//! The platform area end to end: files, links, the audit log, system status
//! and backup reports, settings. Full router, real database, row-level
//! security as `thuis_app`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod audit;
mod files;
mod gc;
mod links;
mod settings;
mod system;

use http::StatusCode;
use thuis_testkit::TestResponse;

/// A problem+json response with this status and code.
pub fn assert_problem(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(response.value()["code"], code, "{}", response.text());
}

/// The SQLSTATE of a database error (`42501`: permission denied).
pub fn sqlstate(err: &sqlx::Error) -> Option<String> {
    err.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
}
