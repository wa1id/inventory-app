//! Fixtures of the platform workstream: uploads, sample files, settings and
//! status rows, notifications sent to a person.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use http::{Method, Request, header};
use serde_json::Value;
use thuis_kernel::files::FileStore;
use uuid::Uuid;

use crate::{TestApp, TestDb, TestResponse};

/// Small valid files of each accepted type (and some that are refused).
pub mod samples {
    /// A PNG header with the given size (enough to be sniffed and measured).
    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
        out
    }

    /// A tiny PDF; `marker` makes different contents.
    pub fn pdf(marker: &str) -> Vec<u8> {
        format!("%PDF-1.7\n% {marker}\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n")
            .into_bytes()
    }

    /// Plain UTF-8 text.
    pub fn text(content: &str) -> Vec<u8> {
        content.as_bytes().to_vec()
    }

    /// A ZIP header: not an accepted type.
    pub fn zip() -> Vec<u8> {
        b"PK\x03\x04\x14\0\0\0\x08\0\0\0!\0".repeat(8)
    }

    /// HTML with a script: text-like but carrying a NUL so it is refused.
    pub fn binary_text() -> Vec<u8> {
        b"<html><script>alert(1)</script>\0</html>".to_vec()
    }
}

impl TestApp {
    /// `POST /api/v1/files?space_id=` with `bytes` as the body and `name`
    /// percent-encoded in `X-File-Name`.
    pub async fn upload(
        &self,
        token: &str,
        space_id: Uuid,
        name: Option<&str>,
        bytes: &[u8],
    ) -> TestResponse {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/files?space_id={space_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, bytes.len());
        if let Some(name) = name {
            builder = builder.header("x-file-name", percent_encode(name));
        }
        self.request(builder.body(Body::from(bytes.to_vec())).expect("request"))
            .await
    }

    /// Any method with `If-Match: "<version>"` and an optional JSON body.
    pub async fn send_if_match(
        &self,
        method: Method,
        path: &str,
        token: &str,
        version: i32,
        json: Option<&Value>,
    ) -> TestResponse {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::IF_MATCH, format!("\"{version}\""));
        let body = match json {
            Some(value) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(value).expect("serialise body"))
            }
            None => Body::empty(),
        };
        self.request(builder.body(body).expect("request")).await
    }

    /// The file store the application uses.
    pub fn file_store(&self) -> Arc<FileStore> {
        self.state()
            .services()
            .require::<FileStore>()
            .expect("file store")
    }

    /// `THUIS_FILES_DIR` of this application (a directory per test database).
    pub fn files_dir(&self) -> PathBuf {
        self.state().config().storage.files_dir.clone()
    }

    /// Number of blob files on disk (temp files not counted).
    pub fn blob_count(&self) -> usize {
        fn walk(dir: &std::path::Path, depth: u8) -> usize {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return 0;
            };
            entries
                .flatten()
                .filter(|e| depth > 0 || e.file_name() != "tmp")
                .map(|e| {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path, depth + 1)
                    } else {
                        usize::from(depth == 2)
                    }
                })
                .sum()
        }
        walk(&self.files_dir(), 0)
    }
}

fn percent_encode(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A `core.system_status` row, as the tests look at it.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusRow {
    /// `ok`, `warning`, `failed`, `unknown`.
    pub status: String,
    /// Last success.
    pub last_ok_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Last error text.
    pub last_error: Option<String>,
    /// Open incident since.
    pub incident_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Details.
    pub details: Value,
}

impl TestDb {
    /// The status row of `check`, if any.
    pub async fn status_row(&self, check: &str) -> Option<StatusRow> {
        let mut tx = self.system().begin().await.expect("begin");
        let row = sqlx::query_as!(
            StatusRow,
            "SELECT status, last_ok_at, last_error, incident_at, details \
             FROM core.system_status WHERE check_name = $1",
            check
        )
        .fetch_optional(&mut *tx)
        .await
        .expect("status row");
        tx.commit().await.expect("commit");
        row
    }

    /// Notifications of `user`, oldest first, as `(kind, title, body, data)`.
    pub async fn notifications_of(&self, user: Uuid) -> Vec<(String, String, String, Value)> {
        let mut tx = self.system().begin().await.expect("begin");
        let rows = sqlx::query!(
            "SELECT kind, title, body, data FROM core.notifications \
             WHERE user_id = $1 ORDER BY created_at, id",
            user
        )
        .fetch_all(&mut *tx)
        .await
        .expect("notifications");
        tx.commit().await.expect("commit");
        rows.into_iter()
            .map(|r| (r.kind, r.title, r.body, r.data))
            .collect()
    }

    /// Soft-deletes a file `days` ago (as the system identity; bypasses the
    /// API so tests can age a deletion).
    pub async fn age_file_deletion(&self, file: Uuid, days: i32) {
        let mut tx = self
            .database()
            .scoped(thuis_kernel::acting::system())
            .begin()
            .await
            .expect("begin");
        sqlx::query!(
            "UPDATE core.files SET deleted_at = now() - make_interval(days => $2) WHERE id = $1",
            file,
            days
        )
        .execute(&mut *tx)
        .await
        .expect("age deletion");
        tx.commit().await.expect("commit");
    }
}
