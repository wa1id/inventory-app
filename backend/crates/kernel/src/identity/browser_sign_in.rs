//! Signing in to the console with a phone: the console's sign-in page shows
//! a QR code (`<origin>/sign-in/<code>`), the admin scans it in the app,
//! sees which browser is asking and approves, and the page opens the
//! console.
//!
//! ```text
//! browser ── GET /admin/sign-in ────────► a request: code (in the QR code) + this browser's cookie
//! phone   ── look {code} ───────────────► "Chrome on Mac wants to sign in"
//!         ── approve {code} ────────────► the request now has a person
//! browser ── POST /admin/sign-in/wait ──► web session for that person (once, this browser only)
//! ```
//!
//! * The code alone opens nothing: only the browser that asked holds the
//!   cookie the session is given to, and only an admin's app session can
//!   approve.
//! * Requests live [`MINUTES`] minutes, in memory only: a restart forgets
//!   them and the page asks again. At most [`MAX_WAITING`] at a time.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use chrono::{DateTime, Utc};
use thuis_db::{ScopedDb, SystemDb};
use uuid::Uuid;

use super::Identity;
use super::record::{self, Entry};
use super::session::{self, CreatedSession, Lifetime, NewSession};
use super::token::{self, BROWSER_SIGN_IN_PREFIX, Secret, constant_time_eq};
use crate::actor::{Actor, SessionKind};
use crate::error::{Error, Result};

/// How long a request waits for the phone.
pub const MINUTES: i64 = 5;
/// The most requests kept at once; a new one then replaces the oldest.
pub const MAX_WAITING: usize = 200;

/// A new request, for the page.
#[derive(Debug)]
pub struct Asked {
    /// Names the request when the page asks how it is going. Not a secret.
    pub id: Uuid,
    /// What the QR code holds.
    pub url: String,
    /// When the page needs a new one.
    pub expires_at: DateTime<Utc>,
}

/// What the phone shows before approving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    /// "Chrome on Mac".
    pub browser: String,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

/// How a request is going.
#[derive(Debug)]
pub enum Progress {
    /// Nobody approved it yet.
    Waiting,
    /// Approved: the new web session. The request is done.
    SignedIn(CreatedSession),
    /// Unknown, run out, or asked by another browser: ask again.
    Gone,
}

struct Request {
    code_hash: [u8; 32],
    browser_hash: [u8; 32],
    browser: String,
    expires_at: DateTime<Utc>,
    approved_by: Option<Uuid>,
}

/// The requests waiting for a phone.
#[derive(Default)]
pub(super) struct Requests(Mutex<HashMap<Uuid, Request>>);

enum Taken {
    Waiting,
    Approved { user_id: Uuid, browser: String },
    Gone,
}

impl Requests {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Request>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, id: Uuid, request: Request) {
        let now = Utc::now();
        let mut all = self.lock();
        all.retain(|_, r| r.expires_at > now);
        while all.len() >= MAX_WAITING {
            let Some(oldest) = all
                .iter()
                .min_by_key(|(_, r)| r.expires_at)
                .map(|(id, _)| *id)
            else {
                break;
            };
            all.remove(&oldest);
        }
        all.insert(id, request);
    }

    fn look(&self, code: &str) -> Option<Asking> {
        let (hash, now) = (token::hash(code), Utc::now());
        self.lock()
            .values()
            .find(|r| r.code_hash == hash && r.expires_at > now && r.approved_by.is_none())
            .map(|r| Asking {
                browser: r.browser.clone(),
                expires_at: r.expires_at,
            })
    }

    fn approve(&self, code: &str, user_id: Uuid) -> bool {
        let (hash, now) = (token::hash(code), Utc::now());
        let mut all = self.lock();
        let found = all
            .values_mut()
            .find(|r| r.code_hash == hash && r.expires_at > now && r.approved_by.is_none());
        match found {
            Some(request) => {
                request.approved_by = Some(user_id);
                true
            }
            None => false,
        }
    }

    /// The state of `id` for the browser holding `secret`; an approved
    /// request is removed.
    fn take(&self, id: Uuid, secret: &str) -> Taken {
        let now = Utc::now();
        let mut all = self.lock();
        let approved_by = match all.get(&id) {
            Some(r)
                if r.expires_at > now
                    && constant_time_eq(&token::hash(secret), &r.browser_hash) =>
            {
                r.approved_by
            }
            _ => return Taken::Gone,
        };
        let Some(user_id) = approved_by else {
            return Taken::Waiting;
        };
        match all.remove(&id) {
            Some(r) => Taken::Approved {
                user_id,
                browser: r.browser,
            },
            None => Taken::Gone,
        }
    }

    pub(super) fn prune(&self) {
        let now = Utc::now();
        self.lock().retain(|_, r| r.expires_at > now);
    }
}

/// The sign-in URL for a code, as the QR code holds it.
pub fn url(origin: &str, code: &str) -> String {
    format!("{}/sign-in/{code}", origin.trim_end_matches('/'))
}

/// The value of a new browser cookie for the sign-in page.
pub fn browser_secret() -> Result<Secret> {
    token::random()
}

/// Whether a cookie value can be one of ours (43 base64url characters), so
/// the page may keep using it for its next request.
pub fn is_browser_secret(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// "Chrome on Mac" from a `User-Agent`, for the phone's question and the
/// session list. Unknown parts are left out; nothing known is "Web browser".
pub fn browser_name(user_agent: &str) -> String {
    let first = |table: &[(&str, &'static str)]| {
        table
            .iter()
            .find(|(mark, _)| user_agent.contains(mark))
            .map(|(_, name)| *name)
    };
    // Order matters: Edge and Opera also say Chrome, and Chrome says Safari.
    let browser = first(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ])
    .unwrap_or("Web browser");
    let system = first(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Macintosh", "Mac"),
        ("Windows", "Windows"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    match system {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_owned(),
    }
}

fn gone() -> Error {
    Error::not_found("sign-in request").reason("identity.browser_sign_in_gone")
}

impl Identity {
    /// A new request of the browser that holds `browser_secret`.
    pub fn ask_browser_sign_in(&self, browser_secret: &str, user_agent: &str) -> Result<Asked> {
        let id = Uuid::now_v7();
        let code = token::generate(BROWSER_SIGN_IN_PREFIX)?;
        let expires_at = Utc::now() + chrono::Duration::minutes(MINUTES);
        self.browser_sign_ins.add(
            id,
            Request {
                code_hash: code.hash(),
                browser_hash: token::hash(browser_secret),
                browser: browser_name(user_agent),
                expires_at,
                approved_by: None,
            },
        );
        Ok(Asked {
            id,
            url: url(self.origin(), code.expose()),
            expires_at,
        })
    }

    /// Which browser a scanned code is for. Only the admin's app may look
    /// or approve: the console is for admins, and a console session must
    /// not be able to make itself another one.
    pub fn look_at_browser_sign_in(&self, actor: &Actor, code: &str) -> Result<Asking> {
        may_approve(actor)?;
        self.browser_sign_ins.look(code).ok_or_else(gone)
    }

    /// The admin approves: the browser is signed in as them the next time
    /// it asks. Once per request; audited.
    pub async fn approve_browser_sign_in(
        &self,
        db: &ScopedDb,
        actor: &Actor,
        code: &str,
    ) -> Result<()> {
        let asking = self.look_at_browser_sign_in(actor, code)?;
        let mut tx = db.begin().await?;
        record::audit_scoped(
            &mut tx,
            Entry {
                actor_id: Some(actor.user_id()),
                action: "identity.browser_sign_in.approved",
                entity: "session",
                entity_id: Some(actor.session_id()),
                via_admin: true,
                details: serde_json::json!({ "browser": asking.browser }),
            },
        )
        .await?;
        tx.commit().await?;
        if self.browser_sign_ins.approve(code, actor.user_id()) {
            Ok(())
        } else {
            Err(gone())
        }
    }

    /// How request `id` is going, for the browser that holds
    /// `browser_secret`. An approved one becomes a web session here, once,
    /// if the person who approved it is still an active admin.
    pub async fn finish_browser_sign_in(
        &self,
        db: &SystemDb,
        id: Uuid,
        browser_secret: &str,
    ) -> Result<Progress> {
        let (user_id, browser) = match self.browser_sign_ins.take(id, browser_secret) {
            Taken::Waiting => return Ok(Progress::Waiting),
            Taken::Gone => return Ok(Progress::Gone),
            Taken::Approved { user_id, browser } => (user_id, browser),
        };
        let mut tx = db.begin().await?;
        let allowed = sqlx::query_scalar!(
            "SELECT id FROM core.users \
             WHERE id = $1 AND is_admin AND status = 'active' AND kind = 'person' FOR SHARE",
            user_id,
        )
        .fetch_optional(&mut *tx)
        .await?
        .is_some();
        if !allowed {
            return Ok(Progress::Gone);
        }
        let session = session::create_with_lifetime(
            &mut tx,
            &NewSession {
                user_id,
                kind: SessionKind::Web,
                device_name: Some(&browser),
                platform: Some("web"),
                expires_at: None,
                scopes: &[],
            },
            Lifetime::web(),
        )
        .await?;
        record::audit_system(
            &mut tx,
            Entry {
                actor_id: Some(user_id),
                action: "identity.browser_sign_in.used",
                entity: "session",
                entity_id: Some(session.id),
                via_admin: false,
                details: serde_json::json!({ "browser": browser }),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(Progress::SignedIn(session))
    }
}

fn may_approve(actor: &Actor) -> Result<()> {
    actor.require_admin()?;
    if actor.session_kind() != SessionKind::App {
        return Err(Error::forbidden(
            "approve a browser's sign-in from the Thuis app",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(code: &str, secret: &str, minutes: i64) -> Request {
        Request {
            code_hash: token::hash(code),
            browser_hash: token::hash(secret),
            browser: "Chrome on Mac".to_owned(),
            expires_at: Utc::now() + chrono::Duration::minutes(minutes),
            approved_by: None,
        }
    }

    #[test]
    fn only_the_browser_that_asked_gets_in_and_only_once() {
        let all = Requests::default();
        let (id, admin) = (Uuid::now_v7(), Uuid::now_v7());
        all.add(id, request("code", "cookie", 5));
        assert!(matches!(all.take(id, "cookie"), Taken::Waiting));
        assert_eq!(all.look("code").unwrap().browser, "Chrome on Mac");
        assert!(!all.approve("another code", admin));
        assert!(all.approve("code", admin));
        // One approval; the code shows nothing any more.
        assert!(!all.approve("code", Uuid::now_v7()));
        assert_eq!(all.look("code"), None);
        assert!(matches!(all.take(id, "another cookie"), Taken::Gone));
        assert!(matches!(
            all.take(id, "cookie"),
            Taken::Approved { user_id, .. } if user_id == admin
        ));
        assert!(matches!(all.take(id, "cookie"), Taken::Gone));
    }

    #[test]
    fn requests_run_out_and_the_oldest_makes_room() {
        let all = Requests::default();
        let old = Uuid::now_v7();
        all.add(old, request("old", "cookie", -1));
        assert_eq!(all.look("old"), None);
        assert!(!all.approve("old", Uuid::now_v7()));
        assert!(matches!(all.take(old, "cookie"), Taken::Gone));

        for n in 0..=MAX_WAITING {
            let minutes = i64::try_from(n).unwrap() + 1;
            all.add(Uuid::now_v7(), request(&format!("code {n}"), "c", minutes));
        }
        assert_eq!(all.lock().len(), MAX_WAITING);
        assert_eq!(all.look("code 0"), None);
        assert!(all.look("code 1").is_some());
    }

    #[test]
    fn browsers_have_a_short_name() {
        for (agent, name) in [
            (
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
                "Chrome on Mac",
            ),
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0",
                "Edge on Windows",
            ),
            (
                "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0",
                "Firefox on Linux",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1",
                "Safari on iPhone",
            ),
            ("curl/8.5.0", "Web browser"),
            ("", "Web browser"),
        ] {
            assert_eq!(browser_name(agent), name);
        }
    }

    #[test]
    fn cookies_must_look_like_ours() {
        assert!(is_browser_secret(browser_secret().unwrap().expose()));
        assert!(!is_browser_secret(""));
        assert!(!is_browser_secret(&"a".repeat(44)));
        assert!(!is_browser_secret(&format!("{};", "a".repeat(42))));
    }
}
