//! yt-dlp `-J` 영상 메타데이터 단일 조회·공유 모듈.
//! 자막(04), 스토리보드(06), 통합(08) 단계가 동일한 메타데이터를 재사용하도록 분리한다.

use serde_json::Value;

use crate::config::{RuntimeConfig, ToolKind};
use crate::process::{CommandExecutor, ExecOptions, ToolRunner};
use crate::types::{strip_utf8_bom, StageError, VideoInfo};

/// 파싱된 YouTube 영상 메타데이터 스냅샷.
#[derive(Debug, Clone)]
pub struct VideoMetadata {
    /// 요청 URL.
    pub url: String,
    /// 영상 길이(초). 미상인 경우 `None`.
    pub duration_sec: Option<f64>,
    /// 원본 언어 코드 (예: `ko`, `en`).
    pub language: Option<String>,
    /// 원본 `yt-dlp -J` JSON 트리 (자막·스토리보드·포맷 추출용).
    pub raw: Value,
}

impl VideoMetadata {
    /// CLI 응답용 `VideoInfo`를 생성한다.
    pub fn to_video_info(&self) -> VideoInfo {
        VideoInfo {
            url: self.url.clone(),
            duration_sec: self.duration_sec,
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
        Ok(Self {
            url: url.to_string(),
            duration_sec,
            language,
            raw: value,
        })
    }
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
