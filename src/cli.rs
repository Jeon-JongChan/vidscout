//! CLI 인자 파싱 및 사전 검증 모듈 (Stage 02).
//! 부작용(작업 폴더 생성, 외부 도구 호출) 전에 모든 입력 규칙을 검사한다.

use std::path::PathBuf;

use crate::types::StageError;

/// 파싱·검증을 통과한 명령 타입.
#[derive(Debug, Clone, PartialEq)]
pub enum CliCommand {
    /// `--version` / `-V`.
    Version,
    /// Plain text help, independent of runtime configuration.
    Help { command: Option<String> },
    /// Machine-readable interface and result contract.
    Schema,
    /// Local dependency checks; model loading is optional and may be slow.
    Doctor { load_model: bool },
    /// `vidscout search <query> [--limit N]`.
    Search { query: String, limit: usize },
    /// `vidscout transcript <url> [--out DIR]`.
    Transcript { url: String, out: Option<PathBuf> },
    /// `vidscout visual <url> (--fast-storyboard | --stream-capture [...]) [--out DIR]`.
    Visual {
        url: String,
        kind: VisualMode,
        out: Option<PathBuf>,
    },
    /// `vidscout analyze-prep <url> [--mode code|game|auto] [--out DIR]`.
    AnalyzePrep {
        url: String,
        mode: PrepMode,
        out: Option<PathBuf>,
    },
}

/// `visual` 명령의 시각 추출 모드.
#[derive(Debug, Clone, PartialEq)]
pub enum VisualMode {
    /// 유튜브 스토리보드 스프라이트.
    FastStoryboard,
    /// 적응형 스트리밍 캡처 (원시 옵션 보존, 프로필은 capture 단계에서 1회 결정).
    StreamCapture(RawCaptureOptions),
}

/// 사용자가 지정한 원시 스트리밍 캡처 옵션 (생략 여부 보존).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawCaptureOptions {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub max_frames: Option<usize>,
    pub width: Option<u32>,
    pub zoom: bool,
}

/// `analyze-prep` 모드.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepMode {
    Code,
    Game,
    Auto,
}

impl PrepMode {
    /// JSON 출력용 모드 문자열.
    pub fn as_str(self) -> &'static str {
        match self {
            PrepMode::Code => "code",
            PrepMode::Game => "game",
            PrepMode::Auto => "auto",
        }
    }
}

/// 명령 이름과 오류를 반환하기 위한 파싱 결과 타입.
pub fn parse_args(args: &[String]) -> Result<CliCommand, (String, StageError)> {
    let Some(first) = args.first() else {
        return Err((
            "cli".to_string(),
            StageError::new(
                "cli",
                "INVALID_INPUT",
                "명령이 필요합니다: search | transcript | visual | analyze-prep",
            ),
        ));
    };

    let command = first.as_str();
    let known = ["search", "transcript", "visual", "analyze-prep", "doctor", "schema"];
    if args.len() == 1 && matches!(command, "--help" | "-h" | "help") {
        return Ok(CliCommand::Help { command: None });
    }
    if args.len() == 2 && command == "help" && known.contains(&args[1].as_str()) {
        return Ok(CliCommand::Help { command: Some(args[1].clone()) });
    }
    if args.len() == 2 && known.contains(&command) && matches!(args[1].as_str(), "--help" | "-h") {
        return Ok(CliCommand::Help { command: Some(first.clone()) });
    }
    match command {
        "--version" | "-V" => Ok(CliCommand::Version),
        "schema" | "--schema" if args.len() == 1 => Ok(CliCommand::Schema),
        "doctor" if args.len() == 1 || (args.len() == 2 && args[1] == "--load-model") =>
            Ok(CliCommand::Doctor { load_model: args.len() == 2 }),
        "doctor" => Err(("doctor".into(), StageError::new("doctor", "INVALID_INPUT",
            "Usage: vidscout doctor [--load-model]"))),

        "search" => parse_search(&args[1..]).map_err(|e| ("search".to_string(), e)),
        "transcript" => parse_transcript(&args[1..]).map_err(|e| ("transcript".to_string(), e)),
        "visual" => parse_visual(&args[1..]).map_err(|e| ("visual".to_string(), e)),
        "analyze-prep" => parse_analyze_prep(&args[1..]).map_err(|e| ("analyze-prep".to_string(), e)),
        other => Err((
            "cli".to_string(),
            StageError::new(
                "cli",
                "INVALID_INPUT",
                format!("알 수 없는 명령입니다: {}", other),
            ),
        )),
    }
}

/// `search` 인자를 파싱·검증한다.
fn parse_search(args: &[String]) -> Result<CliCommand, StageError> {
    let mut query: Option<String> = None;
    let mut limit: usize = 5;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                let raw = take_value(args, &mut i, "--limit", "search")?;
                let parsed: usize = raw.parse().map_err(|_| {
                    StageError::new("search", "INVALID_INPUT", "--limit은 양의 정수여야 합니다.")
                })?;
                if parsed == 0 {
                    return Err(StageError::new(
                        "search",
                        "INVALID_INPUT",
                        "--limit은 1 이상이어야 합니다.",
                    ));
                }
                limit = parsed;
            }
            opt if opt.starts_with('-') => {
                return Err(StageError::new(
                    "search",
                    "INVALID_INPUT",
                    format!("알 수 없는 옵션입니다: {}", opt),
                ));
            }
            pos => {
                if query.is_some() {
                    return Err(StageError::new(
                        "search",
                        "INVALID_INPUT",
                        "검색어는 하나의 인자로 전달해야 합니다.",
                    ));
                }
                query = Some(pos.to_string());
            }
        }
        i += 1;
    }

    let q = query.ok_or_else(|| {
        StageError::new("search", "INVALID_INPUT", "검색어를 입력해 주세요.")
    })?;
    if q.trim().is_empty() {
        return Err(StageError::new(
            "search",
            "INVALID_INPUT",
            "검색어는 공백뿐일 수 없습니다.",
        ));
    }
    Ok(CliCommand::Search { query: q, limit })
}

/// `transcript` 인자를 파싱·검증한다.
fn parse_transcript(args: &[String]) -> Result<CliCommand, StageError> {
    let mut url: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                let raw = take_value(args, &mut i, "--out", "transcript")?;
                out = Some(PathBuf::from(raw));
            }
            opt if opt.starts_with('-') => {
                return Err(StageError::new(
                    "transcript",
                    "INVALID_INPUT",
                    format!("알 수 없는 옵션입니다: {}", opt),
                ));
            }
            pos => {
                if url.is_some() {
                    return Err(StageError::new(
                        "transcript",
                        "INVALID_INPUT",
                        "단일 YouTube URL 하나만 지정할 수 있습니다.",
                    ));
                }
                url = Some(pos.to_string());
            }
        }
        i += 1;
    }

    let u = url.ok_or_else(|| {
        StageError::new("transcript", "INVALID_INPUT", "YouTube URL을 입력해 주세요.")
    })?;
    validate_youtube_url(&u, "transcript")?;
    Ok(CliCommand::Transcript { url: u, out })
}

/// `visual` 인자를 파싱·검증한다.
fn parse_visual(args: &[String]) -> Result<CliCommand, StageError> {
    let mut url: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut storyboard = false;
    let mut stream = false;
    let mut raw_opts = RawCaptureOptions::default();
    let mut has_stream_only_opt = false;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--fast-storyboard" => storyboard = true,
            "--stream-capture" => stream = true,
            "--zoom" => {
                raw_opts.zoom = true;
                has_stream_only_opt = true;
            }
            "--start" => {
                let v = take_value(args, &mut i, "--start", "visual")?;
                raw_opts.start = Some(parse_finite_f64(v, "--start", "visual")?);
                has_stream_only_opt = true;
            }
            "--end" => {
                let v = take_value(args, &mut i, "--end", "visual")?;
                raw_opts.end = Some(parse_finite_f64(v, "--end", "visual")?);
                has_stream_only_opt = true;
            }
            "--max-frames" => {
                let v = take_value(args, &mut i, "--max-frames", "visual")?;
                let n: usize = v.parse().map_err(|_| {
                    StageError::new("visual", "INVALID_INPUT", "--max-frames는 정수여야 합니다.")
                })?;
                raw_opts.max_frames = Some(n);
                has_stream_only_opt = true;
            }
            "--width" => {
                let v = take_value(args, &mut i, "--width", "visual")?;
                let w: u32 = v.parse().map_err(|_| {
                    StageError::new("visual", "INVALID_INPUT", "--width는 정수여야 합니다.")
                })?;
                raw_opts.width = Some(w);
                has_stream_only_opt = true;
            }
            "--out" => {
                let raw = take_value(args, &mut i, "--out", "visual")?;
                out = Some(PathBuf::from(raw));
            }
            opt if opt.starts_with('-') => {
                return Err(StageError::new(
                    "visual",
                    "INVALID_INPUT",
                    format!("알 수 없는 옵션입니다: {}", opt),
                ));
            }
            pos => {
                if url.is_some() {
                    return Err(StageError::new(
                        "visual",
                        "INVALID_INPUT",
                        "단일 YouTube URL 하나만 지정할 수 있습니다.",
                    ));
                }
                url = Some(pos.to_string());
            }
        }
        i += 1;
    }

    let u = url.ok_or_else(|| {
        StageError::new("visual", "INVALID_INPUT", "YouTube URL을 입력해 주세요.")
    })?;
    validate_youtube_url(&u, "visual")?;

    if storyboard && stream {
        return Err(StageError::new(
            "visual",
            "MODE_CONFLICT",
            "--fast-storyboard와 --stream-capture는 동시에 사용할 수 없습니다.",
        ));
    }
    if !storyboard && !stream {
        return Err(StageError::new(
            "visual",
            "INVALID_INPUT",
            "--fast-storyboard 또는 --stream-capture 중 하나를 지정해야 합니다.",
        ));
    }
    if storyboard && has_stream_only_opt {
        return Err(StageError::new(
            "visual",
            "INVALID_OPTION",
            "--start, --end, --max-frames, --width, --zoom은 --stream-capture 전용입니다.",
        ));
    }

    let kind = if storyboard {
        VisualMode::FastStoryboard
    } else {
        // 영상 길이 조회·폴더 생성 전에 길이와 무관한 캡처 옵션 오류를 즉시 거절한다.
        validate_raw_capture_options(&raw_opts)?;
        VisualMode::StreamCapture(raw_opts)
    };
    Ok(CliCommand::Visual { url: u, kind, out })
}

/// 영상 길이와 무관하게 사전 판정 가능한 스트리밍 캡처 옵션을 검증한다.
pub(crate) fn validate_raw_capture_options(raw: &RawCaptureOptions) -> Result<(), StageError> {
    if let Some(w) = raw.width {
        if w < 256 {
            return Err(StageError::new(
                "visual",
                "INVALID_OPTION",
                "--width는 256 이상이어야 합니다.",
            ));
        }
        // u32 오버플로(width * 9) 및 비정상 메모리 예산 방지 상한
        if w > 3840 {
            return Err(StageError::new(
                "visual",
                "INVALID_OPTION",
                "--width는 3840 이하이어야 합니다.",
            ));
        }
        if raw.zoom && w < 640 {
            return Err(StageError::new(
                "visual",
                "INVALID_OPTION",
                "--zoom 사용 시 --width는 640 이상이어야 합니다.",
            ));
        }
    }
    if let Some(n) = raw.max_frames {
        if n == 0 || n > 100 {
            return Err(StageError::new(
                "visual",
                "INVALID_OPTION",
                "--max-frames는 1 이상 100 이하의 정수여야 합니다.",
            ));
        }
    }
    let is_zoom = raw.zoom || raw.width.map(|w| w >= 640).unwrap_or(false);
    if is_zoom && (raw.start.is_none() || raw.end.is_none()) {
        return Err(StageError::new(
            "visual",
            "INVALID_RANGE",
            "확대(zoom) 캡처는 --start와 --end를 모두 지정한 부분 구간만 허용합니다.",
        ));
    }
    if let Some(s) = raw.start {
        if s < 0.0 {
            return Err(StageError::new(
                "visual",
                "INVALID_RANGE",
                "--start는 0 이상이어야 합니다.",
            ));
        }
    }
    if let Some(e) = raw.end {
        if raw.start.unwrap_or(0.0) >= e {
            return Err(StageError::new(
                "visual",
                "INVALID_RANGE",
                "--start는 --end보다 작아야 합니다.",
            ));
        }
    }
    Ok(())
}

/// `analyze-prep` 인자를 파싱·검증한다.
fn parse_analyze_prep(args: &[String]) -> Result<CliCommand, StageError> {
    let mut url: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut mode = PrepMode::Auto;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--mode" => {
                let raw = take_value(args, &mut i, "--mode", "analyze-prep")?;
                mode = match raw {
                    "code" => PrepMode::Code,
                    "game" => PrepMode::Game,
                    "auto" => PrepMode::Auto,
                    _ => {
                        return Err(StageError::new(
                            "analyze-prep",
                            "INVALID_INPUT",
                            "--mode는 code, game, auto 중 하나여야 합니다.",
                        ));
                    }
                };
            }
            "--out" => {
                let raw = take_value(args, &mut i, "--out", "analyze-prep")?;
                out = Some(PathBuf::from(raw));
            }
            opt if opt.starts_with('-') => {
                return Err(StageError::new(
                    "analyze-prep",
                    "INVALID_INPUT",
                    format!("알 수 없는 옵션입니다: {}", opt),
                ));
            }
            pos => {
                if url.is_some() {
                    return Err(StageError::new(
                        "analyze-prep",
                        "INVALID_INPUT",
                        "단일 YouTube URL 하나만 지정할 수 있습니다.",
                    ));
                }
                url = Some(pos.to_string());
            }
        }
        i += 1;
    }

    let u = url.ok_or_else(|| {
        StageError::new("analyze-prep", "INVALID_INPUT", "YouTube URL을 입력해 주세요.")
    })?;
    validate_youtube_url(&u, "analyze-prep")?;
    Ok(CliCommand::AnalyzePrep { url: u, mode, out })
}

/// 단일 YouTube 영상 URL인지 검증한다. 재생목록·라이브·비-YouTube 호스트를 거절한다.
pub fn validate_youtube_url(raw: &str, stage: &str) -> Result<(), StageError> {
    let invalid = || StageError::new(stage, "INVALID_URL", "유효한 단일 YouTube 영상 URL이 아닙니다.");
    // Accept only known authorities and simple paths. In particular, a port/user-info
    // combination or a backslash cannot turn a trusted-looking host into another host.
    if raw.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err(invalid());
    }
    let rest = raw.strip_prefix("https://").or_else(|| raw.strip_prefix("http://"))
        .ok_or_else(invalid)?;
    let (authority, path_query) = rest.split_once('/').ok_or_else(invalid)?;
    let host = authority.to_ascii_lowercase();
    if !matches!(host.as_str(), "youtube.com" | "www.youtube.com" | "m.youtube.com" | "youtu.be") {
        return Err(invalid());
    }
    let path_query = path_query.split('#').next().unwrap_or("");
    let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
    if path == "playlist" || path.starts_with("playlist/") || path == "live" || path.starts_with("live/") {
        return Err(StageError::new(stage, "UNSUPPORTED_URL", "재생목록 전체 또는 실시간 방송 URL은 지원하지 않습니다."));
    }
    // Avoid encoded/duplicate selectors; unrelated ordinary query parameters are harmless.
    let mut video_values = query.split('&').filter_map(|kv| {
        let (key, value) = kv.split_once('=').unwrap_or((kv, ""));
        (key == "v").then_some(value)
    });
    if query.split('&').any(|kv| kv.split('=').next().is_some_and(|key| key.contains('%'))) {
        return Err(invalid());
    }
    let id = if host == "youtu.be" {
        if video_values.next().is_some() { return Err(invalid()); }
        path
    } else if path == "watch" {
        let value = video_values.next().ok_or_else(invalid)?;
        if video_values.next().is_some() { return Err(invalid()); }
        value
    } else if let Some(id) = path.strip_prefix("shorts/") {
        if video_values.next().is_some() { return Err(invalid()); }
        id
    } else {
        return Err(invalid());
    };
    if !is_valid_video_id(id) { return Err(invalid()); }
    Ok(())
}

/// Keep the existing lightweight identifier range (6–20 ASCII identifier bytes);
/// provider metadata determines whether an actual video is available.
pub(crate) fn is_valid_video_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 옵션 뒤에 따라오는 인자 값을 꺼낸다.
fn take_value<'a>(
    args: &'a [String],
    index: &mut usize,
    flag: &str,
    stage: &str,
) -> Result<&'a str, StageError> {
    *index += 1;
    args.get(*index).map(String::as_str).ok_or_else(|| {
        StageError::new(
            stage,
            "INVALID_INPUT",
            format!("{} 옵션에 값이 필요합니다.", flag),
        )
    })
}

/// 유한한 실수 인자를 파싱한다.
fn parse_finite_f64(raw: &str, flag: &str, stage: &str) -> Result<f64, StageError> {
    let val: f64 = raw.parse().map_err(|_| {
        StageError::new(stage, "INVALID_INPUT", format!("{}는 숫자여야 합니다.", flag))
    })?;
    if !val.is_finite() {
        return Err(StageError::new(
            stage,
            "INVALID_INPUT",
            format!("{}는 유한한 실수여야 합니다.", flag),
        ));
    }
    Ok(val)
}
