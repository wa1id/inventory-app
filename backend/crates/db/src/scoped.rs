use std::fmt;
use std::ops::{Deref, DerefMut};

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::DbError;

/// Who a [`ScopedDb`] acts for: the row-level security session context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionContext {
    /// `app.user_id`: the signed-in person.
    pub user_id: Uuid,
    /// `app.is_admin`: the household admin passes every space check.
    pub is_admin: bool,
}

/// Database access on behalf of one person. Handlers get this, never the pool.
///
/// Every query runs inside [`ScopedDb::begin`], which sets the session context
/// for that transaction only. Row-level security then filters every row by
/// space, even for a query without a `WHERE` clause.
#[derive(Clone)]
pub struct ScopedDb {
    pool: PgPool,
    ctx: SessionContext,
}

impl fmt::Debug for ScopedDb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedDb").field("ctx", &self.ctx).finish()
    }
}

impl ScopedDb {
    pub(crate) fn new(pool: PgPool, ctx: SessionContext) -> Self {
        Self { pool, ctx }
    }

    /// The context every transaction of this handle runs with.
    pub fn context(&self) -> SessionContext {
        self.ctx
    }

    /// The person this handle acts for.
    pub fn user_id(&self) -> Uuid {
        self.ctx.user_id
    }

    /// Whether this handle acts for the household admin.
    pub fn is_admin(&self) -> bool {
        self.ctx.is_admin
    }

    /// Opens a transaction with `app.user_id` / `app.is_admin` set for its
    /// duration (`set_config(..., true)` = `SET LOCAL`). Commit or drop it;
    /// dropping rolls back.
    pub async fn begin(&self) -> Result<ScopedTx, DbError> {
        self.begin_with(TxOptions::default()).await
    }

    /// Like [`ScopedDb::begin`], with an isolation level or read-only mode.
    /// Postgres only accepts these before the first query of a transaction,
    /// so they are set here, before the session context.
    ///
    /// ```ignore
    /// // Check-then-write flows (state transitions, "printed in the last ten
    /// // minutes?") that must not interleave: retry on Error::Unavailable.
    /// let mut tx = db.begin_with(TxOptions::SERIALIZABLE).await?;
    /// ```
    pub async fn begin_with(&self, options: TxOptions) -> Result<ScopedTx, DbError> {
        let mut tx = self.pool.begin().await?;
        if let Some(statement) = options.statement() {
            // A utility statement: runtime API on purpose (the macros cannot
            // describe it). The text is one of six constants.
            sqlx::query(statement).execute(&mut *tx).await?;
        }
        let user_id = self.ctx.user_id.to_string();
        let is_admin = if self.ctx.is_admin { "on" } else { "off" };
        sqlx::query!(
            "SELECT set_config('app.user_id', $1, true) AS user_id, \
                    set_config('app.is_admin', $2, true) AS is_admin, \
                    set_config('app.system', 'off', true) AS system",
            user_id,
            is_admin,
        )
        .fetch_one(&mut *tx)
        .await?;
        Ok(ScopedTx { tx, ctx: self.ctx })
    }
}

/// Transaction isolation level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Isolation {
    /// Postgres' default: each statement sees what was committed before it.
    #[default]
    ReadCommitted,
    /// One snapshot for the whole transaction.
    RepeatableRead,
    /// As if transactions ran one after another; conflicts fail with
    /// SQLSTATE 40001 (`Error::Unavailable`, safe to retry).
    Serializable,
}

/// Options for [`ScopedDb::begin_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxOptions {
    /// Isolation level.
    pub isolation: Isolation,
    /// Reject writes (GET handlers that want a guarantee).
    pub read_only: bool,
}

impl TxOptions {
    /// Serializable, read-write.
    pub const SERIALIZABLE: Self = Self {
        isolation: Isolation::Serializable,
        read_only: false,
    };

    /// Read committed, read-only.
    pub const READ_ONLY: Self = Self {
        isolation: Isolation::ReadCommitted,
        read_only: true,
    };

    fn statement(self) -> Option<&'static str> {
        match (self.isolation, self.read_only) {
            (Isolation::ReadCommitted, false) => None,
            (Isolation::ReadCommitted, true) => {
                Some("SET TRANSACTION ISOLATION LEVEL READ COMMITTED, READ ONLY")
            }
            (Isolation::RepeatableRead, false) => {
                Some("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            }
            (Isolation::RepeatableRead, true) => {
                Some("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            }
            (Isolation::Serializable, false) => {
                Some("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            }
            (Isolation::Serializable, true) => {
                Some("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ ONLY")
            }
        }
    }
}

/// An open transaction with the session context set. Derefs to
/// [`PgConnection`], so queries run as `query!(..).fetch_all(&mut *tx)`.
pub struct ScopedTx {
    tx: Transaction<'static, Postgres>,
    ctx: SessionContext,
}

impl fmt::Debug for ScopedTx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedTx").field("ctx", &self.ctx).finish()
    }
}

impl ScopedTx {
    /// The person this transaction acts for (fill `created_by`, audit actor).
    pub fn user_id(&self) -> Uuid {
        self.ctx.user_id
    }

    /// Whether the admin is acting (audit `via_admin`).
    pub fn is_admin(&self) -> bool {
        self.ctx.is_admin
    }

    /// Commits the change, its audit entry and its outbox event together.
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

impl Deref for ScopedTx {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        &self.tx
    }
}

impl DerefMut for ScopedTx {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}
