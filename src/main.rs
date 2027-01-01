//! vidscout CLI 최상위 진입점.
//! 인자 파싱 → 오케스트레이터 실행 → 단일 JSON 출력 → 종료 코드 반환만 담당한다.

mod captions;
mod capture;
mod cli;
mod config;
mod http;
mod metadata;
mod prep;
mod process;
mod range;
mod search;
mod storyboard;
mod stt;
mod types;

use std::time::Instant;

use cli::CliCommand;
use config::RuntimeConfig;
use process::SystemProcessRunner;

/// CLI를 실행하고 최상위 JSON 한 건을 stdout에 출력한 뒤 계약 종료 코드를 반환한다.
fn main() {
    let start = Instant::now();
    let elapsed = || start.elapsed().as_millis();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    let outcome = match cli::parse_args(&raw_args) {
        Ok(CliCommand::Version) => {
            println!("vidscout {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(cmd) => {
            let cfg = RuntimeConfig::from_env();
            let exec = SystemProcessRunner::new();
            prep::execute_command(cmd, &cfg, &exec, elapsed)
        }
        Err((name, err)) => prep::error_outcome(&name, elapsed(), err),
    };

    println!("{}", outcome.json);
    std::process::exit(outcome.exit_code);
}
