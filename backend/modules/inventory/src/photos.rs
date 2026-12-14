//! Photos of items. The bytes are kernel files (`core.files`), downloaded
//! with `GET /api/v1/files/{file_id}/content`. `/items/{id}/photos`,
//! `/photos`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::files::{self, FileRecord, FileStore, NewFile, StagedBlob, name};
use thuis_kernel::{Error, Result};
use uuid::Uuid;

use crate::items;
use crate::model::{InventoryPhoto, InventoryPhotoList, InventoryPhotoUpdate};
use crate::request_keys::{self, IdempotencyKey, Operation};
use crate::rows;
use crate::support::{
    self, WRITE, check_version, declared_length, entity, found, require_live, require_read,
    require_write, with_etag,
};

/// Largest full picture.
pub const MAX_PHOTO_BYTES: u64 = 10 * 1024 * 1024;
/// Largest thumbnail.
pub const MAX_THUMB_BYTES: u64 = 1024 * 1024;
/// Most live photos on one item.
pub const MAX_PER_ITEM: i64 = 20;

/// A photo the person can see, live or deleted (404 otherwise).
pub async fn get_photo(conn: &mut ScopedTx, id: Uuid) -> Result<InventoryPhoto> {
    found(rows::photo(conn, id).await?, "photo")
}

/// The app's file store with a lower size limit.
pub fn store_with_limit(store: &FileStore, limit: u64) -> FileStore {
    FileStore::new(store.root().to_path_buf(), store.max_bytes().min(limit))
}

/// Stages an upload and checks that it is a picture (415 otherwise).
async fn stage_image(store: &FileStore, headers: &HeaderMap, body: Body) -> Result<StagedBlob> {
    let staged = store
        .stage(body.into_data_stream(), declared_length(headers))
        .await?;
    if !staged.file_type().is_image() {
        return Err(Error::UnsupportedMediaType(
            "send a JPEG, PNG, WebP or HEIC picture".into(),
        ));
    }
    Ok(staged)
}

fn file_name(headers: &HeaderMap) -> Result<Option<String>> {
    headers
        .get(name::FILENAME_HEADER)
        .map(|v| {
            v.to_str()
                .map_err(|_| Error::invalid("X-File-Name must be percent-encoded"))
                .and_then(name::decode_header)
        })
        .transpose()
}

fn event_payload(photo: &InventoryPhoto) -> serde_json::Value {
    json!({"id": photo.id, "version": photo.version, "item_id": photo.item_id})
}

/// Inserts a photo row for a stored file (position: after the others).
pub async fn insert_row(
    conn: &mut ScopedTx,
    space_id: Uuid,
    item_id: Uuid,
    file: &FileRecord,
    thumb: Option<&FileRecord>,
) -> Result<Uuid> {
    let id = sqlx::query_scalar!(
        "INSERT INTO inventory.item_photos \
                (space_id, item_id, file_id, thumb_file_id, position, width, height, byte_size) \
         VALUES ($1, $2, $3, $4, \
                 (SELECT coalesce(max(position) + 1, 0) FROM inventory.item_photos \
                   WHERE space_id = $1 AND item_id = $2 AND deleted_at IS NULL), \
                 $5, $6, $7) \
         RETURNING id",
        space_id,
        item_id,
        file.id,
        thumb.map(|t| t.id),
        file.width,
        file.height,
        file.bytes,
    )
    .fetch_one(&mut **conn)
    .await?;
    Ok(id)
}

/// The item's live photos, cover first.
#[utoipa::path(get, path = "/items/{item_id}/photos", tag = "inventory", operation_id = "photo_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id")),
    responses(
        (status = 200, description = "Cover first", body = InventoryPhotoList),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such item you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Path(item_id): Path<Uuid>,
) -> ApiResult<Json<InventoryPhotoList>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let item = items::get_detail(&mut tx, item_id).await?;
    tx.commit().await?;
    Ok(Json(InventoryPhotoList {
        photos: item.photos,
    }))
}

/// Adds a photo to an item: the picture itself is the body (JPEG, PNG,
/// WebP or HEIC, at most 10 MiB). It goes after the item's other photos.
/// With an `Idempotency-Key`, sending the same picture for the same item
/// again answers with the first answer and adds nothing.
#[utoipa::path(post, path = "/items/{item_id}/photos", tag = "inventory", operation_id = "photo_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id"),
        ("Idempotency-Key" = Option<String>, Header,
         description = "Optional: a new random value per photo (a UUID), 1-200 visible ASCII characters. \
                        The same picture for the same item with the same key again (a retry after a lost \
                        answer) answers with the first answer (status, body, ETag) and adds nothing; the \
                        key counts for 30 days, per person. It is taken only once every byte arrived: \
                        after an upload that was cut off, send the same key again."),
        ("X-File-Name" = Option<String>, Header,
         description = "The picture's name, percent-encoded UTF-8. Optional."),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The picture's bytes"),
    responses(
        (status = 201, description = "Added (or, for a known key, added by the first request)", body = InventoryPhoto,
         headers(
            ("ETag" = String, description = "The row version, for If-Match"),
            ("Idempotent-Replayed" = String, description = "`true` when the answer is the first request's under this Idempotency-Key"),
         )),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live item you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The item has 20 photos already, or the Idempotency-Key added a photo you can no longer see (`inventory.key_reused`)", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Over 10 MiB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a picture", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty, interrupted, a bad name header, a bad Idempotency-Key (`inventory.key_invalid`), or the key was used for another request (`inventory.key_reused`)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(item_id): Path<Uuid>,
    IdempotencyKey(key): IdempotencyKey,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store: Arc<FileStore> = state.services().require::<FileStore>()?;
    let store = store_with_limit(&store, MAX_PHOTO_BYTES);
    let file_name = file_name(&headers)?;
    let fingerprint = |staged: &StagedBlob| {
        request_keys::fingerprint(
            Operation::PhotoCreate,
            &[
                item_id.as_bytes(),
                file_name.as_deref().unwrap_or_default().as_bytes(),
                &[u8::from(file_name.is_some())],
                staged.hash().as_bytes(),
            ],
        )
    };

    // The same key again: compare the request, answer as the first time.
    // Before the item's checks, so a photo of an item deleted since still
    // gets its answer; the bytes are read only for the same operation.
    if let Some(key) = key.as_deref() {
        actor.require_permission(WRITE)?;
        if let Some(earlier) = request_keys::find(&db, &actor, key).await? {
            if !earlier.is(Operation::PhotoCreate) {
                return Err(request_keys::reused_for_another_request().into());
            }
            let staged = stage_image(&store, &headers, body).await?;
            let fingerprint = fingerprint(&staged);
            return Ok(
                request_keys::replay(&db, earlier, Operation::PhotoCreate, &fingerprint).await?,
            );
        }
    }

    // Check before reading a byte; not held while the body streams in.
    let mut tx = db.begin().await?;
    let item = items::get_detail(&mut tx, item_id).await?;
    require_live("item", item.deleted_at)?;
    require_write(&mut tx, &actor, item.space_id).await?;
    tx.commit().await?;

    let staged = stage_image(&store, &headers, body).await?;

    let mut tx = db.begin().await?;
    let item = items::get_detail(&mut tx, item_id).await?;
    let decision = require_write(&mut tx, &actor, item.space_id).await?;
    // The key is taken here, once every byte arrived: an upload cut off
    // leaves it free. Before the other checks, so a second request with the
    // key (which waits here for the first) answers from it rather than
    // finding the photo it made (the 20-photo limit).
    let claim = match key.as_deref() {
        Some(key) => {
            let fingerprint = fingerprint(&staged);
            let claimed = request_keys::claim(
                &mut tx,
                &actor,
                item.space_id,
                key,
                Operation::PhotoCreate,
                &fingerprint,
            )
            .await?;
            let Some(claim) = claimed else {
                tx.rollback().await?;
                return Ok(request_keys::after_lost_claim(
                    &db,
                    &actor,
                    key,
                    Operation::PhotoCreate,
                    &fingerprint,
                )
                .await?);
            };
            Some(claim)
        }
        None => None,
    };
    require_live("item", item.deleted_at)?;
    let count = live_count(&mut tx, item.space_id, item_id).await?;
    if count >= MAX_PER_ITEM {
        return Err(Error::conflict(format!(
            "An item has at most {MAX_PER_ITEM} photos. Delete one first."
        ))
        .into());
    }
    let file = files::create(
        &mut tx,
        &store,
        staged,
        NewFile {
            space_id: item.space_id,
            name: file_name.as_deref(),
            owner: Some(entity::ITEM),
        },
    )
    .await?;
    let id = insert_row(&mut tx, item.space_id, item_id, &file, None).await?;
    let photo = get_photo(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.photo.added",
        (entity::PHOTO, id),
        photo.space_id,
        json!({"item_id": item_id, "file_id": file.id}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.photo.created",
        (entity::PHOTO, id),
        photo.space_id,
        event_payload(&photo),
    )
    .await?;
    let response = match claim {
        Some(claim) => {
            let body = serde_json::to_string(&photo).map_err(|e| Error::internal(e.to_string()))?;
            request_keys::complete(&mut tx, claim, id, StatusCode::CREATED, photo.version, body)
                .await?
        }
        None => with_etag(StatusCode::CREATED, photo.version, photo),
    };
    tx.commit().await?;
    Ok(response)
}

async fn live_count(conn: &mut ScopedTx, space_id: Uuid, item_id: Uuid) -> Result<i64> {
    let n = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM inventory.item_photos
            WHERE space_id = $1 AND item_id = $2 AND deleted_at IS NULL"#,
        space_id,
        item_id
    )
    .fetch_one(&mut **conn)
    .await?;
    Ok(n)
}

/// One photo (also a deleted one).
#[utoipa::path(get, path = "/photos/{photo_id}", tag = "inventory", operation_id = "photo_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("photo_id" = Uuid, Path, description = "Photo id")),
    responses(
        (status = 200, description = "The photo", body = InventoryPhoto,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such photo you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let photo = get_photo(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, photo.version, photo))
}

/// Reorders a photo: the lowest position is the cover.
#[utoipa::path(patch, path = "/photos/{photo_id}", tag = "inventory", operation_id = "photo_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("photo_id" = Uuid, Path, description = "Photo id"),
        ("If-Match" = String, Header, description = "The version you edited: \"3\"")),
    request_body = InventoryPhotoUpdate,
    responses(
        (status = 200, description = "Changed", body = InventoryPhoto,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live photo you can see", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryPhotoUpdate>,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let current = get_photo(&mut tx, id).await?;
    require_live("photo", current.deleted_at)?;
    require_write(&mut tx, &actor, current.space_id).await?;
    check_version("photo", current.version, version)?;
    sqlx::query_scalar!(
        "UPDATE inventory.item_photos SET position = $3 \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        body.position
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| support::changed("photo"))?;
    let photo = get_photo(&mut tx, id).await?;
    support::event(
        &mut tx,
        "inventory.photo.updated",
        (entity::PHOTO, id),
        photo.space_id,
        event_payload(&photo),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, photo.version, photo))
}

/// Deletes a photo (soft: it comes back when its item is restored).
#[utoipa::path(delete, path = "/photos/{photo_id}", tag = "inventory", operation_id = "photo_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("photo_id" = Uuid, Path, description = "Photo id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live photo you can see", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let current = get_photo(&mut tx, id).await?;
    require_live("photo", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("photo", current.version, version)?;
    let new_version = sqlx::query_scalar!(
        "UPDATE inventory.item_photos SET deleted_at = now() \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| support::changed("photo"))?;
    support::audit(
        &mut tx,
        "inventory.photo.deleted",
        (entity::PHOTO, id),
        current.space_id,
        json!({"item_id": current.item_id}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.photo.deleted",
        (entity::PHOTO, id),
        current.space_id,
        json!({"id": id, "version": new_version, "item_id": current.item_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Locks a live photo row for a content change; returns its space, file and
/// thumbnail.
async fn lock_live(conn: &mut ScopedTx, id: Uuid) -> Result<(Uuid, Option<Uuid>, Option<Uuid>)> {
    let row = sqlx::query!(
        "SELECT space_id, file_id, thumb_file_id FROM inventory.item_photos \
          WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        id
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| Error::not_found("photo"))?;
    Ok((row.space_id, row.file_id, row.thumb_file_id))
}

/// Sets the picture of a photo that has none yet (imports). Sending the
/// same picture again changes nothing; a different one is refused (a new
/// picture is a new photo).
#[utoipa::path(put, path = "/photos/{photo_id}/content", tag = "inventory", operation_id = "photo_content_put",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("photo_id" = Uuid, Path, description = "Photo id"),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The picture's bytes (JPEG, PNG, WebP or HEIC, at most 10 MiB)"),
    responses(
        (status = 200, description = "Stored, or it was already this picture", body = InventoryPhoto,
         headers(("ETag" = String, description = "The row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live photo you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "This photo already has another picture", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Over 10 MiB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a picture", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty or interrupted", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn content_put(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store: Arc<FileStore> = state.services().require::<FileStore>()?;
    let store = store_with_limit(&store, MAX_PHOTO_BYTES);
    let mut tx = db.begin().await?;
    let current = get_photo(&mut tx, id).await?;
    require_live("photo", current.deleted_at)?;
    require_write(&mut tx, &actor, current.space_id).await?;
    tx.commit().await?;

    let staged = stage_image(&store, &headers, body).await?;

    let mut tx = db.begin().await?;
    let (space_id, file_id, _) = lock_live(&mut tx, id).await?;
    require_write(&mut tx, &actor, space_id).await?;
    match file_id {
        Some(existing) => {
            let file = files::get(&mut tx, existing).await?;
            if file.hash()? != *staged.hash() {
                return Err(Error::conflict("This photo already has a picture.").into());
            }
        }
        None => {
            let file = files::create(
                &mut tx,
                &store,
                staged,
                NewFile {
                    space_id,
                    name: None,
                    owner: Some(entity::ITEM),
                },
            )
            .await?;
            sqlx::query!(
                "UPDATE inventory.item_photos \
                    SET file_id = $2, width = coalesce($3, width), \
                        height = coalesce($4, height), byte_size = $5 \
                  WHERE id = $1",
                id,
                file.id,
                file.width,
                file.height,
                file.bytes,
            )
            .execute(&mut *tx)
            .await?;
            let photo = get_photo(&mut tx, id).await?;
            support::event(
                &mut tx,
                "inventory.photo.updated",
                (entity::PHOTO, id),
                space_id,
                event_payload(&photo),
            )
            .await?;
        }
    }
    let photo = get_photo(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, photo.version, photo))
}

/// Sets a photo's thumbnail (320 px, made by the app; at most 1 MiB). It
/// replaces an earlier one; the same picture again changes nothing.
#[utoipa::path(put, path = "/photos/{photo_id}/thumbnail", tag = "inventory", operation_id = "photo_thumbnail_put",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("photo_id" = Uuid, Path, description = "Photo id"),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The thumbnail's bytes (JPEG, PNG, WebP or HEIC, at most 1 MiB)"),
    responses(
        (status = 200, description = "Stored", body = InventoryPhoto,
         headers(("ETag" = String, description = "The row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live photo you can see", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Over 1 MiB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a picture", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty or interrupted", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn thumbnail_put(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store: Arc<FileStore> = state.services().require::<FileStore>()?;
    let store = store_with_limit(&store, MAX_THUMB_BYTES);
    let mut tx = db.begin().await?;
    let current = get_photo(&mut tx, id).await?;
    require_live("photo", current.deleted_at)?;
    require_write(&mut tx, &actor, current.space_id).await?;
    tx.commit().await?;

    let staged = stage_image(&store, &headers, body).await?;

    let mut tx = db.begin().await?;
    let (space_id, _, old_thumb) = lock_live(&mut tx, id).await?;
    require_write(&mut tx, &actor, space_id).await?;
    let unchanged = match old_thumb {
        Some(old) => match files::get(&mut tx, old).await {
            Ok(file) => file.hash()? == *staged.hash(),
            Err(Error::NotFound(_)) => false,
            Err(e) => return Err(e.into()),
        },
        None => false,
    };
    if !unchanged {
        set_thumbnail(&mut tx, &actor, &store, id, space_id, old_thumb, staged).await?;
        let photo = get_photo(&mut tx, id).await?;
        support::event(
            &mut tx,
            "inventory.photo.updated",
            (entity::PHOTO, id),
            space_id,
            event_payload(&photo),
        )
        .await?;
    }
    let photo = get_photo(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, photo.version, photo))
}

/// Stores `staged` as the photo's thumbnail; the old thumbnail's file row
/// is soft-deleted.
async fn set_thumbnail(
    tx: &mut ScopedTx,
    actor: &thuis_kernel::Actor,
    store: &FileStore,
    id: Uuid,
    space_id: Uuid,
    old_thumb: Option<Uuid>,
    staged: StagedBlob,
) -> Result<()> {
    let file = files::create(
        tx,
        store,
        staged,
        NewFile {
            space_id,
            name: None,
            owner: Some(entity::ITEM),
        },
    )
    .await?;
    sqlx::query!(
        "UPDATE inventory.item_photos SET thumb_file_id = $2 WHERE id = $1",
        id,
        file.id
    )
    .execute(&mut **tx)
    .await?;
    if let Some(old) = old_thumb {
        match files::get(tx, old).await {
            Ok(old_file) => files::delete(tx, actor, old, old_file.version).await?,
            Err(Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
