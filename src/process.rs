//! 외부 프로세스 실행 및 비밀값 마스킹 SPM(Single Point of Management).
//! 모든 외부 도구는 인자 배열로 호출하며 stdout/stderr 동시 읽기, 크기 상한,
//! 제한 시간 초과 시 자식 트리 종료를 여기서 일괄 통제한다.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{RuntimeConfig, ToolKind};
use crate::types::StageError;

/// 프로세스 실행 결과.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// 프로세스 종료 코드.
    pub exit_code: i32,
    /// 표준 출력 (바이트 제한 내).
    pub stdout: Vec<u8>,
    /// 표준 오류 (바이트 제한 내).
    pub stderr: Vec<u8>,
    /// 표준 출력이 상한으로 잘렸는지 여부.
    #[allow(dead_code)]
    pub stdout_truncated: bool,
    /// 표준 오류가 상한으로 잘렸는지 여부.
    #[allow(dead_code)]
    pub stderr_truncated: bool,
}

/// 프로세스 실행 실패 사유.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessError {
    /// 실행 파일 시작 실패.
    Spawn(String),
    /// 제한 시간 초과 (자식 프로세스 종료 시도 완료).
    Timeout(Duration),
    /// 입출력 또는 대기 오류.
    Io(String),
}

impl ProcessError {
    /// JSON 응답용 오류 코드 문자열.
    pub fn code(&self) -> &'static str {
        match self {
            ProcessError::Spawn(_) => "SPAWN_FAILED",
            ProcessError::Timeout(_) => "TIMEOUT",
            ProcessError::Io(_) => "IO_ERROR",
        }
    }

    /// 마스킹된 오류 메시지를 반환한다.
    pub fn message(&self) -> String {
        match self {
            ProcessError::Spawn(m) => redact_secrets(m),
            ProcessError::Timeout(d) => {
                format!("외부 도구 실행 제한 시간({}ms)을 초과했습니다.", d.as_millis())
            }
            ProcessError::Io(m) => redact_secrets(m),
        }
    }
}

/// 외부 프로세스 실행 시 사용할 옵션.
#[derive(Debug, Clone)]
pub struct ExecOptions {
    /// 최대 대기 시간.
    pub timeout: Duration,
    /// stdout 최대 수집 바이트.
    pub max_stdout_bytes: usize,
    /// stderr 최대 수집 바이트.
    pub max_stderr_bytes: usize,
    /// 선택적 작업 디렉터리 (비-ASCII 경로 회피 등).
    pub cwd: Option<std::path::PathBuf>,
}

impl ExecOptions {
    /// 기본 제한(stdout 16 MiB, stderr 1 MiB)으로 옵션을 생성한다.
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            max_stdout_bytes: 16 * 1024 * 1024,
            max_stderr_bytes: 1024 * 1024,
            cwd: None,
        }
    }
}

/// 두 프로세스를 `src | dst` 파이프로 연결해 실행한 결과.
#[derive(Debug, Clone)]
pub struct PipeOutput {
    pub producer_exit: i32,
    pub consumer_exit: i32,
    pub producer_stderr: Vec<u8>,
    pub consumer_stderr: Vec<u8>,
}

/// 테스트에서 가짜 어댑터를 주입할 수 있는 프로세스 실행 심(seam).
pub trait CommandExecutor: Send + Sync {
    /// 인자 배열로 외부 명령을 실행하고 결과를 반환한다.
    fn run(&self, program: &Path, args: &[String], opts: &ExecOptions) -> Result<CommandOutput, ProcessError>;

    /// `producer`의 stdout을 `consumer`의 stdin에 직접 파이프 연결하고 두 종료 코드를 모두 반환한다.
    fn run_pipe(
        &self,
        producer: &Path,
        producer_args: &[String],
        consumer: &Path,
        consumer_args: &[String],
        opts: &ExecOptions,
    ) -> Result<PipeOutput, ProcessError>;
}

/// 실제 OS 프로세스를 실행하는 기본 어댑터.
#[derive(Debug, Default, Clone)]
pub struct SystemProcessRunner;

impl SystemProcessRunner {
    /// 기본 실행기를 생성한다.
    pub fn new() -> Self {
        Self
    }

    /// 실행 파일 확장자에 맞춰 Command를 준비한다.
    /// Windows `.cmd`/`.bat`는 `cmd.exe /D /C`를 경유하되 일반 `.exe`는 셸 없이 직접 실행한다.
    pub fn build_command(program: &Path, args: &[String]) -> Command {
        let is_batch = program
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
            .unwrap_or(false);

        if cfg!(windows) && is_batch {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/D").arg("/C").arg(program);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                for arg in args {
                    if arg.contains(['<', '>', '&', '|', '^', ' ', '\t']) && !arg.starts_with('"') {
                        let escaped = arg.replace('"', "\\\"");
                        cmd.raw_arg(format!("\"{}\"", escaped));
                    } else {
                        cmd.arg(arg);
                    }
                }
            }
            #[cfg(not(windows))]
            cmd.args(args);
            cmd
        } else {
            let mut cmd = Command::new(program);
            cmd.args(args);
            cmd
        }
    }

    /// 제한 시간 초과 시 자식 프로세스(및 Windows 하위 트리)를 강제 종료한다.
    pub fn kill_tree(child: &mut Child) {
        if cfg!(windows) {
            let pid = child.id().to_string();
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl CommandExecutor for SystemProcessRunner {
    fn run(&self, program: &Path, args: &[String], opts: &ExecOptions) -> Result<CommandOutput, ProcessError> {
        let mut cmd = Self::build_command(program, args);
        if let Some(dir) = &opts.cwd {
            cmd.current_dir(dir);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| ProcessError::Spawn(format!("{} 실행 실패: {}", program.display(), e)))?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let max_out = opts.max_stdout_bytes;
        let max_err = opts.max_stderr_bytes;

        // 파이프 교착 방지를 위해 stdout/stderr를 별도 스레드에서 동시에 읽는다.
        let out_handle = thread::spawn(move || read_bounded(stdout_pipe, max_out));
        let err_handle = thread::spawn(move || read_bounded(stderr_pipe, max_err));

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if start.elapsed() >= opts.timeout {
                        Self::kill_tree(&mut child);
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(ProcessError::Timeout(opts.timeout));
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(e) => {
                    Self::kill_tree(&mut child);
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(ProcessError::Io(format!("프로세스 대기 실패: {}", e)));
                }
            }
        };

        let (stdout, stdout_truncated) = out_handle.join().unwrap_or_default();
        let (stderr, stderr_truncated) = err_handle.join().unwrap_or_default();

        Ok(CommandOutput {
            exit_code: status.code().unwrap_or(-1),
            stdout,
            stderr,
            stdout_truncated,
            stderr_truncated,
        })
    }

    fn run_pipe(
        &self,
        producer: &Path,
        producer_args: &[String],
        consumer: &Path,
        consumer_args: &[String],
        opts: &ExecOptions,
    ) -> Result<PipeOutput, ProcessError> {
        let mut prod_cmd = Self::build_command(producer, producer_args);
        prod_cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut prod = prod_cmd
            .spawn()
            .map_err(|e| ProcessError::Spawn(format!("{} 실행 실패: {}", producer.display(), e)))?;

        let prod_stdout = match prod.stdout.take() {
            Some(s) => s,
            None => {
                Self::kill_tree(&mut prod);
                return Err(ProcessError::Io("producer stdout 파이프를 열 수 없습니다.".to_string()));
            }
        };
        let prod_err_pipe = prod.stderr.take();

        let mut cons_cmd = Self::build_command(consumer, consumer_args);
        cons_cmd
            .stdin(Stdio::from(prod_stdout))
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut cons = match cons_cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                Self::kill_tree(&mut prod);
                return Err(ProcessError::Spawn(format!("{} 실행 실패: {}", consumer.display(), e)));
            }
        };
        let cons_err_pipe = cons.stderr.take();
        let max_err = opts.max_stderr_bytes;

        let p_err_handle = thread::spawn(move || read_bounded(prod_err_pipe, max_err));
        let c_err_handle = thread::spawn(move || read_bounded(cons_err_pipe, max_err));

        let start = Instant::now();
        let mut prod_status = None;
        let mut cons_status = None;

        while prod_status.is_none() || cons_status.is_none() {
            if prod_status.is_none() {
                match prod.try_wait() {
                    Ok(Some(s)) => prod_status = Some(s),
                    Ok(None) => {}
                    Err(e) => {
                        Self::kill_tree(&mut prod);
                        Self::kill_tree(&mut cons);
                        return Err(ProcessError::Io(format!("producer 대기 실패: {}", e)));
                    }
                }
            }
            if cons_status.is_none() {
                match cons.try_wait() {
                    Ok(Some(s)) => cons_status = Some(s),
                    Ok(None) => {}
                    Err(e) => {
                        Self::kill_tree(&mut prod);
                        Self::kill_tree(&mut cons);
                        return Err(ProcessError::Io(format!("consumer 대기 실패: {}", e)));
                    }
                }
            }
            if prod_status.is_none() || cons_status.is_none() {
                if start.elapsed() >= opts.timeout {
                    Self::kill_tree(&mut prod);
                    Self::kill_tree(&mut cons);
                    let _ = p_err_handle.join();
                    let _ = c_err_handle.join();
                    return Err(ProcessError::Timeout(opts.timeout));
                }
                thread::sleep(Duration::from_millis(15));
            }
        }

        let (producer_stderr, _) = p_err_handle.join().unwrap_or_default();
        let (consumer_stderr, _) = c_err_handle.join().unwrap_or_default();

        Ok(PipeOutput {
            producer_exit: prod_status.and_then(|s| s.code()).unwrap_or(-1),
            consumer_exit: cons_status.and_then(|s| s.code()).unwrap_or(-1),
            producer_stderr,
            consumer_stderr,
        })
    }
}

/// 스트림을 상한 바이트까지만 저장하고 남은 데이터는 버려 파이프 막힘을 막는다.
fn read_bounded<R: Read>(pipe: Option<R>, limit: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = pipe else {
        return (Vec::new(), false);
    };
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < limit {
                    let take = (limit - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (buf, truncated)
}

/// 오류/진단 문자열에서 서명 URL 파라미터, 쿠키, 임시 직링크 토큰을 마스킹한다.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    // 민감 쿼리 파라미터 값을 [REDACTED]로 치환한다.
    for key in ["signature=", "sig=", "token=", "lsig=", "expire=", "key=", "pot="] {
        out = redact_query_param(&out, key);
    }
    // Cookie / Authorization 헤더 라인 값을 마스킹한다.
    let mut lines = Vec::new();
    for line in out.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("cookie:") {
            lines.push("Cookie: [REDACTED]".to_string());
        } else if lower.contains("authorization:") {
            lines.push("Authorization: [REDACTED]".to_string());
        } else {
            lines.push(line.to_string());
        }
    }
    if out.ends_with('\n') {
        let mut joined = lines.join("\n");
        joined.push('\n');
        joined
    } else {
        lines.join("\n")
    }
}

/// 특정 쿼리 키(`sig=` 등) 뒤의 값을 구분자(`&`, 공백, 따옴표 등) 전까지 가린다.
fn redact_query_param(text: &str, key: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let lower = text.to_ascii_lowercase();
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find(key) {
        let pos = cursor + rel;
        let before_ok = pos == 0
            || matches!(
                text.as_bytes()[pos - 1],
                b'?' | b'&' | b' ' | b'\t' | b'"' | b'\'' | b';'
            );
        if !before_ok {
            result.push_str(&text[cursor..pos + key.len()]);
            cursor = pos + key.len();
            continue;
        }
        result.push_str(&text[cursor..pos + key.len()]);
        result.push_str("[REDACTED]");
        let value_start = pos + key.len();
        let mut end = value_start;
        for (idx, ch) in text[value_start..].char_indices() {
            if matches!(ch, '&' | ' ' | '\t' | '\r' | '\n' | '"' | '\'' | ')' | ']' | '>') {
                end = value_start + idx;
                break;
            }
            end = value_start + idx + ch.len_utf8();
        }
        cursor = end;
    }
    result.push_str(&text[cursor..]);
    result
}

/// stderr 바이트를 UTF-8 문자열(손실 허용)로 변환하고 비밀값을 마스킹한다.
pub fn sanitized_stderr(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    redact_secrets(s.trim())
}

/// `RuntimeConfig`와 `CommandExecutor`를 결합한 깊은 외부 도구 실행기.
/// 도구 경로 해석, 타임아웃 적용, `ProcessError → StageError` 변환, 비정상 종료 stderr 마스킹을 한 곳에서 보장한다.
pub struct ToolRunner<'a> {
    cfg: &'a RuntimeConfig,
    exec: &'a dyn CommandExecutor,
}

impl<'a> ToolRunner<'a> {
    /// 설정과 실행기에서 `ToolRunner`를 생성한다.
    pub fn new(cfg: &'a RuntimeConfig, exec: &'a dyn CommandExecutor) -> Self {
        Self { cfg, exec }
    }

    /// 기본 타임아웃으로 도구를 실행하고 비정상 종료 시 마스킹된 `StageError`를 반환한다.
    pub fn run_tool(
        &self,
        tool: ToolKind,
        args: &[String],
        stage: &str,
        err_code: &str,
        fallback_label: &str,
    ) -> Result<CommandOutput, StageError> {
        let opts = ExecOptions::new(self.cfg.timeout);
        self.run_tool_with(tool, args, &opts, stage, |code, msg| {
            let text = if msg.is_empty() {
                format!("{} (exit {})", fallback_label, code)
            } else {
                msg.to_string()
            };
            (err_code.to_string(), text)
        })
    }

    /// 커스텀 `ExecOptions`와 오류 분류기를 받아 도구를 실행한다.
    pub fn run_tool_with<F>(
        &self,
        tool: ToolKind,
        args: &[String],
        opts: &ExecOptions,
        stage: &str,
        classify_err: F,
    ) -> Result<CommandOutput, StageError>
    where
        F: FnOnce(i32, &str) -> (String, String),
    {
        let bin = self.cfg.resolve_tool(tool, stage)?;
        let out = self
            .exec
            .run(&bin, args, opts)
            .map_err(|e| StageError::new(stage, e.code(), e.message()))?;
        if out.exit_code != 0 {
            let msg = sanitized_stderr(&out.stderr);
            let (code, final_msg) = classify_err(out.exit_code, &msg);
            return Err(StageError::new(stage, code, final_msg));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_secrets_hides_signed_params_and_headers() {
        let raw = "ERR https://rr1.googlevideo.com/v?signature=ABC123&sig=DEF&token=GHI\nCookie: secret=1\n";
        let masked = redact_secrets(raw);
        assert!(!masked.contains("ABC123"));
        assert!(!masked.contains("DEF"));
        assert!(!masked.contains("GHI"));
        assert!(!masked.contains("secret=1"));
        assert!(masked.contains("[REDACTED]"));
    }
}
