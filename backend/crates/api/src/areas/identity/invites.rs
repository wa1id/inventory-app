//! `/api/v1/invites` (admin): make an invite (a QR code that works once,
//! for 15 minutes), list and revoke open ones, show the QR image.

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::Error;
use thuis_kernel::identity::invites::{self, InviteInfo, InviteState, Invitee, SpaceGrant};
use thuis_kernel::identity::qr;
use thuis_kernel::page::{Page, PageQuery};
use utoipa::ToSchema;
use uuid::Uuid;

use super::service;
use crate::extract::{Json, Path, Query};
use crate::openapi::tags;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// `POST /api/v1/invites`: either `user_id` (an existing person, on a new
/// or signed-out phone) or `display_name` and friends (someone new).
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateInvite {
    /// An existing person.
    pub user_id: Option<Uuid>,
    /// Someone new: their name (1-80 characters).
    pub display_name: Option<String>,
    /// Someone new: `nl` (default) or `en`.
    pub locale: Option<String>,
    /// Someone new: their permission preset.
    pub preset_id: Option<Uuid>,
    /// Someone new: the shared spaces they join.
    #[serde(default)]
    pub spaces: Vec<SpaceGrant>,
}

/// A new invite. `url` holds the secret code: show it (or the QR image)
/// to the person, nowhere else.
#[derive(Debug, Serialize, ToSchema)]
pub struct CreatedInvite {
    /// Invite id.
    pub id: Uuid,
    /// The person it is for.
    pub user_id: Uuid,
    /// It made someone new.
    pub new_person: bool,
    /// `https://<origin>/invite/<code>`: what the QR code holds.
    pub url: String,
    /// The QR image (`GET`, admin; works while the invite is open).
    pub qr_svg_url: String,
    /// When it stops working (15 minutes).
    pub expires_at: DateTime<Utc>,
}

/// Make an invite (admin). For someone new this creates the person now
/// (status `invited`, with their preset and spaces); they get in by
/// scanning the invite. For an existing person it signs in the phone that
/// scans it, and replaces their open invites.
#[utoipa::path(post, path = "/invites", tag = tags::IDENTITY,
    operation_id = "identity_invites_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = CreateInvite,
    responses(
        (status = 201, description = "Made", body = CreatedInvite),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such person", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The person is switched off", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Invalid input", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Json(body): Json<CreateInvite>,
) -> ApiResult<Response> {
    actor.require_admin()?;
    let identity = service(&state)?;
    let invitee = match (&body.user_id, &body.display_name) {
        (Some(user_id), None) => {
            if body.locale.is_some() || body.preset_id.is_some() || !body.spaces.is_empty() {
                return Err(
                    Error::invalid("an invite for an existing person takes only user_id").into(),
                );
            }
            Invitee::Existing { user_id: *user_id }
        }
        (None, Some(name)) => Invitee::NewPerson {
            display_name: name,
            locale: body.locale.as_deref().unwrap_or("nl"),
            preset_id: body.preset_id,
            spaces: &body.spaces,
        },
        _ => {
            return Err(Error::invalid("give either user_id or display_name").into());
        }
    };
    // System context: the invite, the new person and their memberships are
    // written together; the audit row names the admin.
    let mut tx = state.db().system().begin().await?;
    let created = invites::create(&mut tx, identity.origin(), actor.user_id(), &invitee).await?;
    tx.commit().await?;
    let response = CreatedInvite {
        id: created.id,
        user_id: created.user_id,
        new_person: created.new_person,
        url: created.url.clone(),
        qr_svg_url: format!("/api/v1/invites/{}/qr.svg", created.id),
        expires_at: created.expires_at,
    };
    identity.remember_invite_code(created.id, created.code, created.expires_at);
    let mut response = (StatusCode::CREATED, Json(response)).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// Open invites (admin), oldest first.
#[utoipa::path(get, path = "/invites", tag = tags::IDENTITY,
    operation_id = "identity_invites_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(PageQuery),
    responses(
        (status = 200, description = "Open invites", body = Page<InviteInfo>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<InviteInfo>>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let rows = invites::list_open(&mut tx, page.after, page.fetch_limit()).await?;
    tx.commit().await?;
    Ok(Json(Page::from_rows(rows, &page, |i| i.id)))
}

/// An invite and how it is going.
#[derive(Debug, Serialize, ToSchema)]
pub struct InviteStatus {
    /// Invite id.
    pub id: Uuid,
    /// The person it is for.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// `open`, `used` (they are in), `revoked` or `expired`.
    pub state: InviteState,
    /// When it stops or stopped working.
    pub expires_at: DateTime<Utc>,
}

/// One invite, open or not (admin): ask it while the QR code is on screen
/// to see when the person got in.
#[utoipa::path(get, path = "/invites/{id}", tag = tags::IDENTITY,
    operation_id = "identity_invites_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Invite id")),
    responses(
        (status = 200, description = "The invite", body = InviteStatus),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No invite with this id", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<InviteStatus>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let found = invites::get(&mut tx, id).await?;
    tx.commit().await?;
    let found = found.ok_or_else(|| Error::not_found("invite"))?;
    Ok(Json(InviteStatus {
        id: found.info.id,
        user_id: found.info.user_id,
        display_name: found.info.display_name,
        state: found.state,
        expires_at: found.info.expires_at,
    }))
}

/// Revoke an open invite (admin). Someone new it created stays, as
/// `invited`: invite them again, or remove them.
#[utoipa::path(delete, path = "/invites/{id}", tag = tags::IDENTITY,
    operation_id = "identity_invites_revoke",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Invite id")),
    responses(
        (status = 204, description = "Revoked"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No open invite with this id", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn revoke(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    invites::revoke(&mut tx, id, actor.user_id()).await?;
    tx.commit().await?;
    service(&state)?.forget_invite_code(id);
    Ok(StatusCode::NO_CONTENT)
}

/// The invite's QR code as SVG (admin), while it is open. Codes are kept
/// in memory only: after a server restart (or for an invite made on the
/// command line) this is 404; make a new invite.
#[utoipa::path(get, path = "/invites/{id}/qr.svg", tag = tags::IDENTITY,
    operation_id = "identity_invites_qr",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Invite id")),
    responses(
        (status = 200, description = "The QR code", content_type = "image/svg+xml"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Not open, or its code is no longer known", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn qr_svg(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    actor.require_admin()?;
    let identity = service(&state)?;
    let mut tx = db.begin().await?;
    let open = invites::is_open(&mut tx, id).await?;
    tx.commit().await?;
    if !open {
        identity.forget_invite_code(id);
        return Err(Error::not_found("open invite").into());
    }
    let code = identity
        .invite_code(id)
        .ok_or_else(|| Error::not_found("QR code for this invite (make a new invite)"))?;
    let svg = qr::svg(&invites::invite_url(identity.origin(), &code))?;
    let mut response = svg.into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/svg+xml"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
