//! 2단계 계층적 탐색(scan/zoom) 스트리밍 캡처 및 타일 시트 합성 모듈 (Stage 07).
//! `.tools/plan/_shared/capture.md`의 프로필 선택·시간 계산·HTTP Range 확인·병렬 캡처·시트 합성을 담당한다.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::thread;

use crate::cli::RawCaptureOptions;
use crate::config::{normalize_path, RuntimeConfig, ToolKind};
use crate::range::{RangeSource, TransferBudget, BLOCK};
use crate::metadata::VideoMetadata;
use crate::process::{CommandExecutor, ExecOptions, ToolRunner};
use crate::types::{round3, CellInfo, StageError, VisualOutput};

/// 동시 FFmpeg 캡처 작업자 상한.
const MAX_WORKERS: usize = 4;

/// 1차 스캔 최대 폭 상한(4×4 기준 1280×720 이하).
const SCAN_WIDTH_BUDGET: u32 = 1280;

/// 캡처 프로필 (`scan` 또는 `zoom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureProfile {
    Scan,
    Zoom,
}

impl CaptureProfile {
    /// JSON 출력용 프로필 문자열.
    pub fn as_str(self) -> &'static str {
        match self {
            CaptureProfile::Scan => "scan",
            CaptureProfile::Zoom => "zoom",
        }
    }

    /// 프로필별 최종 JPEG `-q:v` 품질값.
    pub fn jpeg_quality(self) -> u8 {
        match self {
            CaptureProfile::Scan => 6,
            CaptureProfile::Zoom => 3,
        }
    }

    /// 프로필별 `yt-dlp -g` 포맷 선택식.
    /// 음성 병합(`+`), 재생목록(`m3u8`), 전체 다운로드를 배제하고 단일 HTTP 영상 트랙(DASH video-only 우선)을 고른다.
    /// 모든 대체 선택에 프로필 해상도 상한(scan <= 480p, zoom <= 720p)을 유지해 자동 1080p 전환을 차단한다.
    pub fn format_selector(self) -> &'static str {
        match self {
            CaptureProfile::Scan => {
                "bestvideo[height<=480][protocol^=http]/best[height<=480][protocol^=http][vcodec!=none]/bestvideo[height<=360][protocol^=http]/best[height<=360][protocol^=http][vcodec!=none]"
            }
            CaptureProfile::Zoom => {
                "bestvideo[height<=720][protocol^=http]/best[height<=720][protocol^=http][vcodec!=none]"
            }
        }
    }
}

/// 검증이 완료된 스트리밍 캡처 실행 계획 (외부 도구 없이 계산·검증 가능).
#[derive(Debug, Clone, PartialEq)]
pub struct CapturePlan {
    pub profile: CaptureProfile,
    pub start_sec: f64,
    pub end_sec: f64,
    pub width: u32,
    pub cell_height: u32,
    pub grid_k: u32,
    pub max_frames: usize,
    pub interval_sec: f64,
    pub full_range: bool,
    pub targets: Vec<f64>,
}

impl CapturePlan {
    /// 시트당 셀 수 (`K × K`).
    pub fn cells_per_sheet(&self) -> usize {
        (self.grid_k * self.grid_k) as usize
    }

    /// 필요한 시트 총 장수.
    pub fn sheet_count(&self) -> usize {
        let per = self.cells_per_sheet();
        self.targets.len().div_ceil(per)
    }

    /// JSON 출력용 그리드 문자열 (예: `4x4`, `2x2`).
    pub fn grid_label(&self) -> String {
        format!("{}x{}", self.grid_k, self.grid_k)
    }
}

/// 옵션 생략 여부를 보존한 상태에서 프로필·범위·그리드·시각 목록을 한 번에 확정한다.
pub fn resolve_capture_plan(
    duration_sec: f64,
    raw: &RawCaptureOptions,
) -> Result<CapturePlan, StageError> {
    if !duration_sec.is_finite() || duration_sec <= 0.0 {
        return Err(StageError::new(
            "visual",
            "INVALID_DURATION",
            "유효한 영상 길이(양의 유한 실수)가 필요합니다.",
        ));
    }

    // 1. 프로필 먼저 결정 (--zoom 또는 명시된 --width >= 640이면 zoom)
    let profile = if raw.zoom || raw.width.map(|w| w >= 640).unwrap_or(false) {
        CaptureProfile::Zoom
    } else {
        CaptureProfile::Scan
    };

    // 직접 호출과 CLI가 같은 허용 범위를 사용한다.
    crate::cli::validate_raw_capture_options(raw)?;
    let (default_width, default_frames) = match profile {
        CaptureProfile::Scan => (320, 16),
        CaptureProfile::Zoom => (640, 4),
    };
    let width = raw.width.unwrap_or(default_width);
    let max_frames = raw.max_frames.unwrap_or(default_frames);
    let start_sec = raw.start.unwrap_or(0.0);
    let end_sec = raw.end.unwrap_or(duration_sec);
    if profile == CaptureProfile::Zoom && start_sec.abs() < 1e-9 && (end_sec - duration_sec).abs() < 1e-9 {
        return Err(StageError::new(
            "visual", "FULL_RANGE_ZOOM", "전체 영상 구간과 동일한 확대 요청은 허용하지 않습니다.",
        ));
    }

    if !start_sec.is_finite()
        || !end_sec.is_finite()
        || start_sec < 0.0
        || start_sec >= end_sec
        || end_sec > duration_sec + 1e-9
    {
        return Err(StageError::new(
            "visual",
            "INVALID_RANGE",
            "구간은 0 <= start < end <= duration 조건을 만족해야 합니다.",
        ));
    }

    // 5. 그리드 크기 K 결정 (scan: min(4, floor(1280/width)), zoom: 2)
    let grid_k = match profile {
        CaptureProfile::Scan => (SCAN_WIDTH_BUDGET / width).clamp(1, 4),
        CaptureProfile::Zoom => 2,
    };
    let cell_height = (width * 9) / 16;

    // 6. 균등 분할 시각 계산 (직전 시각에 반올림 간격을 누적하지 않음)
    let interval_sec = (end_sec - start_sec) / (max_frames as f64);
    let targets: Vec<f64> = (0..max_frames)
        .map(|i| start_sec + (i as f64) * interval_sec)
        .collect();

    let full_range = start_sec.abs() < 1e-9 && (end_sec - duration_sec).abs() < 1e-6;

    Ok(CapturePlan {
        profile,
        start_sec,
        end_sec,
        width,
        cell_height,
        grid_k,
        max_frames,
        interval_sec,
        full_range,
        targets,
    })
}

/// 시각(초)을 오버레이 표시용 문자열로 포맷한다.
/// 소수 초가 있거나 정밀 간격(`interval < 1.0`)이면 `.mmm` 밀리초를 포함한다.
pub fn format_timestamp(sec: f64, include_millis: bool) -> String {
    let clamped = sec.max(0.0);
    let total_ms = (clamped * 1000.0).round() as u64;
    let total_sec = total_ms / 1000;
    let ms = total_ms % 1000;
    let hours = total_sec / 3600;
    let mins = (total_sec % 3600) / 60;
    let secs = total_sec % 60;

    if hours > 0 {
        if include_millis {
            format!("{:02}:{:02}:{:02}.{:03}", hours, mins, secs, ms)
        } else {
            format!("{:02}:{:02}:{:02}", hours, mins, secs)
        }
    } else if include_millis {
        format!("{:02}:{:02}.{:03}", mins, secs, ms)
    } else {
        format!("{:02}:{:02}", mins, secs)
    }
}

/// 스트리밍 캡처 결과.
#[derive(Debug, Clone)]
pub struct CaptureOutcome {
    pub visual: VisualOutput,
    pub errors: Vec<StageError>,
    pub partial: bool,
}

/// 프로필·범위 검증 → `yt-dlp -g` → HTTP Range 검사 → 병렬 프레임 캡처 → 타일 시트 합성을 실행한다.
pub fn run_stream_capture(
    meta: &VideoMetadata,
    raw_opts: &RawCaptureOptions,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<CaptureOutcome, StageError> {
    let duration = meta.duration_sec.ok_or_else(|| {
        StageError::new(
            "visual",
            "INVALID_DURATION",
            "영상 길이 메타데이터가 없어 스트리밍 캡처를 수행할 수 없습니다.",
        )
    })?;
    let plan = resolve_capture_plan(duration, raw_opts)?;
    if cfg.max_transfer_bytes == 0 {
        return Err(StageError::new("visual", "INVALID_CONFIG", "VIDSCOUT_MAX_TRANSFER_BYTES는 양의 u64여야 합니다."));
    }
    let budget = TransferBudget::new(cfg.max_transfer_bytes);

    // 필요한 도구 사전 확인 (네트워크 요청 전 검증)
    let _ = cfg.resolve_tool(ToolKind::YtDlp, "visual")?;
    let _ = cfg.resolve_tool(ToolKind::Ffmpeg, "visual")?;

    let mut warnings = Vec::new();
    let (stream_url, mut stream_height) =
        resolve_direct_stream(&meta.url, plan.profile, cfg, exec)?;
    // 동일 권한과 선택 옵션으로만 최대 한 번 직링크를 다시 조회한다.
    // HTTP 403은 만료라고 추정하지 않는다. 초기 probe도 같은 예산을 공유한다.
    let mut refreshed = false;
    let source = match RangeSource::open(&stream_url, cfg.timeout, exec, &budget) {
        Err(e) if e.code == "SIGNATURE_EXPIRED" => {
            refreshed = true;
            let (fresh_url, fresh_h) = resolve_direct_stream(&meta.url, plan.profile, cfg, exec)?;
            stream_height = fresh_h;
            RangeSource::open(&fresh_url, cfg.timeout, exec, &budget)?
        }
        other => other?,
    };

    if plan.profile == CaptureProfile::Zoom {
        if let Some(h) = stream_height {
            if h < 720 {
                warnings.push(StageError::new(
                    "visual",
                    "LOW_RES_FALLBACK",
                    format!("720p 스트림을 찾지 못해 {}p 해상도를 사용합니다.", h),
                ));
            }
        }
    }

    // 개별 프레임 PNG 임시 디렉터리
    let frames_dir = run_dir.join("frames");
    fs::create_dir_all(&frames_dir).map_err(|e| {
        StageError::new("visual", "IO_ERROR", format!("frames 폴더 생성 실패: {}", e))
    })?;

    // 병렬 캡처 (최대 4개 작업자) + 서명 만료 시 1회 직링크 갱신 후 미완료 지점만 재시도
    let mut results = capture_frames_parallel(&source, &plan, &frames_dir, cfg, exec);
    let expired_indices: Vec<usize> = results
        .iter()
        .enumerate()
        .filter_map(|(idx, r)| match r {
            Err(e) if e.code == "SIGNATURE_EXPIRED" => Some(idx),
            _ => None,
        })
        .collect();

    let denied = results.iter().any(|r| matches!(r, Err(e) if e.code == "HTTP_403"));
    if !refreshed && !denied && !expired_indices.is_empty() {
        let retry = (|| {
            let (new_url, new_h) = resolve_direct_stream(&meta.url, plan.profile, cfg, exec)?;
            let fresh = RangeSource::open(&new_url, cfg.timeout, exec, &budget)?;
            if fresh.size() != source.size() || matches!((stream_height, new_h), (Some(a), Some(b)) if a != b) {
                return Err(StageError::new("visual", "STREAM_CHANGED", "직링크 갱신 후 영상 크기 또는 해상도가 달라졌습니다."));
            }
            // 실패한 이전 프레임 파일이 있어도 덮어쓰지 않는다.
            let retry_dir = frames_dir.join("retry");
            fs::create_dir(&retry_dir).map_err(|e| StageError::new("visual", "IO_ERROR", format!("재시도 폴더 생성 실패: {e}")))?;
            for &idx in &expired_indices {
                results[idx] = capture_single_frame(&fresh, &plan, idx, &retry_dir, cfg, exec);
            }
            Ok::<(), StageError>(())
        })();
        if let Err(error) = retry {
            for idx in expired_indices { results[idx] = Err(error.clone()); }
        }
    }

    // 결과 집계 및 셀 매핑 (완료 순서와 무관하게 index 순 정렬)
    let per_sheet = plan.cells_per_sheet();
    let mut cells = Vec::with_capacity(plan.max_frames);
    let mut captured_count = 0usize;
    let mut errors = warnings;

    for (idx, res) in results.iter().enumerate() {
        let sheet = idx / per_sheet;
        let cell = idx % per_sheet;
        let target_sec = round3(plan.targets[idx]);
        match res {
            Ok(path) if path.is_file() => {
                captured_count += 1;
                cells.push(CellInfo {
                    index: idx,
                    target_sec,
                    sheet,
                    cell,
                    missing: None,
                });
            }
            Ok(_) => {
                errors.push(StageError::with_index(
                    "visual",
                    "FRAME_MISSING",
                    format!("프레임 {} 파일이 생성되지 않았습니다.", idx),
                    idx,
                ));
                cells.push(CellInfo {
                    index: idx,
                    target_sec,
                    sheet,
                    cell,
                    missing: Some(true),
                });
            }
            Err(e) => {
                errors.push(StageError::with_index("visual", e.code.clone(), e.message.clone(), idx));
                cells.push(CellInfo {
                    index: idx,
                    target_sec,
                    sheet,
                    cell,
                    missing: Some(true),
                });
            }
        }
    }

    if captured_count == 0 {
        return Err(select_capture_failure(errors));
    }

    // 시트별 타일 합성 (단 한 번 JPEG 인코딩) 및 시트별 실제 이미지 유효성 검증
    let sheet_count = plan.sheet_count();
    let mut sheets = Vec::with_capacity(sheet_count);
    for s_idx in 0..sheet_count {
        let start_i = s_idx * per_sheet;
        let end_i = ((s_idx + 1) * per_sheet).min(plan.max_frames);
        let sheet_inputs: Vec<Option<PathBuf>> = (start_i..end_i)
            .map(|i| match &results[i] {
                Ok(p) if p.is_file() => Some(p.clone()),
                _ => None,
            })
            .collect();

        let sheet_path = run_dir.join(format!("sheet-{:02}.jpg", s_idx + 1));
        compose_sheet(&sheet_inputs, &plan, &sheet_path, cfg, exec)?;
        if !crate::types::is_valid_image_file(&sheet_path) {
            return Err(StageError::new(
                "visual",
                "EMPTY_ARTIFACT",
                format!("생성된 시트 파일이 유효한 이미지가 아닙니다: {}", sheet_path.display()),
            ));
        }
        sheets.push(normalize_path(&sheet_path));
    }

    let partial = captured_count < plan.max_frames || !errors.is_empty();
    Ok(CaptureOutcome {
        visual: VisualOutput::StreamCapture {
            start_sec: round3(plan.start_sec),
            end_sec: round3(plan.end_sec),
            profile: plan.profile.as_str().to_string(),
            width: plan.width,
            stream_height,
            grid: plan.grid_label(),
            requested: plan.max_frames,
            captured: captured_count,
            interval_sec: round3(plan.interval_sec),
            sheets,
            cells,
            full_range: plan.full_range,
            transfer: budget.snapshot(),
        },
        errors,
        partial,
    })
}

/// 시트가 없으면 기존 단일 오류 계약을 유지하되 권한 차단과 예산 소진을 숨기지 않는다.
/// 같은 종류가 여러 개일 때 첫 프레임의 오류와 인덱스를 보존한다.
fn select_capture_failure(errors: Vec<StageError>) -> StageError {
    let budget = errors.iter().find(|e| e.code == "TRANSFER_BUDGET_EXCEEDED");
    if let Some(denied) = errors.iter().find(|e| e.code == "HTTP_403") {
        let mut primary = denied.clone();
        if let Some(budget) = budget {
            primary.message.push_str(&format!(" | {}: {}", budget.code, budget.message));
        }
        return primary;
    }
    if let Some(budget) = budget {
        return budget.clone();
    }
    errors.into_iter().find(|e| e.code != "LOW_RES_FALLBACK").unwrap_or_else(|| {
        StageError::new("visual", "CAPTURE_FAILED", "유효한 캡처 프레임이 하나도 없습니다.")
    })
}

/// `yt-dlp -g --print "%(height)s"`로 직링크 URL과 선택된 실제 스트림 높이를 얻는다.
fn resolve_direct_stream(
    video_url: &str,
    profile: CaptureProfile,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<(String, Option<u32>), StageError> {
    let args = vec![
        "--ignore-config".to_string(),
        "--no-playlist".to_string(),
        "-f".to_string(),
        profile.format_selector().to_string(),
        "--print".to_string(),
        "%(height)s".to_string(),
        "-g".to_string(),
        video_url.to_string(),
    ];
    let runner = ToolRunner::new(cfg, exec);
    let out = runner.run_tool(
        ToolKind::YtDlp,
        &args,
        "visual",
        "STREAM_RESOLVE_FAILED",
        "스트림 직링크 조회 실패",
    )?;

    let text = String::from_utf8_lossy(&out.stdout);
    let mut height = None;
    let mut stream_url = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            stream_url = Some(trimmed.to_string());
        } else if let Ok(h) = trimmed.parse::<u32>() {
            height = Some(h);
        }
    }

    let url = stream_url.ok_or_else(|| {
        StageError::new(
            "visual",
            "STREAM_RESOLVE_FAILED",
            "yt-dlp에서 유효한 HTTP(S) 영상 직링크를 얻지 못했습니다.",
        )
    })?;
    Ok((url, height))
}

/// 최대 `MAX_WORKERS`(4)개 스레드로 개별 프레임들을 병렬 캡처하고 인덱스 순 결과를 돌려준다.
fn capture_frames_parallel(
    source: &RangeSource<'_>,
    plan: &CapturePlan,
    frames_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Vec<Result<PathBuf, StageError>> {
    let count = plan.targets.len();
    let workers = MAX_WORKERS.min(count).max(1);
    let next_idx = Arc::new(AtomicUsize::new(0));
    let slots: Arc<Mutex<Vec<Option<Result<PathBuf, StageError>>>>> =
        Arc::new(Mutex::new(vec![None; count]));

    thread::scope(|s| {
        for _ in 0..workers {
            let next_idx = Arc::clone(&next_idx);
            let slots = Arc::clone(&slots);
            s.spawn(move || loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= count {
                    break;
                }
                let res = capture_single_frame(source, plan, idx, frames_dir, cfg, exec);
                if let Ok(mut guard) = slots.lock() {
                    guard[idx] = Some(res);
                }
            });
        }
    });

    let mut guard = slots.lock().unwrap();
    guard
        .drain(..)
        .enumerate()
        .map(|(i, item)| {
            item.unwrap_or_else(|| {
                Err(StageError::with_index(
                    "visual",
                    "FRAME_MISSING",
                    format!("프레임 {} 결과가 누락되었습니다.", i),
                    i,
                ))
            })
        })
        .collect()
}

/// FFmpeg 선행 `-ss` 탐색으로 단일 프레임을 캡처하고 비율 보존 리사이즈·여백·타임스탬프 필터를 적용한다.
fn capture_single_frame(
    source: &RangeSource<'_>,
    plan: &CapturePlan,
    idx: usize,
    frames_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<PathBuf, StageError> {
    let target = plan.targets[idx];
    let frame_path = frames_dir.join(format!("frame-{:03}.png", idx));
    let include_ms = plan.interval_sec < 1.0 || target.fract().abs() >= 1e-6;
    let label = format_timestamp(target, include_ms).replace(':', "\\:");

    // 비율 보존 축소 후 잘라내기 없이 목표 셀(W×H)에 여백(pad)을 채운다.
    let vf = format!(
        "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black,drawtext=text='{label}':x=6:y=6:fontsize=14:fontcolor=white:box=1:boxcolor=black@0.65:boxborderw=3",
        w = plan.width,
        h = plan.cell_height,
        label = label
    );

    source.capture(|stream_url| {
        let args = vec![
            "-nostdin".to_string(),
            "-n".to_string(),
            "-request_size".to_string(),
            BLOCK.to_string(),
            "-ss".to_string(),
            format!("{:.3}", target),
            "-i".to_string(),
            stream_url.to_string(),
            "-an".to_string(),
            "-frames:v".to_string(),
            "1".to_string(),
            "-vf".to_string(),
            vf,
            frame_path.to_string_lossy().to_string(),
        ];

        let runner = ToolRunner::new(cfg, exec);
        runner.run_tool_with(
            ToolKind::Ffmpeg,
            &args,
            &ExecOptions::new(cfg.timeout),
            "visual",
            |exit, msg| {
                // FFmpeg only receives a local proxy URL. Only the proxy's actual
                // classified upstream response may trigger a renewal, not stderr text.
                let code = "FRAME_CAPTURE_ERROR";
                let text = if msg.is_empty() {
                    format!("프레임 {} 캡처 실패 (exit {})", idx, exit)
                } else {
                    msg.to_string()
                };
                (code.to_string(), text)
            },
        )?;

        Ok(frame_path)
    })
}

/// 한 시트에 속하는 프레임들을 `K×K` 타일로 묶어 단일 JPEG(`-q:v 6` 또는 `3`)로 저장한다.
/// 누락 칸은 검은색 `lavfi` 플레이스홀더로 채워 다른 프레임을 당기거나 복제하지 않는다.
fn compose_sheet(
    inputs: &[Option<PathBuf>],
    plan: &CapturePlan,
    sheet_path: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<(), StageError> {
    let per_sheet = plan.cells_per_sheet();
    let mut args = vec!["-nostdin".to_string(), "-n".to_string()];

    // 빈칸 입력은 반드시 1프레임(r=1, d=1 + trim=end_frame=1)으로 제한한다.
    // 기본 r=25(25프레임)이면 concat 뒤의 정상 프레임들이 첫 타일 밖으로 밀려 검게 사라진다.
    for slot in 0..per_sheet {
        match inputs.get(slot).and_then(Option::as_ref) {
            Some(path) => {
                args.push("-i".to_string());
                args.push(path.to_string_lossy().to_string());
            }
            None => {
                args.push("-f".to_string());
                args.push("lavfi".to_string());
                args.push("-i".to_string());
                args.push(format!(
                    "color=c=black:s={}x{}:d=1:r=1",
                    plan.width, plan.cell_height
                ));
            }
        }
    }

    // 모든 입력을 정확히 1프레임으로 자른 뒤 concat → tile=KxK로 묶는다.
    let mut filter = String::new();
    for slot in 0..per_sheet {
        filter.push_str(&format!(
            "[{}:v]trim=end_frame=1,setpts=PTS-STARTPTS[v{}];",
            slot, slot
        ));
    }
    for slot in 0..per_sheet {
        filter.push_str(&format!("[v{}]", slot));
    }
    filter.push_str(&format!(
        "concat=n={}:v=1:a=0,tile={}x{}",
        per_sheet, plan.grid_k, plan.grid_k
    ));

    args.push("-filter_complex".to_string());
    args.push(filter);
    args.push("-frames:v".to_string());
    args.push("1".to_string());
    args.push("-q:v".to_string());
    args.push(plan.profile.jpeg_quality().to_string());
    args.push(sheet_path.to_string_lossy().to_string());

    let runner = ToolRunner::new(cfg, exec);
    runner.run_tool(
        ToolKind::Ffmpeg,
        &args,
        "visual",
        "SHEET_COMPOSE_FAILED",
        "시트 합성 실패",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_error(code: &str, message: &str, index: usize) -> StageError {
        StageError::with_index("visual", code, message, index)
    }

    #[test]
    fn complete_failure_prioritizes_access_denial_and_keeps_budget_details() {
        let warning = StageError::new("visual", "LOW_RES_FALLBACK", "low resolution");
        let expiry = frame_error("SIGNATURE_EXPIRED", "gone (410)", 0);
        let denied = frame_error("HTTP_403", "access denied (403)", 1);
        let budget = frame_error("TRANSFER_BUDGET_EXCEEDED", "reserved 42 / 42 bytes; next 2 bytes", 2);
        for order in [vec![warning.clone(), expiry.clone(), denied.clone(), budget.clone()],
                      vec![budget.clone(), expiry.clone(), denied.clone(), warning.clone()]] {
            let selected = select_capture_failure(order);
            assert_eq!(selected.code, "HTTP_403");
            assert_eq!(selected.index, Some(1));
            assert!(selected.message.contains("access denied (403)"));
            assert!(selected.message.contains("TRANSFER_BUDGET_EXCEEDED"));
            assert!(selected.message.contains("42 / 42 bytes"));
        }
    }

    #[test]
    fn complete_failure_preserves_budget_over_unrelated_capture_errors() {
        let expired = frame_error("SIGNATURE_EXPIRED", "gone", 0);
        let missing = frame_error("FRAME_MISSING", "missing", 1);
        let budget = frame_error("TRANSFER_BUDGET_EXCEEDED", "reserved 42 / 42 bytes", 2);
        let selected = select_capture_failure(vec![expired, missing, budget.clone()]);
        assert_eq!(selected, budget);
    }

    #[test]
    fn complete_failure_keeps_legacy_fallback_for_other_errors() {
        let warning = StageError::new("visual", "LOW_RES_FALLBACK", "low resolution");
        let first = frame_error("FRAME_MISSING", "first", 0);
        let second = frame_error("RANGE_UNSUPPORTED", "second", 1);
        assert_eq!(select_capture_failure(vec![warning.clone(), first.clone(), second]), first);
        assert_eq!(select_capture_failure(vec![warning]).code, "CAPTURE_FAILED");
        assert_eq!(select_capture_failure(vec![]).code, "CAPTURE_FAILED");
    }

    #[test]
    fn reference_table_all_rows() {
        // 0~60s, default scan (16, 320px, 4x4, 1 sheet)
        let p = resolve_capture_plan(60.0, &RawCaptureOptions::default()).unwrap();
        assert_eq!(p.profile, CaptureProfile::Scan);
        assert_eq!(p.width, 320);
        assert_eq!(p.grid_k, 4);
        assert_eq!(p.max_frames, 16);
        assert!((p.interval_sec - 3.75).abs() < 1e-9);
        assert!((p.targets[0] - 0.0).abs() < 1e-9);
        assert!((p.targets[15] - 56.25).abs() < 1e-9);
        assert_eq!(p.sheet_count(), 1);
        assert!(p.full_range);

        // 0~10,800s, default scan
        let p = resolve_capture_plan(10800.0, &RawCaptureOptions::default()).unwrap();
        assert!((p.interval_sec - 675.0).abs() < 1e-9);
        assert!((p.targets[15] - 10125.0).abs() < 1e-9);
        assert_eq!(p.sheet_count(), 1);
        assert_eq!(format_timestamp(10125.0, false), "02:48:45");

        // 42~46s, scan (16 frames)
        let opts = RawCaptureOptions {
            start: Some(42.0),
            end: Some(46.0),
            ..Default::default()
        };
        let p = resolve_capture_plan(60.0, &opts).unwrap();
        assert_eq!(p.profile, CaptureProfile::Scan);
        assert!((p.interval_sec - 0.25).abs() < 1e-9);
        assert!((p.targets[0] - 42.0).abs() < 1e-9);
        assert!((p.targets[15] - 45.75).abs() < 1e-9);
        assert_eq!(p.sheet_count(), 1);
        assert_eq!(format_timestamp(42.25, true), "00:42.250");

        // 42~46s zoom (default 4 frames, 640px, 2x2, 1 sheet)
        let opts = RawCaptureOptions {
            start: Some(42.0),
            end: Some(46.0),
            zoom: true,
            ..Default::default()
        };
        let p = resolve_capture_plan(60.0, &opts).unwrap();
        assert_eq!(p.profile, CaptureProfile::Zoom);
        assert_eq!(p.width, 640);
        assert_eq!(p.grid_k, 2);
        assert_eq!(p.max_frames, 4);
        assert!((p.interval_sec - 1.0).abs() < 1e-9);
        assert_eq!(p.targets, vec![42.0, 43.0, 44.0, 45.0]);
        assert_eq!(p.sheet_count(), 1);

        // 42~46s zoom 16 frames -> 4 sheets
        let opts = RawCaptureOptions {
            start: Some(42.0),
            end: Some(46.0),
            max_frames: Some(16),
            zoom: true,
            ..Default::default()
        };
        let p = resolve_capture_plan(60.0, &opts).unwrap();
        assert_eq!(p.sheet_count(), 4);

        // 0~60s scan 100 frames -> 7 sheets
        let opts = RawCaptureOptions {
            max_frames: Some(100),
            ..Default::default()
        };
        let p = resolve_capture_plan(60.0, &opts).unwrap();
        assert!((p.interval_sec - 0.6).abs() < 1e-9);
        assert!((p.targets[99] - 59.4).abs() < 1e-9);
        assert_eq!(p.sheet_count(), 7);

        // 42~46s scan 1 frame
        let opts = RawCaptureOptions {
            start: Some(42.0),
            end: Some(46.0),
            max_frames: Some(1),
            ..Default::default()
        };
        let p = resolve_capture_plan(60.0, &opts).unwrap();
        assert!((p.interval_sec - 4.0).abs() < 1e-9);
        assert_eq!(p.targets, vec![42.0]);
        assert_eq!(p.sheet_count(), 1);
    }

    #[test]
    fn boundary_widths_and_frames_and_zoom_guards() {
        // width 255 -> err, 256 -> 4x4 scan, 480 -> 2x2 scan, 639 -> 2x2 scan, 640 without range -> err (zoom)
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(255), ..Default::default() }
        )
        .is_err());

        let p256 = resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(256), ..Default::default() },
        )
        .unwrap();
        assert_eq!(p256.profile, CaptureProfile::Scan);
        assert_eq!(p256.grid_k, 4);

        let p480 = resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(480), ..Default::default() },
        )
        .unwrap();
        assert_eq!(p480.profile, CaptureProfile::Scan);
        assert_eq!(p480.grid_k, 2);

        let p639 = resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(639), ..Default::default() },
        )
        .unwrap();
        assert_eq!(p639.profile, CaptureProfile::Scan);
        assert_eq!(p639.grid_k, 2);

        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(640), ..Default::default() }
        )
        .is_err());

        // zoom + width 639 -> err
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions {
                start: Some(10.0),
                end: Some(20.0),
                width: Some(639),
                zoom: true,
                ..Default::default()
            }
        )
        .is_err());

        // zoom equal to full video -> err
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions {
                start: Some(0.0),
                end: Some(60.0),
                zoom: true,
                ..Default::default()
            }
        )
        .is_err());

        // max_frames 0 / 101 -> err
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions { max_frames: Some(0), ..Default::default() }
        )
        .is_err());
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions { max_frames: Some(101), ..Default::default() }
        )
        .is_err());
    }

    #[test]
    fn format_selector_supports_dash_video_only_http_tracks() {
        let scan = CaptureProfile::Scan.format_selector();
        let zoom = CaptureProfile::Zoom.format_selector();
        assert!(scan.starts_with("bestvideo[height<=480][protocol^=http]"));
        assert!(zoom.starts_with("bestvideo[height<=720][protocol^=http]"));
        // 모든 대체 선택에 해상도 상한이 유지되어 자동 1080p 전환이 차단되어야 한다.
        assert!(scan.split('/').all(|branch| branch.contains("height<=")));
        assert!(zoom.split('/').all(|branch| branch.contains("height<=720")));
        // 과도한 폭 상한(>3840) 거절 확인
        assert!(resolve_capture_plan(
            60.0,
            &RawCaptureOptions { width: Some(4000), ..Default::default() }
        )
        .is_err());
    }
}
