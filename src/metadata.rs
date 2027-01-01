//! yt-dlp `-J` 영상 메타데이터 단일 조회·공유 모듈.
//! 자막(04), 스토리보드(06), 통합(08) 단계가 동일한 메타데이터를 재사용하도록 분리한다.

use serde_json::Value;

use crate::config::{RuntimeConfig, ToolKind};
use crate::process::{CommandExecutor, ExecOptions, ToolRunner};
use crate::types::{round3, strip_utf8_bom, ChapterInfo, StageError, VideoInfo};

/// 파싱된 YouTube 영상 메타데이터 스냅샷.
#[derive(Debug, Clone)]
pub struct VideoMetadata {
    /// 요청 URL.
    pub url: String,
    /// 영상 길이(초). 미상인 경우 `None`.
    pub duration_sec: Option<f64>,
    /// 원본 언어 코드 (예: `ko`, `en`).
    pub language: Option<String>,
    /// 메타데이터에 포함된 챕터 목록.
    pub chapters: Vec<ChapterInfo>,
    /// 원본 `yt-dlp -J` JSON 트리 (자막·스토리보드·포맷 추출용).
    pub raw: Value,
}

impl VideoMetadata {
    /// CLI 응답용 `VideoInfo`를 생성한다.
    pub fn to_video_info(&self) -> VideoInfo {
        VideoInfo {
            url: self.url.clone(),
            duration_sec: self.duration_sec,
            chapters: self.chapters.clone(),
        }
    }

    /// 원본 JSON 바이트에서 메타데이터를 파싱한다 (UTF-8 BOM 제거 포함).
    pub fn from_json_bytes(url: &str, raw_bytes: &[u8], stage: &str) -> Result<Self, StageError> {
        let value: Value = serde_json::from_slice(strip_utf8_bom(raw_bytes)).map_err(|e| {
            StageError::new(
                stage,
                "PARSE_ERROR",
                format!("영상 메타데이터 JSON 파싱 실패: {}", e),
            )
        })?;
        if !value.is_object() {
            return Err(StageError::new(stage, "PARSE_ERROR", "영상 메타데이터는 JSON 객체여야 합니다."));
        }
        if !is_supported_video_metadata(&value) {
            return Err(StageError::new(stage, "UNSUPPORTED_URL",
                "재생목록 전체 또는 진행 중/예정 라이브 영상은 지원하지 않습니다."));
        }
        let duration_sec = value
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|d| d.is_finite() && *d > 0.0);
        let language = value
            .get("language")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let chapters = parse_chapters(&value);
        Ok(Self {
            url: url.to_string(),
            duration_sec,
            language,
            chapters,
            raw: value,
        })
    }
}

/// `yt-dlp -J` JSON의 `chapters` 배열에서 유효한 챕터 목록을 추출한다.
fn parse_chapters(value: &Value) -> Vec<ChapterInfo> {
    let Some(arr) = value.get("chapters").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let start = item.get("start_time").and_then(Value::as_f64)?;
            let end = item.get("end_time").and_then(Value::as_f64)?;
            let title = item.get("title").and_then(Value::as_str)?.trim();
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start || title.is_empty() {
                return None;
            }
            Some(ChapterInfo {
                start_sec: round3(start),
                end_sec: round3(end),
                title: title.to_string(),
            })
        })
        .collect()
}

/// Refuse explicit metadata identifying a playlist, live, or upcoming broadcast.
pub(crate) fn is_supported_video_metadata(value: &Value) -> bool {
    !matches!(value.get("_type").and_then(Value::as_str), Some("playlist" | "multi_video"))
        && !matches!(value.get("live_status").and_then(Value::as_str), Some("is_live" | "is_upcoming"))
        && value.get("is_live").and_then(Value::as_bool) != Some(true)
        && value.get("ie_key").and_then(Value::as_str).is_none_or(|key|
            key.eq_ignore_ascii_case("Youtube"))
        && !value.get("entries").is_some_and(Value::is_array)
}

/// `yt-dlp --ignore-config --no-playlist --skip-download -J URL`로 메타데이터를 1회 조회한다.
pub fn fetch_metadata(
    url: &str,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    stage: &str,
) -> Result<VideoMetadata, StageError> {
    let args = vec![
        "--ignore-config".to_string(),
        "--no-playlist".to_string(),
        "--skip-download".to_string(),
        "-J".to_string(),
        url.to_string(),
    ];
    let runner = ToolRunner::new(cfg, exec);
    let output = runner.run_tool_with(
        ToolKind::YtDlp,
        &args,
        &ExecOptions::new(cfg.timeout),
        stage,
        |exit, msg| {
            let code = if msg.contains("403") || msg.to_ascii_lowercase().contains("forbidden") {
                "HTTP_403"
            } else {
                "METADATA_ERROR"
            };
            let text = if msg.is_empty() {
                format!("yt-dlp 메타데이터 조회 실패 (exit {})", exit)
            } else {
                msg.to_string()
            };
            (code.to_string(), text)
        },
    )?;

    VideoMetadata::from_json_bytes(url, &output.stdout, stage)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_live_upcoming_or_playlist_metadata_without_network() {
        for obj in [
            serde_json::json!({"duration":60,"live_status":"is_live"}),
            serde_json::json!({"duration":60,"live_status":"is_upcoming"}),
            serde_json::json!({"duration":60,"is_live":true}),
            serde_json::json!({"_type":"playlist","entries":[]}),
            serde_json::json!({"_type":"multi_video","entries":[]}),
        ] {
            let err = VideoMetadata::from_json_bytes("https://youtu.be/example0001", &serde_json::to_vec(&obj).unwrap(), "prep").unwrap_err();
            assert_eq!(err.code,"UNSUPPORTED_URL");
        }
        let vod = VideoMetadata::from_json_bytes("https://youtu.be/example0001", br#"{"duration":60,"live_status":"was_live"}"#, "prep").unwrap();
        assert_eq!(vod.duration_sec,Some(60.0));
        assert!(vod.chapters.is_empty());
    }

    #[test]
    fn parses_valid_chapters_and_skips_malformed_entries() {
        let obj = serde_json::json!({
            "duration": 120,
            "chapters": [
                {"start_time": 0.0, "end_time": 30.5, "title": "Intro"},
                {"start_time": 30.5, "end_time": 30.5, "title": "ZeroLen"},
                {"start_time": 30.5, "end_time": 120.0, "title": "  Parry Timing  "},
                {"start_time": 10.0, "end_time": 20.0, "title": "   "}
            ]
        });
        let meta = VideoMetadata::from_json_bytes(
            "https://youtu.be/example0001",
            &serde_json::to_vec(&obj).unwrap(),
            "prep",
        ).unwrap();
        assert_eq!(meta.chapters.len(), 2);
        assert_eq!(meta.chapters[0].title, "Intro");
        assert_eq!(meta.chapters[1].title, "Parry Timing");
        assert_eq!(meta.chapters[1].start_sec, 30.5);
    }
}
