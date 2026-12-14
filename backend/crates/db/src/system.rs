use std::fmt;
use std::ops::{Deref, DerefMut};

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::DbError;

/// Kernel-internal database access without a person: session-token lookup,
/// invite redemption, the job runner, the event dispatcher.
///
/// Sets `app.system = 'on'`, which only the policies of kernel tables honour
/// (`core.sessions`, `core.jobs`, ...). It grants nothing on space-scoped
/// tables: `core.can_access` ignores it.
///
/// **Not for module code.** Modules get a [`ScopedDb`](crate::ScopedDb) from
/// the request; they cannot reach a [`Database`](crate::Database) to create
/// one of these.
#[derive(Clone)]
pub struct SystemDb {
    pool: PgPool,
}

impl fmt::Debug for SystemDb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemDb")
    }
}

impl SystemDb {
    pub(crate) fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Opens a transaction with `app.system = on` and no person.
    pub async fn begin(&self) -> Result<SystemTx, DbError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SELECT set_config('app.system', 'on', true) AS system, \
                    set_config('app.user_id', '', true) AS user_id, \
                    set_config('app.is_admin', 'off', true) AS is_admin"
        )
        .fetch_one(&mut *tx)
        .await?;
        Ok(SystemTx { tx })
    }

    /// Opens a **read-only** transaction that sees every row (system and
    /// admin context). Only for whole-database checks such as `thuis verify`.
    pub async fn begin_inspect(&self) -> Result<SystemTx, DbError> {
        let mut tx = self.pool.begin().await?;
        // Must be the first statement of the transaction; a utility statement,
        // so the runtime API (the macros cannot describe it).
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "SELECT set_config('app.system', 'on', true) AS system, \
                    set_config('app.user_id', '', true) AS user_id, \
                    set_config('app.is_admin', 'on', true) AS is_admin"
        )
        .fetch_one(&mut *tx)
        .await?;
        Ok(SystemTx { tx })
    }
}

/// An open system transaction. Derefs to [`PgConnection`].
pub struct SystemTx {
    tx: Transaction<'static, Postgres>,
}

impl fmt::Debug for SystemTx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SystemTx")
    }
}

impl SystemTx {
    /// Commits.
    pub async fn commit(self) -> Result<(), DbError> {
        self.tx.commit().await?;
        Ok(())
    }

    /// Rolls back explicitly (dropping does the same).
    pub async fn rollback(self) -> Result<(), DbError> {
        self.tx.rollback().await?;
        Ok(())
    }
}

impl Deref for SystemTx {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        &self.tx
    }
}

impl DerefMut for SystemTx {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}
