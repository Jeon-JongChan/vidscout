//! 자막 부재 확정 시에만 실행되는 오디오 전용 추출 및 로컬 Whisper STT 모듈 (Stage 05).

use std::fs;
use std::path::Path;

use crate::captions::{parse_vtt, write_timing};
use crate::config::{normalize_path, RuntimeConfig, ToolKind};
use crate::process::{sanitized_stderr, CommandExecutor, ExecOptions, ToolRunner};
use crate::types::{StageError, TranscriptInfo};

/// 오디오 전용 트랙을 16kHz mono PCM WAV로 변환한 뒤 로컬 `whisper-cli`로 전사한다.
/// 합본 영상 폴백은 사용하지 않으며, 무음·모델 부재·오디오 없음·전사 실패를 구분한다.
pub fn transcribe_audio(
    url: &str,
    duration_sec: Option<f64>,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> Result<TranscriptInfo, StageError> {
    // 자막이 없을 때만 STT 도구와 모델 존재 여부를 검증한다.
    let ytdlp = cfg.resolve_tool(ToolKind::YtDlp, "stt")?;
    let ffmpeg = cfg.resolve_tool(ToolKind::Ffmpeg, "stt")?;
    let _ = cfg.resolve_tool(ToolKind::Whisper, "stt")?;
    let model = cfg.resolve_tool(ToolKind::WhisperModel, "stt")?;

    let audio_wav = run_dir.join("audio.wav");
    if audio_wav.exists() {
        return Err(StageError::new(
            "stt",
            "FILE_EXISTS",
            "중간 오디오 파일(audio.wav)이 이미 존재해 덮어쓰기를 중단했습니다.",
        ));
    }

    let ytdlp_args = vec![
        "--ignore-config".to_string(),
        "--no-playlist".to_string(),
        "-f".to_string(),
        "bestaudio".to_string(),
        "-o".to_string(),
        "-".to_string(),
        url.to_string(),
    ];
    let ffmpeg_args = vec![
        "-nostdin".to_string(),
        "-n".to_string(),
        "-i".to_string(),
        "pipe:0".to_string(),
        "-vn".to_string(),
        "-ar".to_string(),
        "16000".to_string(),
        "-ac".to_string(),
        "1".to_string(),
        "-c:a".to_string(),
        "pcm_s16le".to_string(),
        audio_wav.to_string_lossy().to_string(),
    ];

    // 긴 영상의 오디오 다운로드·WAV 변환이 일반 타임아웃(60초)에 걸리지 않도록 STT 타임아웃을 적용한다.
    let pipe_out = exec
        .run_pipe(&ytdlp, &ytdlp_args, &ffmpeg, &ffmpeg_args, &ExecOptions::new(cfg.stt_timeout))
        .map_err(|e| StageError::new("stt", e.code(), e.message()))?;

    if pipe_out.producer_exit != 0 {
        let msg = sanitized_stderr(&pipe_out.producer_stderr);
        let lower = msg.to_ascii_lowercase();
        let code = if lower.contains("requested format is not available")
            || lower.contains("no audio")
            || lower.contains("bestaudio")
        {
            "NO_AUDIO_ONLY"
        } else {
            "AUDIO_FETCH_ERROR"
        };
        return Err(StageError::new(
            "stt",
            code,
            if msg.is_empty() {
                format!("오디오 전용 스트림 추출 실패 (exit {})", pipe_out.producer_exit)
            } else {
                msg
            },
        ));
    }
    if pipe_out.consumer_exit != 0 {
        let msg = sanitized_stderr(&pipe_out.consumer_stderr);
        return Err(StageError::new(
            "stt",
            "AUDIO_CONVERT_ERROR",
            if msg.is_empty() {
                format!("FFmpeg WAV 변환 실패 (exit {})", pipe_out.consumer_exit)
            } else {
                msg
            },
        ));
    }

    if !audio_wav.is_file() {
        return Err(StageError::new(
            "stt",
            "AUDIO_CONVERT_ERROR",
            "audio.wav 파일이 생성되지 않았습니다.",
        ));
    }

    let speech_prefix = run_dir.join("speech");
    let speech_txt = run_dir.join("speech.txt");
    let speech_vtt = run_dir.join("speech.vtt");
    // Windows whisper-cli(C++ fopen)가 한글·공백 포함 모델 경로를 열지 못하는 문제를 피하기 위해
    // 모델 디렉터리를 작업 디렉터리로 두고 파일명만 -m으로 전달한다.
    let (model_arg, model_cwd) = match (model.parent(), model.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => (
            name.to_string_lossy().to_string(),
            Some(parent.to_path_buf()),
        ),
        _ => (model.to_string_lossy().to_string(), None),
    };
    let whisper_args = vec![
        "-m".to_string(),
        model_arg,
        "-f".to_string(),
        audio_wav.to_string_lossy().to_string(),
        "-l".to_string(),
        "auto".to_string(),
        "-otxt".to_string(),
        "-of".to_string(),
        speech_prefix.to_string_lossy().to_string(),
        "-ovtt".to_string(),
    ];

    let mut w_opts = ExecOptions::new(cfg.stt_timeout);
    w_opts.cwd = model_cwd;
    let runner = ToolRunner::new(cfg, exec);
    runner.run_tool_with(ToolKind::Whisper, &whisper_args, &w_opts, "stt", |exit, msg| {
        let text = if msg.is_empty() {
            format!("whisper-cli 실행 실패 (exit {})", exit)
        } else {
            msg.to_string()
        };
        ("STT_ERROR".to_string(), text)
    })?;

    if !speech_txt.is_file() {
        return Err(StageError::new(
            "stt",
            "STT_EMPTY",
            "whisper-cli 출력 텍스트 파일(speech.txt)이 생성되지 않았습니다.",
        ));
    }

    let raw_text = fs::read_to_string(&speech_txt).map_err(|e| {
        StageError::new("stt", "IO_ERROR", format!("speech.txt 읽기 실패: {}", e))
    })?;
    let cleaned = filter_speech_transcript(&raw_text)?;

    let transcript_path = run_dir.join("transcript.txt");
    if transcript_path.exists() {
        return Err(StageError::new(
            "stt",
            "FILE_EXISTS",
            "transcript.txt가 이미 존재해 덮어쓰기를 중단했습니다.",
        ));
    }
    fs::write(&transcript_path, cleaned.as_bytes()).map_err(|e| {
        StageError::new("stt", "IO_ERROR", format!("transcript.txt 저장 실패: {}", e))
    })?;

    // whisper-cli가 VTT를 함께 생성한 경우에만 선택적으로 transcript.tsv를 만든다.
    let timing_path = try_build_whisper_timing(&speech_vtt, run_dir, duration_sec);

    Ok(TranscriptInfo {
        source: "whisper".to_string(),
        language: None,
        path: normalize_path(&transcript_path),
        timing_path,
    })
}

/// Whisper가 생성한 `speech.vtt`가 유효하면 `transcript.tsv`로 저장하고 경로를 반환한다.
fn try_build_whisper_timing(
    speech_vtt: &Path,
    run_dir: &Path,
    duration_sec: Option<f64>,
) -> Option<String> {
    let raw_vtt = fs::read(speech_vtt).ok()?;
    let cues = parse_vtt(&raw_vtt, duration_sec).ok()?;
    if cues.is_empty() {
        return None;
    }
    let timing_path = run_dir.join("transcript.tsv");
    write_timing(&timing_path, &cues).ok()?;
    Some(normalize_path(&timing_path))
}

/// Whisper 전사 원문에서 비발화·효과음 표기(`[GUNSHOTS]`, `(music)`, `*sigh*`, `♪...♪` 등)와
/// 연속 반복 환각을 1차 필터링한다. 실제 발화가 남지 않으면 `STT_NO_SPEECH` 오류를 반환한다.
pub fn filter_speech_transcript(raw: &str) -> Result<String, StageError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(StageError::new(
            "stt",
            "STT_EMPTY",
            "전사 결과가 비어 있습니다 (무음 또는 발화 미감지).",
        ));
    }

    let mut tokens = trimmed.split_whitespace();
    let mut words = Vec::new();
    while let Some(word) = tokens.next() {
        if matches!(word, "♪" | "♫" | "♬") || skip_sound_label(word, &mut tokens) {
            continue;
        }
        words.push(word);
    }

    let deduped = collapse_hallucination_loops(&words);
    let cleaned = deduped.join(" ");

    // 구두점이나 기호만 남은 결과는 발화로 인정하지 않는다.
    let has_speech_chars = cleaned.chars().any(|c| c.is_alphanumeric());
    if !has_speech_chars {
        return Err(StageError::new(
            "stt",
            "STT_NO_SPEECH",
            "실제 발화 없이 효과음·비발화 표기만 감지되었습니다.",
        ));
    }

    Ok(cleaned)
}

/// 짝이 맞는 구분자 안의 문구 전체가 알려진 효과음일 때만 뒤따르는 어절까지 소비한다.
fn skip_sound_label<'a>(word: &'a str, rest: &mut std::str::SplitWhitespace<'a>) -> bool {
    let Some((open, close)) = [('[', ']'), ('(', ')'), ('*', '*')]
        .into_iter()
        .find(|(open, _)| word.starts_with(*open) && word.len() > 1)
    else {
        return false;
    };
    // 목록의 최장 문구는 세 어절이다. 미완성 표기나 코드가 뒤의 발화를 삼키지 않게 한다.
    let mut lookahead = rest.clone();
    let mut label = word[open.len_utf8()..].to_owned();
    for count in 1..=3 {
        if let Some(name) = label.trim_end_matches(['.', ',', '!', '?']).strip_suffix(close) {
            let known = matches!(name.to_ascii_lowercase().as_str(),
                "music" | "applause" | "sigh" | "gunshots" | "gunshot" | "silence" |
                "blank_audio" | "laughter" | "noise" | "음악" | "박수" | "효과음" | "웃음" |
                "무음" | "총성" | "background music" | "dramatic music" | "music playing" |
                "music playing softly" | "background noise" | "sound effects" | "배경 음악" |
                "배경 소음" | "박수 소리" | "웃음 소리");
            if known {
                *rest = lookahead;
            }
            return known;
        }
        if count == 3 {
            break;
        }
        let Some(next) = lookahead.next() else { break };
        label.push(' ');
        label.push_str(next);
    }
    false
}

/// 동일 1~3어절 패턴이 4회 이상 연속 반복되는 Whisper 환각 루프를 1회로 축약한다.
fn collapse_hallucination_loops<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = Vec::with_capacity(words.len());
    let mut i = 0;

    while i < words.len() {
        let mut collapsed = false;
        for pat_len in 1..=3usize {
            if i + pat_len * 4 > words.len() {
                continue;
            }
            let pat = &words[i..i + pat_len];
            let mut reps = 1usize;
            while i + (reps + 1) * pat_len <= words.len()
                && words[i + reps * pat_len..i + (reps + 1) * pat_len]
                    .iter()
                    .zip(pat.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                reps += 1;
            }
            if reps >= 4 {
                out.extend_from_slice(pat);
                i += reps * pat_len;
                collapsed = true;
                break;
            }
        }
        if !collapsed {
            out.push(words[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_out_sfx_only_transcripts() {
        let gunshots = "[GUNSHOTS] [GUNSHOTS] [GUNSHOTS] [GUNSHOTS]";
        let err = filter_speech_transcript(gunshots).unwrap_err();
        assert_eq!(err.code, "STT_NO_SPEECH");

        let mixed_sfx = "(music) [BLANK_AUDIO] ♪ ♫ [박수] *sigh* ...";
        let err2 = filter_speech_transcript(mixed_sfx).unwrap_err();
        assert_eq!(err2.code, "STT_NO_SPEECH");
    }

    #[test]
    fn keeps_real_speech_and_strips_sfx_tags() {
        let text = "[음악] 지금 방패를 든다 (효과음) 패링 성공 ♪";
        assert_eq!(
            filter_speech_transcript(text).unwrap(),
            "지금 방패를 든다 패링 성공"
        );

        let korean = "헬로~ 테스팅 실드 페리 피드백 123";
        assert_eq!(filter_speech_transcript(korean).unwrap(), korean);
    }

    #[test]
    fn collapses_whisper_repetition_hallucination() {
        let loop_text = "thank you thank you thank you thank you thank you now parry";
        assert_eq!(
            filter_speech_transcript(loop_text).unwrap(),
            "thank you now parry"
        );
    }

    #[test]
    fn builds_whisper_timing_tsv_when_vtt_exists() {
        let tmp = std::env::temp_dir().join(format!("vidscout-stt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let vtt = tmp.join("speech.vtt");
        fs::write(&vtt, "WEBVTT\n\n00:00:01.000 --> 00:00:03.250\nparry flash\n").unwrap();
        let path = try_build_whisper_timing(&vtt, &tmp, Some(10.0)).unwrap();
        let tsv = fs::read_to_string(&path).unwrap();
        assert!(tsv.contains("1.000\t3.250\tparry flash"), "{tsv}");
        assert!(try_build_whisper_timing(&tmp.join("missing.vtt"), &tmp, Some(10.0)).is_none());
        let _ = fs::remove_dir_all(&tmp);
    }
}
