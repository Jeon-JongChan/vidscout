//! 유튜브 내장 스토리보드 스프라이트 선택 및 다운로드 모듈 (Stage 06).
//! 번호(`sb0`/`sb1`)로 화질을 추정하지 않고 해상도·조각 수 기반 저비용 보드 1종을 고른다.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::config::{normalize_path, RuntimeConfig};
use crate::http::http_get;
use crate::metadata::VideoMetadata;
use crate::process::CommandExecutor;
use crate::types::{is_valid_image_bytes, round3, SpriteInfo, StageError, VisualOutput};

/// 선택된 스토리보드 포맷 후보.
#[derive(Debug, Clone)]
struct StoryboardFormat {
    format_id: String,
    width: u64,
    height: u64,
    rows: Option<u32>,
    columns: Option<u32>,
    fragments: Vec<StoryboardFragment>,
}

/// 단일 스프라이트 조각 메타데이터.
#[derive(Debug, Clone)]
struct StoryboardFragment {
    url: String,
    duration_sec: Option<f64>,
}

/// 스토리보드 추출 결과 3분류.
#[derive(Debug, Clone)]
pub enum StoryboardOutcome {
    /// 스프라이트 이미지를 1장 이상 내려받았다.
    Ok {
        visual: VisualOutput,
        warnings: Vec<StageError>,
    },
    /// 메타데이터에 사용 가능한 스토리보드 포맷이 없다.
    Unavailable,
    /// 보드 포맷은 존재하나 네트워크/HTTP 요청이 실패했다.
    Error(StageError),
}

/// 메타데이터에서 저비용 스토리보드 한 종류를 선택해 스프라이트만 `run_dir`에 저장한다.
/// 중간 조각이 실패해도 뒤쪽 조각의 시각이 당겨지지 않도록 다운로드 전에 전체 시간표를 먼저 확정한다.
pub fn fetch_storyboard(
    meta: &VideoMetadata,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> StoryboardOutcome {
    let Some(board) = select_low_cost_board(&meta.raw) else {
        return StoryboardOutcome::Unavailable;
    };

    let schedule = compute_fragment_schedule(&board.fragments, meta.duration_sec);
    let mut sprites = Vec::new();
    let mut warnings = Vec::new();
    let mut first_error: Option<StageError> = None;

    for (idx, frag) in board.fragments.iter().enumerate() {
        let (start_sec, end_sec, approximate) = schedule[idx];

        let resp = match http_get(&frag.url, cfg.timeout, 16 * 1024 * 1024, exec, "visual") {
            Ok(r) => r,
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e.clone());
                }
                warnings.push(e);
                continue;
            }
        };

        if resp.status < 200 || resp.status >= 300 {
            let err = StageError::new(
                "visual",
                "HTTP_ERROR",
                format!("스프라이트 {} 수신 실패 (HTTP {})", idx + 1, resp.status),
            );
            if first_error.is_none() {
                first_error = Some(err.clone());
            }
            warnings.push(err);
            continue;
        }

        if !is_valid_image_bytes(&resp.body) {
            let err = StageError::new(
                "visual",
                "INVALID_IMAGE",
                format!("스프라이트 {} 응답이 유효한 이미지 형식이 아닙니다.", idx + 1),
            );
            if first_error.is_none() {
                first_error = Some(err.clone());
            }
            warnings.push(err);
            continue;
        }

        let ext = detect_image_ext(&frag.url, resp.header("content-type"));
        let filename = format!("sprite-{:03}.{}", idx + 1, ext);
        let out_path = run_dir.join(&filename);
        if let Err(e) = fs::write(&out_path, &resp.body) {
            let err = StageError::new(
                "visual",
                "IO_ERROR",
                format!("{} 저장 실패: {}", filename, e),
            );
            if first_error.is_none() {
                first_error = Some(err.clone());
            }
            warnings.push(err);
            continue;
        }

        sprites.push(SpriteInfo {
            path: normalize_path(&out_path),
            format_id: board.format_id.clone(),
            rows: board.rows,
            columns: board.columns,
            start_sec,
            end_sec,
            approximate,
        });
    }

    if sprites.is_empty() {
        return StoryboardOutcome::Error(first_error.unwrap_or_else(|| {
            StageError::new(
                "visual",
                "STORYBOARD_FAILED",
                "스토리보드 스프라이트를 하나도 받지 못했습니다.",
            )
        }));
    }

    StoryboardOutcome::Ok {
        visual: VisualOutput::FastStoryboard { sprites },
        warnings,
    }
}

/// 원본 조각 순서대로 누적 시간표`(start_sec, end_sec, approximate)`를 먼저 계산한다.
/// 앞 구간이 추정치이면 이후 누적 구간에도 `approximate = Some(true)`를 전파한다.
fn compute_fragment_schedule(
    fragments: &[StoryboardFragment],
    total_duration: Option<f64>,
) -> Vec<(Option<f64>, Option<f64>, Option<bool>)> {
    // 이미 확정된 구간은 그대로 두고, 남은 시간만 길이가 불명인 조각끼리 나눈다.
    let known: f64 = fragments.iter().filter_map(|f| f.duration_sec).sum();
    let unknown = fragments.iter().filter(|f| f.duration_sec.is_none()).count();
    let estimate = total_duration
        .filter(|d| unknown > 0 && d.is_finite() && *d > known)
        .map(|d| (d - known) / unknown as f64);
    let mut out = Vec::with_capacity(fragments.len());
    let mut cursor: Option<f64> = Some(0.0);
    let mut any_approx = false;

    for frag in fragments {
        match (cursor, frag.duration_sec) {
            (Some(s), Some(dur)) if dur.is_finite() && dur > 0.0 => {
                let e = s + dur;
                cursor = Some(e);
                let approx = if any_approx { Some(true) } else { None };
                out.push((Some(round3(s)), Some(round3(e)), approx));
            }
            (Some(s), _) => {
                if let Some(est) = estimate {
                    any_approx = true;
                    let e = s + est;
                    cursor = Some(e);
                    out.push((Some(round3(s)), Some(round3(e)), Some(true)));
                } else {
                    cursor = None;
                    out.push((None, None, None));
                }
            }
            (None, _) => {
                out.push((None, None, None));
            }
        }
    }
    out
}

/// 전체 구간을 덮는 저비용 스토리보드 포맷 하나를 선택한다.
/// 포맷 ID 숫자로 추측하지 않고 `면적 × 조각 수` 비용이 가장 낮은 후보를 택한다.
fn select_low_cost_board(raw: &Value) -> Option<StoryboardFormat> {
    let formats = raw.get("formats").and_then(Value::as_array)?;
    let mut candidates = Vec::new();

    for f in formats {
        let format_id = f
            .get("format_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let format_note = f
            .get("format_note")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let ext = f.get("ext").and_then(Value::as_str).unwrap_or("");

        let is_board = format_note.contains("storyboard")
            || ext.eq_ignore_ascii_case("mhtml")
            || format_id.starts_with("sb");
        if !is_board {
            continue;
        }

        let Some(frag_arr) = f.get("fragments").and_then(Value::as_array) else {
            continue;
        };
        if frag_arr.is_empty() {
            continue;
        }

        let mut fragments = Vec::new();
        for frag in frag_arr {
            if let Some(url) = frag.get("url").and_then(Value::as_str) {
                if !url.trim().is_empty() {
                    let duration_sec = frag
                        .get("duration")
                        .and_then(Value::as_f64)
                        .filter(|d| d.is_finite() && *d > 0.0);
                    fragments.push(StoryboardFragment {
                        url: url.trim().to_string(),
                        duration_sec,
                    });
                }
            }
        }
        if fragments.is_empty() {
            continue;
        }

        let width = f.get("width").and_then(Value::as_u64).unwrap_or(160);
        let height = f.get("height").and_then(Value::as_u64).unwrap_or(90);
        let rows = f.get("rows").and_then(Value::as_u64).map(|v| v as u32);
        let columns = f.get("columns").and_then(Value::as_u64).map(|v| v as u32);

        candidates.push(StoryboardFormat {
            format_id,
            width,
            height,
            rows,
            columns,
            fragments,
        });
    }

    candidates.sort_by_key(|c| {
        let cost = c
            .width
            .saturating_mul(c.height)
            .saturating_mul(c.fragments.len() as u64);
        (cost, c.fragments.len(), c.format_id.clone())
    });
    candidates.into_iter().next()
}

/// Content-Type 헤더를 우선 확인하고, 없을 때만 URL 확장자에서 이미지 확장자를 결정한다.
fn detect_image_ext(url: &str, content_type: Option<&str>) -> &'static str {
    if let Some(ct) = content_type {
        let lct = ct.to_ascii_lowercase();
        if lct.contains("webp") {
            return "webp";
        }
        if lct.contains("png") {
            return "png";
        }
        if lct.contains("jpeg") || lct.contains("jpg") {
            return "jpg";
        }
    }
    let lower_url = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if lower_url.ends_with(".webp") {
        return "webp";
    }
    if lower_url.ends_with(".png") {
        return "png";
    }
    "jpg"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_takes_priority_over_url_extension() {
        assert_eq!(
            detect_image_ext("https://i.ytimg.com/sb/abc/M0.jpg?sqp=123", Some("image/webp")),
            "webp"
        );
        assert_eq!(
            detect_image_ext("https://i.ytimg.com/sb/abc/M0.jpg", Some("image/jpeg")),
            "jpg"
        );
    }

    #[test]
    fn schedule_preserves_timestamps_and_propagates_approximate() {
        let frags = vec![
            StoryboardFragment { url: "u1".into(), duration_sec: None },
            StoryboardFragment { url: "u2".into(), duration_sec: Some(10.0) },
            StoryboardFragment { url: "u3".into(), duration_sec: Some(10.0) },
        ];
        let sched = compute_fragment_schedule(&frags, Some(30.0));
        assert_eq!(sched[0], (Some(0.0), Some(10.0), Some(true)));
        assert_eq!(sched[1], (Some(10.0), Some(20.0), Some(true)));
        assert_eq!(sched[2], (Some(20.0), Some(30.0), Some(true)));
    }
}
