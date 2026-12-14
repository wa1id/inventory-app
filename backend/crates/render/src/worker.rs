//! The child side of [`crate::PdfiumRenderer`] (render.md, "The worker
//! process").
//!
//! `bins/thuis` has a hidden subcommand, `thuis render-worker --library
//! <path> --memory-limit-bytes <n>`, that calls [`run`] before any runtime
//! or logging starts. One process answers one request:
//!
//! 1. Keeps the protocol's stdout to itself (a duplicate of fd 1) and points
//!    fd 1 at stderr, so nothing pdfium might print can corrupt a response.
//! 2. Limits itself: `RLIMIT_AS` (`--memory-limit-bytes`), no core dumps,
//!    no file writes (`RLIMIT_FSIZE` 0), [`WORKER_CPU_SECONDS`] of CPU,
//!    `SIGKILL` when the parent dies, and first in line for the OOM killer
//!    (`oom_score_adj` 1000).
//! 3. Reads one request (document bytes and what to do) from stdin. A PNG
//!    or JPEG (a preview or a label) is decoded here too
//!    ([`crate::picture`]): without pdfium, after the sandbox below.
//! 4. Loads pdfium from `--library`, then drops the right to open files,
//!    connect or bind sockets and signal other processes (Landlock, as far
//!    as the kernel supports it; a kernel or container without Landlock
//!    still has the limits above). pdfium starts after that, so it never
//!    reads system fonts: every machine renders alike (the image has none).
//! 5. Writes one response and exits 0. Typed failures (encrypted,
//!    unreadable, no such page, pdfium missing) are responses; anything
//!    else is a non-zero exit, which the parent reports as
//!    [`crate::RenderError::Internal`].
//!
//! It never writes document text or bytes to stderr.

use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use pdfium_render::prelude::Pdfium;
use rustix::process::{Resource, Rlimit};

use crate::protocol::{self, Response, WireError};

/// CPU seconds a worker may use: a backstop for a worker whose parent is
/// gone (the parent's wall-clock timeout, 20 s, normally ends it first).
pub const WORKER_CPU_SECONDS: u64 = 60;

/// The worker's flags, parsed by `bins/thuis`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerArgs {
    /// `--library`: absolute path of `libpdfium.so`.
    pub library_path: PathBuf,
    /// `--memory-limit-bytes`: the address-space limit to set first.
    pub memory_limit_bytes: u64,
}

impl WorkerArgs {
    /// Parses `--library <path> --memory-limit-bytes <n>` (either order),
    /// for binaries without their own argument parser.
    pub fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Self, String> {
        let mut library_path = None;
        let mut memory_limit_bytes = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--library") => library_path = args.next().map(PathBuf::from),
                Some("--memory-limit-bytes") => {
                    memory_limit_bytes = args
                        .next()
                        .and_then(|v| v.to_str().and_then(|v| v.parse().ok()));
                }
                _ => return Err(format!("unexpected argument {}", arg.to_string_lossy())),
            }
        }
        Ok(Self {
            library_path: library_path.ok_or("--library <path> is required")?,
            memory_limit_bytes: memory_limit_bytes.ok_or("--memory-limit-bytes <n> is required")?,
        })
    }
}

/// Runs one request on stdin/stdout. Exit code 0 when a response (success
/// or a typed error) was written; anything else means the worker failed
/// and the parent reports [`crate::RenderError::Internal`].
pub fn run(args: &WorkerArgs) -> ExitCode {
    match serve(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // stderr is read by the parent and logged; no document content.
            let _ = writeln!(io::stderr(), "render worker: {message}");
            ExitCode::FAILURE
        }
    }
}

fn serve(args: &WorkerArgs) -> Result<(), String> {
    let mut out = take_stdout().map_err(|err| format!("stdout: {err}"))?;
    limit_resources(args.memory_limit_bytes).map_err(|err| format!("limits: {err}"))?;
    let (request, document) =
        protocol::read_request(&mut io::stdin().lock()).map_err(|err| format!("request: {err}"))?;
    if crate::picture::is_image(&document) {
        let _ = sandbox();
        let (response, payload) = crate::picture::handle(&request, &document);
        drop(document);
        return protocol::write_frame(&mut out, &response, &payload)
            .map_err(|err| format!("response: {err}"));
    }
    let (response, payload) = match Pdfium::bind_to_library(&args.library_path) {
        Err(err) => (
            Response::Failed {
                error: WireError::RendererUnavailable {
                    detail: format!(
                        "libpdfium could not be loaded from {}: {err:?}",
                        args.library_path.display()
                    ),
                },
            },
            Vec::new(),
        ),
        Ok(bindings) => {
            // Best effort: on a kernel (or container) without Landlock the
            // resource limits still hold.
            let _ = sandbox();
            let pdfium = Pdfium::new(bindings);
            crate::pdf::handle(&pdfium, &request, document)
        }
    };
    protocol::write_frame(&mut out, &response, &payload).map_err(|err| format!("response: {err}"))
}

/// A private handle on the protocol's stdout; fd 1 then points at stderr.
fn take_stdout() -> io::Result<File> {
    let stdout = io::stdout();
    let protocol = rustix::io::dup(&stdout)?;
    rustix::stdio::dup2_stdout(io::stderr())?;
    Ok(File::from(protocol))
}

/// The resource limits [`run`] sets first (public for the crate's test
/// worker, which checks that the memory limit holds). On Linux the worker
/// also volunteers to be the first process the OOM killer picks (the
/// container's memory limit counts the server and its workers together).
pub fn limit_resources(memory_limit_bytes: u64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // Raising one's own score needs no privilege; best effort.
        let _ = std::fs::write("/proc/self/oom_score_adj", b"1000");
    }
    let limit = |resource, value: u64| {
        rustix::process::setrlimit(
            resource,
            Rlimit {
                current: Some(value),
                maximum: Some(value),
            },
        )
    };
    limit(Resource::As, memory_limit_bytes)?;
    limit(Resource::Core, 0)?;
    limit(Resource::Fsize, 0)?;
    limit(Resource::Cpu, WORKER_CPU_SECONDS)?;
    #[cfg(target_os = "linux")]
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL))?;
    Ok(())
}

/// How far [`sandbox`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandboxed {
    /// Every restriction asked for holds.
    Fully,
    /// Those the kernel supports hold (file access from Linux 5.13, TCP
    /// bind and connect from 6.7, abstract sockets and signals from 6.12).
    Partly,
    /// None: no Landlock in this kernel or container.
    Not,
}

/// Drops, for this process and its children for good, the right to open,
/// create or change files, to bind or connect TCP sockets, and to reach
/// abstract Unix sockets or signal processes outside it: as much of that
/// as the kernel's Landlock supports. Public for the crate's test worker.
#[cfg(target_os = "linux")]
pub fn sandbox() -> Sandboxed {
    use landlock::{
        ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetCreated, RulesetStatus,
        Scope,
    };
    let abi = ABI::V6;
    let status = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
        .and_then(|r| r.scope(Scope::from_all(abi)))
        .and_then(Ruleset::create)
        .and_then(RulesetCreated::restrict_self);
    match status.map(|s| s.ruleset) {
        Ok(RulesetStatus::FullyEnforced) => Sandboxed::Fully,
        Ok(RulesetStatus::PartiallyEnforced) => Sandboxed::Partly,
        Ok(RulesetStatus::NotEnforced) | Err(_) => Sandboxed::Not,
    }
}

/// See the Linux version: other systems have no Landlock.
#[cfg(not(target_os = "linux"))]
pub fn sandbox() -> Sandboxed {
    Sandboxed::Not
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_its_flags() {
        let args = WorkerArgs::parse(
            [
                "--library",
                "/x/libpdfium.so",
                "--memory-limit-bytes",
                "1024",
            ]
            .map(Into::into),
        )
        .unwrap();
        assert_eq!(args.library_path, PathBuf::from("/x/libpdfium.so"));
        assert_eq!(args.memory_limit_bytes, 1024);
        assert!(WorkerArgs::parse(["--library", "/x"].map(Into::into)).is_err());
        assert!(WorkerArgs::parse(["--other"].map(Into::into)).is_err());
        assert!(
            WorkerArgs::parse(["--library", "/x", "--memory-limit-bytes", "lots"].map(Into::into))
                .is_err()
        );
    }
}
