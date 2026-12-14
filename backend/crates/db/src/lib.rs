//! Thuis database layer.
//!
//! Every query a person causes runs through a [`ScopedDb`]: its
//! [`begin`](ScopedDb::begin) opens a transaction and sets the row-level
//! security session context (`app.user_id`, `app.is_admin`) with
//! `set_config(..., true)`, so the setting dies with the transaction and a
//! pooled connection never leaks it to the next request.
//!
//! Kernel-internal work that happens before anyone is known (session-token
//! lookup, the job runner) uses a [`SystemDb`], which sets `app.system = 'on'`.
//! Only the policies of kernel tables honour that flag; `core.can_access`, which
//! guards every space-scoped table, does not.
//!
//! # Who may hold what
//!
//! * [`Database`] (the pool) is created by the binary and held privately by
//!   the API state and the kernel. It is the only way to obtain a
//!   [`ScopedDb`] or a [`SystemDb`].
//! * Module crates never depend on `thuis-db`: they get `ScopedDb`/`ScopedTx`
//!   through `thuis_kernel::db` and receive a `ScopedDb` from the API's `Db`
//!   extractor. A test in `thuis-testkit` enforces this.
//!
//! The migration runner lives in [`migrate`]; role bootstrap for dev and test
//! databases in [`bootstrap`].

pub mod bootstrap;
mod error;
mod listen;
pub mod migrate;
mod pool;
pub mod role;
mod scoped;
mod system;

pub use error::DbError;
pub use listen::{Listener, Wakeup};
pub use pool::{Database, PoolSettings};
pub use role::RoleCheck;
pub use scoped::{Isolation, ScopedDb, ScopedTx, SessionContext, TxOptions};
pub use system::{SystemDb, SystemTx};

/// Re-exported so callers name the same types the transactions deref to.
pub use sqlx::{PgConnection, PgPool, Postgres};
