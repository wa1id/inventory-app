//! QR labels: `inventory://c/<token>`, as today. `/qr`, and
//! `/containers/{id}/qr`.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{Json, Path};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Actor, Error, Result};
use uuid::Uuid;

use crate::codes;
use crate::containers;
use crate::model::{
    InventoryContainerKind, InventoryQrBind, InventoryQrBinding, InventoryQrResolve, InventoryScan,
    InventoryScanOutcome,
};
use crate::rows;
use crate::support::{self, entity, require_live, require_read, require_write};

async fn binding(tx: &mut ScopedTx, id: Uuid) -> Result<InventoryQrBinding> {
    let row = sqlx::query!(
        "SELECT id, space_id, token, container_id, created_at, updated_at, deleted_at, version \
           FROM inventory.qr_bindings WHERE id = $1",
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(InventoryQrBinding {
        id: row.id,
        space_id: row.space_id,
        payload: codes::qr_payload(&row.token),
        token: row.token,
        container_id: row.container_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
        deleted_at: row.deleted_at,
        version: row.version,
    })
}

/// Soft-deletes `ids` (live bindings) with their audit rows and events.
async fn unbind_all(
    tx: &mut ScopedTx,
    space_id: Uuid,
    rows: &[(Uuid, Uuid)],
    decision: &Decision,
) -> Result<()> {
    for (id, container_id) in rows {
        sqlx::query!(
            "UPDATE inventory.qr_bindings SET deleted_at = now() \
              WHERE id = $1 AND deleted_at IS NULL",
            id
        )
        .execute(&mut **tx)
        .await?;
        support::audit(
            tx,
            "inventory.qr.unbound",
            (entity::QR, *id),
            space_id,
            json!({"container_id": container_id}),
            decision,
        )
        .await?;
        support::event(
            tx,
            "inventory.qr.unbound",
            (entity::QR, *id),
            space_id,
            json!({"id": id, "container_id": container_id}),
        )
        .await?;
    }
    Ok(())
}

/// Binds `token` to the live container `container_id`, replacing the live
/// binding of the token and of the container in its space.
async fn bind(
    tx: &mut ScopedTx,
    actor: &Actor,
    container_id: Uuid,
    token: &str,
) -> Result<InventoryQrBinding> {
    let container = containers::get_detail(tx, container_id).await?;
    require_live("container", container.deleted_at)?;
    let decision = require_write(tx, actor, container.space_id).await?;
    if container.kind == InventoryContainerKind::DropZone {
        return Err(Error::conflict("The drop zone cannot get a QR label."));
    }
    if let Some(qr) = &container.qr
        && qr.token == token
    {
        return Ok(qr.clone());
    }
    let old: Vec<(Uuid, Uuid)> = sqlx::query!(
        "SELECT id, container_id FROM inventory.qr_bindings \
          WHERE space_id = $1 AND deleted_at IS NULL AND (token = $2 OR container_id = $3) \
          FOR UPDATE",
        container.space_id,
        token,
        container_id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.id, r.container_id))
    .collect();
    unbind_all(tx, container.space_id, &old, &decision).await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO inventory.qr_bindings (space_id, token, container_id) \
         VALUES ($1, $2, $3) RETURNING id",
        container.space_id,
        token,
        container_id
    )
    .fetch_one(&mut **tx)
    .await?;
    support::audit(
        tx,
        "inventory.qr.bound",
        (entity::QR, id),
        container.space_id,
        json!({"container_id": container_id, "replaced": old.len()}),
        &decision,
    )
    .await?;
    support::event(
        tx,
        "inventory.qr.bound",
        (entity::QR, id),
        container.space_id,
        json!({"id": id, "container_id": container_id}),
    )
    .await?;
    binding(tx, id).await
}

/// What a scanned code is: the container it is linked to (in spaces you
/// can see; the oldest link wins), a label of ours linked to nothing you
/// can see, or not an inventory label.
#[utoipa::path(post, path = "/qr/resolve", tag = "inventory", operation_id = "qr_resolve",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryQrResolve,
    responses(
        (status = 200, description = "What it is", body = InventoryScan),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn resolve(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<InventoryQrResolve>,
) -> ApiResult<Json<InventoryScan>> {
    require_read(&actor)?;
    let Some(token) = codes::parse_qr_payload(&body.payload) else {
        return Ok(Json(InventoryScan {
            outcome: InventoryScanOutcome::Invalid,
            token: None,
            container: None,
            also_bound_in: Vec::new(),
        }));
    };
    let mut tx = db.begin().await?;
    let bound = sqlx::query!(
        "SELECT space_id, container_id FROM inventory.qr_bindings \
          WHERE token = $1 AND deleted_at IS NULL ORDER BY created_at, id",
        token
    )
    .fetch_all(&mut *tx)
    .await?;
    let scan = match bound.first() {
        None => InventoryScan {
            outcome: InventoryScanOutcome::Unknown,
            token: Some(token),
            container: None,
            also_bound_in: Vec::new(),
        },
        Some(winner) => {
            let container = rows::container(&mut tx, winner.container_id).await?;
            let mut also: Vec<Uuid> = Vec::new();
            for b in &bound[1..] {
                if b.space_id != winner.space_id && !also.contains(&b.space_id) {
                    also.push(b.space_id);
                }
            }
            InventoryScan {
                outcome: if container.is_some() {
                    InventoryScanOutcome::Bound
                } else {
                    InventoryScanOutcome::Unknown
                },
                token: Some(token),
                container,
                also_bound_in: also,
            }
        }
    };
    tx.commit().await?;
    Ok(Json(scan))
}

/// Links a scanned label to a container (replacing the label's earlier
/// link and the container's earlier label in that space).
#[utoipa::path(post, path = "/qr/bindings", tag = "inventory", operation_id = "qr_bind",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryQrBind,
    responses(
        (status = 201, description = "Linked", body = InventoryQrBinding),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot get a QR label", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not an inventory label", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn bind_scanned(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<InventoryQrBind>,
) -> ApiResult<Response> {
    let token = codes::parse_qr_payload(&body.payload)
        .ok_or_else(|| Error::invalid("this is not an inventory label"))?;
    let mut tx = db.begin().await?;
    let made = bind(&mut tx, &actor, body.container_id, &token).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

/// A new label for a container: a new random token, linked (it replaces
/// the container's earlier label). `payload` is what the QR code holds.
#[utoipa::path(post, path = "/containers/{container_id}/qr", tag = "inventory", operation_id = "container_qr_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id")),
    responses(
        (status = 201, description = "Linked", body = InventoryQrBinding),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot get a QR label", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn container_qr_create(
    Auth(actor): Auth,
    Db(db): Db,
    Path(container_id): Path<Uuid>,
) -> ApiResult<Response> {
    let token = codes::new_qr_token()?;
    let mut tx = db.begin().await?;
    let made = bind(&mut tx, &actor, container_id, &token).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

/// Removes a container's label link.
#[utoipa::path(delete, path = "/containers/{container_id}/qr", tag = "inventory", operation_id = "container_qr_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id")),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such container you can see, or it has no label", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn container_qr_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(container_id): Path<Uuid>,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let container = containers::get_detail(&mut tx, container_id).await?;
    let decision = require_write(&mut tx, &actor, container.space_id).await?;
    let Some(qr) = container.qr else {
        return Err(Error::not_found("QR label").into());
    };
    unbind_all(
        &mut tx,
        container.space_id,
        &[(qr.id, container_id)],
        &decision,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
