//! 런타임 경로 및 환경 설정 SPM(Single Point of Management).
//! 외부 도구 경로, 모델 위치, 타임아웃, 고유 작업 폴더 생성을 이 모듈에서만 결정한다.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::types::StageError;

/// Shared configuration keys/defaults are also published by the discovery contract.
pub const TIMEOUT_ENV: &str = "VIDSCOUT_TIMEOUT_MS";
pub const STT_TIMEOUT_ENV: &str = "VIDSCOUT_STT_TIMEOUT_MS";
pub const MAX_TRANSFER_ENV: &str = "VIDSCOUT_MAX_TRANSFER_BYTES";
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_STT_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 1_073_741_824;

/// 외부 도구 종류. 기능을 실행할 때 필요한 도구만 지연 검증한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    YtDlp,
    Ffmpeg,
    Whisper,
    WhisperModel,
}

impl ToolKind {
    /// 환경 변수 이름을 반환한다.
    pub fn env_key(self) -> &'static str {
        match self {
            ToolKind::YtDlp => "VIDSCOUT_YTDLP",
            ToolKind::Ffmpeg => "VIDSCOUT_FFMPEG",
            ToolKind::Whisper => "VIDSCOUT_WHISPER",
            ToolKind::WhisperModel => "VIDSCOUT_WHISPER_MODEL",
        }
    }

    /// 오류 보고용 단계 이름을 반환한다.
    pub fn label(self) -> &'static str {
        match self {
            ToolKind::YtDlp => "yt-dlp",
            ToolKind::Ffmpeg => "ffmpeg",
            ToolKind::Whisper => "whisper-cli",
            ToolKind::WhisperModel => "whisper-model",
        }
    }
}

/// 런타임 전역 설정의 단일 소유자.
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// 실행 파일이 위치한 디렉터리 (`current_exe().parent()`).
    exe_dir: PathBuf,
    /// 명시된 환경 변수 오버라이드 경로들.
    ytdlp_env: Option<PathBuf>,
    ffmpeg_env: Option<PathBuf>,
    whisper_env: Option<PathBuf>,
    whisper_model_env: Option<PathBuf>,
    /// 외부 프로세스 기본 제한 시간.
    pub timeout: Duration,
    /// 로컬 Whisper STT 전용 제한 시간 (기본 300초).
    pub stt_timeout: Duration,
    /// Global media-transfer budget (bytes) for a single request.
    pub max_transfer_bytes: u64,
    config_error: Option<StageError>,
}

impl RuntimeConfig {
    /// 현재 프로세스 환경에서 설정을 한 번만 읽어 생성한다.
    pub fn from_env() -> Self {
        let exe_dir = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let timeout_ms = env::var(TIMEOUT_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let stt_timeout_ms = env::var(STT_TIMEOUT_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_STT_TIMEOUT_MS);
        let max = read_positive_u64(MAX_TRANSFER_ENV, DEFAULT_MAX_TRANSFER_BYTES);
        let (max_transfer_bytes, config_error) = match max {
            Ok(n) => (n, None),
            Err(err) => (DEFAULT_MAX_TRANSFER_BYTES, Some(err)),
        };
        Self {
            exe_dir,
            ytdlp_env: read_non_empty_env(ToolKind::YtDlp.env_key()),
            ffmpeg_env: read_non_empty_env(ToolKind::Ffmpeg.env_key()),
            whisper_env: read_non_empty_env(ToolKind::Whisper.env_key()),
            whisper_model_env: read_non_empty_env(ToolKind::WhisperModel.env_key()),
            timeout: Duration::from_millis(timeout_ms),
            stt_timeout: Duration::from_millis(stt_timeout_ms),
            max_transfer_bytes,
            config_error,
        }
    }

    /// 테스트용 명시적 설정 생성자.
    #[cfg(test)]
    pub fn with_paths(
        exe_dir: PathBuf,
        ytdlp: Option<PathBuf>,
        ffmpeg: Option<PathBuf>,
        whisper: Option<PathBuf>,
        whisper_model: Option<PathBuf>,
        timeout: Duration,
    ) -> Self {
        Self {
            exe_dir,
            ytdlp_env: ytdlp,
            ffmpeg_env: ffmpeg,
            whisper_env: whisper,
            whisper_model_env: whisper_model,
            timeout,
            stt_timeout: Duration::from_millis(DEFAULT_STT_TIMEOUT_MS),
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
            config_error: None,
        }
    }

    pub fn validate(&self) -> Result<(), StageError> {
        self.config_error.clone().map_or(Ok(()), Err)
    }

    /// 필요한 외부 도구/모델 경로를 해석하고 존재 여부를 확인한다.
    /// 환경 변수가 명시되었으나 존재하지 않으면 오류를 반환한다.
    pub fn resolve_tool(&self, tool: ToolKind, stage: &str) -> Result<PathBuf, StageError> {
        let explicit = match tool {
            ToolKind::YtDlp => &self.ytdlp_env,
            ToolKind::Ffmpeg => &self.ffmpeg_env,
            ToolKind::Whisper => &self.whisper_env,
            ToolKind::WhisperModel => &self.whisper_model_env,
        };
        if let Some(path) = explicit {
            if path.is_file() {
                return Ok(path.clone());
            }
            return Err(StageError::new(
                stage,
                "TOOL_MISSING",
                format!(
                    "{} 환경 변수({}) 경로를 찾을 수 없습니다: {}",
                    tool.label(),
                    tool.env_key(),
                    normalize_path(path)
                ),
            ));
        }

        let default_path = match tool {
            ToolKind::YtDlp => self.exe_dir.join("yt-dlp.exe"),
            ToolKind::Ffmpeg => self.exe_dir.join("ffmpeg.exe"),
            ToolKind::Whisper => self.exe_dir.join("whisper-cli.exe"),
            ToolKind::WhisperModel => self
                .exe_dir
                .parent()
                .map(|p| p.join("models").join("ggml-base.bin"))
                .unwrap_or_else(|| self.exe_dir.join("../models/ggml-base.bin")),
        };
        if default_path.is_file() {
            return Ok(default_path);
        }
        Err(StageError::new(
            stage,
            "TOOL_MISSING",
            format!(
                "{} 기본 경로를 찾을 수 없습니다: {} ({}로 지정 가능)",
                tool.label(),
                normalize_path(&default_path),
                tool.env_key()
            ),
        ))
    }

    /// 기본 분석 결과 상위 폴더를 계산한다.
    /// 배포본이 프로젝트 `.tools/portable/bin` 안에 있으면 `../../runs`, 아니면 실행 파일 기준 `runs`를 쓴다.
    pub fn default_out_dir(&self) -> PathBuf {
        let candidate = self.exe_dir.join("..").join("..").join("runs");
        let parent_name = self
            .exe_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if parent_name.eq_ignore_ascii_case("portable") {
            candidate
        } else {
            self.exe_dir.join("runs")
        }
    }

    /// `--out` 상위 폴더 아래에 고유한 새 작업 폴더를 만든다.
    /// 기존 폴더가 존재하면 번호 접미사를 붙여 재시도하며 절대 덮어쓰지 않는다.
    pub fn create_run_dir(&self, out_base: Option<&Path>, prefix: &str) -> Result<PathBuf, StageError> {
        let base = out_base
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.default_out_dir());
        fs::create_dir_all(&base).map_err(|e| {
            StageError::new(
                "cli",
                "IO_ERROR",
                format!("작업 상위 폴더를 만들 수 없습니다: {}", e),
            )
        })?;
        let abs_base = fs::canonicalize(&base).unwrap_or(base);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let pid = std::process::id();

        for seq in 0..1000u32 {
            let name = if seq == 0 {
                format!("{}-{}-{}", prefix, stamp, pid)
            } else {
                format!("{}-{}-{}-{}", prefix, stamp, pid, seq)
            };
            let dir = abs_base.join(name);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(StageError::new(
                        "cli",
                        "IO_ERROR",
                        format!("고유 작업 폴더를 만들 수 없습니다: {}", e),
                    ));
                }
            }
        }
        Err(StageError::new(
            "cli",
            "IO_ERROR",
            "고유 작업 폴더 이름 충돌을 해결하지 못했습니다.",
        ))
    }
}

/// JSON 출력용 절대 경로 문자열(슬래시 정규화, Windows 확장 접두사 제거)을 반환한다.
pub fn normalize_path(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").unwrap_or(&s).to_string()
}

/// 비어 있지 않은 환경 변수 값을 PathBuf로 읽는다.
fn read_non_empty_env(key: &str) -> Option<PathBuf> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn read_positive_u64(key: &str, default: u64) -> Result<u64, StageError> {
    match env::var(key) {
        Err(env::VarError::NotPresent) => Ok(default),
        Ok(value) => value.trim().parse::<u64>().ok().filter(|v| *v > 0)
            .ok_or_else(|| StageError::new("config", "INVALID_CONFIG", format!("{key} must be a positive integer (bytes)."))),
        Err(_) => Err(StageError::new("config", "INVALID_CONFIG", format!("{key} must be a positive integer (bytes)."))),
    }
}
