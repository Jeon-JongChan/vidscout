//! vidscout CLI 공통 JSON 응답 및 오류 타입 정의.
//! `.tools/plan/_shared/cli.md` 계약을 단일 타입 정의로 유지한다.

use serde::{Deserialize, Serialize};

/// 현재 JSON 응답 스키마 버전.
pub const SCHEMA_VERSION: u32 = 1;

/// 명령 실행 상태. 종료 코드(0/2/1)와 1:1로 매핑된다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResponseStatus {
    /// 요청한 작업이 모두 성공했다 (검색 0건 포함). 종료 코드 0.
    Ok,
    /// 일부 유효한 결과가 있고 일부 단계가 실패했다. 종료 코드 2.
    Partial,
    /// 유효한 결과가 전혀 없다. 종료 코드 1.
    Error,
}

impl ResponseStatus {
    /// 계약에 따른 프로세스 종료 코드를 반환한다.
    pub fn exit_code(self) -> i32 {
        match self {
            ResponseStatus::Ok => 0,
            ResponseStatus::Partial => 2,
            ResponseStatus::Error => 1,
        }
    }
}

/// 단계별 구조화 오류 정보.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageError {
    /// 오류가 발생한 단계 이름 (예: cli, search, transcript, stt, visual, prep).
    pub stage: String,
    /// 기계 판독용 오류 코드 (예: INVALID_INPUT, TIMEOUT, HTTP_ERROR).
    pub code: String,
    /// 비밀값이 마스킹된 사용자·에이전트용 메시지.
    pub message: String,
    /// 캡처 셀 단위 실패 시 해당 셀 인덱스 (0부터 시작).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

impl StageError {
    /// 일반 단계 오류를 생성한다.
    pub fn new(stage: impl Into<String>, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            stage: stage.into(),
            code: code.into(),
            message: message.into(),
            index: None,
        }
    }

    /// 캡처 셀 인덱스를 포함한 오류를 생성한다.
    pub fn with_index(
        stage: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
        index: usize,
    ) -> Self {
        Self {
            stage: stage.into(),
            code: code.into(),
            message: message.into(),
            index: Some(index),
        }
    }
}

/// `search` 명령의 정규화된 영상 후보 한 건.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    /// 영상 제목.
    pub title: String,
    /// 채널 또는 업로더 이름 (알 수 없으면 생략).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// 조회수. 미상인 경우 `null` (0으로 추정하지 않음).
    pub view_count: Option<u64>,
    /// 영상 길이(초). 미상인 경우 `null`.
    pub duration_sec: Option<f64>,
    /// 단일 YouTube 영상 URL.
    pub url: String,
}

/// `search` 명령의 최상위 JSON 응답.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    /// 스키마 버전 (항상 1).
    pub schema_version: u32,
    /// 실행한 명령 이름 ("search").
    pub command: String,
    /// 실행 상태.
    pub status: ResponseStatus,
    /// 경과 시간(밀리초).
    pub elapsed_ms: u128,
    /// 검색 후보 목록.
    pub results: Vec<SearchResult>,
    /// 발생한 오류 목록.
    pub errors: Vec<StageError>,
}

/// 영상 메타데이터에 포함된 단일 챕터 구간.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterInfo {
    /// 챕터 시작 시각(초).
    pub start_sec: f64,
    /// 챕터 종료 시각(초).
    pub end_sec: f64,
    /// 챕터 제목.
    pub title: String,
}

/// 파일 생성 명령(`transcript`, `visual`, `analyze-prep`)의 대상 영상 정보.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    /// 대상 YouTube URL.
    pub url: String,
    /// 영상 길이(초). 미상인 경우 `null`.
    pub duration_sec: Option<f64>,
    /// 메타데이터에 포함된 챕터 목록 (없으면 생략).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<ChapterInfo>,
}

/// 텍스트 추출 결과 메타데이터.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptInfo {
    /// 출처: `manual`, `auto`, `whisper`.
    pub source: String,
    /// 언어 코드. 알 수 없으면 `null`.
    pub language: Option<String>,
    /// 정제된 본문 파일의 절대 경로.
    pub path: String,
    /// 자막으로 확인한 구간의 시작 초, 끝 초, 본문을 담은 TSV 경로.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing_path: Option<String>,
}

/// 스토리보드 스프라이트 한 장의 정보.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpriteInfo {
    /// 저장된 스프라이트 이미지 절대 경로.
    pub path: String,
    /// 선택된 스토리보드 포맷 ID (예: `sb1`).
    pub format_id: String,
    /// 그리드 행 수.
    pub rows: Option<u32>,
    /// 그리드 열 수.
    pub columns: Option<u32>,
    /// 시작 시각(초). 알 수 없으면 `null`.
    pub start_sec: Option<f64>,
    /// 종료 시각(초). 알 수 없으면 `null`.
    pub end_sec: Option<f64>,
    /// 시각이 메타데이터 실측이 아닌 추정치인지 여부.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approximate: Option<bool>,
}

/// 스트리밍 캡처 시트의 개별 셀 매핑.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellInfo {
    /// 전체 요청 중 0 기반 인덱스.
    pub index: usize,
    /// 요청한 영상 기준 시각(초).
    pub target_sec: f64,
    /// 시트 번호 (0 기반).
    pub sheet: usize,
    /// 시트 내 셀 번호 (0 기반, 행 우선).
    pub cell: usize,
    /// 실패해 비워 둔 칸인지 여부.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<bool>,
}

/// 보수적 원본 Range 요청 예산과 검증된 206 응답 본문 집계.
/// 요청 전에 모든 요청 바이트를 예약하고 실패·갱신에도 돌려받지 않는다.
/// 헤더, TLS/리다이렉트, 실패한 응답 본문, 메타데이터·자막·STT 전송은 집계하지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferStats {
    pub limit_bytes: u64,
    pub reserved_bytes: u64,
    pub validated_bytes: u64,
    pub requests: u64,
}

/// 시각 추출 결과 (스트리밍 캡처 또는 고속 스토리보드).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum VisualOutput {
    /// 구간별 저해상도/확대 스트리밍 캡처 결과.
    #[serde(rename = "stream-capture")]
    StreamCapture {
        /// 구간 시작 시각(초).
        start_sec: f64,
        /// 구간 종료 시각(초).
        end_sec: f64,
        /// 선택 프로필: `scan` 또는 `zoom`.
        profile: String,
        /// 셀 폭(픽셀).
        width: u32,
        /// 실제 선택된 스트림 높이(픽셀).
        stream_height: Option<u32>,
        /// 그리드 문자열 (예: `4x4`, `2x2`).
        grid: String,
        /// 요청한 프레임 장수.
        requested: usize,
        /// 실제 캡처에 성공한 장수.
        captured: usize,
        /// 샘플링 간격(초).
        interval_sec: f64,
        /// 생성된 시트 JPEG 절대 경로 목록.
        sheets: Vec<String>,
        /// 셀별 시간·위치 매핑.
        cells: Vec<CellInfo>,
        /// 전체 영상 구간 스캔 여부 (에이전트 재사용 판단용).
        full_range: bool,
        /// 이 호출에서 원본 Range 요청에 한정한 계측. 전체 네트워크 바이트가 아니다.
        transfer: TransferStats,
    },
    /// 유튜브 내장 스토리보드 스프라이트 결과.
    #[serde(rename = "fast-storyboard")]
    FastStoryboard {
        /// 내려받은 스프라이트 목록.
        sprites: Vec<SpriteInfo>,
    },
}

/// 파일 생성 명령(`transcript`, `visual`, `analyze-prep`)의 최상위 JSON 응답.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactResponse {
    /// 스키마 버전 (항상 1).
    pub schema_version: u32,
    /// 실행한 명령 이름.
    pub command: String,
    /// 실행 상태.
    pub status: ResponseStatus,
    /// 경과 시간(밀리초).
    pub elapsed_ms: u128,
    /// 대상 영상 정보.
    pub video: Option<VideoInfo>,
    /// 통합 시 요청 모드, 시각 단독 시 경로, 전사 단독 시 `null`.
    pub mode: Option<String>,
    /// 이번 호출의 고유 작업 폴더 절대 경로.
    pub run_dir: Option<String>,
    /// 텍스트 추출 결과 (미실행·실패 시 `null`).
    pub transcript: Option<TranscriptInfo>,
    /// 시각 추출 결과 (미실행·실패 시 `null`).
    pub visual: Option<VisualOutput>,
    /// 발생한 오류 목록.
    pub errors: Vec<StageError>,
}

/// UTF-8 BOM(\xEF\xBB\xBF)이 선두에 있으면 제거한다.
pub fn strip_utf8_bom(raw: &[u8]) -> &[u8] {
    raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw)
}

/// 초 단위 실수를 소수점 셋째 자리로 반올림한다.
pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// 디코더 실행 없이 전송이 끝났는지 확인한다. 파일 앞부분만 받은 경우 성공으로 세지 않는다.
pub fn is_valid_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 24 {
        return false;
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        // 이미지 데이터가 시작된 JPEG만 허용한다. 메타데이터와 종료 마커만 있는 파일은 제외한다.
        return bytes.ends_with(b"\xff\xd9") && bytes.windows(2).any(|pair| pair == b"\xff\xda");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return bytes[8..16] == *b"\0\0\0\rIHDR"
            && bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
            && bytes.windows(4).any(|part| part == b"IDAT");
    }
    if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        return length == bytes.len() - 8 && matches!(&bytes[12..16], b"VP8 " | b"VP8L" | b"VP8X");
    }
    false
}

/// 16바이트 헤더만 보지 않고 실제 수신한 파일의 끝까지 검사한다.
pub fn is_valid_image_file(path: &std::path::Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| is_valid_image_bytes(&bytes))
}

impl ArtifactResponse {
    /// 입력 검증 등 작업 시작 전 오류 응답을 만든다.
    pub fn error(command: &str, elapsed_ms: u128, error: StageError) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            command: command.to_string(),
            status: ResponseStatus::Error,
            elapsed_ms,
            video: None,
            mode: None,
            run_dir: None,
            transcript: None,
            visual: None,
            errors: vec![error],
        }
    }
}
