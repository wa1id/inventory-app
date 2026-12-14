//! The inventory module: places, containers, items, photos, tags, QR
//! labels, search, the app's read-cache sync, and the imports of today's
//! data. Contract: `docs/contracts/inventory.md`.
//!
//! Routes live under `/api/v1/inventory`; every read needs
//! `inventory.read`, every write `inventory.write` and editor access to the
//! row's space (row-level security checks again on every row). Item and
//! photo creates take an optional `Idempotency-Key` ([`request_keys`]).

pub mod cascade;
pub mod cli;
pub mod codes;
pub mod containers;
pub mod dropzone;
pub mod import;
pub mod items;
pub mod model;
pub mod moves;
pub mod photos;
pub mod places;
pub mod qr;
pub mod request_keys;
pub mod rows;
pub mod search;
pub mod support;
pub mod sync;
pub mod tags;
pub mod text;

use axum::extract::DefaultBodyLimit;
use thuis_api::AppState;
use thuis_kernel::jobs::{JobContext, JobSpec};
use thuis_kernel::{ClientEntry, ManifestContext, Module, ModuleMigrations, Permission};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub use cli::InventoryCommand;

/// Migration versions of this module.
pub const MIGRATION_RANGE: std::ops::RangeInclusive<i64> = 3000..=3999;

/// The permissions this module declares.
pub const PERMISSIONS: &[Permission] = &[
    Permission::new(support::READ, "See the inventory"),
    Permission::new(support::WRITE, "Change the inventory"),
];

/// The inventory module (key `inventory`).
#[derive(Debug, Clone, Copy, Default)]
pub struct InventoryModule;

impl Module<AppState> for InventoryModule {
    fn key(&self) -> &'static str {
        "inventory"
    }

    fn permissions(&self) -> &'static [Permission] {
        PERMISSIONS
    }

    fn migrations(&self) -> Option<ModuleMigrations> {
        Some(ModuleMigrations {
            range: MIGRATION_RANGE,
            migrator: sqlx::migrate!("./migrations"),
        })
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        let imports = OpenApiRouter::new()
            .routes(routes!(import::create))
            .layer(DefaultBodyLimit::max(import::BODY_LIMIT));
        OpenApiRouter::new()
            .merge(imports)
            .routes(routes!(places::list, places::create))
            .routes(routes!(places::get, places::update, places::delete))
            .routes(routes!(places::restore))
            .routes(routes!(places::deletion_impact))
            .routes(routes!(places::move_place))
            .routes(routes!(containers::list, containers::create))
            .routes(routes!(
                containers::get,
                containers::update,
                containers::delete
            ))
            .routes(routes!(containers::restore))
            .routes(routes!(containers::deletion_impact))
            .routes(routes!(containers::move_container))
            .routes(routes!(qr::container_qr_create, qr::container_qr_delete))
            .routes(routes!(items::list, items::create))
            .routes(routes!(items::recent))
            .routes(routes!(items::counts))
            .routes(routes!(items::get, items::update, items::delete))
            .routes(routes!(items::restore))
            .routes(routes!(items::move_item))
            .routes(routes!(photos::list, photos::create))
            .routes(routes!(photos::get, photos::update, photos::delete))
            .routes(routes!(photos::content_put))
            .routes(routes!(photos::thumbnail_put))
            .routes(routes!(tags::list, tags::create))
            .routes(routes!(tags::update, tags::delete))
            .routes(routes!(qr::resolve))
            .routes(routes!(qr::bind_scanned))
            .routes(routes!(search::search))
            .routes(routes!(sync::sync))
    }

    fn manifest(&self, cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: if cx.locale == "nl" {
                "Inventaris"
            } else {
                "Inventory"
            }
            .into(),
            icon: "shippingbox".into(),
            order: 10,
            home_card: true,
        }
    }

    fn jobs(&self) -> Vec<JobSpec> {
        vec![
            JobSpec::new("inventory.prune_departures", prune_departures).schedule("10 4 * * *"),
            JobSpec::new(request_keys::PRUNE_JOB, request_keys::prune)
                .schedule(request_keys::PRUNE_SCHEDULE),
        ]
    }
}

/// Departures older than 30 days go: no cursor that old is continued (it
/// gets a reset).
async fn prune_departures(cx: JobContext) -> thuis_kernel::Result<()> {
    let mut tx = cx.db().begin().await?;
    let removed = sqlx::query!(
        "DELETE FROM inventory.departures WHERE created_at < now() - interval '30 days'"
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    tracing::info!(removed, "pruned inventory departures");
    Ok(())
}
