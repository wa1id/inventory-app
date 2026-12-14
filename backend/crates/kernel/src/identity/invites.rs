//! Invites (a QR code that works once, for 15 minutes) and break-glass login
//! links (`thuis admin login-link`). Both live in `core.invites`
//! (`purpose = 'invite' | 'login_link'`) with only the SHA-256 of the code.
//!
//! An invite either brings in a **new person** (created now with status
//! `invited`, their preset and space memberships, signing in impossible
//! until the invite is redeemed) or **links an existing person** to whoever
//! signs in with it (how the admin binds their own Pocket ID account at
//! bootstrap). Redemption happens at the end of the OIDC sign-in started
//! from `/invite/<code>`, atomically: one sign-in wins, in time.
//!
//! A login link turns into a web (console) session directly, without
//! Pocket ID: it is for when the admin's passkey is lost.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::{ScopedTx, SystemTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::record::{self, Entry};
use super::session::{self, CreatedSession, Lifetime, NewSession};
use super::token::{self, INVITE_PREFIX, LOGIN_LINK_PREFIX, Secret};
use crate::access::SpaceRole;
use crate::acting::SYSTEM_USER_ID;
use crate::actor::SessionKind;
use crate::error::{Error, Result};
use crate::people::{self, NewUser};

/// How long an invite works.
pub const INVITE_MINUTES: i32 = 15;
/// How long a login link works.
pub const LOGIN_LINK_MINUTES: i32 = 15;

/// A space membership a new person gets with their invite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SpaceGrant {
    /// A shared space.
    pub space_id: Uuid,
    /// Their role in it.
    pub role: SpaceRole,
    /// When the membership ends (a house-sitter), if it does.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::str::FromStr for SpaceGrant {
    type Err = String;

    /// `<space id>` (viewer) or `<space id>:<viewer|editor|owner>`, as the
    /// command line takes it.
    fn from_str(raw: &str) -> std::result::Result<Self, String> {
        let (id, role) = raw.split_once(':').unwrap_or((raw, "viewer"));
        let space_id = id
            .trim()
            .parse::<Uuid>()
            .map_err(|_| format!("{id:?} is not a space id"))?;
        let role = match role.trim() {
            "viewer" => SpaceRole::Viewer,
            "editor" => SpaceRole::Editor,
            "owner" => SpaceRole::Owner,
            other => return Err(format!("{other:?} is not viewer, editor or owner")),
        };
        Ok(Self {
            space_id,
            role,
            expires_at: None,
        })
    }
}

/// Who an invite is for.
#[derive(Debug, Clone)]
pub enum Invitee<'a> {
    /// Someone new: created now, signs in for the first time with the invite.
    NewPerson {
        /// 1-80 characters.
        display_name: &'a str,
        /// `nl` or `en`.
        locale: &'a str,
        /// Their permission preset (Partner, Kid, House-sitter).
        preset_id: Option<Uuid>,
        /// Shared spaces they join.
        spaces: &'a [SpaceGrant],
    },
    /// An existing person, linked to whoever signs in with the invite.
    Existing {
        /// `core.users.id`.
        user_id: Uuid,
    },
}

/// A new invite. The code is shown once (as a URL and QR code).
#[derive(Debug, Clone)]
pub struct CreatedInvite {
    /// `core.invites.id`.
    pub id: Uuid,
    /// The person it is for.
    pub user_id: Uuid,
    /// Whether it created that person.
    pub new_person: bool,
    /// The secret code.
    pub code: Secret,
    /// `<origin>/invite/<code>`: what the QR code holds.
    pub url: String,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

/// The invite URL for a code.
pub fn invite_url(origin: &str, code: &str) -> String {
    format!("{}/invite/{code}", origin.trim_end_matches('/'))
}

/// The login-link URL for a code.
pub fn login_link_url(origin: &str, code: &str) -> String {
    format!("{}/auth/link/{code}", origin.trim_end_matches('/'))
}

/// Creates an invite (system context, after the caller checked that the
/// admin asked; `created_by` is that admin, or the system identity for the
/// command line). A new invite for an existing person replaces their open
/// ones.
pub async fn create(
    tx: &mut SystemTx,
    origin: &str,
    created_by: Uuid,
    invitee: &Invitee<'_>,
) -> Result<CreatedInvite> {
    let (user_id, new_person) = match invitee {
        Invitee::NewPerson {
            display_name,
            locale,
            preset_id,
            spaces,
        } => (
            create_person(tx, display_name, locale, *preset_id, spaces).await?,
            true,
        ),
        Invitee::Existing { user_id } => {
            let user = sqlx::query!("SELECT status, kind FROM core.users WHERE id = $1", user_id)
                .fetch_optional(&mut **tx)
                .await?
                .ok_or_else(|| Error::not_found("person"))?;
            if user.kind != "person" {
                return Err(Error::invalid("that is not a person"));
            }
            if user.status == "disabled" {
                return Err(Error::conflict(
                    "this person is switched off; switch them on first",
                ));
            }
            sqlx::query!(
                "UPDATE core.invites SET revoked_at = now() \
                 WHERE user_id = $1 AND purpose = 'invite' \
                   AND used_at IS NULL AND revoked_at IS NULL",
                user_id
            )
            .execute(&mut **tx)
            .await?;
            (*user_id, false)
        }
    };

    let code = token::generate(INVITE_PREFIX)?;
    let row = sqlx::query!(
        "INSERT INTO core.invites (user_id, purpose, code_hash, created_by, expires_at) \
         VALUES ($1, 'invite', $2, $3, now() + $4::int * interval '1 minute') \
         RETURNING id, expires_at",
        user_id,
        &code.hash()[..],
        created_by,
        INVITE_MINUTES,
    )
    .fetch_one(&mut **tx)
    .await?;
    record::audit_system(
        tx,
        Entry {
            actor_id: Some(created_by),
            action: "identity.invite.created",
            entity: "invite",
            entity_id: Some(row.id),
            via_admin: created_by != SYSTEM_USER_ID,
            details: serde_json::json!({ "user_id": user_id, "new_person": new_person }),
        },
    )
    .await?;
    Ok(CreatedInvite {
        id: row.id,
        user_id,
        new_person,
        url: invite_url(origin, code.expose()),
        code,
        expires_at: row.expires_at,
    })
}

async fn create_person(
    tx: &mut SystemTx,
    display_name: &str,
    locale: &str,
    preset_id: Option<Uuid>,
    spaces: &[SpaceGrant],
) -> Result<Uuid> {
    if let Some(preset_id) = preset_id {
        let exists = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM core.presets WHERE id = $1) AS "exists!""#,
            preset_id
        )
        .fetch_one(&mut **tx)
        .await?;
        if !exists {
            return Err(Error::invalid("that preset does not exist"));
        }
    }
    let mut space_ids: Vec<Uuid> = spaces.iter().map(|g| g.space_id).collect();
    space_ids.sort_unstable();
    space_ids.dedup();
    if space_ids.len() != spaces.len() {
        return Err(Error::invalid("a space is listed twice"));
    }
    let usable = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.spaces
           WHERE id = ANY($1) AND kind = 'shared' AND deleted_at IS NULL"#,
        &space_ids,
    )
    .fetch_one(&mut **tx)
    .await?;
    if usize::try_from(usable).ok() != Some(space_ids.len()) {
        return Err(Error::invalid(
            "every space must be an existing shared space",
        ));
    }

    let created = people::create_user(
        tx,
        &NewUser {
            display_name,
            is_admin: false,
            locale,
        },
    )
    .await?;
    sqlx::query!(
        "UPDATE core.users SET status = 'invited', preset_id = $2 WHERE id = $1",
        created.user_id,
        preset_id,
    )
    .execute(&mut **tx)
    .await?;
    for grant in spaces {
        sqlx::query!(
            "INSERT INTO core.space_members (space_id, user_id, role, expires_at) \
             VALUES ($1, $2, $3, $4)",
            grant.space_id,
            created.user_id,
            grant.role.as_str(),
            grant.expires_at,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(created.user_id)
}

/// An invite that can still be used.
#[derive(Debug, Clone)]
pub struct OpenInvite {
    /// `core.invites.id`.
    pub id: Uuid,
    /// The person it is for.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// A newcomer (status `invited`), not an existing person being linked.
    pub new_person: bool,
    /// The Pocket ID account Thuis created for it, if any.
    pub provider_user_id: Option<String>,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

/// The open invite with this code: not used, revoked or expired, for a
/// person who is not switched off.
pub async fn find_open(tx: &mut SystemTx, code: &str) -> Result<Option<OpenInvite>> {
    let row = sqlx::query!(
        r#"
        SELECT i.id, i.user_id, u.display_name, u.status, i.provider_user_id, i.expires_at
        FROM core.invites i
        JOIN core.users u ON u.id = i.user_id
        WHERE i.code_hash = $1
          AND i.purpose = 'invite'
          AND i.used_at IS NULL
          AND i.revoked_at IS NULL
          AND i.expires_at > now()
          AND u.kind = 'person'
          AND u.status <> 'disabled'
        "#,
        &token::hash(code)[..],
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| OpenInvite {
        id: r.id,
        user_id: r.user_id,
        display_name: r.display_name,
        new_person: r.status == "invited",
        provider_user_id: r.provider_user_id,
        expires_at: r.expires_at,
    }))
}

/// What redeeming an invite found.
#[derive(Debug, Clone)]
pub(crate) struct Consumed {
    pub user_id: Uuid,
    pub provider_user_id: Option<String>,
}

/// Marks an invite used, if it still can be (atomic: of two concurrent
/// redemptions exactly one gets `Some`).
pub(crate) async fn consume(tx: &mut SystemTx, invite_id: Uuid) -> Result<Option<Consumed>> {
    let row = sqlx::query!(
        "UPDATE core.invites SET used_at = now() \
         WHERE id = $1 AND purpose = 'invite' \
           AND used_at IS NULL AND revoked_at IS NULL AND expires_at > now() \
         RETURNING user_id, provider_user_id",
        invite_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| Consumed {
        user_id: r.user_id,
        provider_user_id: r.provider_user_id,
    }))
}

/// An open invite, as the admin's list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InviteInfo {
    /// Invite id.
    pub id: Uuid,
    /// The person it is for.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// It brings in someone new (rather than linking an existing person).
    pub new_person: bool,
    /// When it was made.
    pub created_at: DateTime<Utc>,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
    /// Who made it.
    pub created_by: Option<Uuid>,
}

/// Open invites, oldest first, keyset-paged by id. The admin's context
/// (`tx`) sees them all; anyone else sees at most their own. An invite of a
/// deactivated person is left out: it cannot be used (see [`find_open`]).
pub async fn list_open(
    tx: &mut ScopedTx,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<InviteInfo>> {
    let rows = sqlx::query!(
        r#"
        SELECT i.id, i.user_id, u.display_name, u.status, i.created_at, i.expires_at, i.created_by
        FROM core.invites i
        JOIN core.users u ON u.id = i.user_id
        WHERE i.purpose = 'invite'
          AND i.used_at IS NULL
          AND i.revoked_at IS NULL
          AND i.expires_at > now()
          AND u.status <> 'disabled'
          AND ($1::uuid IS NULL OR i.id > $1)
        ORDER BY i.id
        LIMIT $2
        "#,
        after,
        limit,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| InviteInfo {
            id: r.id,
            user_id: r.user_id,
            display_name: r.display_name,
            new_person: r.status == "invited",
            created_at: r.created_at,
            expires_at: r.expires_at,
            created_by: r.created_by,
        })
        .collect())
}

/// An invite, open or not, as the admin's context sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundInvite {
    /// Who it is for, and when it ran or runs out.
    pub info: InviteInfo,
    /// It can still be used: not used, cancelled or run out, and its person
    /// is not deactivated.
    pub open: bool,
}

/// The invite `id` (`purpose = 'invite'`), whatever its state, or `None`
/// when the context in `tx` cannot see it. The admin uses it to say who a
/// finished invite was for.
pub async fn get(tx: &mut ScopedTx, id: Uuid) -> Result<Option<FoundInvite>> {
    let row = sqlx::query!(
        r#"
        SELECT i.id, i.user_id, u.display_name, u.status, i.created_at, i.expires_at, i.created_by,
               (i.used_at IS NULL AND i.revoked_at IS NULL AND i.expires_at > now()
                AND u.status <> 'disabled') AS "open!"
        FROM core.invites i
        JOIN core.users u ON u.id = i.user_id
        WHERE i.id = $1 AND i.purpose = 'invite'
        "#,
        id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| FoundInvite {
        info: InviteInfo {
            id: r.id,
            user_id: r.user_id,
            display_name: r.display_name,
            new_person: r.status == "invited",
            created_at: r.created_at,
            expires_at: r.expires_at,
            created_by: r.created_by,
        },
        open: r.open,
    }))
}

/// Whether the invite `id` can still be used (for its QR code).
pub async fn is_open(tx: &mut ScopedTx, id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM core.invites
               WHERE id = $1 AND purpose = 'invite' AND used_at IS NULL
                 AND revoked_at IS NULL AND expires_at > now()
           ) AS "open!""#,
        id,
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// Revokes an open invite as the admin in `tx` (404 when it is not open).
/// The person it created stays, with status `invited`; invite them again
/// with [`Invitee::Existing`], or remove them in the people admin.
pub async fn revoke(tx: &mut ScopedTx, id: Uuid, actor_id: Uuid) -> Result<()> {
    let user_id = sqlx::query_scalar!(
        "UPDATE core.invites SET revoked_at = now() \
         WHERE id = $1 AND purpose = 'invite' AND used_at IS NULL AND revoked_at IS NULL \
           AND expires_at > now() \
         RETURNING user_id",
        id,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("open invite"))?;
    record::audit_scoped(
        tx,
        Entry {
            actor_id: Some(actor_id),
            action: "identity.invite.revoked",
            entity: "invite",
            entity_id: Some(id),
            via_admin: true,
            details: serde_json::json!({ "user_id": user_id }),
        },
    )
    .await
}

/// A new login link. The code is shown once.
#[derive(Debug, Clone)]
pub struct CreatedLink {
    /// Whose console session it opens.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// The secret code.
    pub code: Secret,
    /// `<origin>/auth/link/<code>`.
    pub url: String,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

/// Creates a one-time console link for `user_id`, or for the household
/// admin when `None` (refused when there is not exactly one active admin).
/// Used by `thuis admin login-link` (system context).
pub async fn create_login_link(
    tx: &mut SystemTx,
    origin: &str,
    user_id: Option<Uuid>,
) -> Result<CreatedLink> {
    let user_id = match user_id {
        Some(id) => id,
        None => {
            let admins = sqlx::query_scalar!(
                "SELECT id FROM core.users \
                 WHERE is_admin AND status = 'active' AND kind = 'person' ORDER BY created_at"
            )
            .fetch_all(&mut **tx)
            .await?;
            match admins.as_slice() {
                [only] => *only,
                [] => {
                    return Err(Error::invalid(
                        "there is no active admin; create one with `thuis admin create-user --admin`",
                    ));
                }
                _ => {
                    return Err(Error::invalid(
                        "there are several admins; choose one with --user",
                    ));
                }
            }
        }
    };
    let user = sqlx::query!(
        "SELECT display_name, status, kind FROM core.users WHERE id = $1",
        user_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    if user.kind != "person" || user.status != "active" {
        return Err(Error::invalid("only an active person can use a login link"));
    }
    let code = token::generate(LOGIN_LINK_PREFIX)?;
    let row = sqlx::query!(
        "INSERT INTO core.invites (user_id, purpose, code_hash, created_by, expires_at) \
         VALUES ($1, 'login_link', $2, $3, now() + $4::int * interval '1 minute') \
         RETURNING id, expires_at",
        user_id,
        &code.hash()[..],
        SYSTEM_USER_ID,
        LOGIN_LINK_MINUTES,
    )
    .fetch_one(&mut **tx)
    .await?;
    record::audit_system(
        tx,
        Entry {
            actor_id: Some(SYSTEM_USER_ID),
            action: "identity.login_link.created",
            entity: "invite",
            entity_id: Some(row.id),
            via_admin: false,
            details: serde_json::json!({ "user_id": user_id, "via": "command_line" }),
        },
    )
    .await?;
    Ok(CreatedLink {
        user_id,
        display_name: user.display_name,
        url: login_link_url(origin, code.expose()),
        code,
        expires_at: row.expires_at,
    })
}

/// Whether a login-link code can still be used (for the confirmation page).
pub async fn login_link_is_open(tx: &mut SystemTx, code: &str) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM core.invites i JOIN core.users u ON u.id = i.user_id
               WHERE i.code_hash = $1 AND i.purpose = 'login_link'
                 AND i.used_at IS NULL AND i.revoked_at IS NULL AND i.expires_at > now()
                 AND u.status = 'active' AND u.kind = 'person'
           ) AS "open!""#,
        &token::hash(code)[..],
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// Uses a login link: marks it used (once, atomically) and opens a web
/// session for its person. `None` when the link is unknown, used, revoked,
/// expired, or its person is not active.
pub async fn redeem_login_link(tx: &mut SystemTx, code: &str) -> Result<Option<CreatedSession>> {
    let row = sqlx::query!(
        "UPDATE core.invites SET used_at = now() \
         WHERE code_hash = $1 AND purpose = 'login_link' \
           AND used_at IS NULL AND revoked_at IS NULL AND expires_at > now() \
         RETURNING id, user_id",
        &token::hash(code)[..],
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let active = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM core.users
               WHERE id = $1 AND status = 'active' AND kind = 'person') AS "active!""#,
        row.user_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if !active {
        return Ok(None);
    }
    let created = session::create_with_lifetime(
        tx,
        &NewSession {
            user_id: row.user_id,
            kind: SessionKind::Web,
            device_name: Some("Login link"),
            platform: Some("web"),
            expires_at: None,
            scopes: &[],
        },
        Lifetime::web(),
    )
    .await?;
    record::audit_system(
        tx,
        Entry {
            actor_id: Some(row.user_id),
            action: "identity.login_link.used",
            entity: "invite",
            entity_id: Some(row.id),
            via_admin: false,
            details: serde_json::json!({ "session_id": created.id }),
        },
    )
    .await?;
    Ok(Some(created))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_grants_parse_from_the_command_line() {
        let id = Uuid::now_v7();
        let grant: SpaceGrant = format!("{id}:editor").parse().unwrap();
        assert_eq!((grant.space_id, grant.role), (id, SpaceRole::Editor));
        let grant: SpaceGrant = id.to_string().parse().unwrap();
        assert_eq!(grant.role, SpaceRole::Viewer);
        assert!("nope:editor".parse::<SpaceGrant>().is_err());
        assert!(format!("{id}:boss").parse::<SpaceGrant>().is_err());
    }

    #[test]
    fn urls_have_no_double_slash() {
        assert_eq!(
            invite_url("https://thuis.example/", "thuis_i_x"),
            "https://thuis.example/invite/thuis_i_x"
        );
        assert_eq!(
            login_link_url("http://localhost:8080", "thuis_l_x"),
            "http://localhost:8080/auth/link/thuis_l_x"
        );
    }
}
