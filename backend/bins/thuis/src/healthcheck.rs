//! `thuis healthcheck`: the container's `HEALTHCHECK`.
//!
//! The runtime image has no shell and no curl, so the binary probes the
//! server it runs next to: `GET /readyz` (or `/healthz` with `--live`) over
//! plain HTTP on loopback, at the port in `THUIS_BIND`. It exits 0 when the
//! server answers 200 and 1 otherwise, within a few seconds.
//!
//! `/readyz` is the default, so "healthy" in Docker and the TrueNAS app list
//! means what people care about: the API answers, the database answers and
//! no migration is pending. Use `--live` where only "the process is up"
//! matters.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::ExitCode;
use std::time::Duration;

use thuis_kernel::config::{ConfigError, Env, Source};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::CliError;

/// The whole probe (connect, request, status line) must finish within this.
/// Docker's own `--timeout` is longer, so a hung server is reported by us
/// with a reason instead of being killed silently.
const TIMEOUT: Duration = Duration::from_secs(4);

/// The status line is all we read; anything longer is not our server.
const MAX_HEAD: usize = 1024;

/// `thuis healthcheck [--live]`.
pub async fn run(live: bool) -> Result<ExitCode, CliError> {
    let addr = probe_addr(Env.get("THUIS_BIND").as_deref())?;
    let path = if live { "/healthz" } else { "/readyz" };
    match tokio::time::timeout(TIMEOUT, probe(addr, path)).await {
        Ok(Ok(200)) => {
            println!("ok: {path} answered 200");
            Ok(ExitCode::SUCCESS)
        }
        Ok(Ok(status)) => {
            eprintln!("unhealthy: {path} answered {status}");
            Ok(ExitCode::FAILURE)
        }
        Ok(Err(err)) => {
            eprintln!("unhealthy: http://{addr}{path}: {err}");
            Ok(ExitCode::FAILURE)
        }
        Err(_) => {
            eprintln!(
                "unhealthy: http://{addr}{path} did not answer within {}s",
                TIMEOUT.as_secs()
            );
            Ok(ExitCode::FAILURE)
        }
    }
}

/// Where to connect: `THUIS_BIND` (default `127.0.0.1:8080`, as `serve`),
/// with an unspecified address (`0.0.0.0`, `::`) replaced by loopback.
fn probe_addr(bind: Option<&str>) -> Result<SocketAddr, ConfigError> {
    let mut addr = match bind {
        None => SocketAddr::from((Ipv4Addr::LOCALHOST, 8080)),
        Some(raw) => raw.trim().parse().map_err(|_| ConfigError::Invalid {
            var: "THUIS_BIND",
            reason: format!("{raw:?} is not an address like 0.0.0.0:8080"),
        })?,
    };
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        });
    }
    Ok(addr)
}

/// Sends one `GET` and returns the HTTP status code.
async fn probe(addr: SocketAddr, path: &str) -> io::Result<u16> {
    let mut stream = TcpStream::connect(addr).await?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nUser-Agent: thuis-healthcheck\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;

    let mut head = Vec::with_capacity(256);
    let mut chunk = [0_u8; 256];
    while !contains_line_end(&head) && head.len() < MAX_HEAD {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        // `read` never returns more than the buffer holds.
        head.extend_from_slice(&chunk[..n]);
    }
    status_code(&head).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the answer is not an HTTP response",
        )
    })
}

fn contains_line_end(bytes: &[u8]) -> bool {
    bytes.windows(2).any(|w| w == b"\r\n")
}

/// The status code of an HTTP/1.x status line (`HTTP/1.1 200 OK\r\n`).
fn status_code(head: &[u8]) -> Option<u16> {
    let end = head.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&head[..end]).ok()?;
    let mut parts = line.splitn(3, ' ');
    if !parts.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let code = parts.next()?;
    if code.len() != 3 {
        return None;
    }
    code.parse().ok()
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn probes_loopback_when_bound_to_every_address() {
        assert_eq!(probe_addr(None).unwrap(), "127.0.0.1:8080".parse().unwrap());
        assert_eq!(
            probe_addr(Some("0.0.0.0:8080")).unwrap(),
            "127.0.0.1:8080".parse().unwrap()
        );
        assert_eq!(
            probe_addr(Some("[::]:9000")).unwrap(),
            "[::1]:9000".parse().unwrap()
        );
        assert_eq!(
            probe_addr(Some(" 10.0.0.5:8080 ")).unwrap(),
            "10.0.0.5:8080".parse().unwrap()
        );
        assert!(matches!(
            probe_addr(Some("8080")),
            Err(ConfigError::Invalid {
                var: "THUIS_BIND",
                ..
            })
        ));
    }

    #[test]
    fn reads_the_status_code() {
        assert_eq!(status_code(b"HTTP/1.1 200 OK\r\n"), Some(200));
        assert_eq!(
            status_code(b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 2\r\n"),
            Some(503)
        );
        assert_eq!(status_code(b"HTTP/1.0 204\r\n"), Some(204));
        assert_eq!(status_code(b"HTTP/1.1 200 OK"), None, "no line end");
        assert_eq!(status_code(b"SSH-2.0-OpenSSH\r\n"), None);
        assert_eq!(status_code(b"HTTP/1.1 2000 OK\r\n"), None);
        assert_eq!(status_code(b""), None);
    }

    /// A one-shot server that answers the first request with `answer`.
    async fn serve_once(answer: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let n = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..n]).into_owned();
            assert!(request.starts_with("GET /readyz HTTP/1.1\r\n"), "{request}");
            socket.write_all(answer).await.unwrap();
        });
        addr
    }

    #[tokio::test]
    async fn answers_with_the_servers_status() {
        let ok = serve_once(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{}").await;
        assert_eq!(probe(ok, "/readyz").await.unwrap(), 200);

        let not_ready = serve_once(b"HTTP/1.1 503 Service Unavailable\r\n\r\n").await;
        assert_eq!(probe(not_ready, "/readyz").await.unwrap(), 503);

        let garbage = serve_once(b"hello").await;
        assert_eq!(
            probe(garbage, "/readyz").await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn a_closed_port_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert!(probe(addr, "/readyz").await.is_err());
    }
}
