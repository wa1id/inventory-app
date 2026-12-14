//! Sessions: create one, resolve a presented token to an [`Actor`], list,
//! revoke, and keep the Apple push token of the device.
//!
//! **Lifetimes** ([`Lifetime`]): app sessions slide, 90 days after their last
//! use; web (console) sessions slide 12 hours after their last use and end 7
//! days after sign-in at the latest; agent sessions last until revoked.
//! "Use" is counted at most once a minute (when `last_seen_at` moves).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::{ScopedTx, SystemDb, SystemTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::record::{self, Entry};
use super::token::{self, SESSION_PREFIX, Secret};
use crate::actor::{AGENT_SCOPES, Actor, ActorParts, SessionKind};
use crate::error::{Error, Result};
use crate::events::{self, NewEvent};

/// A session to create.
#[derive(Debug, Clone)]
pub struct NewSession<'a> {
    /// Whose session.
    pub user_id: Uuid,
    /// App, web console or print agent.
    pub kind: SessionKind,
    /// "Walid's iPhone".
    pub device_name: Option<&'a str>,
    /// "ios", "macos", "linux".
    pub platform: Option<&'a str>,
    /// `None` = until revoked.
    pub expires_at: Option<DateTime<Utc>>,
    /// Agent sessions only: what the credential may do, a subset of
    /// [`AGENT_SCOPES`] (`printing.agent` for the print agent,
    /// `system.backup_report` for thuis-backup). Empty for app and web.
    pub scopes: &'a [&'a str],
}

/// A created session and its token. The token is shown to the client once and
/// never stored.
#[derive(Debug, Clone)]
pub struct CreatedSession {
    /// `core.sessions.id`.
    pub id: Uuid,
    /// The bearer token / cookie value.
    pub token: Secret,
    /// When it ends unless used again (`None`: until revoked).
    pub expires_at: Option<DateTime<Utc>>,
}

/// How long a session lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lifetime {
    /// Sliding: the session ends this long after its last use.
    pub idle: Option<chrono::Duration>,
    /// It ends this long after it was created, used or not.
    pub absolute: Option<chrono::Duration>,
}

impl Lifetime {
    /// iPhone and iPad app: 90 days after the last use.
    pub fn app() -> Self {
        Self {
            idle: Some(chrono::Duration::days(90)),
            absolute: None,
        }
    }

    /// Web console: 12 hours after the last use, 7 days at most.
    pub fn web() -> Self {
        Self {
            idle: Some(chrono::Duration::hours(12)),
            absolute: Some(chrono::Duration::days(7)),
        }
    }

    /// Agents (print agent, thuis-backup): until revoked.
    pub fn agent() -> Self {
        Self {
            idle: None,
            absolute: None,
        }
    }

    /// The standard lifetime of a session kind.
    pub fn for_kind(kind: SessionKind) -> Self {
        match kind {
            SessionKind::App => Self::app(),
            SessionKind::Web => Self::web(),
            SessionKind::Agent => Self::agent(),
        }
    }
}

/// Creates a session with a fixed `expires_at` (system context: nobody is
/// signed in yet). Sign-in uses [`create_with_lifetime`].
pub async fn create(tx: &mut SystemTx, new: &NewSession<'_>) -> Result<CreatedSession> {
    insert(tx, new, None, None).await
}

/// Creates a session that lives as `lifetime` says (`new.expires_at` is
/// ignored when the lifetime has an idle or absolute limit).
pub async fn create_with_lifetime(
    tx: &mut SystemTx,
    new: &NewSession<'_>,
    lifetime: Lifetime,
) -> Result<CreatedSession> {
    let seconds = |d: chrono::Duration| d.num_seconds().max(1);
    let idle = lifetime
        .idle
        .map(|d| i32::try_from(seconds(d)).unwrap_or(i32::MAX));
    let absolute = lifetime.absolute.map(seconds);
    insert(tx, new, idle, absolute).await
}

/// Creates an iPhone or iPad app session for `user_id`, the way sign-in
/// does (`POST /api/v1/auth/token`): [`Lifetime::app`], no scopes, and the
/// device name and platform the app sent, cleaned ([`clean_label`]: 80 and
/// 40 characters). `thuis admin app-session` makes the same session
/// ([`app_sessions::mint`](super::app_sessions::mint)). The caller has
/// checked that the person is active.
pub async fn create_app(
    tx: &mut SystemTx,
    user_id: Uuid,
    device_name: Option<&str>,
    platform: Option<&str>,
) -> Result<CreatedSession> {
    let device_name = device_name.and_then(|d| clean_label(d, 80));
    let platform = platform.and_then(|p| clean_label(p, 40));
    create_with_lifetime(
        tx,
        &NewSession {
            user_id,
            kind: SessionKind::App,
            device_name: device_name.as_deref(),
            platform: platform.as_deref(),
            expires_at: None,
            scopes: &[],
        },
        Lifetime::app(),
    )
    .await
}

/// A label a client sent ("Sam's iPhone", "ios") as it is stored: control
/// characters dropped, at most `max` characters, trimmed; `None` when
/// nothing is left.
pub fn clean_label(raw: &str, max: usize) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(max).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

async fn insert(
    tx: &mut SystemTx,
    new: &NewSession<'_>,
    idle_seconds: Option<i32>,
    absolute_seconds: Option<i64>,
) -> Result<CreatedSession> {
    match new.kind {
        SessionKind::Agent => {
            if new.scopes.is_empty() {
                return Err(Error::invalid("an agent session needs at least one scope"));
            }
            if let Some(bad) = new.scopes.iter().find(|s| !AGENT_SCOPES.contains(s)) {
                return Err(Error::invalid(format!("{bad} is not an agent scope")));
            }
        }
        SessionKind::App | SessionKind::Web => {
            if !new.scopes.is_empty() {
                return Err(Error::invalid("only agent sessions have scopes"));
            }
        }
    }
    let scopes: Vec<String> = new.scopes.iter().map(|s| (*s).to_owned()).collect();
    let token = token::generate(SESSION_PREFIX)?;
    let row = sqlx::query!(
        r#"
        INSERT INTO core.sessions
            (user_id, kind, token_hash, device_name, platform, scopes,
             idle_timeout_seconds, max_expires_at, expires_at)
        SELECT $1, $2, $3, $4, $5, $6, $7::int, m.max_at,
               CASE WHEN $7::int IS NULL AND m.max_at IS NULL THEN $8::timestamptz
                    WHEN $7::int IS NULL THEN m.max_at
                    ELSE LEAST(now() + $7::int * interval '1 second',
                               coalesce(m.max_at, 'infinity'::timestamptz))
               END
        FROM (SELECT now() + $9::bigint * interval '1 second' AS max_at) m
        RETURNING id, expires_at
        "#,
        new.user_id,
        new.kind.as_str(),
        &token.hash()[..],
        new.device_name,
        new.platform,
        &scopes,
        idle_seconds,
        new.expires_at,
        absolute_seconds,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(CreatedSession {
        id: row.id,
        token,
        expires_at: row.expires_at,
    })
}

/// Resolves a presented token to the person and session, or `None` when the
/// token is unknown, revoked, expired, or the person is not active.
///
/// An `agent` session resolves to a narrowed actor (never admin, only its
/// scopes; see [`Actor`]). Callers decide which kinds a route accepts: the
/// API's `Auth` takes app and web sessions, `AgentAuth` only agents.
///
/// Permissions are `core.effective_permissions` (authz, migration 1200):
/// preset plus grants, limited to registered keys that are not retired.
///
/// Runs as system (the lookup happens before anyone is known) and bumps
/// `last_seen_at` at most once a minute.
pub async fn authenticate(db: &SystemDb, presented: &str) -> Result<Option<Actor>> {
    resolve(db, presented, Use::Counts).await
}

/// [`authenticate`] for a request the person did not make themselves: a
/// page refreshing itself in the background (the web console's 10-second
/// refresh). It does not count as use: `last_seen_at` and a sliding
/// session's `expires_at` stay as they are, so an open tab on an unattended
/// computer still signs out after the idle limit.
pub async fn authenticate_quietly(db: &SystemDb, presented: &str) -> Result<Option<Actor>> {
    resolve(db, presented, Use::Background).await
}

/// Whether a request counts as the person using the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Counts,
    Background,
}

async fn resolve(db: &SystemDb, presented: &str, usage: Use) -> Result<Option<Actor>> {
    let hash = token::hash(presented);
    let mut tx = db.begin().await?;
    let row = sqlx::query!(
        r#"
        SELECT s.id AS session_id,
               s.kind AS session_kind,
               s.scopes,
               u.id AS user_id,
               u.display_name,
               u.is_admin,
               u.locale,
               core.effective_permissions(u.id) AS "permissions!: Vec<String>"
        FROM core.sessions s
        JOIN core.users u ON u.id = s.user_id
        WHERE s.token_hash = $1
          AND s.revoked_at IS NULL
          AND (s.expires_at IS NULL OR s.expires_at > now())
          AND u.status = 'active'
        "#,
        &hash[..],
    )
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let session_id = row.session_id;
    let actor = Actor::from_parts(ActorParts {
        user_id: row.user_id,
        display_name: row.display_name,
        user_is_admin: row.is_admin,
        locale: row.locale,
        session_id,
        session_kind: row.session_kind.parse()?,
        user_permissions: row.permissions.into_iter().collect(),
        scopes: row.scopes,
    });
    if usage == Use::Background {
        tx.commit().await?;
        return Ok(Some(actor));
    }

    // Sliding sessions move their end with each use (at most once a minute).
    sqlx::query!(
        r#"
        UPDATE core.sessions
        SET last_seen_at = now(),
            expires_at = CASE
                WHEN idle_timeout_seconds IS NULL THEN expires_at
                ELSE LEAST(now() + idle_timeout_seconds * interval '1 second',
                           coalesce(max_expires_at, 'infinity'::timestamptz))
            END
        WHERE id = $1 AND (last_seen_at IS NULL OR last_seen_at < now() - interval '1 minute')
        "#,
        session_id,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(actor))
}

/// A session as its owner (or the admin) sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SessionInfo {
    /// Session id.
    pub id: Uuid,
    /// Whose session.
    pub user_id: Uuid,
    /// App, web console or agent.
    pub kind: SessionKind,
    /// "Walid's iPhone", "Print agent".
    pub device_name: Option<String>,
    /// "ios", "web", "agent".
    pub platform: Option<String>,
    /// When it signed in.
    pub created_at: DateTime<Utc>,
    /// Last use (updated at most once a minute).
    pub last_seen_at: Option<DateTime<Utc>>,
    /// When it ends unless used again; `null` = until revoked.
    pub expires_at: Option<DateTime<Utc>>,
    /// Agents only: what the credential may do.
    pub scopes: Vec<String>,
    /// Whether the device receives push notifications.
    pub push_enabled: bool,
    /// The session this request came with ("this device").
    pub current: bool,
}

/// Active sessions (not revoked, not expired) of `user_id`, as the person
/// in `tx` sees them: their own, or anyone's for the admin. Keyset-paged by
/// id (`after`, `limit`). `current_session` is marked `current`.
pub async fn list(
    tx: &mut ScopedTx,
    user_id: Uuid,
    current_session: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<SessionInfo>> {
    let rows = sqlx::query!(
        r#"
        SELECT id, user_id, kind, device_name, platform, created_at, last_seen_at,
               expires_at, scopes, apns_token IS NOT NULL AS "push_enabled!"
        FROM core.sessions
        WHERE user_id = $1
          AND revoked_at IS NULL
          AND (expires_at IS NULL OR expires_at > now())
          AND ($2::uuid IS NULL OR id > $2)
        ORDER BY id
        LIMIT $3
        "#,
        user_id,
        after,
        limit,
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(SessionInfo {
                id: r.id,
                user_id: r.user_id,
                kind: r.kind.parse()?,
                device_name: r.device_name,
                platform: r.platform,
                created_at: r.created_at,
                last_seen_at: r.last_seen_at,
                expires_at: r.expires_at,
                scopes: r.scopes,
                push_enabled: r.push_enabled,
                current: r.id == current_session,
            })
        })
        .collect()
}

/// What a revoke found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// Revoked now.
    Now {
        /// Whose session it was.
        user_id: Uuid,
    },
    /// It was revoked before (nothing changed).
    Already,
    /// No such session, or not one the person may see.
    NotFound,
}

/// The event a revoke emits (for the session's person): open event streams
/// re-check their access when it passes, so the revoked session's stream
/// ends at once instead of at its next periodic check.
pub const SESSION_REVOKED_EVENT: &str = "identity.session_revoked";

/// Revokes a session as the person in `tx`, `actor_id` (their own, or any
/// for the admin; row-level security decides), records it in the audit
/// log and emits [`SESSION_REVOKED_EVENT`]. A revoked session stays
/// revoked; its device gets no more pushes.
pub async fn revoke(tx: &mut ScopedTx, actor_id: Uuid, session_id: Uuid) -> Result<Revoked> {
    let updated = sqlx::query!(
        "UPDATE core.sessions SET revoked_at = now(), apns_token = NULL, apns_environment = NULL \
         WHERE id = $1 AND revoked_at IS NULL RETURNING user_id, kind",
        session_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(row) = updated {
        record::audit_scoped(
            tx,
            Entry {
                actor_id: Some(actor_id),
                action: "identity.session.revoked",
                entity: "session",
                entity_id: Some(session_id),
                via_admin: row.user_id != actor_id,
                details: serde_json::json!({ "user_id": row.user_id, "kind": row.kind }),
            },
        )
        .await?;
        events::emit(
            tx,
            &NewEvent::new(SESSION_REVOKED_EVENT)
                .about("session", session_id)
                .for_person(row.user_id)
                .payload(serde_json::json!({ "kind": row.kind })),
        )
        .await?;
        return Ok(Revoked::Now {
            user_id: row.user_id,
        });
    }
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM core.sessions WHERE id = $1) AS "exists!""#,
        session_id,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(if exists {
        Revoked::Already
    } else {
        Revoked::NotFound
    })
}

/// The APNs environment a device token belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApnsEnvironment {
    /// TestFlight and App Store builds (`api.push.apple.com`).
    Production,
    /// Development builds from Xcode (`api.sandbox.push.apple.com`).
    Sandbox,
}

impl ApnsEnvironment {
    /// The value stored in `core.sessions.apns_environment`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Sandbox => "sandbox",
        }
    }

    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("sandbox") => Self::Sandbox,
            _ => Self::Production,
        }
    }
}

/// Whether `token` looks like an APNs device token (hex, 32 to 100 bytes).
pub fn is_apns_token(token: &str) -> bool {
    (64..=200).contains(&token.len())
        && token.len().is_multiple_of(2)
        && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Sets (or, with `None`, clears) the push token of an active app session.
/// The same device token is removed from every other session first, so a
/// phone that signed in again, or changed hands, is not pushed twice or to
/// the wrong person. Runs as system: the session id comes from the
/// authenticated request, never from the client.
pub async fn set_push_token(
    tx: &mut SystemTx,
    session_id: Uuid,
    push: Option<(&str, ApnsEnvironment)>,
) -> Result<()> {
    match push {
        Some((token, environment)) => {
            let token = token.to_ascii_lowercase();
            if !is_apns_token(&token) {
                return Err(Error::invalid("apns_token is not an Apple device token"));
            }
            sqlx::query!(
                "UPDATE core.sessions SET apns_token = NULL, apns_environment = NULL \
                 WHERE apns_token = $1 AND id <> $2",
                token,
                session_id,
            )
            .execute(&mut **tx)
            .await?;
            let updated = sqlx::query!(
                "UPDATE core.sessions SET apns_token = $2, apns_environment = $3 \
                 WHERE id = $1 AND kind = 'app' AND revoked_at IS NULL",
                session_id,
                token,
                environment.as_str(),
            )
            .execute(&mut **tx)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(Error::invalid(
                    "only the app's own session registers for push",
                ));
            }
        }
        None => {
            sqlx::query!(
                "UPDATE core.sessions SET apns_token = NULL, apns_environment = NULL WHERE id = $1",
                session_id,
            )
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// Where to push a person: one entry per active app session with a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTarget {
    /// The session (to clear its token when Apple says it is gone).
    pub session_id: Uuid,
    /// The APNs device token (hex).
    pub apns_token: String,
    /// Which APNs endpoint to use.
    pub environment: ApnsEnvironment,
}

/// The devices to push `user_id`'s notifications to (system context; for
/// the events area's push worker). Revoked and expired sessions, and
/// disabled people, have none.
pub async fn push_targets(tx: &mut SystemTx, user_id: Uuid) -> Result<Vec<PushTarget>> {
    let rows = sqlx::query!(
        r#"
        SELECT s.id, s.apns_token AS "apns_token!", s.apns_environment
        FROM core.sessions s
        JOIN core.users u ON u.id = s.user_id
        WHERE s.user_id = $1
          AND s.kind = 'app'
          AND s.apns_token IS NOT NULL
          AND s.revoked_at IS NULL
          AND (s.expires_at IS NULL OR s.expires_at > now())
          AND u.status = 'active'
        ORDER BY s.id
        "#,
        user_id,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| PushTarget {
            session_id: r.id,
            apns_token: r.apns_token,
            environment: ApnsEnvironment::parse(r.apns_environment.as_deref()),
        })
        .collect())
}

/// Forgets a device token Apple reported as no longer valid (APNs 410
/// `Unregistered`, 400 `BadDeviceToken`). Returns how many sessions had it.
pub async fn forget_push_token(tx: &mut SystemTx, apns_token: &str) -> Result<u64> {
    let done = sqlx::query!(
        "UPDATE core.sessions SET apns_token = NULL, apns_environment = NULL \
         WHERE apns_token = $1",
        apns_token.to_ascii_lowercase(),
    )
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected())
}

/// Deletes sessions that ended (revoked or expired) more than `days` ago.
/// Housekeeping, system context.
pub async fn purge_ended(tx: &mut SystemTx, days: i32) -> Result<u64> {
    let done = sqlx::query!(
        "DELETE FROM core.sessions \
         WHERE coalesce(revoked_at, expires_at) < now() - $1::int * interval '1 day'",
        days,
    )
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_cleaned() {
        assert_eq!(
            clean_label("  Sam's iPhone\n", 80).as_deref(),
            Some("Sam's iPhone")
        );
        assert_eq!(clean_label("\u{7}", 80), None);
        assert_eq!(clean_label("abcdef", 3).as_deref(), Some("abc"));
    }

    #[test]
    fn lifetimes_per_kind() {
        assert_eq!(
            Lifetime::for_kind(SessionKind::App).idle,
            Some(chrono::Duration::days(90))
        );
        assert_eq!(
            Lifetime::for_kind(SessionKind::Web).idle,
            Some(chrono::Duration::hours(12))
        );
        assert_eq!(
            Lifetime::for_kind(SessionKind::Web).absolute,
            Some(chrono::Duration::days(7))
        );
        assert_eq!(Lifetime::for_kind(SessionKind::Agent), Lifetime::agent());
    }

    #[test]
    fn apns_tokens_are_hex() {
        assert!(is_apns_token(&"ab".repeat(32)));
        assert!(!is_apns_token(&"ab".repeat(16)));
        assert!(!is_apns_token(&"zz".repeat(32)));
        assert!(!is_apns_token(&format!("{}a", "ab".repeat(32))));
    }
}
