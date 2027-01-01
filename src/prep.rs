//! CLI 명령 통합 실행 오케스트레이터 모듈 (C1 심화).
//! 모든 명령(`search`, `transcript`, `visual`, `analyze-prep`)의 실행,
//! 자막→STT 폴백 정책, 시각 경로 선택, 산출물 검증, 단일 JSON 직렬화를 한 곳에서 관리한다.

use std::fs;
use std::path::Path;

use crate::captions::{extract_captions, CaptionOutcome};
use crate::capture::run_stream_capture;
use crate::cli::{CliCommand, PrepMode, RawCaptureOptions, VisualMode};
use crate::config::{normalize_path, RuntimeConfig};
use crate::metadata::{fetch_metadata, VideoMetadata};
use crate::process::CommandExecutor;
use crate::search::run_search;
use crate::storyboard::{fetch_storyboard, StoryboardOutcome};
use crate::stt::transcribe_audio;
use crate::types::{
    ArtifactResponse, ResponseStatus, SearchResponse, StageError, TranscriptInfo, VisualOutput, SCHEMA_VERSION,
};

/// 프로세스 종료 부작용 없이 반환하는 단일 명령 실행 결과.
#[derive(Debug, Clone)]
pub struct CommandOutcome {
    /// 표준 출력에 그대로 쓸 UTF-8 JSON 한 건.
    pub json: String,
    /// 계약 종료 코드 (`0` ok, `2` partial, `1` error).
    pub exit_code: i32,
}

/// 검증된 CLI 명령을 실행하고 직렬화된 JSON과 종료 코드를 반환한다.
pub fn execute_command(
    cmd: CliCommand,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    elapsed_ms: impl Fn() -> u128,
) -> CommandOutcome {
    match cmd {
        CliCommand::Version | CliCommand::Help { .. } | CliCommand::Schema =>
            unreachable!("discovery is handled by main"),
        CliCommand::Doctor { load_model } =>
            crate::doctor::run_doctor(cfg, exec, load_model, elapsed_ms),
        CliCommand::Search { query, limit } => {
            let resp = run_search(&query, limit, cfg, exec, elapsed_ms);
            serialize_outcome(&resp, resp.status.exit_code())
        }
        CliCommand::Transcript { url, out } => {
            run_transcript_cmd(&url, out.as_deref(), cfg, exec, elapsed_ms)
        }
        CliCommand::Visual { url, kind, out } => {
            run_visual_cmd(&url, kind, out.as_deref(), cfg, exec, elapsed_ms)
        }
        CliCommand::AnalyzePrep { url, mode, out } => {
            run_analyze_prep(&url, mode, out.as_deref(), cfg, exec, elapsed_ms)
        }
    }
}

/// 단독 `transcript` 명령을 실행한다.
fn run_transcript_cmd(
    url: &str,
    out_base: Option<&Path>,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    elapsed_ms: impl Fn() -> u128,
) -> CommandOutcome {
    let run_dir = match cfg.create_run_dir(out_base, "transcript") {
        Ok(d) => d,
        Err(e) => return error_outcome("transcript", elapsed_ms(), e),
    };
    let meta = match fetch_metadata(url, cfg, exec, "transcript") {
        Ok(m) => m,
        Err(e) => {
            let resp = ArtifactResponse {
                schema_version: SCHEMA_VERSION,
                command: "transcript".to_string(),
                status: ResponseStatus::Error,
                elapsed_ms: elapsed_ms(),
                video: None,
                mode: None,
                run_dir: Some(normalize_path(&run_dir)),
                transcript: None,
                visual: None,
                errors: vec![e],
            };
            return serialize_outcome(&resp, resp.status.exit_code());
        }
    };
    let video = Some(meta.to_video_info());
    let (status, transcript, errors) = match extract_transcript_or_stt(&meta, &run_dir, cfg, exec) {
        Ok(info) => (ResponseStatus::Ok, Some(info), Vec::new()),
        Err(err) => (ResponseStatus::Error, None, vec![err]),
    };
    let resp = ArtifactResponse {
        schema_version: SCHEMA_VERSION,
        command: "transcript".to_string(),
        status,
        elapsed_ms: elapsed_ms(),
        video,
        mode: None,
        run_dir: Some(normalize_path(&run_dir)),
        transcript,
        visual: None,
        errors,
    };
    serialize_outcome(&resp, resp.status.exit_code())
}

/// 단독 `visual` 명령(`--fast-storyboard` 또는 `--stream-capture`)을 실행한다.
fn run_visual_cmd(
    url: &str,
    kind: VisualMode,
    out_base: Option<&Path>,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    elapsed_ms: impl Fn() -> u128,
) -> CommandOutcome {
    let mode_label = match kind {
        VisualMode::FastStoryboard => "fast-storyboard",
        VisualMode::StreamCapture(_) => "stream-capture",
    };
    let run_dir = match cfg.create_run_dir(out_base, "visual") {
        Ok(d) => d,
        Err(e) => return error_outcome("visual", elapsed_ms(), e),
    };
    let meta = match fetch_metadata(url, cfg, exec, "visual") {
        Ok(m) => m,
        Err(e) => {
            let resp = ArtifactResponse {
                schema_version: SCHEMA_VERSION,
                command: "visual".to_string(),
                status: ResponseStatus::Error,
                elapsed_ms: elapsed_ms(),
                video: None,
                mode: Some(mode_label.to_string()),
                run_dir: Some(normalize_path(&run_dir)),
                transcript: None,
                visual: None,
                errors: vec![e],
            };
            return serialize_outcome(&resp, resp.status.exit_code());
        }
    };
    let video = Some(meta.to_video_info());
    let (visual, errors, partial) = match kind {
        VisualMode::FastStoryboard => extract_storyboard_checked(&meta, &run_dir, cfg, exec),
        VisualMode::StreamCapture(raw_opts) => {
            extract_stream_checked(&meta, &raw_opts, &run_dir, cfg, exec)
        }
    };
    let status = match (&visual, partial) {
        (Some(_), false) if errors.is_empty() => ResponseStatus::Ok,
        (Some(_), _) => ResponseStatus::Partial,
        (None, _) => ResponseStatus::Error,
    };
    let resp = ArtifactResponse {
        schema_version: SCHEMA_VERSION,
        command: "visual".to_string(),
        status,
        elapsed_ms: elapsed_ms(),
        video,
        mode: Some(mode_label.to_string()),
        run_dir: Some(normalize_path(&run_dir)),
        transcript: None,
        visual,
        errors,
    };
    serialize_outcome(&resp, resp.status.exit_code())
}

/// `analyze-prep` 통합 실행 및 `run_dir/manifest.json` 기록을 수행한다.
fn run_analyze_prep(
    url: &str,
    mode: PrepMode,
    out_base: Option<&Path>,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    elapsed_ms: impl Fn() -> u128,
) -> CommandOutcome {
    let run_dir = match cfg.create_run_dir(out_base, "prep") {
        Ok(d) => d,
        Err(e) => return error_outcome("analyze-prep", elapsed_ms(), e),
    };
    let run_dir_str = normalize_path(&run_dir);

    let meta = match fetch_metadata(url, cfg, exec, "prep") {
        Ok(m) => m,
        Err(e) => {
            let resp = ArtifactResponse {
                schema_version: SCHEMA_VERSION,
                command: "analyze-prep".to_string(),
                status: ResponseStatus::Error,
                elapsed_ms: elapsed_ms(),
                video: None,
                mode: Some(mode.as_str().to_string()),
                run_dir: Some(run_dir_str),
                transcript: None,
                visual: None,
                errors: vec![e],
            };
            return finalize_manifest(resp, &run_dir);
        }
    };

    let video = Some(meta.to_video_info());
    let mut errors = Vec::new();

    // 같은 메타데이터만 공유하고 서로 다른 파일에 쓰므로 느린 전사가 화면 탐색을 막지 않는다.
    let (text_result, (visual, visual_errors, _)) = std::thread::scope(|scope| {
        let text = scope.spawn(|| extract_transcript_or_stt(&meta, &run_dir, cfg, exec));
        let scan = || extract_stream_checked(&meta, &RawCaptureOptions::default(), &run_dir, cfg, exec);
        let view = if mode == PrepMode::Game {
            scan()
        } else {
            let board = extract_storyboard_checked(&meta, &run_dir, cfg, exec);
            // 네트워크 장애와 손상된 보드는 고비용 스캔으로 자동 전환하지 않는다.
            if mode == PrepMode::Auto && board.0.is_none()
                && matches!(board.1.as_slice(), [e] if e.code == "BOARD_UNAVAILABLE")
            {
                scan()
            } else {
                board
            }
        };
        let result = text.join().unwrap_or_else(|_| {
            Err(StageError::new("transcript", "WORKER_ERROR", "전사 작업이 중단됐습니다."))
        });
        (result, view)
    });
    let transcript = match text_result {
        Ok(info) => Some(info),
        Err(e) => {
            errors.push(e);
            None
        }
    };
    errors.extend(visual_errors);

    let status = match (transcript.is_some(), visual.is_some(), errors.is_empty()) {
        (true, true, true) => ResponseStatus::Ok,
        (true, _, _) | (_, true, _) => ResponseStatus::Partial,
        _ => ResponseStatus::Error,
    };

    let resp = ArtifactResponse {
        schema_version: SCHEMA_VERSION,
        command: "analyze-prep".to_string(),
        status,
        elapsed_ms: elapsed_ms(),
        video,
        mode: Some(mode.as_str().to_string()),
        run_dir: Some(run_dir_str),
        transcript,
        visual,
        errors,
    };
    finalize_manifest(resp, &run_dir)
}

/// 단일 텍스트 추출 정책: 수동 자막 → 자동 자막 → (부재 확정 시에만) 로컬 STT + 산출물 비어있음 검증.
fn extract_transcript_or_stt(
    meta: &VideoMetadata,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<TranscriptInfo, StageError> {
    let info = match extract_captions(meta, run_dir, cfg, exec) {
        CaptionOutcome::Found(info) => info,
        CaptionOutcome::Absent => transcribe_audio(&meta.url, meta.duration_sec, run_dir, cfg, exec)?,
        CaptionOutcome::Error(err) => return Err(err),
    };
    if !verify_file_non_empty(&info.path) {
        return Err(StageError::new(
            "transcript",
            "EMPTY_ARTIFACT",
            "생성된 transcript.txt가 비어 있거나 읽을 수 없습니다.",
        ));
    }
    Ok(info)
}

/// 단일 스토리보드 추출 정책: `Unavailable` → `BOARD_UNAVAILABLE` 매핑 + 파일 실재 검증.
fn extract_storyboard_checked(
    meta: &VideoMetadata,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> (Option<VisualOutput>, Vec<StageError>, bool) {
    match fetch_storyboard(meta, run_dir, cfg, exec) {
        StoryboardOutcome::Ok { visual, warnings } => {
            if verify_visual_artifacts(&visual) {
                let partial = !warnings.is_empty();
                (Some(visual), warnings, partial)
            } else {
                let mut errs = warnings;
                errs.push(StageError::new(
                    "visual",
                    "EMPTY_ARTIFACT",
                    "생성된 스프라이트 파일을 확인할 수 없습니다.",
                ));
                (None, errs, false)
            }
        }
        StoryboardOutcome::Unavailable => (
            None,
            vec![StageError::new(
                "visual",
                "BOARD_UNAVAILABLE",
                "사용 가능한 스토리보드 포맷이 없습니다.",
            )],
            false,
        ),
        StoryboardOutcome::Error(err) => (None, vec![err], false),
    }
}

/// 단일 스트리밍 캡처 추출 정책 + 시트 파일 실재 검증.
fn extract_stream_checked(
    meta: &VideoMetadata,
    raw_opts: &RawCaptureOptions,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> (Option<VisualOutput>, Vec<StageError>, bool) {
    match run_stream_capture(meta, raw_opts, run_dir, cfg, exec) {
        Ok(outcome) => {
            if verify_visual_artifacts(&outcome.visual) {
                (Some(outcome.visual), outcome.errors, outcome.partial)
            } else {
                let mut errs = outcome.errors;
                errs.push(StageError::new(
                    "visual",
                    "EMPTY_ARTIFACT",
                    "생성된 시트 파일을 확인할 수 없습니다.",
                ));
                (None, errs, false)
            }
        }
        Err(err) => (None, vec![err], false),
    }
}

/// 응답 JSON 한 건을 생성해 `run_dir/manifest.json`에 동일 내용으로 기록한다.
fn finalize_manifest(mut resp: ArtifactResponse, run_dir: &Path) -> CommandOutcome {
    let manifest_path = run_dir.join("manifest.json");
    let json = match serde_json::to_string(&resp) {
        Ok(j) => j,
        Err(e) => {
            resp.status = ResponseStatus::Error;
            resp.errors.push(StageError::new(
                "prep",
                "SERIALIZE_ERROR",
                format!("manifest JSON 직렬화 실패: {}", e),
            ));
            return serialize_outcome(&resp, 1);
        }
    };

    if let Err(e) = fs::write(&manifest_path, json.as_bytes()) {
        resp.status = ResponseStatus::Error;
        resp.errors.push(StageError::new(
            "prep",
            "MANIFEST_WRITE_FAILED",
            format!("manifest.json 저장 실패: {}", e),
        ));
        return serialize_outcome(&resp, 1);
    }

    CommandOutcome {
        json,
        exit_code: resp.status.exit_code(),
    }
}

/// 직렬화 가능한 응답을 `CommandOutcome`으로 변환한다.
pub fn serialize_outcome<T: serde::Serialize>(value: &T, exit_code: i32) -> CommandOutcome {
    match serde_json::to_string(value) {
        Ok(json) => CommandOutcome { json, exit_code },
        Err(e) => CommandOutcome {
            json: format!(
                "{{\"schema_version\":1,\"command\":\"cli\",\"status\":\"error\",\"elapsed_ms\":0,\"errors\":[{{\"stage\":\"cli\",\"code\":\"SERIALIZE_ERROR\",\"message\":\"{}\"}}]}}",
                e
            ),
            exit_code: 1,
        },
    }
}

/// 작업 시작 전 오류 응답을 `CommandOutcome`으로 생성한다.
pub fn error_outcome(command: &str, elapsed_ms: u128, err: StageError) -> CommandOutcome {
    if command == "search" {
        return serialize_outcome(&SearchResponse {
            schema_version: SCHEMA_VERSION, command: command.to_string(),
            status: ResponseStatus::Error, elapsed_ms, results: Vec::new(),
            errors: vec![err],
        }, 1);
    }
    if command == "doctor" {
        return serialize_outcome(&serde_json::json!({
            "schema_version": SCHEMA_VERSION, "command":"doctor", "status":"error",
            "elapsed_ms":elapsed_ms, "checks":[], "errors":[err]
        }), 1);
    }
    let resp = ArtifactResponse::error(command, elapsed_ms, err);
    serialize_outcome(&resp, resp.status.exit_code())
}

/// 파일이 실제로 존재하고 0바이트보다 큰지 확인한다.
fn verify_file_non_empty(path: &str) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// 시각 결과의 모든 이미지 파일이 실제 존재하고 유효한 이미지 형식인지 확인한다.
fn verify_visual_artifacts(visual: &VisualOutput) -> bool {
    match visual {
        VisualOutput::StreamCapture { sheets, .. } => {
            !sheets.is_empty() && sheets.iter().all(|p| crate::types::is_valid_image_file(Path::new(p)))
        }
        VisualOutput::FastStoryboard { sprites } => {
            !sprites.is_empty()
                && sprites
                    .iter()
                    .all(|s| crate::types::is_valid_image_file(Path::new(&s.path)))
        }
    }
}
