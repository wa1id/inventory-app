//! Returns: parcels going back to shops, from the label file to the money
//! coming back (docs/contracts/returns.md).
//!
//! * **Cases** ([`cases`]): one return parcel, its status and the person's
//!   actions on it; every transition is checked in Rust ([`rules`]) and
//!   recorded in the case's timeline with who did it.
//! * **Labels** ([`labels`]): a PDF or picture imported into the kernel's
//!   file store, its frame (crop) and the exact 1-bit picture that prints,
//!   all through the [`thuis_render::Renderer`] trait.
//! * **Printing** ([`print`]): through the kernel's printing API, with an
//!   `Idempotency-Key` and a question before printing the same label again
//!   within ten minutes; the `print_status` subscription follows the job.
//! * **Templates** and **shops** ([`templates`], [`shops`]), **money
//!   waiting** ([`summary`]) and the 09:00 **reminders** ([`reminders`]).
//!
//! Every operation is a public function over a `ScopedDb` and an `Actor`,
//! so the console pages ([`console`], under `/admin/returns`) call the same
//! code the HTTP handlers do.

pub mod cases;
pub mod console;
pub mod errors;
pub mod labels;
pub mod model;
pub mod print;
pub mod reminders;
pub mod rules;
pub mod shops;
mod store;
pub mod summary;
pub mod templates;

use std::sync::Arc;

use axum::Extension;
use thuis_api::AppState;
use thuis_kernel::events::Subscription;
use thuis_kernel::jobs::JobSpec;
use thuis_kernel::printing;
use thuis_kernel::{
    ClientEntry, ConsolePages, ManifestContext, Module, ModuleMigrations, Permission,
};
use thuis_render::Renderer;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub use labels::SharedRenderer;
pub use store::{CASE, LABEL, PRINT, RECEIPT, SHOP, TEMPLATE};

/// See returns.
pub const READ: &str = "returns.read";
/// Add and update returns.
pub const WRITE: &str = "returns.write";
/// Print return labels (with `printing.print`).
pub const PRINT_PERMISSION: &str = "returns.print";

/// The module's permissions.
pub const PERMISSIONS: &[Permission] = &[
    Permission::new(READ, "See returns"),
    Permission::new(WRITE, "Add and update returns"),
    Permission::new(PRINT_PERMISSION, "Print return labels"),
];

/// Reserved migration versions.
pub const MIGRATION_RANGE: std::ops::RangeInclusive<i64> = 4000..=4999;

/// The name of the subscription to `printing.job_updated`.
pub const PRINT_STATUS: &str = "print_status";

/// Schemas that only query parameters use (`GET /cases?status=&sort=`).
/// utoipa writes a `$ref` for them but collects schemas from bodies only,
/// so the module publishes them here; `thuis openapi` refuses a document
/// with a reference that points at nothing
/// (`thuis_api::openapi::unresolved_references`).
#[derive(OpenApi)]
#[openapi(components(schemas(model::ReturnsCaseFilter, model::ReturnsCaseSort)))]
struct QuerySchemas;

/// The returns module (key `returns`).
#[derive(Debug, Clone)]
pub struct ReturnsModule {
    renderer: SharedRenderer,
}

impl ReturnsModule {
    /// The module with the renderer its labels go through
    /// (`PdfiumRenderer` in production, `FakeRenderer` in tests).
    pub fn new(renderer: Arc<dyn Renderer>) -> Self {
        Self { renderer }
    }

    /// The renderer.
    pub fn renderer(&self) -> &SharedRenderer {
        &self.renderer
    }
}

/// The module's migrations (for test plans and the catalog test).
pub fn migrations() -> ModuleMigrations {
    ModuleMigrations {
        range: MIGRATION_RANGE,
        migrator: sqlx::migrate!("./migrations"),
    }
}

impl Module<AppState> for ReturnsModule {
    fn key(&self) -> &'static str {
        "returns"
    }

    fn permissions(&self) -> &'static [Permission] {
        PERMISSIONS
    }

    fn migrations(&self) -> Option<ModuleMigrations> {
        Some(migrations())
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::with_openapi(QuerySchemas::openapi())
            .routes(routes!(cases::case_list, cases::case_create))
            .routes(routes!(labels::case_import))
            .routes(routes!(
                cases::case_get,
                cases::case_update,
                cases::case_delete
            ))
            .routes(routes!(cases::case_restore))
            .routes(routes!(cases::case_drop_off))
            .routes(routes!(cases::case_refund))
            .routes(routes!(cases::case_dispute))
            .routes(routes!(cases::case_cancel))
            .routes(routes!(cases::case_reopen))
            .routes(routes!(cases::case_receipt_set, cases::case_receipt_delete))
            .routes(routes!(cases::case_timeline))
            .routes(routes!(print::case_print))
            .routes(routes!(print::print_list))
            .routes(routes!(print::print_find))
            .routes(routes!(labels::label_create))
            .routes(routes!(labels::label_get))
            .routes(routes!(labels::label_crop_set))
            .routes(routes!(labels::label_page_preview))
            .routes(routes!(labels::label_page_suggestion))
            .routes(routes!(labels::label_preview_get))
            .routes(routes!(
                templates::template_list,
                templates::template_create
            ))
            .routes(routes!(
                templates::template_update,
                templates::template_delete
            ))
            .routes(routes!(shops::shop_list, shops::shop_create))
            .routes(routes!(shops::shop_update, shops::shop_delete))
            .routes(routes!(summary::summary_get))
            .layer(Extension(self.renderer.clone()))
    }

    fn console(&self) -> Option<ConsolePages<AppState>> {
        Some(console::pages(self.renderer.clone()))
    }

    fn jobs(&self) -> Vec<JobSpec> {
        vec![JobSpec::new(reminders::JOB, reminders::job).schedule(reminders::SCHEDULE)]
    }

    fn subscriptions(&self) -> Vec<Subscription> {
        vec![Subscription::new(printing::JOB_UPDATED, print::on_job_updated).named(PRINT_STATUS)]
    }

    fn manifest(&self, cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: if cx.locale == "nl" {
                "Retouren"
            } else {
                "Returns"
            }
            .into(),
            icon: "shippingbox.and.arrow.backward".into(),
            order: 20,
            home_card: true,
        }
    }
}
