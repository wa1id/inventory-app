//! Authorization routes: permissions, presets, the people console, spaces
//! and their members.
//!
//! **Owner: authz workstream.** Mounted under `/api/v1`; this area owns the
//! path prefixes `/people`, `/permissions`, `/presets`, `/spaces`. The
//! logic lives in `thuis_kernel::authz`; these handlers only translate HTTP.
//!
//! | Route | Who |
//! |---|---|
//! | `GET /permissions` | admin |
//! | `GET /presets`, `GET/PUT /presets/{id}` | admin |
//! | `/people/...` (list, add, edit, deactivate, reactivate, admin flag, grants, effective permissions) | admin |
//! | `GET /spaces`, `GET /spaces/{id}` | anyone signed in (what they can see) |
//! | `POST /spaces` | admin |
//! | `PATCH`, `DELETE /spaces/{id}` | the space's owners, admin |
//! | `POST /spaces/{id}/restore`, `/purge` | admin |
//! | `/spaces/{id}/members...` | the space's owners, admin |
//! | `POST /spaces/{id}/leave` | its members |
//!
//! Agent credentials get 403 everywhere here (`Auth`). A space the caller
//! cannot see is a 404, one they see but may not manage a 403.

use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use serde::Deserialize;
use thuis_kernel::authz::members::{self, Member, MemberChange, NewMember};
use thuis_kernel::authz::people::{self, EffectivePermissions, NewPerson, Person, PersonChange};
use thuis_kernel::authz::presets::{self, Preset, PresetUpdate};
use thuis_kernel::authz::spaces::{self, NewSpace, Space, SpaceChange};
use thuis_kernel::authz::{RegisteredPermission, sync};
use thuis_kernel::{Page, PageQuery, SpaceScope};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{IfMatch, Json, Path, Query, etag};
use crate::openapi::tags;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// This area's routes (relative to `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(permissions_list))
        .routes(routes!(presets_list))
        .routes(routes!(presets_get, presets_update))
        .routes(routes!(people_list, people_create))
        .routes(routes!(people_get, people_update))
        .routes(routes!(people_deactivate))
        .routes(routes!(people_reactivate))
        .routes(routes!(people_admin_grant, people_admin_revoke))
        .routes(routes!(people_permissions_get))
        .routes(routes!(people_permissions_grant, people_permissions_revoke))
        .routes(routes!(spaces_list, spaces_create))
        .routes(routes!(spaces_get, spaces_update, spaces_delete))
        .routes(routes!(spaces_restore))
        .routes(routes!(spaces_purge))
        .routes(routes!(space_members_list, space_members_add))
        .routes(routes!(space_members_update, space_members_remove))
        .routes(routes!(spaces_leave))
}

/// `200` with the row's version as `ETag`.
fn tagged<T: serde::Serialize>(version: i32, body: T) -> impl IntoResponse {
    ([(header::ETAG, etag(version))], Json(body))
}

/// `201` with the row's version as `ETag`.
fn created<T: serde::Serialize>(version: i32, body: T) -> impl IntoResponse {
    (
        StatusCode::CREATED,
        [(header::ETAG, etag(version))],
        Json(body),
    )
}

// ---------------------------------------------------------------------------
// Permissions and presets
// ---------------------------------------------------------------------------

/// Every registered permission (the console's switches). Admin only.
#[utoipa::path(get, path = "/permissions", tag = tags::AUTHZ,
    operation_id = "authz_permissions_list",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Registered permissions, by key", body = Vec<RegisteredPermission>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn permissions_list(
    Auth(actor): Auth,
    Db(db): Db,
) -> ApiResult<Json<Vec<RegisteredPermission>>> {
    Ok(Json(sync::registered(&db, &actor).await?))
}

/// Every preset. Admin only.
#[utoipa::path(get, path = "/presets", tag = tags::AUTHZ,
    operation_id = "authz_presets_list",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Presets, by name", body = Vec<Preset>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn presets_list(Auth(actor): Auth, Db(db): Db) -> ApiResult<Json<Vec<Preset>>> {
    Ok(Json(presets::list(&db, &actor).await?))
}

/// One preset, with its version as `ETag`. Admin only.
#[utoipa::path(get, path = "/presets/{id}", tag = tags::AUTHZ,
    operation_id = "authz_presets_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Preset id")),
    responses(
        (status = 200, description = "The preset", body = Preset,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such preset", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn presets_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let preset = presets::get(&db, &actor, id).await?;
    Ok(tagged(preset.version, preset))
}

/// Replaces a preset's name, description and permission keys. Keys of
/// modules that are not registered are kept and ignored until they are.
/// Takes effect on each holder's next request. Admin only.
#[utoipa::path(put, path = "/presets/{id}", tag = tags::AUTHZ,
    operation_id = "authz_presets_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Preset id"),
        ("If-Match" = String, Header, description = "The version you edited, like \"3\""),
    ),
    request_body = PresetUpdate,
    responses(
        (status = 200, description = "The changed preset", body = Preset,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such preset", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Another preset has this name", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad name or permission key", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn presets_update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(change): Json<PresetUpdate>,
) -> ApiResult<impl IntoResponse> {
    let preset = presets::update(&db, &actor, id, version, &change).await?;
    Ok(tagged(preset.version, preset))
}

// ---------------------------------------------------------------------------
// People
// ---------------------------------------------------------------------------

/// The household's people (not the system identity), by id. Admin only.
#[utoipa::path(get, path = "/people", tag = tags::AUTHZ,
    operation_id = "authz_people_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(PageQuery),
    responses(
        (status = 200, description = "One page of people", body = Page<Person>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad paging parameters", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<Person>>> {
    Ok(Json(people::list(&db, &actor, &page).await?))
}

/// Adds a person with their personal space and, optionally, a preset. They
/// sign in later with an invite. Admin only.
#[utoipa::path(post, path = "/people", tag = tags::AUTHZ,
    operation_id = "authz_people_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = NewPerson,
    responses(
        (status = 201, description = "The new person", body = Person,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad name, locale or preset", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_create(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Json(new): Json<NewPerson>,
) -> ApiResult<impl IntoResponse> {
    let person = people::create(&state.db().system(), &actor, &new).await?;
    Ok(created(person.version, person))
}

/// One person, with their version as `ETag`. Admin only.
#[utoipa::path(get, path = "/people/{id}", tag = tags::AUTHZ,
    operation_id = "authz_people_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "The person", body = Person,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let person = people::get(&db, &actor, id).await?;
    Ok(tagged(person.version, person))
}

/// Changes a person's name, language or preset; absent fields stay. A
/// preset change takes effect on their next request. Admin only.
#[utoipa::path(patch, path = "/people/{id}", tag = tags::AUTHZ,
    operation_id = "authz_people_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "User id"),
        ("If-Match" = String, Header, description = "The version you edited, like \"3\""),
    ),
    request_body = PersonChange,
    responses(
        (status = 200, description = "The changed person", body = Person,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad name, locale or preset", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(change): Json<PersonChange>,
) -> ApiResult<impl IntoResponse> {
    let person = people::update(&db, &actor, id, version, &change).await?;
    Ok(tagged(person.version, person))
}

/// Deactivates a person: they cannot sign in, every session they have is
/// signed out now, and their open invites stop working. Their memberships
/// stay for a later reactivation. Not
/// yourself, never the last admin. Admin only.
#[utoipa::path(post, path = "/people/{id}/deactivate", tag = tags::AUTHZ,
    operation_id = "authz_people_deactivate",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "The person, deactivated", body = Person),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Yourself, or the last admin", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_deactivate(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Person>> {
    Ok(Json(people::deactivate(&db, &actor, id).await?))
}

/// Lets a deactivated person sign in again (with a new sign-in: their old
/// sessions stay signed out). Admin only.
#[utoipa::path(post, path = "/people/{id}/reactivate", tag = tags::AUTHZ,
    operation_id = "authz_people_reactivate",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "The person, active", body = Person),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_reactivate(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Person>> {
    Ok(Json(people::reactivate(&db, &actor, id).await?))
}

/// Makes a person a household admin. Admin only.
#[utoipa::path(put, path = "/people/{id}/admin", tag = tags::AUTHZ,
    operation_id = "authz_people_admin_grant",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "The person, now admin", body = Person),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_admin_grant(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Person>> {
    Ok(Json(people::set_admin(&db, &actor, id, true).await?))
}

/// Takes admin away from a person; never from the last active admin. Admin
/// only.
#[utoipa::path(delete, path = "/people/{id}/admin", tag = tags::AUTHZ,
    operation_id = "authz_people_admin_revoke",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "The person, no longer admin", body = Person),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The last admin", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_admin_revoke(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Person>> {
    Ok(Json(people::set_admin(&db, &actor, id, false).await?))
}

/// What a person may do: preset, extra grants, inactive keys and the
/// effective set. Admin only.
#[utoipa::path(get, path = "/people/{id}/permissions", tag = tags::AUTHZ,
    operation_id = "authz_people_permissions_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "User id")),
    responses(
        (status = 200, description = "Their permissions", body = EffectivePermissions),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_permissions_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<EffectivePermissions>> {
    Ok(Json(people::effective_permissions(&db, &actor, id).await?))
}

/// Grants an extra permission on top of the preset (idempotent). Admin
/// only.
#[utoipa::path(put, path = "/people/{id}/permissions/{key}", tag = tags::AUTHZ,
    operation_id = "authz_people_permissions_grant",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "User id"),
        ("key" = String, Path, description = "Permission key, like returns.print"),
    ),
    responses(
        (status = 200, description = "Their permissions", body = EffectivePermissions),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Unknown or retired permission", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_permissions_grant(
    Auth(actor): Auth,
    Db(db): Db,
    Path((id, key)): Path<(Uuid, String)>,
) -> ApiResult<Json<EffectivePermissions>> {
    Ok(Json(people::grant(&db, &actor, id, &key).await?))
}

/// Revokes an extra permission (idempotent; the preset's stay). Admin only.
#[utoipa::path(delete, path = "/people/{id}/permissions/{key}", tag = tags::AUTHZ,
    operation_id = "authz_people_permissions_revoke",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "User id"),
        ("key" = String, Path, description = "Permission key, like returns.print"),
    ),
    responses(
        (status = 200, description = "Their permissions", body = EffectivePermissions),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn people_permissions_revoke(
    Auth(actor): Auth,
    Db(db): Db,
    Path((id, key)): Path<(Uuid, String)>,
) -> ApiResult<Json<EffectivePermissions>> {
    Ok(Json(people::revoke(&db, &actor, id, &key).await?))
}

// ---------------------------------------------------------------------------
// Spaces
// ---------------------------------------------------------------------------

/// `GET /spaces` parameters.
// `utoipa::IntoParams` spelled out: with it imported, the `params(..)`
// expansion trips `unused_qualifications`.
#[derive(Debug, Clone, Copy, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SpaceListQuery {
    /// `mine`, `shared` or `all`; absent = your personal space and the
    /// shared ones. `all` is everything you can see (the admin: every
    /// person's space too).
    pub scope: Option<SpaceScope>,
    /// Admin only: include deleted spaces (to restore them).
    #[serde(default)]
    pub include_deleted: bool,
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// Return spaces after this id (the previous page's `next_after`).
    pub after: Option<Uuid>,
}

/// The spaces you can see, with your role in each, by id.
#[utoipa::path(get, path = "/spaces", tag = tags::AUTHZ,
    operation_id = "authz_spaces_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceListQuery),
    responses(
        (status = 200, description = "One page of spaces", body = Page<Space>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "An agent credential, or include_deleted without being the admin", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad scope or paging parameters", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(q): Query<SpaceListQuery>,
) -> ApiResult<Json<Page<Space>>> {
    let page = PageQuery {
        limit: q.limit,
        after: q.after,
    };
    Ok(Json(
        spaces::list(&db, &actor, q.scope, q.include_deleted, &page).await?,
    ))
}

/// Creates a shared space; you become its first owner. Admin only.
#[utoipa::path(post, path = "/spaces", tag = tags::AUTHZ,
    operation_id = "authz_spaces_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = NewSpace,
    responses(
        (status = 201, description = "The new space", body = Space,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad name", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(new): Json<NewSpace>,
) -> ApiResult<impl IntoResponse> {
    let space = spaces::create(&db, &actor, &new).await?;
    Ok(created(space.version, space))
}

/// One space you can see, with its version as `ETag`.
#[utoipa::path(get, path = "/spaces/{id}", tag = tags::AUTHZ,
    operation_id = "authz_spaces_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    responses(
        (status = 200, description = "The space", body = Space,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space, or not yours to see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let space = spaces::get(&db, &actor, id).await?;
    Ok(tagged(space.version, space))
}

/// Renames a space: its owners and the admin.
#[utoipa::path(patch, path = "/spaces/{id}", tag = tags::AUTHZ,
    operation_id = "authz_spaces_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Space id"),
        ("If-Match" = String, Header, description = "The version you edited, like \"3\""),
    ),
    request_body = SpaceChange,
    responses(
        (status = 200, description = "The renamed space", body = Space,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space, or not yours to see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The space is deleted", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad name", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(change): Json<SpaceChange>,
) -> ApiResult<impl IntoResponse> {
    let space = spaces::rename(&db, &actor, id, version, &change).await?;
    Ok(tagged(space.version, space))
}

/// Deletes a shared space (the admin can restore it): its owners and the
/// admin. Personal spaces cannot be deleted.
#[utoipa::path(delete, path = "/spaces/{id}", tag = tags::AUTHZ,
    operation_id = "authz_spaces_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Space id"),
        ("If-Match" = String, Header, description = "The version you saw, like \"3\""),
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space, or not yours to see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "A personal space, or already deleted", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    spaces::delete(&db, &actor, id, version).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Brings back a deleted space with everything in it. Admin only.
#[utoipa::path(post, path = "/spaces/{id}/restore", tag = tags::AUTHZ,
    operation_id = "authz_spaces_restore",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    responses(
        (status = 200, description = "The space", body = Space,
         headers(("ETag" = String, description = "Row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_restore(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let space = spaces::restore(&db, &actor, id).await?;
    Ok(tagged(space.version, space))
}

/// Removes a deleted shared space for good, with everything in it. Admin
/// only.
#[utoipa::path(post, path = "/spaces/{id}/purge", tag = tags::AUTHZ,
    operation_id = "authz_spaces_purge",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    responses(
        (status = 204, description = "Removed for good"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "A personal space, or not deleted first", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_purge(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    spaces::purge(&db, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Members
// ---------------------------------------------------------------------------

/// Who is in a space, owners first (expired memberships included and
/// marked): its owners and the admin.
#[utoipa::path(get, path = "/spaces/{id}/members", tag = tags::AUTHZ,
    operation_id = "authz_space_members_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    responses(
        (status = 200, description = "The members", body = Vec<Member>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space, or not yours to see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_members_list(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Vec<Member>>> {
    Ok(Json(
        members::list(&db, &state.db().system(), &actor, id).await?,
    ))
}

/// Adds a person to a shared space with a role and an optional end date:
/// its owners and the admin.
#[utoipa::path(post, path = "/spaces/{id}/members", tag = tags::AUTHZ,
    operation_id = "authz_space_members_add",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    request_body = NewMember,
    responses(
        (status = 201, description = "The new member", body = Member,
         headers(("ETag" = String, description = "Membership version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space or person", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Already a member, a personal space, or a deleted space", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad role or an end date in the past", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_members_add(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    Json(new): Json<NewMember>,
) -> ApiResult<impl IntoResponse> {
    let member = members::add(&db, &state.db().system(), &actor, id, &new).await?;
    Ok(created(member.version, member))
}

/// Changes a member's role or end date: its owners and the admin. A space
/// keeps at least one owner without an end date.
#[utoipa::path(patch, path = "/spaces/{id}/members/{user_id}", tag = tags::AUTHZ,
    operation_id = "authz_space_members_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Space id"),
        ("user_id" = Uuid, Path, description = "The member"),
        ("If-Match" = String, Header, description = "The membership version you edited, like \"3\""),
    ),
    request_body = MemberChange,
    responses(
        (status = 200, description = "The changed membership", body = Member,
         headers(("ETag" = String, description = "Membership version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space or member", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The last owner, a personal space, or a deleted space", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad role or an end date in the past", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_members_update(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path((id, user_id)): Path<(Uuid, Uuid)>,
    IfMatch(version): IfMatch,
    Json(change): Json<MemberChange>,
) -> ApiResult<impl IntoResponse> {
    let member = members::update(
        &db,
        &state.db().system(),
        &actor,
        id,
        user_id,
        version,
        &change,
    )
    .await?;
    Ok(tagged(member.version, member))
}

/// Removes someone from a space: its owners and the admin. A space keeps at
/// least one owner without an end date.
#[utoipa::path(delete, path = "/spaces/{id}/members/{user_id}", tag = tags::AUTHZ,
    operation_id = "authz_space_members_remove",
    security(("bearer" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Space id"),
        ("user_id" = Uuid, Path, description = "The member"),
    ),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an owner, or an agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space or member", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The last owner, a personal space, or a deleted space", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn space_members_remove(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path((id, user_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<StatusCode> {
    members::remove(&db, &state.db().system(), &actor, id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Leaves a shared space. The last owner without an end date makes someone
/// else owner first.
#[utoipa::path(post, path = "/spaces/{id}/leave", tag = tags::AUTHZ,
    operation_id = "authz_spaces_leave",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Space id")),
    responses(
        (status = 204, description = "Left"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space, or not yours to see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The last owner, your personal space, or not a member", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn spaces_leave(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    members::leave(&db, &state.db().system(), &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
