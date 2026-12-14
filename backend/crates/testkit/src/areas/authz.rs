//! Fixtures of the authz workstream: presets, deactivation, the admin flag
//! and the permission sync. Like the core fixtures they run as system
//! (kernel context, real policies), so they create only states the product
//! can reach.

use thuis_kernel::authz::{self, SyncReport};
use thuis_kernel::module::RegistryInfo;
use uuid::Uuid;

use crate::TestDb;

impl TestDb {
    /// The id of a preset by name (seeded: "Partner", "Kid", "House-sitter").
    pub async fn preset(&self, name: &str) -> Uuid {
        let mut tx = self.system().begin().await.expect("begin");
        let id = sqlx::query_scalar!("SELECT id FROM core.presets WHERE name = $1", name)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("preset {name:?}: {e}"));
        tx.commit().await.expect("commit");
        id
    }

    /// Gives `user` a preset (`None` clears it).
    pub async fn set_preset(&self, user: Uuid, preset: Option<Uuid>) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET preset_id = $2 WHERE id = $1",
            user,
            preset
        )
        .execute(&mut *tx)
        .await
        .expect("set preset");
        tx.commit().await.expect("commit");
    }

    /// Replaces a preset's permission keys (registered or not).
    pub async fn set_preset_permissions(&self, preset: Uuid, keys: &[&str]) {
        let keys: Vec<String> = keys.iter().map(|k| (*k).to_owned()).collect();
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.presets SET permissions = $2 WHERE id = $1",
            preset,
            &keys
        )
        .execute(&mut *tx)
        .await
        .expect("set preset permissions");
        tx.commit().await.expect("commit");
    }

    /// Deactivates a person and revokes every session and open invite they
    /// have, as the people console does.
    pub async fn deactivate(&self, user: Uuid) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET status = 'disabled' WHERE id = $1",
            user
        )
        .execute(&mut *tx)
        .await
        .expect("deactivate");
        sqlx::query!(
            "UPDATE core.sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
            user
        )
        .execute(&mut *tx)
        .await
        .expect("revoke sessions");
        sqlx::query!(
            "UPDATE core.invites SET revoked_at = now() \
             WHERE user_id = $1 AND used_at IS NULL AND revoked_at IS NULL",
            user
        )
        .execute(&mut *tx)
        .await
        .expect("revoke invites");
        tx.commit().await.expect("commit");
    }

    /// Sets the admin flag directly (system context: no last-admin check).
    pub async fn set_admin(&self, user: Uuid, is_admin: bool) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET is_admin = $2 WHERE id = $1",
            user,
            is_admin
        )
        .execute(&mut *tx)
        .await
        .expect("set admin");
        tx.commit().await.expect("commit");
    }

    /// Runs the start-up permission sync for `registry` (TestApp runs it on
    /// start; use this with a bare TestDb, or to simulate a module being
    /// switched off).
    pub async fn sync_permissions(&self, registry: &RegistryInfo) -> SyncReport {
        authz::sync_permissions(&self.system(), registry)
            .await
            .expect("sync permissions")
    }
}
