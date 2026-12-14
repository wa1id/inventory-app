//! Imports of today's data: from the app (`POST /imports`), from the
//! household server's SQLite and from a phone backup in R2 (`thuis admin
//! inventory ...`). All three go through [`apply`].

pub mod apply;
pub mod bundle;
pub mod pictures;
pub mod recovery;
pub mod sqlite;

pub use apply::{Options, Source, apply};
pub use bundle::{InventoryImportBundle, InventoryImportReport};

use thuis_api::extract::Json;
use thuis_api::{ApiResult, Auth, Db, Problem};

use crate::support::require_write;

/// Largest request body of `POST /imports`.
pub const BODY_LIMIT: usize = 16 * 1024 * 1024;

/// Copies what is on the phone into a space: today's dump, ids kept. Safe
/// to send again: rows already here and not older stay as they are. Photos
/// come without their pictures; send each one listed in
/// `photos_awaiting_content` with `PUT /photos/{id}/content`.
#[utoipa::path(post, path = "/imports", tag = "inventory", operation_id = "import_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryImportBundle,
    responses(
        (status = 200, description = "What the import did", body = InventoryImportReport),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Someone changed the same rows at the same moment; send it again", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Over 16 MiB", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a bundle this server reads, or over 20 000 rows", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(bundle): Json<InventoryImportBundle>,
) -> ApiResult<Json<InventoryImportReport>> {
    let mut tx = db.begin().await?;
    let decision = require_write(&mut tx, &actor, bundle.space_id).await?;
    let report = apply(
        &mut tx,
        &bundle,
        Options {
            source: Source::App,
            decision: &decision,
            created_by: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(report))
}
