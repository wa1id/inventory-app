//! The label renderer's start-up check: `render.pdfium` on the System page
//! (`GET /api/v1/system/status`, the console's System page).
//!
//! `thuis serve` starts without pdfium (development, or an image built
//! without it): PDF labels then answer 503 "Label printing isn't set up on
//! the server.", PNG and JPEG labels and everything else work. So that the
//! admin can see why, the server runs [`PdfiumRenderer::self_check`] once
//! at start-up (a real worker reads a built-in one-page PDF) and records
//! the result: `ok` with the library path, or `failed` with the reason. No
//! alert: nothing changes after start-up without a restart.

use chrono::{DateTime, Utc};
use thuis_db::Database;
use thuis_kernel::status::{self, CheckStatus, Observation};
use thuis_render::{PdfiumRenderer, RenderError};

/// The check's name in `core.system_status`.
pub const CHECK: &str = "render.pdfium";

/// Runs the check and records it. Never fails the server: a database that
/// is not reachable yet only costs the record (logged).
pub async fn run(renderer: &PdfiumRenderer, db: &Database, now: DateTime<Utc>) {
    let observation = observe(renderer, now).await;
    match &observation.error {
        None => tracing::info!(
            library = %renderer.config().library_path.display(),
            "label renderer ready"
        ),
        Some(error) => tracing::warn!(
            %error,
            "label printing isn't set up: PDF labels answer 503 until it is"
        ),
    }
    if let Err(err) = record(db, &observation).await {
        tracing::warn!(error = %err, "could not record the label renderer check");
    }
}

/// The check's result.
pub async fn observe(renderer: &PdfiumRenderer, now: DateTime<Utc>) -> Observation {
    let library = renderer.config().library_path.display().to_string();
    let details = serde_json::json!({ "library": library });
    match renderer.self_check().await {
        Ok(()) => Observation {
            status: CheckStatus::Ok,
            error: None,
            details,
            at: now,
        },
        Err(err) => Observation {
            status: CheckStatus::Failed,
            error: Some(reason(&err)),
            details,
            at: now,
        },
    }
}

fn reason(err: &RenderError) -> String {
    match err {
        RenderError::RendererUnavailable(why) => {
            format!("PDF labels can't be printed: {why} (set THUIS_PDFIUM_LIBRARY)")
        }
        other => format!("PDF labels can't be printed: the renderer failed its check: {other}"),
    }
}

async fn record(db: &Database, observation: &Observation) -> thuis_kernel::Result<()> {
    let mut tx = db.system().begin().await?;
    status::record(&mut tx, CHECK, observation).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use thuis_render::{PdfiumConfig, WorkerCommand};

    #[tokio::test]
    async fn a_missing_library_is_a_failed_check_that_says_why() {
        let renderer = PdfiumRenderer::new(PdfiumConfig::new(
            "/nonexistent/libpdfium.so".into(),
            WorkerCommand::thuis("/nonexistent/thuis".into()),
        ));
        let now = Utc::now();
        let observation = observe(&renderer, now).await;
        assert_eq!(observation.status, CheckStatus::Failed);
        let error = observation.error.unwrap();
        assert!(error.contains("/nonexistent/libpdfium.so"), "{error}");
        assert!(error.contains("THUIS_PDFIUM_LIBRARY"), "{error}");
        assert_eq!(
            observation.details["library"],
            serde_json::json!("/nonexistent/libpdfium.so")
        );
        assert_eq!(observation.at, now);
    }
}
