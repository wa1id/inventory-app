//! `GET /api/v1/me`: the signed-in person, their spaces, their permissions,
//! the modules they may see and the identity provider's account page. The
//! apps build their shell (tab bar, space switcher, Account) from this.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::Serialize;
use thuis_kernel::identity::Identity;
use thuis_kernel::{ClientEntry, ManifestContext, SessionKind, SpaceKind, SpaceRole, SpaceScope};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::Json;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// Routes relative to `/api/v1`.
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(me))
}

/// The `GET /api/v1/me` response.
#[derive(Debug, Serialize, ToSchema)]
pub struct Me {
    /// The person.
    pub user: MeUser,
    /// The session this request used.
    pub session: MeSession,
    /// Spaces they are a current member of, personal space first.
    pub spaces: Vec<MeSpace>,
    /// Effective permissions (for the admin: every registered permission).
    pub permissions: Vec<String>,
    /// Modules to show, in tab order.
    pub modules: Vec<ClientEntry>,
    /// Values `?scope=` accepts for them; `all` only for the admin.
    pub scopes: Vec<SpaceScope>,
    /// The identity provider's account page, where the person adds or
    /// removes passkeys (Pocket ID's `<issuer>/settings/account`, the same
    /// page newcomers get as `passkey_setup_url` at sign-in). Open it in a
    /// browser session (ASWebAuthenticationSession). `null` when the
    /// server does not sign in through Pocket ID.
    pub account_url: Option<String>,
}

/// The person.
#[derive(Debug, Serialize, ToSchema)]
pub struct MeUser {
    /// User id.
    pub id: Uuid,
    /// Display name.
    pub display_name: String,
    /// The household admin.
    pub is_admin: bool,
    /// `nl` or `en`.
    pub locale: String,
}

/// The session.
#[derive(Debug, Serialize, ToSchema)]
pub struct MeSession {
    /// Session id (for "sign out this device").
    pub id: Uuid,
    /// How it signed in.
    pub kind: SessionKind,
}

/// One membership.
#[derive(Debug, Serialize, ToSchema)]
pub struct MeSpace {
    /// Space id.
    pub id: Uuid,
    /// Personal or shared.
    pub kind: SpaceKind,
    /// Name.
    pub name: String,
    /// Their role in it.
    pub role: SpaceRole,
    /// When their membership ends, if it does.
    pub expires_at: Option<DateTime<Utc>>,
}

/// The signed-in person, their spaces, permissions and modules.
#[utoipa::path(get, path = "/me", tag = "me", operation_id = "me_get",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "The signed-in person", body = Me),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn me(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
) -> ApiResult<Json<Me>> {
    let mut tx = db.begin().await?;
    // Explicit user filter: the admin's row-level security context sees every
    // membership, but /me lists only their own.
    let rows = sqlx::query!(
        r#"
        SELECT s.id, s.kind, s.name, m.role, m.expires_at
        FROM core.space_members m
        JOIN core.spaces s ON s.id = m.space_id
        WHERE m.user_id = $1
          AND (m.expires_at IS NULL OR m.expires_at > now())
          AND s.deleted_at IS NULL
        ORDER BY s.kind = 'personal' DESC, s.name, s.id
        "#,
        actor.user_id(),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let spaces = rows
        .into_iter()
        .map(|r| {
            Ok(MeSpace {
                id: r.id,
                kind: r.kind.parse()?,
                name: r.name,
                role: r
                    .role
                    .parse()
                    .map_err(|e| thuis_kernel::Error::internal(format!("{e}")))?,
                expires_at: r.expires_at,
            })
        })
        .collect::<Result<Vec<_>, thuis_kernel::Error>>()?;

    let mut permissions: BTreeSet<String> = actor.permissions().clone();
    if actor.is_admin() {
        permissions.extend(
            state
                .modules()
                .permissions()
                .into_iter()
                .map(|p| p.key.to_owned()),
        );
    }

    let modules = state.modules().manifest(&ManifestContext {
        is_admin: actor.is_admin(),
        permissions: actor.permissions(),
        locale: actor.locale(),
    });

    let scopes = if actor.is_admin() {
        vec![SpaceScope::Mine, SpaceScope::Shared, SpaceScope::All]
    } else {
        vec![SpaceScope::Mine, SpaceScope::Shared]
    };

    let account_url = state
        .services()
        .get::<Identity>()
        .and_then(|identity| identity.account_url());

    Ok(Json(Me {
        user: MeUser {
            id: actor.user_id(),
            display_name: actor.display_name().to_owned(),
            is_admin: actor.is_admin(),
            locale: actor.locale().to_owned(),
        },
        session: MeSession {
            id: actor.session_id(),
            kind: actor.session_kind(),
        },
        spaces,
        permissions: permissions.into_iter().collect(),
        modules,
        scopes,
        account_url,
    }))
}
