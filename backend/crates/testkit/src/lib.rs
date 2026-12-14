//! Test helpers for every crate in the workspace.
//!
//! * [`TestDb`]: a fresh, fully migrated Postgres database per test (cloned
//!   from a template that is migrated once per migration set), with pools as
//!   `thuis_app` (row-level security applies) and as the superuser (for
//!   arranging data), dropped when the test ends.
//! * Fixtures on [`TestDb`]: [`TestDb::user`], [`TestDb::admin`],
//!   [`TestDb::shared_space`], [`TestDb::add_member`], [`TestDb::session`]
//!   (returns a bearer token), [`TestDb::grant_permission`].
//! * [`FakeClock`]: time that only moves when told to.
//! * [`TestApp`]: the full router against a test database; send requests
//!   with [`TestApp::get`] and friends (`tower::ServiceExt::oneshot`).
//! * [`demo::DemoModule`]: a tiny module with a migration, a route and a
//!   manifest, to exercise the module contract.
//!
//! Needs `THUIS_TEST_DATABASE_URL` (a superuser URL, set in
//! `.cargo/config.toml` for the dev container) and `scripts/dev-db.sh start`.
//!
//! Per-area fixtures go in `src/areas/<area>.rs` (one file per workstream).

// Test-only crate (a dev-dependency everywhere): failing loudly with a clear
// message is the point, so expect/panic are fine here.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::print_stderr
)]

mod app;
pub mod areas;
mod clock;
mod db;
pub mod demo;
mod fixtures;

pub use app::{TestApp, TestResponse};
pub use clock::FakeClock;
pub use db::{DEV_APP_PASSWORD, DEV_OWNER_PASSWORD, TestDb};
pub use fixtures::TestUser;
