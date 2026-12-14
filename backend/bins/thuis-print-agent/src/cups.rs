//! Printing through CUPS: `lp -d <queue> -o raw` with the label on stdin,
//! and `lpstat -l -p <queue>` for the queue state. Fixed argument lists, no
//! shell.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::Config;

/// How long `lp` may take to accept a label.
const LP_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `lpstat` may take.
const LPSTAT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest error or detail text kept.
const MAX_DETAIL: usize = 300;

/// What `lpstat` says about the queue (the server's `queue_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueState {
    /// Accepting and waiting.
    Idle,
    /// Printing now.
    Printing,
    /// Stopped in CUPS (`cupsenable` starts it again).
    Disabled,
    /// CUPS cannot reach the printer (off or unplugged).
    Offline,
    /// No such queue on this computer.
    NotFound,
    /// `lpstat` failed or said something unexpected.
    Unknown,
}

impl QueueState {
    /// Why a label cannot print now, or `None` when it may be sent (also
    /// when `lpstat` said nothing useful: `lp` then has the last word).
    ///
    /// The admin console recognises these words and shows its own sentence
    /// instead (`api/src/console/printing.rs`, `print_error_words`): change
    /// both together.
    pub fn refusal(self) -> Option<&'static str> {
        match self {
            Self::Idle | Self::Printing | Self::Unknown => None,
            Self::Offline => Some("the printer is off or not connected"),
            Self::Disabled => Some("the printer is stopped in CUPS (cupsenable starts it again)"),
            Self::NotFound => Some("the printer queue does not exist on this computer"),
        }
    }
}

/// The label printer's CUPS queue.
#[derive(Debug, Clone)]
pub struct Cups {
    lp: PathBuf,
    lpstat: PathBuf,
    queue: String,
}

impl Cups {
    /// The queue and programs from the config.
    pub fn new(config: &Config) -> Self {
        Self {
            lp: config.lp_command.clone(),
            lpstat: config.lpstat_command.clone(),
            queue: config.queue.clone(),
        }
    }

    /// Sends `zpl` to the queue raw. `Ok` once CUPS has accepted it; the
    /// error is what `lp` said. With `cancel_after`, CUPS cancels the job
    /// if it has not printed by then (`job-cancel-after`), so a label never
    /// comes out long after it was asked for: by default CUPS keeps trying
    /// a printer that is off for hours.
    pub async fn print(
        &self,
        zpl: &str,
        title: &str,
        cancel_after: Option<Duration>,
    ) -> Result<(), String> {
        let mut args = vec![
            "-d".to_owned(),
            self.queue.clone(),
            "-o".to_owned(),
            "raw".to_owned(),
        ];
        if let Some(after) = cancel_after {
            args.push("-o".to_owned());
            args.push(format!("job-cancel-after={}", after.as_secs().max(1)));
        }
        args.push("-t".to_owned());
        args.push(title.to_owned());
        let mut child = Command::new(&self.lp)
            .args(&args)
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.lp.display()))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "lp has no input".to_owned())?;
        let feed = async move {
            let written = stdin.write_all(zpl.as_bytes()).await;
            drop(stdin);
            written
        };
        let run = async { tokio::join!(feed, child.wait_with_output()) };
        let (written, output) = tokio::time::timeout(LP_TIMEOUT, run)
            .await
            .map_err(|_| format!("lp did not finish within {} seconds", LP_TIMEOUT.as_secs()))?;
        let output = output.map_err(|e| format!("lp failed: {e}"))?;
        if output.status.success() {
            written.map_err(|e| format!("could not hand the label to lp: {e}"))?;
            Ok(())
        } else {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.trim();
            Err(clip(if said.is_empty() {
                format!("lp failed ({})", output.status)
            } else {
                said.to_owned()
            }))
        }
    }

    /// The queue state and a line of detail for the console.
    pub async fn state(&self) -> (QueueState, Option<String>) {
        let output = Command::new(&self.lpstat)
            .args(["-l", "-p", &self.queue])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(LPSTAT_TIMEOUT, output).await {
            Ok(Ok(out)) => parse_lpstat(
                out.status.success(),
                &String::from_utf8_lossy(&out.stdout),
                &String::from_utf8_lossy(&out.stderr),
            ),
            Ok(Err(e)) => (
                QueueState::Unknown,
                Some(clip(format!("cannot run {}: {e}", self.lpstat.display()))),
            ),
            Err(_) => (
                QueueState::Unknown,
                Some("lpstat did not answer".to_owned()),
            ),
        }
    }
}

/// Reads `lpstat -l -p <queue>` (in the C locale):
///
/// ```text
/// printer ZTC-GK420d is idle.  enabled since Sun 13 Dec 2026 10:00:00
///         Waiting for printer to become available.
///         Alerts: offline-report
/// ```
pub fn parse_lpstat(success: bool, stdout: &str, stderr: &str) -> (QueueState, Option<String>) {
    if !success {
        let said = stderr.lines().next().unwrap_or("").trim();
        let state = if said.contains("Invalid destination")
            || said.contains("does not exist")
            || said.contains("Unknown destination")
        {
            QueueState::NotFound
        } else {
            QueueState::Unknown
        };
        let detail = (!said.is_empty()).then(|| clip(said.to_owned()));
        return (state, detail);
    }
    let Some(first) = stdout.lines().find(|l| l.starts_with("printer ")) else {
        return (
            QueueState::NotFound,
            Some("lpstat listed no printer".to_owned()),
        );
    };
    let mut state = if first.contains("disabled") {
        QueueState::Disabled
    } else if first.contains("now printing") {
        QueueState::Printing
    } else if first.contains("is idle") {
        QueueState::Idle
    } else {
        QueueState::Unknown
    };
    let alerts = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("Alerts:"))
        .map(str::trim)
        .filter(|a| !a.is_empty() && *a != "none");
    let waiting = stdout.contains("Waiting for printer to become available");
    if state != QueueState::Disabled && (waiting || alerts.is_some_and(|a| a.contains("offline"))) {
        state = QueueState::Offline;
    }
    let detail = match alerts {
        Some(alerts) => format!("{} (alerts: {alerts})", first.trim()),
        None => first.trim().to_owned(),
    };
    (state, Some(clip(detail)))
}

fn clip(mut text: String) -> String {
    if text.chars().count() > MAX_DETAIL {
        text = text.chars().take(MAX_DETAIL - 1).collect();
        text.push('…');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lpstat_output_becomes_a_queue_state() {
        let idle =
            "printer ZTC-GK420d is idle.  enabled since Sun 13 Dec 2026 10:00:00\n\tAlerts: none\n";
        assert_eq!(parse_lpstat(true, idle, "").0, QueueState::Idle);
        assert_eq!(
            parse_lpstat(true, idle, "").1.as_deref(),
            Some("printer ZTC-GK420d is idle.  enabled since Sun 13 Dec 2026 10:00:00")
        );
        let busy = "printer ZTC-GK420d now printing ZTC-GK420d-12.  enabled since x\n";
        assert_eq!(parse_lpstat(true, busy, "").0, QueueState::Printing);
        let off = "printer ZTC-GK420d is idle.  enabled since x\n\tWaiting for printer to become available.\n\tAlerts: offline-report\n";
        let (state, detail) = parse_lpstat(true, off, "");
        assert_eq!(state, QueueState::Offline);
        assert!(detail.unwrap().contains("alerts: offline-report"));
        let stopped =
            "printer ZTC-GK420d disabled since x -\n\tPaused\n\tAlerts: paused offline-report\n";
        assert_eq!(parse_lpstat(true, stopped, "").0, QueueState::Disabled);
        let missing = "lpstat: Invalid destination name in list \"Nope\".\n";
        assert_eq!(
            parse_lpstat(false, "", missing),
            (
                QueueState::NotFound,
                Some("lpstat: Invalid destination name in list \"Nope\".".to_owned())
            )
        );
        assert_eq!(
            parse_lpstat(false, "", "lpstat: Bad file descriptor\n").0,
            QueueState::Unknown
        );
        assert_eq!(parse_lpstat(true, "", "").0, QueueState::NotFound);
        assert_eq!(
            parse_lpstat(true, "printer X is weird\n", "").0,
            QueueState::Unknown
        );
    }

    #[test]
    fn long_details_are_clipped() {
        let long = "x".repeat(1000);
        assert_eq!(clip(long).chars().count(), MAX_DETAIL);
    }
}
