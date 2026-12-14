//! Core fixtures. They run through the kernel's own code paths (system
//! context, real policies) so a fixture never creates a state the product
//! could not.

use chrono::{DateTime, Utc};
use thuis_kernel::SpaceRole;
use thuis_kernel::actor::SessionKind;
use thuis_kernel::identity::session::{self, NewSession};
use thuis_kernel::people::{self, NewUser};
use uuid::Uuid;

use crate::TestDb;

/// A person created by a fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestUser {
    /// `core.users.id`.
    pub id: Uuid,
    /// Their personal space (they own it).
    pub personal_space: Uuid,
}

impl TestDb {
    /// A member (not admin) with a personal space.
    pub async fn user(&self, name: &str) -> TestUser {
        self.create_user(name, false).await
    }

    /// The household admin, with a personal space.
    pub async fn admin(&self, name: &str) -> TestUser {
        self.create_user(name, true).await
    }

    async fn create_user(&self, name: &str, is_admin: bool) -> TestUser {
        let mut tx = self.system().begin().await.expect("begin");
        let created = people::create_user(
            &mut tx,
            &NewUser {
                display_name: name,
                is_admin,
                locale: "nl",
            },
        )
        .await
        .expect("create user");
        tx.commit().await.expect("commit");
        TestUser {
            id: created.user_id,
            personal_space: created.personal_space_id,
        }
    }

    /// A shared space without members.
    pub async fn shared_space(&self, name: &str) -> Uuid {
        let mut tx = self.system().begin().await.expect("begin");
        let id = sqlx::query_scalar!(
            "INSERT INTO core.spaces (kind, name) VALUES ('shared', $1) RETURNING id",
            name
        )
        .fetch_one(&mut *tx)
        .await
        .expect("create shared space");
        tx.commit().await.expect("commit");
        id
    }

    /// Adds (or updates) a membership. `expires_at` in the past makes an
    /// expired membership.
    pub async fn add_member(
        &self,
        space: Uuid,
        user: Uuid,
        role: SpaceRole,
        expires_at: Option<DateTime<Utc>>,
    ) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "INSERT INTO core.space_members (space_id, user_id, role, expires_at) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (space_id, user_id) DO UPDATE \
             SET role = EXCLUDED.role, expires_at = EXCLUDED.expires_at",
            space,
            user,
            role.as_str(),
            expires_at,
        )
        .execute(&mut *tx)
        .await
        .expect("add member");
        tx.commit().await.expect("commit");
    }

    /// An app session; returns the bearer token.
    pub async fn session(&self, user: Uuid) -> String {
        self.session_of_kind(user, SessionKind::App).await
    }

    /// A session of the given kind (`app` or `web`); returns the token. For
    /// agents use [`TestDb::agent_session`].
    pub async fn session_of_kind(&self, user: Uuid, kind: SessionKind) -> String {
        self.create_session(user, kind, &[]).await
    }

    /// An `agent` session with `scopes` (`printing.agent`,
    /// `system.backup_report`); returns the bearer token.
    pub async fn agent_session(&self, user: Uuid, scopes: &[&str]) -> String {
        self.create_session(user, SessionKind::Agent, scopes).await
    }

    async fn create_session(&self, user: Uuid, kind: SessionKind, scopes: &[&str]) -> String {
        let mut tx = self.system().begin().await.expect("begin");
        let created = session::create(
            &mut tx,
            &NewSession {
                user_id: user,
                kind,
                device_name: Some("test device"),
                platform: Some("test"),
                expires_at: None,
                scopes,
            },
        )
        .await
        .expect("create session");
        tx.commit().await.expect("commit");
        created.token.expose().to_owned()
    }

    /// Revokes every session of `user`.
    pub async fn revoke_sessions(&self, user: Uuid) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.sessions SET revoked_at = now() WHERE user_id = $1",
            user
        )
        .execute(&mut *tx)
        .await
        .expect("revoke sessions");
        tx.commit().await.expect("commit");
    }

    /// Grants an extra permission (registering the permission key first).
    pub async fn grant_permission(&self, user: Uuid, permission: &str) {
        let module = permission.split_once('.').map_or(permission, |(m, _)| m);
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "INSERT INTO core.permissions (key, module) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING",
            permission,
            module,
        )
        .execute(&mut *tx)
        .await
        .expect("register permission");
        sqlx::query!(
            "INSERT INTO core.user_permissions (user_id, permission) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
            user,
            permission,
        )
        .execute(&mut *tx)
        .await
        .expect("grant permission");
        tx.commit().await.expect("commit");
    }
}
