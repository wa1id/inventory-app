//! Printing: labels on the Zebra GK420d, through a small agent on the
//! computer it is plugged into.
//!
//! **Owner: printing workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! The printer is USB-only, on the admin's computer, behind the CUPS raw
//! queue `ZTC-GK420d`. The NAS cannot reach it, so the print agent
//! (`bins/thuis-print-agent`) keeps one outbound SSE connection to Thuis,
//! claims each job, sends its ZPL to `lp -d <queue> -o raw`, and reports the
//! result. When that computer is off nothing prints, and a job nobody claims
//! within two minutes expires, so nothing prints by surprise later.
//!
//! * [`zpl`]: 1-bit bitmaps to ZPL (`^GFA`), the test label, payload checks.
//! * [`raster`]: PNG/JPEG to an exact 812 × 1218 1-bit label.
//! * [`jobs`]: people's side, as a [`ScopedDb`](crate::db::ScopedDb):
//!   [`submit`], [`get`], [`cancel`], [`status`]; for the admin console
//!   [`recent`] (newest jobs with names) and [`connections`] (printers and
//!   their print computers).
//! * [`agent`]: the agent's side, as `SystemDb`: heartbeat (registers the
//!   printer), pending jobs, atomic claim, result.
//! * Housekeeping: expired jobs become final (event plus notification), old
//!   labels are cleared.
//!
//! Job states: `queued` → `sent` (agent claim, only before `expires_at`) →
//! `printed` | `failed`; `queued` → `cancelled` (a person) | `expired`
//! (unclaimed for two minutes; reads show it at once, the sweep makes it
//! final). Each change writes a `printing.job_updated` event (contract 2).
//!
//! For other areas and modules (Inventory QR stickers, Returns labels):
//!
//! ```ignore
//! let hub = state.services().require::<thuis_kernel::printing::Hub>()?;
//! let submitted = thuis_kernel::printing::submit(&db, &actor, &hub, state.clock().now(),
//!     PrintRequest { space_id, printer_id: None, source: Source::Image(png),
//!                    copies: 1, idempotency_key }).await?;
//! ```
//!
//! Permission: `printing.print` ([`PERMISSIONS`]), plus editor in the
//! job's space. The agent's credential holds `printing.agent` (an
//! [`AGENT_SCOPES`](crate::AGENT_SCOPES) entry) and is never a person.

pub mod agent;
mod housekeeping;
pub mod jobs;
pub mod raster;
mod record;
pub mod zpl;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub use housekeeping::{SWEEP_INTERVAL, Swept, sweep};
pub use jobs::{
    JobStatus, ONLINE_WINDOW_SECONDS, PrintJob, PrintRequest, PrinterConnection, PrinterInfo,
    PrinterState, PrinterStatus, QueueState, RecentJob, Source, SourceType, Submitted, cancel,
    connections, get, recent, status, submit,
};
pub use record::JOB_UPDATED;

use crate::boot::Boot;
use crate::error::Result;
use crate::permission::Permission;

/// Print labels (people and the modules acting for them).
pub const PRINT: &str = "printing.print";
/// The print agent's scope: receive, claim and report jobs. Agent sessions
/// only ([`AGENT_SCOPES`](crate::AGENT_SCOPES)).
pub const AGENT: &str = "printing.agent";

/// Permissions this kernel area checks (synced into `core.permissions` by
/// the authz area; contract 8). `printing.agent` is an agent scope, synced
/// with `AGENT_SCOPES`.
pub const PERMISSIONS: &[Permission] = &[Permission::new(
    PRINT,
    "Print labels on the household's label printer",
)];

/// In-process wake-ups for open agent streams, registered as a service at
/// start-up (`state.services().require::<Hub>()`).
///
/// [`submit`] calls [`Hub::job_queued`] after its commit; streams also poll
/// every few seconds, so a job queued another way (or by another process) is
/// still delivered.
#[derive(Debug)]
pub struct Hub {
    queued: watch::Sender<u64>,
    shutdown: CancellationToken,
}

impl Hub {
    /// A hub whose streams end when `shutdown` fires.
    pub fn new(shutdown: CancellationToken) -> Self {
        Self {
            queued: watch::Sender::new(0),
            shutdown,
        }
    }

    /// Wakes every open agent stream to look for new jobs.
    pub fn job_queued(&self) {
        self.queued.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// For a stream: changes whenever a job is queued.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.queued.subscribe()
    }

    /// Fires at shutdown; streams end then.
    pub fn shutdown(&self) -> CancellationToken {
        self.shutdown.clone()
    }
}

/// Start-up hook (see [`boot::start`](crate::boot::start)): registers the
/// [`Hub`] and spawns the housekeeping sweep.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let cancel = boot.tasks.cancellation();
    boot.services.insert(Hub::new(cancel.clone()));
    boot.tasks.spawn(
        "printing.housekeeping",
        housekeeping::run(boot.db.system(), cancel),
    );
    Ok(())
}
