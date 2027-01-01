//! yt-dlp 기반 YouTube 키워드 검색 및 결과 정규화 모듈 (Stage 03).

use serde_json::Value;

use crate::config::{RuntimeConfig, ToolKind};
use crate::process::{CommandExecutor, ToolRunner};
use crate::types::{
    strip_utf8_bom, ResponseStatus, SearchResponse, SearchResult, StageError, SCHEMA_VERSION,
};

/// 검증된 키워드와 limit으로 검색을 수행하고 정규화된 응답을 반환한다.
/// 후보별 상세 조회를 하지 않으며 검색 실패와 정상 빈 목록(0건)을 구분한다.
pub fn run_search(
    query: &str,
    limit: usize,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
    elapsed_ms: impl Fn() -> u128,
) -> SearchResponse {
    // 검색어 전체를 단일 ytsearch 인자 안에 둔다.
    let target = format!("ytsearch{}:{}", limit, query);
    let args = vec![
        "--ignore-config".to_string(),
        "--flat-playlist".to_string(),
        "--skip-download".to_string(),
        "--dump-single-json".to_string(),
        target,
    ];

    let runner = ToolRunner::new(cfg, exec);
    let output = match runner.run_tool(ToolKind::YtDlp, &args, "search", "TOOL_ERROR", "yt-dlp 검색 실패") {
        Ok(out) => out,
        Err(err) => {
            return SearchResponse {
                schema_version: SCHEMA_VERSION,
                command: "search".to_string(),
                status: ResponseStatus::Error,
                elapsed_ms: elapsed_ms(),
                results: Vec::new(),
                errors: vec![err],
            };
        }
    };

    let (results, errors) = parse_search_json(&output.stdout);
    let status = if errors.is_empty() {
        ResponseStatus::Ok
    } else if !results.is_empty() {
        ResponseStatus::Partial
    } else {
        ResponseStatus::Error
    };

    SearchResponse {
        schema_version: SCHEMA_VERSION,
        command: "search".to_string(),
        status,
        elapsed_ms: elapsed_ms(),
        results,
        errors,
    }
}

/// yt-dlp `--dump-single-json` 출력을 정규화된 `SearchResult` 목록으로 변환한다.
/// 미상 수치는 `None`(JSON `null`)으로 유지하며 링크를 구성할 수 없는 항목은 오류로 기록한다.
pub fn parse_search_json(raw: &[u8]) -> (Vec<SearchResult>, Vec<StageError>) {
    let value: Value = match serde_json::from_slice(strip_utf8_bom(raw)) {
        Ok(v) => v,
        Err(e) => {
            return (
                Vec::new(),
                vec![StageError::new(
                    "search",
                    "PARSE_ERROR",
                    format!("검색 JSON 파싱 실패: {}", e),
                )],
            );
        }
    };

    let entries = match value.get("entries").and_then(Value::as_array) {
        Some(arr) => arr,
        None => {
            return (
                Vec::new(),
                vec![StageError::new(
                    "search",
                    "PARSE_ERROR",
                    "검색 결과에 entries 배열이 없습니다.",
                )],
            );
        }
    };

    let mut results = Vec::new();
    let mut errors = Vec::new();

    for (idx, entry) in entries.iter().enumerate() {
        let title = entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let view_count = entry.get("view_count").and_then(Value::as_u64);
        let duration_sec = entry
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|d| d.is_finite() && *d >= 0.0);

        let url = resolve_entry_url(entry);
        match url {
            Some(u) => results.push(SearchResult {
                title,
                view_count,
                duration_sec,
                url: u,
            }),
            None => errors.push(StageError::new(
                "search",
                "MISSING_URL",
                format!("검색 항목 {}에서 유효한 영상 URL을 구성할 수 없습니다.", idx),
            )),
        }
    }

    (results, errors)
}

/// 항목의 `webpage_url` → `url` → 유효한 영상 ID(`id`) 순으로 단일 URL을 구성한다.
fn resolve_entry_url(entry: &Value) -> Option<String> {
    for field in ["webpage_url", "url"] {
        if let Some(raw) = entry.get(field).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return Some(trimmed.to_string());
            }
            if is_valid_video_id(trimmed) {
                return Some(format!("https://www.youtube.com/watch?v={}", trimmed));
            }
        }
    }
    entry
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| is_valid_video_id(id))
        .map(|id| format!("https://www.youtube.com/watch?v={}", id))
}

/// YouTube 영상 ID 형식을 간단히 확인한다 (영숫자·`-`·`_`, 6~20자).
fn is_valid_video_id(id: &str) -> bool {
    (6..=20).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
