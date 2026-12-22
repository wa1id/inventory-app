//! Getting in: with an invite (`POST /api/v1/auth/invite`, no other service
//! involved), or with Pocket ID: start (`/auth/login`), finish
//! (`/auth/callback`), and the iPhone app's code swap
//! (`POST /api/v1/auth/token`).
//!
//! App builds up to 20 open an invite in a web sheet (`/invite/<code>
//! ?client=app`) and expect the code swap: [`Identity::join_by_redirect`]
//! uses the invite up right there and sends them back with that code.
//!
//! ```text
//! browser/app ── /auth/login ──────────────► thuis: flow row (state, nonce, PKCE, browser cookie)
//!             ◄── 303 Pocket ID /authorize ─
//!             ── passkey at Pocket ID ─────►
//!             ── /auth/callback?code&state ► thuis: consume flow, swap code, check ID token,
//!                                                   find the person
//! web:        ◄── 303 return_to + thuis_session cookie
//! app:        ◄── 303 thuis://auth/callback?code=<60 s, one use>&state=<app state>
//! app         ── POST /api/v1/auth/token {code, code_verifier} ──► app session (bearer)
//! ```
//!
//! * The flow row is single use and lives 10 minutes. The callback must come
//!   from the browser that started it (a random cookie, hashed in the row),
//!   so nobody can sign someone else's browser into their own account.
//! * The app's code is bound to the app's PKCE challenge and redirect URI:
//!   another app claiming the `thuis://` scheme cannot redeem it.
//! * Unknown OIDC subjects are refused.

use thuis_db::{SystemDb, SystemTx};
use url::Url;
use uuid::Uuid;

use super::Identity;
use super::invites;
use super::oidc::{OidcClient, OidcError};
use super::session::{self, CreatedSession, Lifetime, NewSession};
use super::token::{self, APP_CODE_PREFIX, constant_time_eq};
use crate::actor::SessionKind;
use crate::error::{Error, Result};

/// How long a sign-in may take between start and callback.
pub const FLOW_MINUTES: i32 = 10;
/// How long the app's one-time code works.
pub const APP_CODE_SECONDS: i32 = 60;

/// Who is signing in, and where they go afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Client {
    /// The web console: a cookie session, then `return_to` (a checked local
    /// path).
    Web {
        /// Where to go afterwards.
        return_to: String,
    },
    /// The iPhone app (ASWebAuthenticationSession).
    App {
        /// One of `THUIS_OIDC_APP_REDIRECT_URIS`.
        redirect_uri: String,
        /// The app's PKCE S256 challenge.
        code_challenge: String,
        /// Echoed back to the app, if given.
        state: Option<String>,
    },
}

/// A started sign-in: send the browser to `location` and set the browser
/// binding cookie (named after `state_tag`, so sign-ins in two tabs do not
/// clash) to `browser_binding`.
#[derive(Debug)]
pub struct Started {
    /// Pocket ID's authorize URL.
    pub location: String,
    /// The value of the short-lived cookie that ties the callback to this
    /// browser.
    pub browser_binding: token::Secret,
    /// [`state_tag`] of this sign-in's `state`.
    pub state_tag: String,
}

/// A short, non-secret tag derived from a sign-in's `state` (16 hex
/// characters of its SHA-256): the start and the callback both know it, so
/// it names the browser-binding cookie.
pub fn state_tag(state: &str) -> String {
    token::hash(state)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Why a sign-in did not work. [`Failure::code`] is what the app receives
/// as `error=` on its redirect URI; the web shows a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Sign-in with Pocket ID is not configured.
    NotSetUp,
    /// Pocket ID (or the database) is unreachable; try again later.
    Unavailable,
    /// The invite is unknown, used, revoked or expired.
    InviteInvalid,
    /// This Pocket ID account belongs to nobody in the household.
    NotInvited,
    /// The person is switched off.
    AccountDisabled,
    /// The person cancelled at Pocket ID.
    Cancelled,
    /// The sign-in is unknown, used, too old, or from another browser.
    Expired,
    /// Pocket ID's answer did not check out.
    Failed,
    /// The app sent unusable parameters (redirect URI, PKCE challenge).
    BadRequest,
}

impl Failure {
    /// Stable code for clients.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotSetUp => "not_set_up",
            Self::Unavailable => "temporarily_unavailable",
            Self::InviteInvalid => "invite_invalid",
            Self::NotInvited => "not_invited",
            Self::AccountDisabled => "account_disabled",
            Self::Cancelled => "access_denied",
            Self::Expired => "expired",
            Self::Failed => "sign_in_failed",
            Self::BadRequest => "invalid_request",
        }
    }
}

/// The callback's query parameters.
#[derive(Debug, Clone, Copy, Default)]
pub struct Callback<'a> {
    /// `state`.
    pub state: Option<&'a str>,
    /// `code`.
    pub code: Option<&'a str>,
    /// `error` (the person cancelled, or Pocket ID refused).
    pub error: Option<&'a str>,
    /// `iss` (RFC 9207), checked when present.
    pub iss: Option<&'a str>,
}

/// A finished sign-in.
#[derive(Debug)]
pub enum Finished {
    /// Set the session cookie, then go to `location`.
    Web {
        /// The new web session.
        session: CreatedSession,
        /// A local path.
        location: String,
    },
    /// Go back to the app (with a code, or with `error=`).
    App {
        /// `thuis://auth/callback?...`.
        location: String,
    },
}

/// The app's code swap.
#[derive(Debug, Clone, Copy)]
pub struct AppCodeRequest<'a> {
    /// From the redirect.
    pub code: &'a str,
    /// The app's PKCE verifier.
    pub code_verifier: &'a str,
    /// "Sam's iPhone".
    pub device_name: Option<&'a str>,
    /// "ios", "ipados".
    pub platform: Option<&'a str>,
}

/// A signed-in app.
#[derive(Debug, Clone)]
pub struct AppSignIn {
    /// The person.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// The household admin.
    pub is_admin: bool,
    /// The new app session (bearer token, shown once).
    pub session: CreatedSession,
}

/// An app joining with an invite.
#[derive(Debug, Clone, Copy)]
pub struct JoinRequest<'a> {
    /// From the QR code.
    pub code: &'a str,
    /// "Sam's iPhone".
    pub device_name: Option<&'a str>,
    /// "ios", "ipados".
    pub platform: Option<&'a str>,
}

struct Flow {
    browser_hash: Vec<u8>,
    nonce_hash: Vec<u8>,
    pkce_verifier: String,
    client: String,
    return_to: Option<String>,
    app_redirect_uri: Option<String>,
    app_code_challenge: Option<String>,
    app_state: Option<String>,
}

fn fail(err: impl std::fmt::Display) -> Failure {
    tracing::error!(error = %err, "sign-in failed on the server");
    Failure::Unavailable
}

fn oidc_fail(err: OidcError) -> Failure {
    match err {
        OidcError::Unavailable(_) => {
            tracing::warn!(error = %err, "sign-in: Pocket ID unavailable");
            Failure::Unavailable
        }
        OidcError::Rejected(_) | OidcError::InvalidToken(_) => {
            tracing::warn!(error = %err, "sign-in refused");
            Failure::Failed
        }
    }
}

impl Identity {
    /// Checks the app's parameters: an allowed redirect URI (exact match), a
    /// well-formed S256 challenge, a short printable state.
    pub fn app_client(
        &self,
        redirect_uri: Option<&str>,
        code_challenge: Option<&str>,
        code_challenge_method: Option<&str>,
        state: Option<&str>,
    ) -> Result<Client, Failure> {
        let redirect_uri = redirect_uri
            .filter(|uri| self.app_redirect_uris.iter().any(|allowed| allowed == uri))
            .ok_or(Failure::BadRequest)?;
        let code_challenge = code_challenge
            .filter(|c| token::is_pkce_value(c))
            .ok_or(Failure::BadRequest)?;
        if !matches!(code_challenge_method, None | Some("S256")) {
            return Err(Failure::BadRequest);
        }
        if let Some(state) = state
            && (state.len() > 200 || !state.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(Failure::BadRequest);
        }
        Ok(Client::App {
            redirect_uri: redirect_uri.to_owned(),
            code_challenge: code_challenge.to_owned(),
            state: state.map(str::to_owned),
        })
    }

    /// Uses an invite and signs the app in as its person, in one
    /// transaction. `None` when the invite does not work (unknown, used,
    /// revoked, expired).
    pub async fn join(
        &self,
        db: &SystemDb,
        request: &JoinRequest<'_>,
    ) -> Result<Option<AppSignIn>> {
        let mut tx = db.begin().await?;
        let Some(joined) = invites::redeem(&mut tx, request.code).await? else {
            return Ok(None);
        };
        let session = session::create_app(
            &mut tx,
            joined.user_id,
            request.device_name,
            request.platform,
        )
        .await?;
        tx.commit().await?;
        self.forget_invite_code(joined.invite_id);
        Ok(Some(AppSignIn {
            user_id: joined.user_id,
            display_name: joined.display_name,
            is_admin: joined.is_admin,
            session,
        }))
    }

    /// Uses an invite for an app build that opens it in a web sheet (up to
    /// build 20) and returns where to send the sheet: the app's redirect
    /// URI with a one-time code for `POST /api/v1/auth/token`, or with
    /// `error=`. `client` comes from [`Identity::app_client`].
    pub async fn join_by_redirect(
        &self,
        db: &SystemDb,
        client: &Client,
        invite_code: &str,
    ) -> Result<String, Failure> {
        let Client::App {
            redirect_uri,
            code_challenge,
            state,
        } = client
        else {
            return Err(Failure::BadRequest);
        };
        let back = |params: &[(&str, &str)]| app_location(redirect_uri, params, state.as_deref());
        let mut tx = db.begin().await.map_err(fail)?;
        let Some(joined) = invites::redeem(&mut tx, invite_code).await.map_err(fail)? else {
            return Ok(back(&[("error", Failure::InviteInvalid.code())]));
        };
        let code = app_code(&mut tx, joined.user_id, code_challenge, redirect_uri).await?;
        tx.commit().await.map_err(fail)?;
        self.forget_invite_code(joined.invite_id);
        Ok(back(&[("code", code.expose())]))
    }

    /// Starts a sign-in with Pocket ID.
    pub async fn start_sign_in(&self, db: &SystemDb, client: Client) -> Result<Started, Failure> {
        let oidc = self.oidc.as_ref().ok_or(Failure::NotSetUp)?;
        let state = token::random().map_err(fail)?;
        let nonce = token::random().map_err(fail)?;
        let verifier = token::random().map_err(fail)?;
        let binding = token::random().map_err(fail)?;
        let challenge = token::pkce_challenge(verifier.expose());
        let authorize = oidc
            .authorize_url(state.expose(), nonce.expose(), &challenge)
            .await
            .map_err(oidc_fail)?;

        let (kind, return_to, app_redirect, app_challenge, app_state) = match &client {
            Client::Web { return_to } => ("web", Some(return_to.as_str()), None, None, None),
            Client::App {
                redirect_uri,
                code_challenge,
                state,
            } => (
                "app",
                None,
                Some(redirect_uri.as_str()),
                Some(code_challenge.as_str()),
                state.as_deref(),
            ),
        };
        let mut tx = db.begin().await.map_err(fail)?;
        sqlx::query!(
            "INSERT INTO core.auth_flows \
                 (state_hash, browser_hash, nonce_hash, pkce_verifier, client, return_to, \
                  app_redirect_uri, app_code_challenge, app_state, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, \
                     now() + $10::int * interval '1 minute')",
            &state.hash()[..],
            &binding.hash()[..],
            &nonce.hash()[..],
            verifier.expose(),
            kind,
            return_to,
            app_redirect,
            app_challenge,
            app_state,
            FLOW_MINUTES,
        )
        .execute(&mut *tx)
        .await
        .map_err(fail)?;
        tx.commit().await.map_err(fail)?;
        Ok(Started {
            location: authorize.to_string(),
            browser_binding: binding,
            state_tag: state_tag(state.expose()),
        })
    }

    /// Finishes a sign-in at the callback. `browser_binding` is the cookie
    /// set by [`Identity::start_sign_in`]. For the app, failures after the
    /// sign-in is known come back as a redirect to the app with `error=`.
    pub async fn finish_sign_in(
        &self,
        db: &SystemDb,
        callback: &Callback<'_>,
        browser_binding: Option<&str>,
    ) -> Result<Finished, Failure> {
        let oidc = self.oidc.as_ref().ok_or(Failure::NotSetUp)?;
        let state = callback
            .state
            .filter(|s| !s.is_empty() && s.len() <= 200)
            .ok_or(Failure::Expired)?;

        // Single use: the flow is consumed before anything else happens.
        let mut tx = db.begin().await.map_err(fail)?;
        let flow = sqlx::query_as!(
            Flow,
            "UPDATE core.auth_flows SET used_at = now() \
             WHERE state_hash = $1 AND used_at IS NULL AND expires_at > now() \
             RETURNING browser_hash, nonce_hash, pkce_verifier, client, return_to, \
                       app_redirect_uri, app_code_challenge, app_state",
            &token::hash(state)[..],
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(fail)?;
        tx.commit().await.map_err(fail)?;
        let flow = flow.ok_or(Failure::Expired)?;

        let same_browser =
            browser_binding.is_some_and(|b| constant_time_eq(&token::hash(b), &flow.browser_hash));
        if !same_browser {
            tracing::info!("sign-in callback arrived in another browser; refused");
            return Err(Failure::Expired);
        }

        match self.complete(db, oidc, &flow, callback).await {
            Ok(done) => Ok(done),
            Err(failure) => match app_target(&flow) {
                Some((uri, state)) => Ok(Finished::App {
                    location: app_location(uri, &[("error", failure.code())], state),
                }),
                None => Err(failure),
            },
        }
    }

    async fn complete(
        &self,
        db: &SystemDb,
        oidc: &OidcClient,
        flow: &Flow,
        callback: &Callback<'_>,
    ) -> Result<Finished, Failure> {
        if let Some(error) = callback.error {
            return Err(if error == "access_denied" {
                Failure::Cancelled
            } else {
                tracing::warn!(error = %error.chars().take(60).collect::<String>(), "Pocket ID returned an error");
                Failure::Failed
            });
        }
        if let Some(iss) = callback.iss
            && iss.trim_end_matches('/') != oidc.issuer()
        {
            return Err(Failure::Failed);
        }
        let code = callback
            .code
            .filter(|c| !c.is_empty() && c.len() <= 2048)
            .ok_or(Failure::Failed)?;
        let identity = oidc
            .redeem(code, &flow.pkce_verifier, &flow.nonce_hash)
            .await
            .map_err(oidc_fail)?;

        let mut tx = db.begin().await.map_err(fail)?;
        let user_id = find_by_subject(&mut tx, &identity.subject).await?;

        let finished = match app_target(flow) {
            None => {
                let session = session::create_with_lifetime(
                    &mut tx,
                    &NewSession {
                        user_id,
                        kind: SessionKind::Web,
                        device_name: None,
                        platform: Some("web"),
                        expires_at: None,
                        scopes: &[],
                    },
                    Lifetime::web(),
                )
                .await
                .map_err(fail)?;
                let location = flow
                    .return_to
                    .clone()
                    .unwrap_or_else(|| super::redirect::DEFAULT_RETURN_TO.to_owned());
                Finished::Web { session, location }
            }
            Some((redirect_uri, app_state)) => {
                let challenge = flow.app_code_challenge.as_deref().ok_or(Failure::Failed)?;
                let code = app_code(&mut tx, user_id, challenge, redirect_uri).await?;
                Finished::App {
                    location: app_location(redirect_uri, &[("code", code.expose())], app_state),
                }
            }
        };
        tx.commit().await.map_err(fail)?;
        Ok(finished)
    }

    /// Swaps the app's one-time code for an app session. The code is used
    /// up by the first attempt, right or wrong.
    pub async fn redeem_app_code(
        &self,
        db: &SystemDb,
        request: &AppCodeRequest<'_>,
    ) -> Result<AppSignIn> {
        if !token::is_pkce_value(request.code_verifier) {
            return Err(Error::invalid(
                "code_verifier must be 43 to 128 letters, digits, '-', '.', '_' or '~'",
            ));
        }
        if request.code.is_empty() || request.code.len() > 200 {
            return Err(Error::Unauthenticated);
        }
        let mut tx = db.begin().await?;
        let row = sqlx::query!(
            "UPDATE core.app_auth_codes SET used_at = now() \
             WHERE code_hash = $1 AND used_at IS NULL AND expires_at > now() \
             RETURNING user_id, code_challenge",
            &token::hash(request.code)[..],
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Err(Error::Unauthenticated);
        };
        let challenge = token::pkce_challenge(request.code_verifier);
        if !constant_time_eq(challenge.as_bytes(), row.code_challenge.as_bytes()) {
            tx.commit().await?;
            tracing::warn!("an app sign-in code came with the wrong PKCE verifier; code used up");
            return Err(Error::Unauthenticated);
        }
        let user = sqlx::query!(
            "SELECT display_name, is_admin FROM core.users \
             WHERE id = $1 AND status = 'active' AND kind = 'person'",
            row.user_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(user) = user else {
            tx.commit().await?;
            return Err(Error::forbidden("this account is switched off"));
        };
        let session =
            session::create_app(&mut tx, row.user_id, request.device_name, request.platform)
                .await?;
        tx.commit().await?;
        Ok(AppSignIn {
            user_id: row.user_id,
            display_name: user.display_name,
            is_admin: user.is_admin,
            session,
        })
    }
}

/// Stores a one-time code for the app (60 seconds, one use, bound to its
/// PKCE challenge) that signs in `user_id`.
async fn app_code(
    tx: &mut SystemTx,
    user_id: Uuid,
    challenge: &str,
    redirect_uri: &str,
) -> Result<token::Secret, Failure> {
    let code = token::generate(APP_CODE_PREFIX).map_err(fail)?;
    sqlx::query!(
        "INSERT INTO core.app_auth_codes \
             (code_hash, user_id, code_challenge, redirect_uri, expires_at) \
         VALUES ($1, $2, $3, $4, now() + $5::int * interval '1 second')",
        &code.hash()[..],
        user_id,
        challenge,
        redirect_uri,
        APP_CODE_SECONDS,
    )
    .execute(&mut **tx)
    .await
    .map_err(fail)?;
    Ok(code)
}

async fn find_by_subject(tx: &mut SystemTx, subject: &str) -> Result<Uuid, Failure> {
    let user = sqlx::query!(
        "SELECT id, status, kind FROM core.users WHERE oidc_sub = $1",
        subject
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(fail)?
    .ok_or(Failure::NotInvited)?;
    if user.kind != "person" || user.status != "active" {
        return Err(Failure::AccountDisabled);
    }
    Ok(user.id)
}

fn app_target(flow: &Flow) -> Option<(&str, Option<&str>)> {
    (flow.client == "app")
        .then_some(flow.app_redirect_uri.as_deref())
        .flatten()
        .map(|uri| (uri, flow.app_state.as_deref()))
}

/// `redirect_uri` with `params` and the app's `state` added to its query.
fn app_location(redirect_uri: &str, params: &[(&str, &str)], state: Option<&str>) -> String {
    match Url::parse(redirect_uri) {
        Ok(mut url) => {
            {
                let mut query = url.query_pairs_mut();
                for (k, v) in params {
                    query.append_pair(k, v);
                }
                if let Some(state) = state {
                    query.append_pair("state", state);
                }
            }
            url.to_string()
        }
        // Allow-listed URIs always parse (checked at start-up).
        Err(_) => redirect_uri.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_locations_carry_code_and_state() {
        assert_eq!(
            app_location("thuis://auth/callback", &[("code", "abc")], Some("s 1")),
            "thuis://auth/callback?code=abc&state=s+1"
        );
        assert_eq!(
            app_location("thuis://auth/callback", &[("error", "expired")], None),
            "thuis://auth/callback?error=expired"
        );
    }

    #[test]
    fn state_tags_are_short_hex() {
        let tag = state_tag("abc");
        assert_eq!(tag.len(), 16);
        assert!(tag.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(tag, state_tag("abc"));
        assert_ne!(tag, state_tag("abd"));
    }
}
