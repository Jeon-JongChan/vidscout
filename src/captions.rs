//! 자막 우선순위 선택, VTT 파싱 및 시간 중첩 중복 제거 모듈 (Stage 04).
//! 결과는 `Found`(본문 있음) / `Absent`(부재 확정) / `Error`(판정 실패) 세 상태로 엄격히 구분한다.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::config::{normalize_path, RuntimeConfig};
use crate::http::http_get;
use crate::metadata::VideoMetadata;
use crate::process::CommandExecutor;
use crate::types::{strip_utf8_bom, StageError, TranscriptInfo};

/// 자막 탐색 결과 3분류.
#[derive(Debug, Clone)]
pub enum CaptionOutcome {
    /// 유효한 자막 본문을 확보하고 `transcript.txt`에 저장했다.
    Found(TranscriptInfo),
    /// 수동·자동 후보가 모두 없거나 정제 후 빈 본문임이 확정됐다.
    Absent,
    /// HTTP 403, 시간 초과, 파싱 오류 등으로 부재를 단정할 수 없다.
    Error(StageError),
}

/// 단일 자막 큐.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VttCue {
    pub(crate) start_sec: f64,
    pub(crate) end_sec: f64,
    pub(crate) text: String,
}

/// 단일 자막 후보.
#[derive(Debug, Clone)]
struct CaptionCandidate {
    source: &'static str,
    language: String,
    url: String,
}

/// 메타데이터에서 수동 → 자동 순으로 VTT 자막을 찾고 정제해 `run_dir/transcript.txt`에 저장한다.
pub fn extract_captions(
    meta: &VideoMetadata,
    run_dir: &Path,
    cfg: &RuntimeConfig,
    exec: &dyn CommandExecutor,
) -> CaptionOutcome {
    let (manual, manual_unsupported) =
        collect_candidates(meta.raw.get("subtitles"), "manual", meta.language.as_deref());
    let (auto, auto_unsupported) = collect_candidates(
        meta.raw.get("automatic_captions"),
        "auto",
        meta.language.as_deref(),
    );

    let mut had_error: Option<StageError> = None;

    for candidate in manual.into_iter().chain(auto.into_iter()) {
        let resp = match http_get(
            &candidate.url,
            cfg.timeout,
            8 * 1024 * 1024,
            exec,
            "transcript",
        ) {
            Ok(r) => r,
            Err(e) => {
                had_error.get_or_insert(e);
                continue;
            }
        };

        if resp.status == 403 {
            return CaptionOutcome::Error(StageError::new(
                "transcript",
                "HTTP_403",
                format!("자막 접근이 차단되었습니다 (HTTP 403, {})", candidate.language),
            ));
        }
        if resp.status < 200 || resp.status >= 300 {
            had_error.get_or_insert_with(|| {
                StageError::new(
                    "transcript",
                    "HTTP_ERROR",
                    format!("자막 요청 실패 (HTTP {}, {})", resp.status, candidate.language),
                )
            });
            continue;
        }

        let cues = match parse_vtt(&resp.body, meta.duration_sec) {
            Ok(cues) => cues,
            Err(e) => {
                // 파싱 불가를 빈 본문으로 취급하지 않고 판정 실패로 기록한다.
                had_error.get_or_insert(e);
                continue;
            }
        };

        if cues.is_empty() {
            continue;
        }

        // 평소에는 짧은 본문만 읽고 필요한 표현이 나온 구간만 따로 찾을 수 있게 한다.
        let cleaned = merge_overlapping_cues(&cues);
        let timing_path = run_dir.join("transcript.tsv");
        if let Err(e) = write_timing(&timing_path, &cues) {
            return CaptionOutcome::Error(StageError::new(
                "transcript", "IO_ERROR", format!("자막 시간표 저장 실패: {e}"),
            ));
        }
        let out_path = run_dir.join("transcript.txt");
        if let Err(e) = fs::write(&out_path, cleaned.as_bytes()) {
            return CaptionOutcome::Error(StageError::new(
                "transcript",
                "IO_ERROR",
                format!("transcript.txt 저장 실패: {}", e),
            ));
        }

        return CaptionOutcome::Found(TranscriptInfo {
            source: candidate.source.to_string(),
            language: Some(candidate.language),
            path: normalize_path(&out_path),
            timing_path: Some(normalize_path(&timing_path)),
        });
    }

    if let Some(err) = had_error {
        CaptionOutcome::Error(err)
    } else if manual_unsupported || auto_unsupported {
        // 자막 트랙은 존재하나 지원하는 VTT 형식이 없는 경우 부재로 오판해 STT를 실행하지 않는다.
        CaptionOutcome::Error(StageError::new(
            "transcript",
            "UNSUPPORTED_CAPTION_FORMAT",
            "자막 트랙은 존재하나 지원하는 VTT 형식이 아닙니다.",
        ))
    } else {
        CaptionOutcome::Absent
    }
}

/// 자막 그룹(`subtitles` 또는 `automatic_captions`)에서 VTT 후보를 언어 우선순위로 정렬한다.
/// 순서: 한국어 → 영어 → 영상 원본 언어 → 나머지 원본 언어. 자동 번역 URL(`tlang=`)은 제외한다.
/// 반환 튜플의 둘째 값(`bool`)은 VTT 외 미지원 형식만 존재하는 트랙이 있었는지 여부다.
fn collect_candidates(
    group: Option<&Value>,
    source: &'static str,
    orig_lang: Option<&str>,
) -> (Vec<CaptionCandidate>, bool) {
    let Some(map) = group.and_then(Value::as_object) else {
        return (Vec::new(), false);
    };

    let mut ranked: Vec<(u8, String, String)> = Vec::new();
    let mut saw_unsupported = false;

    for (lang, tracks) in map {
        if lang.eq_ignore_ascii_case("live_chat") {
            continue;
        }
        let Some(arr) = tracks.as_array() else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let mut has_non_translated_track = false;
        let vtt_url = arr.iter().find_map(|t| {
            let url = t.get("url").and_then(Value::as_str)?;
            if source == "auto" && is_translated_track(lang, url, orig_lang) {
                return None;
            }
            has_non_translated_track = true;
            let ext = t.get("ext").and_then(Value::as_str).unwrap_or("");
            if !ext.eq_ignore_ascii_case("vtt") {
                return None;
            }
            Some(url.to_string())
        });
        if let Some(url) = vtt_url {
            let priority = lang_priority(lang, orig_lang);
            ranked.push((priority, lang.clone(), url));
        } else if has_non_translated_track {
            saw_unsupported = true;
        }
    }

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let list = ranked
        .into_iter()
        .map(|(_, language, url)| CaptionCandidate {
            source,
            language,
            url,
        })
        .collect();
    (list, saw_unsupported)
}

/// 자동 생성 자막이 자동 번역본인지 판별한다.
fn is_translated_track(lang: &str, url: &str, orig_lang: Option<&str>) -> bool {
    if url.contains("tlang=") {
        return true;
    }
    if let Some(orig) = orig_lang {
        if lang.ends_with("-orig") {
            return false;
        }
        if !lang.eq_ignore_ascii_case(orig)
            && !lang.to_ascii_lowercase().starts_with(&format!("{}-", orig.to_ascii_lowercase()))
        {
            return url.contains("kind=asr") && url.contains("lang=") && !url.contains(&format!("lang={}", orig));
        }
    }
    false
}

/// 언어 우선순위 점수(낮을수록 우선): ko=0, en=1, 원본=2, 기타=3.
fn lang_priority(lang: &str, orig_lang: Option<&str>) -> u8 {
    let l = lang.to_ascii_lowercase();
    if l == "ko" || l.starts_with("ko-") {
        0
    } else if l == "en" || l.starts_with("en-") {
        1
    } else if orig_lang
        .map(|o| {
            let lo = o.to_ascii_lowercase();
            l == lo || l.starts_with(&format!("{}-", lo))
        })
        .unwrap_or(false)
    {
        2
    } else {
        3
    }
}

/// 빈 응답과 해석 실패를 구분하고 각 자막의 원래 시각을 보존한다.
pub(crate) fn parse_vtt(raw: &[u8], duration_sec: Option<f64>) -> Result<Vec<VttCue>, StageError> {
    let text = std::str::from_utf8(strip_utf8_bom(raw)).map_err(|e| {
        StageError::new("transcript", "PARSE_ERROR", format!("VTT UTF-8 오류: {}", e))
    })?;
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim().is_empty() {
        return Ok(Vec::new());
    }
    let first_non_empty = normalized
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    if !first_non_empty.trim_start().starts_with("WEBVTT") {
        return Err(StageError::new(
            "transcript",
            "PARSE_ERROR",
            "유효한 WEBVTT 헤더가 없습니다.",
        ));
    }

    parse_vtt_cues(&normalized, duration_sec)
}

/// 표시 시각을 보존한 자막을 한 줄씩 기록한다. 본문의 탭과 줄바꿈은 정리된 상태다.
pub(crate) fn write_timing(path: &Path, cues: &[VttCue]) -> std::io::Result<()> {
    use std::io::{BufWriter, Write};
    let mut file = BufWriter::new(fs::File::create_new(path)?);
    writeln!(file, "start_sec\tend_sec\ttext")?;
    for cue in cues {
        writeln!(file, "{:.3}\t{:.3}\t{}", cue.start_sec, cue.end_sec, cue.text)?;
    }
    file.flush()
}

/// 큐 또는 부가 블록 안의 원시 타이밍 구분자는 빈 줄 누락 등 구문 오류다.
/// 이 검사는 태그 제거와 엔티티 복원보다 먼저 하므로 --&gt; 같은 본문 표현은 보존된다.
fn reject_embedded_timing_separator(line: &str) -> Result<(), StageError> {
    if line.contains("-->") {
        return Err(StageError::new(
            "transcript", "PARSE_ERROR",
            "VTT 블록의 빈 줄이 누락되었거나 본문에 이스케이프되지 않은 타임코드 구분자가 있습니다.",
        ));
    }
    Ok(())
}

/// 정규화된 WebVTT 본문에서 타임코드가 포함된 큐들을 추출한다.
/// `-->`가 포함된 깨진 타임코드 행을 빈 본문으로 삼키지 않고 파싱 오류로 반환한다.
fn parse_vtt_cues(text: &str, duration_sec: Option<f64>) -> Result<Vec<VttCue>, StageError> {
    let mut cues = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut in_header = true;

    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() {
            in_header = false;
            i += 1;
            continue;
        }
        if line == "NOTE" || line.starts_with("NOTE ") || matches!(line, "STYLE" | "REGION") {
            while i < lines.len() && !lines[i].trim().is_empty() {
                reject_embedded_timing_separator(lines[i])?;
                i += 1;
            }
            continue;
        }
        if !line.contains("-->") {
            // 유효한 헤더와 큐 식별자만 건너뛴다. 손상된 본문은 자막 부재가 아니다.
            let header = in_header && line.starts_with("WEBVTT");
            let metadata = in_header && ["Kind:", "Language:", "X-TIMESTAMP-MAP="].iter().any(|k| line.starts_with(k));
            if header || metadata || lines.get(i + 1).is_some_and(|s| s.contains("-->")) {
                i += 1;
                continue;
            }
            return Err(StageError::new("transcript", "PARSE_ERROR", "시간 정보가 없는 VTT 본문입니다."));
        }
        in_header = false;
        let Some((start_sec, mut end_sec)) = parse_timestamp_range(line) else {
            return Err(StageError::new(
                "transcript",
                "PARSE_ERROR",
                format!("유효하지 않은 VTT 타임스탬프 행입니다: {}", line),
            ));
        };
        // yt-dlp duration은 정수 초 내림값이라 마지막 큐가 1초 이내로 넘길 수 있다.
        // 시작 시각이 영상 안이고 끝 시각이 1초 이내 초과면 길이에 맞추고, 명백한 범위 초과는 거절한다.
        if let Some(duration) = duration_sec {
            if start_sec >= duration || end_sec > duration + 1.0 {
                return Err(StageError::new(
                    "transcript", "PARSE_ERROR",
                    format!("VTT 큐 종료 시각({end_sec:.3}초)이 영상 길이를 초과했습니다."),
                ));
            }
            if end_sec > duration {
                end_sec = duration;
            }
        }
        i += 1;
        let mut buf = Vec::new();
        while i < lines.len() && !lines[i].trim().is_empty() {
            reject_embedded_timing_separator(lines[i])?;
            let cleaned = clean_cue_line(lines[i]);
            if !cleaned.is_empty() {
                buf.push(cleaned);
            }
            i += 1;
        }
        let joined = buf.join(" ");
        let normalized_text = collapse_whitespace(&joined);
        if !normalized_text.is_empty() {
            cues.push(VttCue {
                start_sec,
                end_sec,
                text: normalized_text,
            });
        }
    }
    Ok(cues)
}

/// 시간상 겹치는 연속 큐에서만 이전 끝과 현재 시작의 공통 어절을 제거한다.
/// 멀리 떨어진 독립 반복 발화는 보존한다.
fn merge_overlapping_cues(cues: &[VttCue]) -> String {
    let mut out_words: Vec<String> = Vec::new();
    let mut prev_end: Option<f64> = None;

    for cue in cues {
        let curr_words: Vec<&str> = cue.text.split_whitespace().collect();
        if curr_words.is_empty() {
            continue;
        }

        let overlaps = prev_end
            .map(|pe| cue.start_sec <= pe + 0.05)
            .unwrap_or(false);

        let skip = if overlaps && !out_words.is_empty() {
            longest_word_overlap(&out_words, &curr_words)
        } else {
            0
        };

        for w in &curr_words[skip..] {
            out_words.push((*w).to_string());
        }
        prev_end = Some(cue.end_sec);
    }

    out_words.join(" ")
}

/// 이전 누적 단어 끝과 현재 큐 단어 시작이 일치하는 최대 어절 수를 계산한다.
fn longest_word_overlap(prev: &[String], curr: &[&str]) -> usize {
    let max_k = prev.len().min(curr.len());
    for k in (1..=max_k).rev() {
        let prev_tail = &prev[prev.len() - k..];
        let curr_head = &curr[..k];
        if prev_tail
            .iter()
            .zip(curr_head.iter())
            .all(|(p, c)| p == c)
        {
            return k;
        }
    }
    0
}

/// `HH:MM:SS.mmm --> HH:MM:SS.mmm` 또는 `MM:SS.mmm --> MM:SS.mmm` 라인을 파싱한다.
fn parse_timestamp_range(line: &str) -> Option<(f64, f64)> {
    let (lhs, rhs) = line.split_once("-->")?;
    // 뒤쪽은 종료 시각과 큐 설정만 올 수 있다. 추가 시간행을 설정처럼 무시하지 않는다.
    if rhs.contains("-->") {
        return None;
    }
    let start = parse_vtt_time(lhs.trim())?;
    let end_token = rhs.split_whitespace().next()?;
    let end = parse_vtt_time(end_token)?;
    (start.is_finite() && end.is_finite() && start >= 0.0 && end > start).then_some((start, end))
}

/// 단일 VTT 타임스탬프를 초 단위 실수로 변환한다.
fn parse_vtt_time(token: &str) -> Option<f64> {
    // WebVTT는 MM:SS.mmm 또는 HH:MM:SS.mmm(시간은 두 자리 이상)만 허용한다.
    // 부호, 지수, 쉼표, 자릿수 오류, 60 이상의 분·초는 유효한 시간으로 정규화하지 않는다.
    fn sexagesimal(field: &str) -> Option<u64> {
        if field.len() != 2 || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u64 = field.parse().ok()?;
        (value < 60).then_some(value)
    }

    let parts: Vec<&str> = token.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [mm, ss] => (0u64, sexagesimal(mm)?, *ss),
        [hh, mm, ss] if hh.len() >= 2 && hh.bytes().all(|b| b.is_ascii_digit()) => {
            (hh.parse::<u64>().ok()?, sexagesimal(mm)?, *ss)
        }
        _ => return None,
    };
    let (ss, mmm) = seconds.split_once('.')?;
    let seconds = sexagesimal(ss)?;
    if mmm.len() != 3 || !mmm.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let millis: u64 = mmm.parse().ok()?;
    let total_ms = hours.checked_mul(3600)?
        .checked_add(minutes * 60)?
        .checked_add(seconds)?
        .checked_mul(1000)?
        .checked_add(millis)?;
    Some(total_ms as f64 / 1000.0)
}

/// 큐 라인에서 HTML/VTT 태그(`<...>`)를 제거하고 HTML 엔티티를 복원한다.
fn clean_cue_line(line: &str) -> String {
    let mut no_tags = String::with_capacity(line.len());
    let mut in_tag = false;
    for ch in line.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    decode_entities(&no_tags)
}

/// 엔티티를 원문에서 한 번만 읽는다. 복원된 문자열은 다시 엔티티로 해석하지 않는다.
fn decode_entities(mut s: &str) -> String {
    let mut decoded = String::with_capacity(s.len());
    while let Some((prefix, rest)) = s.split_once('&') {
        decoded.push_str(prefix);
        // 제한된 길이만 검사해 잘못된 '&'가 반복되는 입력도 선형 시간으로 처리한다.
        let semi = rest.bytes().take(24).position(|b| b == b';');
        let entity = semi.and_then(|end| {
            let name = &rest[..end];
            let value = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "lrm" => Some('\u{200e}'),
                "rlm" => Some('\u{200f}'),
                _ => name.strip_prefix('#').and_then(|number| {
                    let code = if let Some(hex) = number.strip_prefix('x').or_else(|| number.strip_prefix('X')) {
                        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return None;
                        }
                        u32::from_str_radix(hex, 16).ok()?
                    } else {
                        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        number.parse::<u32>().ok()?
                    };
                    char::from_u32(code).filter(|c| !c.is_control() || c.is_whitespace())
                }),
            };
            value.map(|c| (c, end))
        });
        if let Some((ch, end)) = entity {
            decoded.push(ch);
            s = &rest[end + 1..];
        } else {
            decoded.push('&');
            s = rest;
        }
    }
    decoded.push_str(s);
    decoded
}

/// 연속 공백을 단일 공백으로 정규화한다.
fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vtt_deduplicates_overlapping_cues_and_keeps_distant_repeats() {
        let vtt = b"WEBVTT\n\n00:00:00.000 --> 00:00:02.000\n<c>\xec\xa7\x80\xea\xb8\x88</c> \xeb\xb0\xa9\xed\x8c\xa8\xeb\xa5\xbc\n\n00:00:01.980 --> 00:00:04.000\n\xeb\xb0\xa9\xed\x8c\xa8\xeb\xa5\xbc \xeb\x93\xa0\xeb\x8b\xa4\n\n00:00:10.000 --> 00:00:12.000\n\xeb\x93\xa0\xeb\x8b\xa4\n";
        let out = merge_overlapping_cues(&parse_vtt(vtt, None).unwrap());
        assert_eq!(out, "지금 방패를 든다 든다");
    }

    #[test]
    fn vtt_broken_timestamp_returns_parse_error_not_empty() {
        let bad = b"WEBVTT\n\nbad:time --> also:bad\nhello\n";
        let err = parse_vtt(bad, None).unwrap_err();
        assert_eq!(err.code, "PARSE_ERROR");
    }

    #[test]
    fn strict_timestamp_components_keep_valid_cues() {
        assert_eq!(parse_vtt_time("59:59.123"), Some(3599.123));
        assert_eq!(parse_vtt_time("100:00:00.000"), Some(360000.0));
        for invalid in ["60:00.000", "00:60.000", "00:00:60.000", "0:01.000",
                        "00:01.0000", "01:02,000", "99:99.999",
                        "999999999999999999999:00:00.000"] {
            assert_eq!(parse_vtt_time(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn entities_decode_nonrecursive_numeric_and_keep_malformed_literals() {
        let sample = "&amp;#60; &#60; &#x3E; &quot; &unknown; &#x+41; &#+65; &#1;";
        assert_eq!(
            decode_entities(sample),
            "&#60; < > \" &unknown; &#x+41; &#+65; &#1;"
        );
    }

    #[test]
    fn unsupported_caption_format_flagged_instead_of_absent() {
        let group: Value = serde_json::json!({
            "ko": [{ "ext": "srv3", "url": "https://example.com/sub.srv3" }]
        });
        let (cands, unsupported) = collect_candidates(Some(&group), "manual", Some("ko"));
        assert!(cands.is_empty());
        assert!(unsupported);
    }
}
