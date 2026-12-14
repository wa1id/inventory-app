//! The admin web console (`/admin`): requests as a browser makes them, with
//! the web session cookie, our Origin and the CSRF token.
//!
//! ```ignore
//! let app = TestApp::new().await;
//! let walid = app.db.admin("Walid").await;
//! let cookie = app.db.web_session(walid.id).await;
//! assert_eq!(app.console_get("/admin/people", &cookie).await.status, 200);
//! let r = app.console_post("/admin/spaces", &cookie, &[("name", "Garage")]).await;
//! assert_eq!(r.status, 303);
//! ```

use axum::body::Body;
use http::{Method, Request, header};
use thuis_kernel::SessionKind;
use thuis_kernel::identity::csrf;
use uuid::Uuid;

use crate::{TestApp, TestDb, TestResponse};

/// The origin [`TestApp`] serves (`THUIS_PUBLIC_ORIGIN`).
pub const ORIGIN: &str = "http://thuis.test";

/// The CSRF token a console page renders for this session token.
pub fn csrf_token(session_token: &str) -> String {
    csrf::token_for(session_token)
}

/// How a test console form post is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Csrf<'a> {
    /// The right `_csrf` field (a plain form).
    Field,
    /// The right `X-CSRF-Token` header (htmx, from `hx-headers`).
    Header,
    /// No token at all.
    Missing,
    /// This token in the `_csrf` field.
    Wrong(&'a str),
}

impl TestDb {
    /// A web (console) session for `user`; the token goes in the cookie.
    pub async fn web_session(&self, user: Uuid) -> String {
        self.session_of_kind(user, SessionKind::Web).await
    }
}

impl TestApp {
    /// `GET path` as the browser: the session cookie.
    pub async fn console_get(&self, path: &str, token: &str) -> TestResponse {
        self.get_with_cookie(path, token).await
    }

    /// `GET path` as htmx does it (`HX-Request: true`).
    pub async fn console_htmx_get(&self, path: &str, token: &str) -> TestResponse {
        let request = Request::builder()
            .uri(path)
            .header(header::COOKIE, cookie(token))
            .header("hx-request", "true")
            .body(Body::empty())
            .expect("request");
        self.request(request).await
    }

    /// A plain form post from a console page: cookie, our Origin, `_csrf`.
    pub async fn console_post(
        &self,
        path: &str,
        token: &str,
        fields: &[(&str, &str)],
    ) -> TestResponse {
        self.console_post_with(path, token, fields, Some(ORIGIN), Csrf::Field, false)
            .await
    }

    /// The same post sent by htmx: `HX-Request`, token in the header.
    pub async fn console_post_htmx(
        &self,
        path: &str,
        token: &str,
        fields: &[(&str, &str)],
    ) -> TestResponse {
        self.console_post_with(path, token, fields, Some(ORIGIN), Csrf::Header, true)
            .await
    }

    /// A file form sent by htmx (`multipart/form-data`): cookie, our Origin,
    /// `HX-Request` and the CSRF token in the header unless `csrf` is
    /// [`Csrf::Missing`] or [`Csrf::Wrong`] (then that token in the header).
    /// `files` are `(field, file name, content type, bytes)`.
    pub async fn console_upload(
        &self,
        path: &str,
        token: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &str, &[u8])],
        csrf: Csrf<'_>,
    ) -> TestResponse {
        const BOUNDARY: &str = "thuis-console-test-boundary";
        let mut body: Vec<u8> = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        for (name, file_name, content_type, bytes) in files {
            body.extend_from_slice(
                format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; \
                     filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::COOKIE, cookie(token))
            .header(header::ORIGIN, ORIGIN)
            .header("hx-request", "true")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={BOUNDARY}"),
            );
        match csrf {
            Csrf::Header | Csrf::Field => {
                builder = builder.header(csrf::HEADER, csrf_token(token));
            }
            Csrf::Wrong(wrong) => {
                builder = builder.header(csrf::HEADER, wrong);
            }
            Csrf::Missing => {}
        }
        self.request(builder.body(Body::from(body)).expect("request"))
            .await
    }

    /// A console form post with every part chosen (for the refusals).
    pub async fn console_post_with(
        &self,
        path: &str,
        token: &str,
        fields: &[(&str, &str)],
        origin: Option<&str>,
        csrf: Csrf<'_>,
        htmx: bool,
    ) -> TestResponse {
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        match csrf {
            Csrf::Field => {
                body.append_pair(csrf::FORM_FIELD, &csrf_token(token));
            }
            Csrf::Wrong(wrong) => {
                body.append_pair(csrf::FORM_FIELD, wrong);
            }
            Csrf::Header | Csrf::Missing => {}
        }
        for (name, value) in fields {
            body.append_pair(name, value);
        }
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::COOKIE, cookie(token))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        if csrf == Csrf::Header {
            builder = builder.header(csrf::HEADER, csrf_token(token));
        }
        if htmx {
            builder = builder.header("hx-request", "true");
        }
        self.request(builder.body(Body::from(body.finish())).expect("request"))
            .await
    }
}

fn cookie(token: &str) -> String {
    format!("{}={token}", thuis_api::extract::SESSION_COOKIE)
}
