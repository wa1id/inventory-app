//! `thuis-render-worker`: the render worker as its own executable, for this
//! crate's tests (production runs the same code as `thuis render-worker`).
//!
//! ```text
//! thuis-render-worker [--test-hang | --test-crash | --test-alloc] --library <path> --memory-limit-bytes <n>
//! ```
//!
//! The `--test-*` flags stand in for a broken worker in the tests: one that
//! never answers, one that dies, and one that tries to use more memory than
//! its limit; `--test-sandbox` checks the sandbox (exit 0 when files and
//! TCP are out of reach, 4 when the kernel has no Landlock). They are never
//! passed in production.

use std::process::ExitCode;

use thuis_render::worker::{self, WorkerArgs};

fn main() -> ExitCode {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let misbehave = args
        .first()
        .and_then(|a| a.to_str())
        .filter(|a| a.starts_with("--test-"))
        .map(str::to_owned);
    if misbehave.is_some() {
        args.remove(0);
    }
    let Ok(parsed) = WorkerArgs::parse(args) else {
        return ExitCode::from(2);
    };
    match misbehave.as_deref() {
        Some("--test-hang") => loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        },
        Some("--test-crash") => std::process::abort(),
        Some("--test-alloc") => {
            // More than the limit: the allocation fails and the process aborts.
            if worker::limit_resources(parsed.memory_limit_bytes).is_err() {
                return ExitCode::from(3);
            }
            let limit = usize::try_from(parsed.memory_limit_bytes).unwrap_or(usize::MAX);
            let block = vec![1_u8; limit.saturating_mul(2)];
            ExitCode::from(block.iter().copied().max().unwrap_or(0))
        }
        Some("--test-sandbox") => test_sandbox(&parsed),
        Some(_) => ExitCode::from(2),
        None => worker::run(&parsed),
    }
}

/// Limits and sandbox as a real worker, then tries what it must not do.
fn test_sandbox(args: &WorkerArgs) -> ExitCode {
    if worker::limit_resources(args.memory_limit_bytes).is_err() {
        return ExitCode::from(3);
    }
    let sandboxed = worker::sandbox();
    if sandboxed == worker::Sandboxed::Not {
        return ExitCode::from(4);
    }
    let mut escaped = Vec::new();
    // The library exists and was readable a moment ago.
    if std::fs::File::open(&args.library_path).is_ok() {
        escaped.push("opened a file");
    }
    if std::fs::read_dir("/").is_ok() {
        escaped.push("listed a directory");
    }
    if sandboxed == worker::Sandboxed::Fully && std::net::TcpListener::bind("127.0.0.1:0").is_ok() {
        escaped.push("bound a TCP port");
    }
    if escaped.is_empty() {
        ExitCode::SUCCESS
    } else {
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            format!("sandbox escaped: {}\n", escaped.join(", ")).as_bytes(),
        );
        ExitCode::FAILURE
    }
}
