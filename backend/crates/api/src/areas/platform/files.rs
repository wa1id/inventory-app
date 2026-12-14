//! `/api/v1/files`: upload, list, metadata, rename, delete, download.
//!
//! Upload is a **raw body** (not multipart): `POST /api/v1/files?space_id=`
//! with the file's bytes as the body, its name percent-encoded (UTF-8) in
//! `X-File-Name`, and `Content-Length` when known. The type is decided from
//! the bytes; the request's `Content-Type` is ignored.

use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde::{Deserialize, Serialize};
use thuis_kernel::files::{self, FileFilter, FileRecord, FileStore, FileType, NewFile, name};
use thuis_kernel::{Error, Page, PageQuery};
use tokio_util::io::ReaderStream;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{IfMatch, Json, Path, Query, etag};
use crate::{ApiResult, AppState, Auth, Db, Problem};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upload, list))
        .routes(routes!(get_file, rename, delete))
        .routes(routes!(content))
}

/// `POST /files` query.
// `utoipa::IntoParams` stays qualified: importing it trips `unused_qualifications`
// in the code `#[utoipa::path(params(..))]` generates.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UploadQuery {
    /// The space the file belongs to (you must be able to change things there).
    pub space_id: Uuid,
}

/// `PATCH /files/{id}` body.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileRename {
    /// The new name (the extension is kept when left out).
    pub name: String,
}

fn with_etag(status: StatusCode, file: FileRecord) -> Response {
    let tag = etag(file.version);
    (status, [(header::ETAG, tag)], Json(file)).into_response()
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
}

/// Stores a file in a space. The body is the file itself; PDF, JPEG, HEIC,
/// PNG, WebP and plain text are accepted, up to the configured size (50 MB
/// by default). The same content uploaded twice is stored once.
#[utoipa::path(post, path = "/files", tag = "platform", operation_id = "platform_files_upload",
    security(("bearer" = []), ("session_cookie" = [])),
    params(UploadQuery,
        ("X-File-Name" = Option<String>, Header,
         description = "The file's name, percent-encoded UTF-8 (`Bon%20%E2%82%AC3.pdf`). Directories are dropped."),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The file's bytes"),
    responses(
        (status = 201, description = "Stored", body = FileRecord,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "You cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Too large", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not an accepted type", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty, interrupted, or a bad name header", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn upload(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let file_name = headers
        .get(name::FILENAME_HEADER)
        .map(|v| {
            v.to_str()
                .map_err(|_| Error::invalid("X-File-Name must be percent-encoded"))
                .and_then(name::decode_header)
        })
        .transpose()?;
    let declared = declared_length(&headers);

    // Check before reading a byte; a short transaction, not held while the
    // body streams in.
    let mut tx = db.begin().await?;
    let decision = files::check_upload(&mut tx, &actor, query.space_id).await?;
    tx.commit().await?;

    let staged = store.stage(body.into_data_stream(), declared).await?;

    let mut tx = db.begin().await?;
    let file = files::upload(
        &mut tx,
        &store,
        staged,
        NewFile {
            space_id: query.space_id,
            name: file_name.as_deref(),
            owner: None,
        },
        &decision,
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::CREATED, file))
}

/// Files you can see, oldest first. A file that belongs to a module (a
/// return label, an item photo) is listed only for people who hold that
/// module's read permission.
#[utoipa::path(get, path = "/files", tag = "platform", operation_id = "platform_files_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(FileFilter, PageQuery),
    responses(
        (status = 200, description = "A page of files", body = Page<FileRecord>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<FileFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<FileRecord>>> {
    let mut tx = db.begin().await?;
    let files = files::list(&mut tx, &actor, &filter, &page).await?;
    tx.commit().await?;
    Ok(Json(files))
}

/// A file's details.
#[utoipa::path(get, path = "/files/{id}", tag = "platform", operation_id = "platform_files_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "File id")),
    responses(
        (status = 200, description = "The file", body = FileRecord,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such file, or not yours to see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get_file(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let file = files::get_visible(&mut tx, &actor, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, file))
}

/// Renames a file.
#[utoipa::path(patch, path = "/files/{id}", tag = "platform", operation_id = "platform_files_rename",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "File id"),
        ("If-Match" = String, Header, description = "The version you read, like \"3\"")),
    request_body = FileRename,
    responses(
        (status = 200, description = "Renamed", body = FileRecord,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 403, description = "You cannot change things in this space, or not the module's files", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such file", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad name", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn rename(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<FileRename>,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let file = files::rename(&mut tx, &actor, id, version, &body.name).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, file))
}

/// Deletes a file. It can be restored by the admin for 30 days. A file that
/// belongs to a module needs that module's write permission too.
#[utoipa::path(delete, path = "/files/{id}", tag = "platform", operation_id = "platform_files_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "File id"),
        ("If-Match" = String, Header, description = "The version you read, like \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, description = "You cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such file", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    let mut tx = db.begin().await?;
    files::delete(&mut tx, &actor, id, version).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What a download is served as. Text gets an explicit charset.
fn content_type(file: &FileRecord) -> HeaderValue {
    let value = match FileType::from_mime(&file.mime) {
        Some(FileType::Text) => "text/plain; charset=utf-8",
        Some(t) => t.mime(),
        None => "application/octet-stream",
    };
    HeaderValue::from_static(value)
}

/// Whether `If-None-Match` already names this content.
fn not_modified(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().trim_start_matches("W/"))
        .any(|v| v == tag || v == "*")
}

/// The file's content, as a download. Served with its own type, a safe
/// name, `ETag` = its SHA-256, `X-Content-Type-Options: nosniff` and a
/// sandboxing `Content-Security-Policy`, so nothing in it can run.
#[utoipa::path(get, path = "/files/{id}/content", tag = "platform", operation_id = "platform_files_content",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "File id"),
        ("If-None-Match" = Option<String>, Header, description = "An ETag you have; 304 when it still matches")),
    responses(
        (status = 200, description = "The bytes", body = Vec<u8>, content_type = "application/octet-stream",
         headers(("ETag" = String, description = "\"<sha256>\""),
                 ("Content-Disposition" = String, description = "attachment; filename=..."))),
        (status = 304, description = "Unchanged"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such file, or not yours to see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn content(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let file = files::get_visible(&mut tx, &actor, id).await?;
    tx.commit().await?;

    let hash = file.hash()?;
    let tag = format!("\"{hash}\"");
    let tag_value =
        HeaderValue::from_str(&tag).map_err(|_| Error::internal("an ETag is not a header"))?;
    let common = [
        (header::ETAG, tag_value),
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        ),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; sandbox"),
        ),
    ];
    if not_modified(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, common).into_response());
    }

    let store = state.services().require::<FileStore>()?;
    let blob = store.open(&hash).await?;
    let disposition = HeaderValue::from_str(&name::content_disposition(&file.name))
        .map_err(|_| Error::internal("a file name did not make a header"))?;
    let length = HeaderValue::from(file.bytes);
    let body = Body::from_stream(ReaderStream::with_capacity(blob, 64 * 1024));
    Ok((
        StatusCode::OK,
        common,
        [
            (header::CONTENT_TYPE, content_type(&file)),
            (header::CONTENT_LENGTH, length),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        body,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn if_none_match_lists_and_weak_tags() {
        let mut headers = HeaderMap::new();
        assert!(!not_modified(&headers, "\"ab\""));
        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"x\", W/\"ab\""),
        );
        assert!(not_modified(&headers, "\"ab\""));
        assert!(!not_modified(&headers, "\"abc\""));
    }
}
