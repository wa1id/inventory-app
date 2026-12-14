//! The database types module code may use.
//!
//! Module crates depend on `thuis-kernel`, not on `thuis-db`, so the only
//! database handles they can name are these: a [`ScopedDb`] (received from the
//! API's `Db` extractor) and the [`ScopedTx`] it opens. There is no way from
//! here to a pool or a `SystemDb`.

pub use thuis_db::{DbError, Isolation, ScopedDb, ScopedTx, SessionContext, TxOptions};
