//! HTTP(S) 조회 및 Range 검사 공용 모듈.
//! `http://`는 `std::net::TcpStream`으로 직접 처리해 HTTP 200 비-Range 응답 시 본문을 읽지 않고 즉시 닫는다.
//! `https://`는 Windows 내장 `curl.exe`를 SPM `CommandExecutor`를 통해 호출한다.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use crate::process::{redact_secrets, CommandExecutor, ExecOptions};
use crate::types::StageError;

/// HTTP GET 응답 결과.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    /// HTTP 상태 코드 (예: 200, 206, 403, 404).
    pub status: u16,
    /// 소문자 헤더 이름과 값 목록.
    pub headers: Vec<(String, String)>,
    /// 응답 본문 바이트.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// 대소문자 무시 헤더 조회.
    pub fn header(&self, name: &str) -> Option<&str> {
        let target = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k == &target)
            .map(|(_, v)| v.as_str())
    }
}

/// URL 본문을 GET으로 내려받는다 (크기 상한 및 제한 시간 적용).
pub fn http_get(
    url: &str,
    timeout: Duration,
    max_bytes: usize,
    exec: &dyn CommandExecutor,
    stage: &str,
) -> Result<HttpResponse, StageError> {
    if url.starts_with("http://") {
        http_get_plain(url, None, timeout, max_bytes, false, stage)
    } else if url.starts_with("https://") {
        http_get_via_curl(url, None, timeout, max_bytes, exec, stage)
    } else {
        Err(StageError::new(
            stage,
            "INVALID_URL",
            format!("지원하지 않는 스킴입니다: {}", redact_secrets(url)),
        ))
    }
}

/// 요청한 바이트와 서버가 실제 돌려준 구간·총길이·본문 크기를 같이 검사한다.
/// 탐색 중 원본 크기가 바뀌면 이전 인덱스를 새 영상에 적용하지 않는다.
pub fn read_range(
    url: &str,
    start: u64,
    end: u64,
    size: Option<u64>,
    timeout: Duration,
    exec: &dyn CommandExecutor,
) -> Result<(u64, Vec<u8>), StageError> {
    let spec = format!("{start}-{end}");
    let limit = (end - start + 1) as usize;
    let resp = if url.starts_with("http://") {
        http_get_plain(url, Some(&format!("bytes={spec}")), timeout, limit + 1, true, "visual")?
    } else if url.starts_with("https://") {
        http_get_via_curl(url, Some(&spec), timeout, limit, exec, "visual")?
    } else {
        return Err(StageError::new("visual", "INVALID_URL", "HTTP(S) 영상 주소가 필요합니다."));
    };
    if resp.status == 403 {
        // 403 alone does not prove expiry. Do not refresh a denied resource.
        return Err(StageError::new("visual", "HTTP_403", "영상 접근이 차단되었습니다 (HTTP 403)."));
    }
    if resp.status == 410 {
        return Err(StageError::new("visual", "SIGNATURE_EXPIRED", "영상 직링크를 더 이상 사용할 수 없습니다 (HTTP 410)."));
    }
    let total = resp.header("content-range").and_then(|s| matching_total(s, start, end));
    if let Some(total) = total {
        let expected = (end.min(total - 1) - start + 1) as usize;
        if resp.status == 206 && size.is_none_or(|s| s == total) && resp.body.len() == expected {
            return Ok((total, resp.body));
        }
    }
    Err(StageError::new("visual", "RANGE_UNSUPPORTED",
        format!("부분 요청 범위 또는 본문 크기가 일치하지 않습니다 (HTTP {}).", resp.status)))
}

/// 파일 끝에서만 응답 범위 단축을 허용한다. 탐색에는 실제 파일 크기가 필요하다.
fn matching_total(value: &str, start: u64, end: u64) -> Option<u64> {
    let (unit, spec) = value.trim().split_once(' ')?;
    let (range, size) = spec.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    let total = size.parse::<u64>().ok()?;
    (unit.eq_ignore_ascii_case("bytes") && total > start
        && first.parse::<u64>().ok()? == start
        && last.parse::<u64>().ok()? == end.min(total - 1)).then_some(total)
}

/// `http://` URL을 `TcpStream`으로 직접 요청한다.
/// `close_on_non_206`이 참이면 206이 아닌 응답에서 헤더만 읽고 즉시 소켓을 닫는다.
fn http_get_plain(
    url: &str,
    range_header: Option<&str>,
    timeout: Duration,
    max_bytes: usize,
    close_on_non_206: bool,
    stage: &str,
) -> Result<HttpResponse, StageError> {
    let without_scheme = url.strip_prefix("http://").unwrap_or(url);
    let (host_port, path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/"),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().unwrap_or(80)),
        None => (host_port, 80u16),
    };

    let addrs = format!("{}:{}", host, port)
        .to_socket_addrs()
        .map_err(|e| StageError::new(stage, "NETWORK_ERROR", format!("호스트 해석 실패: {}", e)))?;
    let mut last_err = None;
    let mut stream_opt = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream_opt.ok_or_else(|| {
        StageError::new(
            stage,
            "NETWORK_ERROR",
            format!(
                "연결 실패: {}",
                last_err.map(|e| e.to_string()).unwrap_or_default()
            ),
        )
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: vidscout/0.1\r\n",
        path, host_port
    );
    if let Some(r) = range_header {
        req.push_str(&format!("Range: {}\r\n", r));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .map_err(|e| StageError::new(stage, "NETWORK_ERROR", format!("요청 전송 실패: {}", e)))?;

    // 헤더 끝(\r\n\r\n)까지만 먼저 읽어 200 전체 응답 시 본문을 읽지 않는다.
    let mut buf = Vec::new();
    let mut byte_buf = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return Err(StageError::new(stage, "HTTP_ERROR", "응답 헤더가 너무 큽니다."));
        }
        match stream.read(&mut byte_buf) {
            Ok(0) => {
                return Err(StageError::new(
                    stage,
                    "NETWORK_ERROR",
                    "헤더 수신 중 연결이 종료되었습니다.",
                ));
            }
            Ok(n) => buf.extend_from_slice(&byte_buf[..n]),
            Err(e) => {
                return Err(StageError::new(
                    stage,
                    "NETWORK_ERROR",
                    format!("헤더 수신 실패: {}", e),
                ));
            }
        }
    };

    let header_bytes = &buf[..header_end];
    let leftover = &buf[header_end + 4..];
    let (status, headers) = parse_http_headers(header_bytes, stage)?;

    if close_on_non_206 && status != 206 {
        drop(stream);
        return Ok(HttpResponse {
            status,
            headers,
            body: Vec::new(),
        });
    }

    // Ordinary GET success must contain an entire body. Preserve HTTP denial/error
    // status without consuming its potentially large payload. Range requests retain
    // the special Content-Range and sentinel validation in read_range.
    if !close_on_non_206 {
        if !(200..300).contains(&status) {
            return Ok(HttpResponse { status, headers, body: Vec::new() });
        }
        if headers.iter().any(|(k, v)| k == "transfer-encoding" && !v.eq_ignore_ascii_case("identity")) {
            return Err(StageError::new(stage, "HTTP_ERROR", "직접 HTTP 요청의 전송 인코딩을 안전하게 해석할 수 없습니다."));
        }
        let declared = ordinary_content_length(&headers, stage)?;
        if declared.is_some_and(|n| n > max_bytes) || leftover.len() > max_bytes
            || declared.is_some_and(|n| leftover.len() > n) {
            return Err(incomplete_body(stage));
        }
        let mut body = leftover.to_vec();
        loop {
            if declared == Some(body.len()) { break; }
            // For close-delimited bodies, read one sentinel byte at the limit.
            let room = declared.unwrap_or(max_bytes.saturating_add(1)) - body.len();
            let count = room.min(byte_buf.len());
            if count == 0 { break; }
            match stream.read(&mut byte_buf[..count]) {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&byte_buf[..n]),
                Err(e) => return Err(StageError::new(stage, "NETWORK_ERROR", format!("본문 수신 실패: {e}"))),
            }
            if body.len() > max_bytes { return Err(incomplete_body(stage)); }
        }
        validate_ordinary_body(&headers, body.len(), max_bytes, stage)?;
        return Ok(HttpResponse { status, headers, body });
    }

    let mut body = Vec::new();
    let take = leftover.len().min(max_bytes);
    body.extend_from_slice(&leftover[..take]);

    let content_length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.trim().parse::<usize>().ok());

    while body.len() < max_bytes {
        if let Some(expected) = content_length {
            if body.len() >= expected {
                break;
            }
        }
        match stream.read(&mut byte_buf) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes - body.len();
                let to_copy = n.min(remaining);
                body.extend_from_slice(&byte_buf[..to_copy]);
            }
            Err(e) => {
                return Err(StageError::new(
                    stage,
                    "NETWORK_ERROR",
                    format!("본문 수신 실패: {}", e),
                ));
            }
        }
    }

    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

// Reject malformed/conflicting lengths rather than treating them as an absent length.
fn ordinary_content_length(headers: &[(String, String)], stage: &str) -> Result<Option<usize>, StageError> {
    let mut length = None;
    for (_, raw) in headers.iter().filter(|(k, _)| k == "content-length") {
        let raw = raw.trim();
        let n = raw.parse::<usize>().ok().filter(|_| !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| incomplete_body(stage))?;
        if length.is_some_and(|old| old != n) { return Err(incomplete_body(stage)); }
        length = Some(n);
    }
    Ok(length)
}

fn incomplete_body(stage: &str) -> StageError {
    StageError::new(stage, "HTTP_ERROR", "응답 본문 길이가 제한을 초과하거나 선언된 길이와 일치하지 않습니다.")
}

fn validate_ordinary_body(headers: &[(String, String)], actual: usize, limit: usize, stage: &str) -> Result<(), StageError> {
    if actual > limit || ordinary_content_length(headers, stage)?.is_some_and(|n| n != actual) {
        return Err(incomplete_body(stage));
    }
    Ok(())
}

/// `https://` 요청을 시스템 내장 `curl.exe`(Schannel)로 실행한다.
fn http_get_via_curl(
    url: &str,
    range_spec: Option<&str>,
    timeout: Duration,
    max_bytes: usize,
    exec: &dyn CommandExecutor,
    stage: &str,
) -> Result<HttpResponse, StageError> {
    let curl_path = Path::new("curl.exe");
    let max_time_sec = timeout.as_secs().max(1).to_string();
    let mut args = vec![
        "-sS".to_string(),
        "-L".to_string(),
        "-i".to_string(),
        "--max-time".to_string(),
        max_time_sec,
    ];
    if let Some(r) = range_spec {
        args.push("-r".to_string());
        args.push(r.to_string());
    }
    // 저장 버퍼와 별개로 전송 자체를 제한한다. 사용자 curl 설정의 영향을 받지 않는다.
    args.insert(0, "-q".to_string());
    args.extend(["--suppress-connect-headers".into(), "--max-filesize".into(), max_bytes.to_string()]);
    args.push(url.to_string());

    let mut opts = ExecOptions::new(timeout);
    opts.max_stdout_bytes = max_bytes.saturating_add(64 * 1024);

    let out = exec
        .run(curl_path, &args, &opts)
        .map_err(|e| StageError::new(stage, e.code(), e.message()))?;

    // With --max-filesize, curl may exit 63 after emitting response headers,
    // before the body of a large 403/410 response. Preserve the status first.
    // For a Range request keep one extra byte to detect oversized responses.
    let parsed = parse_curl_response(&out.stdout, max_bytes.saturating_add(1), stage);
    if let Ok(response) = &parsed {
        if matches!(response.status, 403 | 410) {
            return Ok(response.clone());
        }
    }
    if out.exit_code != 0 || out.stdout_truncated {
        if range_spec.is_some() && (out.exit_code == 63 || out.stdout_truncated) {
            return Err(StageError::new("visual", "RANGE_UNSUPPORTED", "요청한 크기보다 큰 응답을 차단했습니다."));
        }
        if range_spec.is_none() && (matches!(out.exit_code, 18 | 63) || out.stdout_truncated) {
            return Err(incomplete_body(stage));
        }
        let msg = redact_secrets(&String::from_utf8_lossy(&out.stderr));
        return Err(StageError::new(stage, "NETWORK_ERROR", msg));
    }

    let response = parsed?;
    if range_spec.is_none() && (200..300).contains(&response.status) {
        validate_ordinary_body(&response.headers, response.body.len(), max_bytes, stage)?;
    }
    Ok(response)
}

/// `curl -L -i` 출력에서 리다이렉트(301/302 등) 중간 헤더 블록을 모두 건너뛰고
/// 최종 HTTP 응답 헤더와 본문만 분리해 파싱한다.
pub(crate) fn parse_curl_response(
    raw: &[u8],
    max_bytes: usize,
    stage: &str,
) -> Result<HttpResponse, StageError> {
    let mut slice = raw;
    let mut last_headers: Option<(u16, Vec<(String, String)>)> = None;

    while slice.starts_with(b"HTTP/") {
        let Some(header_end) = find_header_end(slice) else {
            break;
        };
        let parsed = parse_http_headers(&slice[..header_end], stage)?;
        let status = parsed.0;
        last_headers = Some(parsed);
        slice = &slice[header_end + 4..];
        // 1xx(100 Continue) 또는 3xx 리다이렉트 뒤에만 다음 HTTP 헤더 블록이 온다.
        if !(100..200).contains(&status) && !(300..400).contains(&status) {
            break;
        }
    }

    let (status, headers) = last_headers.ok_or_else(|| {
        StageError::new(
            stage,
            "HTTP_ERROR",
            "curl 응답에서 HTTP 헤더를 찾지 못했습니다.",
        )
    })?;
    let mut body = slice.to_vec();
    if body.len() > max_bytes {
        body.truncate(max_bytes);
    }

    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/// 버퍼에서 `\r\n\r\n` 위치를 찾는다.
fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// HTTP 상태 줄과 헤더 목록을 파싱한다.
fn parse_http_headers(raw: &[u8], stage: &str) -> Result<(u16, Vec<(String, String)>), StageError> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| StageError::new(stage, "HTTP_ERROR", "HTTP 상태 줄이 비어 있습니다."))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            StageError::new(
                stage,
                "HTTP_ERROR",
                format!("유효하지 않은 HTTP 상태 줄: {}", status_line),
            )
        })?;

    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    Ok((status, headers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback_response(headers: &str, body: &[u8], limit: usize) -> Result<HttpResponse, StageError> {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/fixture", listener.local_addr().unwrap());
        let response = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n");
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() { break; }
                }
                let _ = socket.write_all(response.as_bytes()).and_then(|_| socket.write_all(body));
            });
            http_get_plain(&url, None, Duration::from_secs(2), limit, false, "transcript")
        })
    }

    #[test]
    fn ordinary_get_rejects_announced_body_over_limit() {
        let error = loopback_response("Content-Length: 8\r\n", b"abcdefgh", 4).unwrap_err();
        assert_eq!(error.code, "HTTP_ERROR");
    }

    #[test]
    fn ordinary_get_rejects_early_eof() {
        let error = loopback_response("Content-Length: 8\r\n", b"abcd", 16).unwrap_err();
        assert_eq!(error.code, "HTTP_ERROR");
    }

    #[test]
    fn ordinary_get_checks_close_delimited_limit_and_exact_boundaries() {
        assert_eq!(loopback_response("", b"abcd", 4).unwrap().body, b"abcd");
        assert_eq!(loopback_response("Content-Length: 4\r\n", b"abcd", 4).unwrap().body, b"abcd");
        let error = loopback_response("", b"abcde", 4).unwrap_err();
        assert_eq!(error.code, "HTTP_ERROR");
    }

    #[test]
    fn curl_redirect_uses_final_status_and_body() {
        let raw = b"HTTP/1.1 302 Found\r\nLocation: https://cdn.example/video\r\n\r\nHTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/100\r\n\r\nAB";
        let resp = parse_curl_response(raw, 64, "visual").unwrap();
        assert_eq!(resp.status, 206);
        assert_eq!(resp.header("content-range"), Some("bytes 0-1/100"));
        assert_eq!(resp.body, b"AB");
    }

    #[test]
    fn content_range_must_match_requested_zero_offset() {
        assert_eq!(matching_total("bytes 0-1/102400", 0, 1), Some(102400));
        assert_eq!(matching_total("bytes 0-0/1", 0, 1), Some(1));
        for bad in ["bytes 0-1/*", "bytes 0-0/999", "bytes 100-101/999", "bytes 0-99/999", "bytes */100"] {
            assert_eq!(matching_total(bad, 0, 1), None);
        }
    }
}
