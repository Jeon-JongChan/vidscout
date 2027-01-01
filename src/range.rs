//! FFmpeg가 실제로 읽는 모든 구간에 같은 전송 제한을 적용한다.
//! 외부 URL은 이 모듈이 고정하고 FFmpeg에는 해당 프레임 전용 루프백 주소만 준다.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use crate::http::read_range;
use crate::process::CommandExecutor;
use crate::types::{StageError, TransferStats};

/// FFmpeg 요청과 원본 요청의 최대 크기를 일치시킨다.
pub const BLOCK: u64 = 256 * 1024;
/// 프레임 하나에 최대 8 MiB를 허용해 순차 읽기로의 전환을 제한한다.
const MAX_REQUESTS: usize = 32;

/// 한 stream-capture 호출의 모든 (재조회 포함) 원본 Range 예산.
/// 잠금은 예약·집계 중에만 보유하며 외부 I/O 동안 보유하지 않는다.
pub struct TransferBudget(Mutex<TransferStats>);

impl TransferBudget {
    pub fn new(limit_bytes: u64) -> Self {
        Self(Mutex::new(TransferStats { limit_bytes, reserved_bytes: 0, validated_bytes: 0, requests: 0 }))
    }

    pub fn snapshot(&self) -> TransferStats {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn reserve(&self, bytes: u64) -> Result<(), StageError> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if bytes > state.limit_bytes - state.reserved_bytes {
            return Err(StageError::new("visual", "TRANSFER_BUDGET_EXCEEDED",
                format!("원본 Range 요청 예산 초과 (예약 {} / {} bytes; 다음 요청 {} bytes).", state.reserved_bytes, state.limit_bytes, bytes)));
        }
        state.reserved_bytes += bytes;
        state.requests += 1;
        Ok(())
    }

    fn read(&self, url: &str, start: u64, end: u64, size: Option<u64>, timeout: Duration,
        exec: &dyn CommandExecutor) -> Result<(u64, Vec<u8>), StageError> {
        let bytes = end.checked_sub(start).and_then(|n| n.checked_add(1)).ok_or_else(range_error)?;
        self.reserve(bytes)?;
        let (total, data) = read_range(url, start, end, size, timeout, exec)?;
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.validated_bytes += data.len() as u64;
        Ok((total, data))
    }
}

/// 한 직링크에 대한 검증 상태와 병렬 작업자가 공통으로 읽는 첫 블록이다.
pub struct RangeSource<'a> {
    url: String,
    size: u64,
    budget: &'a TransferBudget,
    timeout: Duration,
    exec: &'a dyn CommandExecutor,
    first: OnceLock<Result<Vec<u8>, StageError>>,
    stopped: OnceLock<StageError>,
}

impl<'a> RangeSource<'a> {
    /// 사전 검사로 얻은 길이를 고정한다. 서명 갱신 시에는 새 인스턴스를 만든다.
    pub fn open(url: &str, timeout: Duration, exec: &'a dyn CommandExecutor, budget: &'a TransferBudget) -> Result<Self, StageError> {
        let (size, _) = budget.read(url, 0, 1, None, timeout, exec)?;
        Ok(Self { url: url.to_owned(), size, budget, timeout, exec, first: OnceLock::new(), stopped: OnceLock::new() })
    }

    pub fn size(&self) -> u64 { self.size }

    /// 원본의 명시적 거절/만료 및 Range 위반 시 같은 주소를 반복 요청하지 않는다.
    fn stop_reason(&self) -> Option<StageError> { self.stopped.get().cloned() }

    /// FFmpeg의 실행 동안에만 단일 로컬 입력을 열고 전송 실패의 원인을 보존한다.
    pub fn capture(
        &self,
        run: impl FnOnce(&str) -> Result<PathBuf, StageError> + Send,
    ) -> Result<PathBuf, StageError> {
        if let Some(err) = self.stop_reason() { return Err(err); }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(local_error)?;
        listener.set_nonblocking(true).map_err(local_error)?;
        let input = format!("http://{}/video", listener.local_addr().map_err(local_error)?);
        thread::scope(|scope| {
            let child = scope.spawn(move || run(&input));
            let mut requests = 0;
            while !child.is_finished() {
                match listener.accept() {
                    Ok((mut client, _)) => {
                        requests += 1;
                        let result = if requests > MAX_REQUESTS {
                            Err(StageError::new("visual", "RANGE_LIMIT", "프레임별 전송 한도를 초과했습니다."))
                        } else {
                            self.respond(&mut client)
                        };
                        if let Err(err) = result {
                            if matches!(err.code.as_str(), "HTTP_403" | "SIGNATURE_EXPIRED" | "RANGE_UNSUPPORTED") {
                                let _ = self.stopped.set(err.clone());
                            }
                            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            drop(client);
                            drop(listener);
                            return Err(err);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(4)),
                    Err(e) => return Err(local_error(e)),
                }
            }
            child.join().map_err(|_| StageError::new("visual", "FRAME_CAPTURE_ERROR", "캡처 작업 중단"))?
        })
    }

    /// 로컬 요청에서는 바이트 범위만 읽는다. 임의 목적지나 외부 헤더는 전달하지 않는다.
    fn respond(&self, client: &mut TcpStream) -> Result<(), StageError> {
        // Windows에서 수락한 소켓은 리스너의 비차단 모드를 상속한다.
        client.set_nonblocking(false).map_err(local_error)?;
        client.set_read_timeout(Some(Duration::from_secs(2))).map_err(local_error)?;
        client.set_write_timeout(Some(Duration::from_secs(2))).map_err(local_error)?;
        let mut lines = BufReader::new((&*client).take(8192)).lines();
        if lines.next().transpose().map_err(local_error)?.as_deref() != Some("GET /video HTTP/1.1") {
            return Err(range_error());
        }
        let mut request = None;
        for line in lines {
            let line = line.map_err(local_error)?;
            if line.is_empty() { break; }
            if let Some((key, value)) = line.split_once(':') {
                if key.eq_ignore_ascii_case("range") {
                    request = value.trim().strip_prefix("bytes=").map(str::to_owned);
                }
            }
        }
        let (from, to) = request.as_deref().and_then(|r| r.split_once('-')).ok_or_else(range_error)?;
        let start = from.parse::<u64>().map_err(|_| range_error())?;
        let end = to.parse::<u64>().map_err(|_| range_error())?.min(self.size - 1);
        if let Some(err) = self.stop_reason() { return Err(err); }
        if start > end || end - start >= BLOCK {
            return Err(range_error());
        }

        // 시작 블록의 요청 폭주를 막고, 나머지는 각 프레임 처리 직후 해제한다.
        let fetch = || self.budget.read(&self.url, start, end, Some(self.size), self.timeout, self.exec)
            .map(|(_, data)| data);
        let block;
        let body = if start == 0 && end == (BLOCK - 1).min(self.size - 1) {
            self.first.get_or_init(fetch).as_ref().map_err(Clone::clone)?
        } else {
            block = fetch()?;
            &block
        };
        let header = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            self.size, body.len()
        );
        // FFmpeg가 다음 키프레임으로 이동하며 기존 소켓을 먼저 닫을 수 있다.
        let _ = client.write_all(header.as_bytes()).and_then(|_| client.write_all(body));
        Ok(())
    }
}

/// 원본 영상의 일부만 안전하게 받을 수 없는 상태를 설명한다.
fn range_error() -> StageError {
    StageError::new("visual", "RANGE_UNSUPPORTED", "영상의 부분 요청을 검증할 수 없습니다.")
}

/// 로컬 소켓 오류를 원본 스트림의 응답 오류와 구별한다.
fn local_error(err: io::Error) -> StageError {
    StageError::new("visual", "LOCAL_IO_ERROR", err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn concurrent_reservations_cannot_oversubscribe() {
        let budget = TransferBudget::new(21);
        let barrier = Barrier::new(8);
        let allowed = thread::scope(|scope| {
            let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                barrier.wait();
                budget.reserve(7).is_ok()
            })).collect();
            handles.into_iter().filter_map(|h| h.join().ok()).filter(|&ok| ok).count()
        });
        assert_eq!(allowed, 3);
        assert_eq!(budget.snapshot(), TransferStats { limit_bytes: 21, reserved_bytes: 21, validated_bytes: 0, requests: 3 });
    }

    #[test]
    fn reservations_do_not_overflow_or_refund_failed_requests() {
        let budget = TransferBudget::new(u64::MAX);
        budget.reserve(u64::MAX - 1).unwrap();
        let err = budget.reserve(2).unwrap_err();
        assert_eq!(err.code, "TRANSFER_BUDGET_EXCEEDED");
        budget.reserve(1).unwrap();
        let stats = budget.snapshot();
        assert_eq!(stats.reserved_bytes, u64::MAX);
        assert_eq!(stats.validated_bytes, 0);
        assert_eq!(stats.requests, 2);
    }
}
