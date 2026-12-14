//! `/api/v1/settings`: the household's, a space's and your own settings.
//!
//! `PUT` sends `If-Match` with the version read (`"0"` while a key is still
//! at its default); `DELETE` puts a key back to its default.

use axum::response::{IntoResponse, Response};
use http::header;
use thuis_kernel::settings::{self, SettingValue, SettingWrite, Target};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{IfMatch, Json, Path, etag};
use crate::{ApiResult, AppState, Auth, Db, Problem};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(global_list))
        .routes(routes!(global_get, global_put, global_reset))
        .routes(routes!(space_list))
        .routes(routes!(space_get, space_put, space_reset))
        .routes(routes!(me_list))
        .routes(routes!(me_get, me_put, me_reset))
}

fn one(value: SettingValue) -> Response {
    ([(header::ETAG, etag(value.version))], Json(value)).into_response()
}

async fn list_of(db: &Db, actor: &Auth, target: Target) -> ApiResult<Json<Vec<SettingValue>>> {
    let mut tx = db.begin().await?;
    let values = settings::list(&mut tx, actor, target).await?;
    tx.commit().await?;
    Ok(Json(values))
}

async fn get_of(db: &Db, actor: &Auth, target: Target, key: &str) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let value = settings::get(&mut tx, actor, target, key).await?;
    tx.commit().await?;
    Ok(one(value))
}

async fn put_of(
    db: &Db,
    actor: &Auth,
    target: Target,
    key: &str,
    version: i32,
    body: SettingWrite,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let value = settings::put(&mut tx, actor, target, key, version, body.value).await?;
    tx.commit().await?;
    Ok(one(value))
}

async fn reset_of(
    db: &Db,
    actor: &Auth,
    target: Target,
    key: &str,
    version: i32,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let value = settings::reset(&mut tx, actor, target, key, version).await?;
    tx.commit().await?;
    Ok(one(value))
}

/// The household's settings (defaults included).
#[utoipa::path(get, path = "/settings/global", tag = "platform", operation_id = "platform_settings_global_list",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Every household setting", body = Vec<SettingValue>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn global_list(actor: Auth, db: Db) -> ApiResult<Json<Vec<SettingValue>>> {
    list_of(&db, &actor, Target::Global).await
}

/// One household setting.
#[utoipa::path(get, path = "/settings/global/{key}", tag = "platform", operation_id = "platform_settings_global_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting, like household.name")),
    responses(
        (status = 200, description = "The setting", body = SettingValue,
         headers(("ETag" = String, description = "Its version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such household setting", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn global_get(actor: Auth, db: Db, Path(key): Path<String>) -> ApiResult<Response> {
    get_of(&db, &actor, Target::Global, &key).await
}

/// Changes a household setting (the admin).
#[utoipa::path(put, path = "/settings/global/{key}", tag = "platform", operation_id = "platform_settings_global_put",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read; \"0\" for a default")),
    request_body = SettingWrite,
    responses(
        (status = 200, description = "Saved", body = SettingValue,
         headers(("ETag" = String, description = "The new version"))),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such household setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a valid value", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn global_put(
    actor: Auth,
    db: Db,
    Path(key): Path<String>,
    IfMatch(version): IfMatch,
    Json(body): Json<SettingWrite>,
) -> ApiResult<Response> {
    put_of(&db, &actor, Target::Global, &key, version, body).await
}

/// Puts a household setting back to its default (the admin).
#[utoipa::path(delete, path = "/settings/global/{key}", tag = "platform", operation_id = "platform_settings_global_reset",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read")),
    responses(
        (status = 200, description = "Back to the default", body = SettingValue),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such household setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn global_reset(
    actor: Auth,
    db: Db,
    Path(key): Path<String>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    reset_of(&db, &actor, Target::Global, &key, version).await
}

/// A space's settings (members of the space).
#[utoipa::path(get, path = "/settings/spaces/{space_id}", tag = "platform", operation_id = "platform_settings_space_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("space_id" = Uuid, Path, description = "The space")),
    responses(
        (status = 200, description = "Every setting of the space", body = Vec<SettingValue>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not a member of the space", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_list(
    actor: Auth,
    db: Db,
    Path(space_id): Path<Uuid>,
) -> ApiResult<Json<Vec<SettingValue>>> {
    list_of(&db, &actor, Target::Space(space_id)).await
}

/// One setting of a space.
#[utoipa::path(get, path = "/settings/spaces/{space_id}/{key}", tag = "platform", operation_id = "platform_settings_space_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("space_id" = Uuid, Path, description = "The space"),
        ("key" = String, Path, description = "The setting, like space.color")),
    responses(
        (status = 200, description = "The setting", body = SettingValue,
         headers(("ETag" = String, description = "Its version, for If-Match"))),
        (status = 403, description = "Not a member of the space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space setting", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_get(
    actor: Auth,
    db: Db,
    Path((space_id, key)): Path<(Uuid, String)>,
) -> ApiResult<Response> {
    get_of(&db, &actor, Target::Space(space_id), &key).await
}

/// Changes a setting of a space (its owners, the admin).
#[utoipa::path(put, path = "/settings/spaces/{space_id}/{key}", tag = "platform", operation_id = "platform_settings_space_put",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("space_id" = Uuid, Path, description = "The space"),
        ("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read; \"0\" for a default")),
    request_body = SettingWrite,
    responses(
        (status = 200, description = "Saved", body = SettingValue,
         headers(("ETag" = String, description = "The new version"))),
        (status = 403, description = "Not an owner of the space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a valid value", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_put(
    actor: Auth,
    db: Db,
    Path((space_id, key)): Path<(Uuid, String)>,
    IfMatch(version): IfMatch,
    Json(body): Json<SettingWrite>,
) -> ApiResult<Response> {
    put_of(&db, &actor, Target::Space(space_id), &key, version, body).await
}

/// Puts a setting of a space back to its default (its owners, the admin).
#[utoipa::path(delete, path = "/settings/spaces/{space_id}/{key}", tag = "platform", operation_id = "platform_settings_space_reset",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("space_id" = Uuid, Path, description = "The space"),
        ("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read")),
    responses(
        (status = 200, description = "Back to the default", body = SettingValue),
        (status = 403, description = "Not an owner of the space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_reset(
    actor: Auth,
    db: Db,
    Path((space_id, key)): Path<(Uuid, String)>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    reset_of(&db, &actor, Target::Space(space_id), &key, version).await
}

/// Your own settings.
#[utoipa::path(get, path = "/settings/me", tag = "platform", operation_id = "platform_settings_me_list",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Every personal setting", body = Vec<SettingValue>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn me_list(actor: Auth, db: Db) -> ApiResult<Json<Vec<SettingValue>>> {
    let target = Target::Person(actor.user_id());
    list_of(&db, &actor, target).await
}

/// One of your settings.
#[utoipa::path(get, path = "/settings/me/{key}", tag = "platform", operation_id = "platform_settings_me_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting, like person.home_space")),
    responses(
        (status = 200, description = "The setting", body = SettingValue,
         headers(("ETag" = String, description = "Its version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such personal setting", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn me_get(actor: Auth, db: Db, Path(key): Path<String>) -> ApiResult<Response> {
    let target = Target::Person(actor.user_id());
    get_of(&db, &actor, target, &key).await
}

/// Changes one of your settings.
#[utoipa::path(put, path = "/settings/me/{key}", tag = "platform", operation_id = "platform_settings_me_put",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read; \"0\" for a default")),
    request_body = SettingWrite,
    responses(
        (status = 200, description = "Saved", body = SettingValue,
         headers(("ETag" = String, description = "The new version"))),
        (status = 404, description = "No such personal setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a valid value", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn me_put(
    actor: Auth,
    db: Db,
    Path(key): Path<String>,
    IfMatch(version): IfMatch,
    Json(body): Json<SettingWrite>,
) -> ApiResult<Response> {
    let target = Target::Person(actor.user_id());
    put_of(&db, &actor, target, &key, version, body).await
}

/// Puts one of your settings back to its default.
#[utoipa::path(delete, path = "/settings/me/{key}", tag = "platform", operation_id = "platform_settings_me_reset",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("key" = String, Path, description = "The setting"),
        ("If-Match" = String, Header, description = "The version you read")),
    responses(
        (status = 200, description = "Back to the default", body = SettingValue),
        (status = 404, description = "No such personal setting", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn me_reset(
    actor: Auth,
    db: Db,
    Path(key): Path<String>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let target = Target::Person(actor.user_id());
    reset_of(&db, &actor, target, &key, version).await
}
