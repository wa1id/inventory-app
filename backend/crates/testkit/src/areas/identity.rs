//! Identity fixtures: a cookie-keeping [`Browser`] that walks Thuis'
//! sign-in pages and redirects, and the PKCE helpers of app builds up to 20
//! (which open an invite in a web sheet and swap a code).
//!
//! ```ignore
//! let app = TestApp::new().await;
//! let mut browser = Browser::new(&app);
//! let page = browser.get("/admin/sign-in").await;
//! assert!(browser.cookie("__Host-thuis_browser").is_some());
//! ```

use axum::body::Body;
use http::{Method, Request, header};
use thuis_kernel::identity::token;
use uuid::Uuid;

use crate::{TestApp, TestResponse};

/// Thuis' origin in tests.
pub const APP_ORIGIN: &str = "http://thuis.test";
/// The redirect URI of app builds up to 20.
pub const APP_REDIRECT_URI: &str = thuis_kernel::identity::flow::APP_REDIRECT_URI;

/// A PKCE verifier and its S256 challenge, as the app makes them.
pub fn pkce_pair() -> (String, String) {
    let verifier = token::random().expect("random").expose().to_owned();
    let challenge = token::pkce_challenge(&verifier);
    (verifier, challenge)
}

/// The query string with which app builds up to 20 open an invite
/// (`/invite/<code>?...`).
pub fn app_invite_query(challenge: &str, state: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("client", "app")
        .append_pair("redirect_uri", APP_REDIRECT_URI)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state);
    query.finish()
}

/// A query parameter of an absolute (any scheme) or relative URL.
pub fn query_param(location: &str, name: &str) -> Option<String> {
    let url = url::Url::parse(location)
        .or_else(|_| url::Url::parse(&format!("http://x{location}")))
        .ok()?;
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

#[derive(Debug, Clone)]
struct Cookie {
    name: String,
    value: String,
    path: String,
}

/// A browser: keeps Thuis' cookies (`TestApp`, origin `http://thuis.test`).
#[derive(Debug)]
pub struct Browser<'a> {
    app: &'a TestApp,
    jar: Vec<Cookie>,
    /// Sent as `CF-Connecting-IP` (the rate limiter's client key).
    pub client_ip: String,
}

impl<'a> Browser<'a> {
    /// A browser with no cookies.
    pub fn new(app: &'a TestApp) -> Self {
        Self {
            app,
            jar: Vec::new(),
            client_ip: "198.51.100.1".to_owned(),
        }
    }

    /// The value of a cookie Thuis set.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.jar
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.value.as_str())
    }

    /// Names of the cookies Thuis set.
    pub fn cookie_names(&self) -> Vec<String> {
        self.jar.iter().map(|c| c.name.clone()).collect()
    }

    /// Forgets every cookie (another browser).
    pub fn clear_cookies(&mut self) {
        self.jar.clear();
    }

    /// `GET url` (Thuis path or `http://thuis.test/...`).
    pub async fn get(&mut self, url: &str) -> TestResponse {
        self.send(Method::GET, url, None, &[]).await
    }

    /// `GET url` with extra headers (sent after the jar's cookies).
    pub async fn get_with_headers(&mut self, url: &str, headers: &[(&str, &str)]) -> TestResponse {
        self.send(Method::GET, url, None, headers).await
    }

    /// `POST url` with a urlencoded body and extra headers.
    pub async fn post_form(
        &mut self,
        url: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> TestResponse {
        self.send(Method::POST, url, Some(body.to_owned()), headers)
            .await
    }

    async fn send(
        &mut self,
        method: Method,
        url: &str,
        form: Option<String>,
        extra: &[(&str, &str)],
    ) -> TestResponse {
        let path = url.strip_prefix(APP_ORIGIN).unwrap_or(url);
        assert!(path.starts_with('/'), "not a Thuis URL: {url}");
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("cf-connecting-ip", &self.client_ip);
        let path_only = path.split('?').next().unwrap_or(path);
        let cookies: Vec<String> = self
            .jar
            .iter()
            .filter(|c| path_only.starts_with(&c.path))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        if !cookies.is_empty() {
            builder = builder.header(header::COOKIE, cookies.join("; "));
        }
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        let body = match form {
            Some(form) => {
                builder = builder.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                Body::from(form)
            }
            None => Body::empty(),
        };
        let response = self.app.request(builder.body(body).expect("request")).await;
        for value in response.headers.get_all(header::SET_COOKIE) {
            self.store(value.to_str().expect("cookie header"));
        }
        response
    }

    fn store(&mut self, set_cookie: &str) {
        let mut parts = set_cookie.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.trim().split_once('=')) else {
            return;
        };
        let mut path = "/".to_owned();
        let mut delete = false;
        for attr in parts {
            let attr = attr.trim();
            if let Some(p) = attr.strip_prefix("Path=") {
                p.clone_into(&mut path);
            }
            if attr == "Max-Age=0" {
                delete = true;
            }
        }
        self.jar.retain(|c| !(c.name == name && c.path == path));
        if !delete {
            self.jar.push(Cookie {
                name: name.to_owned(),
                value: value.to_owned(),
                path,
            });
        }
    }
}

impl crate::TestDb {
    /// Sets a person's status (`invited`, `active`, `disabled`).
    pub async fn set_status(&self, user: Uuid, status: &str) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET status = $2 WHERE id = $1",
            user,
            status
        )
        .execute(&mut *tx)
        .await
        .expect("set status");
        tx.commit().await.expect("commit");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_params_are_read_from_custom_schemes() {
        assert_eq!(
            query_param("thuis://auth/callback?code=abc&state=s", "code").as_deref(),
            Some("abc")
        );
        assert_eq!(query_param("/x?y=1", "y").as_deref(), Some("1"));
    }
}
