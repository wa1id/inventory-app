//! Sign-in flows: start (`/auth/login`, `/invite/<code>`), finish
//! (`/auth/callback`), and the iPhone app's code swap
//! (`POST /api/v1/auth/token`).
//!
//! ```text
//! browser/app ── /auth/login ──────────────► thuis: flow row (state, nonce, PKCE, browser cookie)
//!             ◄── 303 Pocket ID /authorize ─
//!             ── passkey at Pocket ID ─────►
//!             ── /auth/callback?code&state ► thuis: consume flow, swap code, check ID token,
//!                                                   redeem invite (if any), find the person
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
//! * Unknown OIDC subjects are refused unless the sign-in carries an invite.

use std::time::Duration as StdDuration;

use thuis_db::{SystemDb, SystemTx};
use url::Url;
use uuid::Uuid;

use super::Identity;
use super::invites::{self, OpenInvite};
use super::oidc::{self, OidcClient, OidcError};
use super::pocket_id::{self, PocketIdApi};
use super::record::{self, Entry};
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
    /// Pocket ID (its authorize URL, or its one-time code page for a
    /// newcomer whose account Thuis just created).
    pub location: String,
    /// The value of the short-lived cookie that ties the callback to this
    /// browser.
    pub browser_binding: token::Secret,
    /// [`state_tag`] of this sign-in's `state`.
    pub state_tag: String,
    /// Set when this start minted a Pocket ID one-time code for a newcomer's
    /// invite: the value of the invite's browser cookie (named after
    /// [`invite_tag`]), which later opens of the invite must present to get
    /// another code.
    pub invite_browser: Option<InviteBrowser>,
}

/// The cookie that binds an invite's Pocket ID one-time codes to the first
/// browser that opened it.
#[derive(Debug)]
pub struct InviteBrowser {
    /// The cookie's value.
    pub value: token::Secret,
    /// How long the cookie is needed: until the invite expires.
    pub max_age_seconds: i64,
}

/// A short, non-secret tag derived from an invite code (16 hex characters
/// of its SHA-256), naming that invite's browser cookie.
pub fn invite_tag(code: &str) -> String {
    state_tag(code)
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
    /// The invite was opened in another browser first; only that one may
    /// continue (a newcomer's Pocket ID code goes to one browser only).
    InviteInUse,
    /// This Pocket ID account belongs to nobody in the household.
    NotInvited,
    /// The person is switched off.
    AccountDisabled,
    /// This Pocket ID account is already linked to someone else.
    AccountInUse,
    /// The invite made a Pocket ID account, and another one signed in.
    WrongAccount,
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
            Self::InviteInUse => "invite_in_use",
            Self::NotInvited => "not_invited",
            Self::AccountDisabled => "account_disabled",
            Self::AccountInUse => "account_in_use",
            Self::WrongAccount => "wrong_account",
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
        /// A local path, or Pocket ID's page for adding a passkey.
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
    /// The person still has to add a passkey: open this page in
    /// ASWebAuthenticationSession.
    pub passkey_setup_url: Option<String>,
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
    invite_id: Option<Uuid>,
}

struct Resolved {
    user_id: Uuid,
    passkey_setup: bool,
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

    /// Whether opening this invite in a browser makes a Pocket ID one-time
    /// code and binds the invite to that browser (a newcomer's invite, with
    /// Pocket ID's admin API on). The web asks for a button press first,
    /// so a link preview, which only GETs, cannot take the invite for
    /// itself. [`Failure::InviteInvalid`] when the invite does not work.
    pub async fn invite_mints_code(&self, db: &SystemDb, code: &str) -> Result<bool, Failure> {
        if self.oidc.is_none() {
            return Err(Failure::NotSetUp);
        }
        let mut tx = db.begin().await.map_err(fail)?;
        let found = invites::find_open(&mut tx, code).await.map_err(fail)?;
        tx.commit().await.map_err(fail)?;
        let invite = found.ok_or(Failure::InviteInvalid)?;
        Ok(self.pocket_id.is_some() && invite.new_person)
    }

    /// Starts a sign-in, optionally carrying an invite code and the
    /// invite's browser cookie ([`invite_tag`]) if the browser has one.
    pub async fn start_sign_in(
        &self,
        db: &SystemDb,
        client: Client,
        invite_code: Option<&str>,
        invite_browser: Option<&str>,
    ) -> Result<Started, Failure> {
        let oidc = self.oidc.as_ref().ok_or(Failure::NotSetUp)?;
        let invite = match invite_code {
            Some(code) => {
                let mut tx = db.begin().await.map_err(fail)?;
                let found = invites::find_open(&mut tx, code).await.map_err(fail)?;
                tx.commit().await.map_err(fail)?;
                Some(found.ok_or(Failure::InviteInvalid)?)
            }
            None => None,
        };

        let state = token::random().map_err(fail)?;
        let nonce = token::random().map_err(fail)?;
        let verifier = token::random().map_err(fail)?;
        let binding = token::random().map_err(fail)?;
        let challenge = token::pkce_challenge(verifier.expose());
        let authorize = oidc
            .authorize_url(state.expose(), nonce.expose(), &challenge)
            .await
            .map_err(oidc_fail)?;

        let mut location = authorize.to_string();
        let mut bound_browser = None;
        if let (Some(invite), Some(pocket)) = (&invite, &self.pocket_id)
            && invite.new_person
        {
            let (code_page, browser) =
                provision(db, oidc, pocket, invite, &authorize, invite_browser).await?;
            location = code_page;
            bound_browser = Some(browser);
        }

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
                  app_redirect_uri, app_code_challenge, app_state, invite_id, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                     now() + $11::int * interval '1 minute')",
            &state.hash()[..],
            &binding.hash()[..],
            &nonce.hash()[..],
            verifier.expose(),
            kind,
            return_to,
            app_redirect,
            app_challenge,
            app_state,
            invite.as_ref().map(|i| i.id),
            FLOW_MINUTES,
        )
        .execute(&mut *tx)
        .await
        .map_err(fail)?;
        tx.commit().await.map_err(fail)?;
        Ok(Started {
            location,
            browser_binding: binding,
            state_tag: state_tag(state.expose()),
            invite_browser: bound_browser,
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
                       app_redirect_uri, app_code_challenge, app_state, invite_id",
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
        let resolved = match flow.invite_id {
            Some(invite_id) => self.redeem_invite(&mut tx, invite_id, &identity).await?,
            None => find_by_subject(&mut tx, &identity.subject).await?,
        };

        let finished = match app_target(flow) {
            None => {
                let session = session::create_with_lifetime(
                    &mut tx,
                    &NewSession {
                        user_id: resolved.user_id,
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
                let location = if resolved.passkey_setup {
                    pocket_id::passkey_setup_url(oidc.issuer())
                } else {
                    flow.return_to
                        .clone()
                        .unwrap_or_else(|| super::redirect::DEFAULT_RETURN_TO.to_owned())
                };
                Finished::Web { session, location }
            }
            Some((redirect_uri, app_state)) => {
                let challenge = flow.app_code_challenge.as_deref().ok_or(Failure::Failed)?;
                let code = token::generate(APP_CODE_PREFIX).map_err(fail)?;
                sqlx::query!(
                    "INSERT INTO core.app_auth_codes \
                         (code_hash, user_id, code_challenge, redirect_uri, passkey_setup, expires_at) \
                     VALUES ($1, $2, $3, $4, $5, now() + $6::int * interval '1 second')",
                    &code.hash()[..],
                    resolved.user_id,
                    challenge,
                    redirect_uri,
                    resolved.passkey_setup,
                    APP_CODE_SECONDS,
                )
                .execute(&mut *tx)
                .await
                .map_err(fail)?;
                Finished::App {
                    location: app_location(redirect_uri, &[("code", code.expose())], app_state),
                }
            }
        };
        tx.commit().await.map_err(fail)?;
        if let Some(invite_id) = flow.invite_id {
            self.forget_invite_code(invite_id);
        }
        Ok(finished)
    }

    async fn redeem_invite(
        &self,
        tx: &mut SystemTx,
        invite_id: Uuid,
        identity: &oidc::Identity,
    ) -> Result<Resolved, Failure> {
        let consumed = invites::consume(tx, invite_id)
            .await
            .map_err(fail)?
            .ok_or(Failure::InviteInvalid)?;
        // Returning early drops (rolls back) the transaction: the invite
        // stays usable for the right person.
        if let Some(expected) = &consumed.provider_user_id
            && expected != &identity.subject
        {
            return Err(Failure::WrongAccount);
        }
        let taken_by = sqlx::query_scalar!(
            "SELECT id FROM core.users WHERE oidc_sub = $1",
            identity.subject
        )
        .fetch_optional(&mut **tx)
        .await
        .map_err(fail)?;
        if taken_by.is_some_and(|other| other != consumed.user_id) {
            return Err(Failure::AccountInUse);
        }
        let user = sqlx::query!(
            "SELECT display_name, status, kind, oidc_sub FROM core.users WHERE id = $1 FOR UPDATE",
            consumed.user_id
        )
        .fetch_optional(&mut **tx)
        .await
        .map_err(fail)?
        .ok_or(Failure::InviteInvalid)?;
        if user.kind != "person" || user.status == "disabled" {
            return Err(Failure::AccountDisabled);
        }
        let new_person = user.status == "invited";
        let relinked = user
            .oidc_sub
            .as_deref()
            .is_some_and(|old| old != identity.subject);
        let bound = sqlx::query!(
            "UPDATE core.users SET oidc_sub = $2, status = 'active' WHERE id = $1",
            consumed.user_id,
            identity.subject,
        )
        .execute(&mut **tx)
        .await;
        match bound.map_err(Error::from) {
            Ok(_) => {}
            Err(Error::Conflict(_)) => return Err(Failure::AccountInUse),
            Err(e) => return Err(fail(e)),
        }
        record::audit_system(
            tx,
            Entry {
                actor_id: Some(consumed.user_id),
                action: "identity.invite.redeemed",
                entity: "invite",
                entity_id: Some(invite_id),
                via_admin: false,
                details: serde_json::json!({
                    "user_id": consumed.user_id,
                    "new_person": new_person,
                    "relinked": relinked,
                }),
            },
        )
        .await
        .map_err(fail)?;
        if new_person {
            record::notify_admins_person_joined(tx, consumed.user_id, &user.display_name)
                .await
                .map_err(fail)?;
        }
        Ok(Resolved {
            user_id: consumed.user_id,
            passkey_setup: consumed.provider_user_id.is_some() && self.pocket_id.is_some(),
        })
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
             RETURNING user_id, code_challenge, passkey_setup",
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
        let device_name = request.device_name.and_then(|d| clean_label(d, 80));
        let platform = request.platform.and_then(|p| clean_label(p, 40));
        let session = session::create_with_lifetime(
            &mut tx,
            &NewSession {
                user_id: row.user_id,
                kind: SessionKind::App,
                device_name: device_name.as_deref(),
                platform: platform.as_deref(),
                expires_at: None,
                scopes: &[],
            },
            Lifetime::app(),
        )
        .await?;
        tx.commit().await?;
        let passkey_setup_url = match (&self.oidc, row.passkey_setup) {
            (Some(oidc), true) => Some(pocket_id::passkey_setup_url(oidc.issuer())),
            _ => None,
        };
        Ok(AppSignIn {
            user_id: row.user_id,
            display_name: user.display_name,
            is_admin: user.is_admin,
            session,
            passkey_setup_url,
        })
    }
}

/// Creates (once per invite) the newcomer's Pocket ID account and a
/// one-time code for it, and returns Pocket ID's code page, which continues
/// to the authorize URL, with the invite's browser cookie.
///
/// The code goes to one browser only: the first open binds the invite to a
/// new random cookie (its hash in `core.invites`), and a later open gets a
/// code only when it presents that cookie ([`Failure::InviteInUse`]
/// otherwise). So whoever glimpses the invite URL cannot quietly sign into
/// the newcomer's Pocket ID account (and add their own passkey there) while
/// the newcomer later redeems the invite as if nothing happened: either the
/// newcomer or they are refused, and the refusal says why.
async fn provision(
    db: &SystemDb,
    oidc: &OidcClient,
    pocket: &PocketIdApi,
    invite: &OpenInvite,
    authorize: &Url,
    presented_browser: Option<&str>,
) -> Result<(String, InviteBrowser), Failure> {
    // Lock the invite: two opens make one account and one binding.
    let mut tx = db.begin().await.map_err(fail)?;
    let row = sqlx::query!(
        "SELECT provider_user_id, login_code_browser_hash, \
                extract(epoch FROM expires_at - now())::bigint AS \"seconds_left!\" \
         FROM core.invites WHERE id = $1 FOR UPDATE",
        invite.id
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(fail)?;
    let browser = match (&row.login_code_browser_hash, presented_browser) {
        (Some(bound), Some(presented)) if constant_time_eq(bound, &token::hash(presented)[..]) => {
            token::Secret::from_string(presented.to_owned())
        }
        (Some(_), _) => {
            tx.rollback().await.map_err(fail)?;
            tracing::warn!(
                invite = %invite.id,
                "an invite for a newcomer was opened in a second browser; refused"
            );
            return Err(Failure::InviteInUse);
        }
        (None, _) => token::random().map_err(fail)?,
    };
    let provider_id = match row.provider_user_id {
        Some(id) => id,
        None => {
            let id = pocket
                .create_user(&invite.display_name)
                .await
                .map_err(|_| Failure::Unavailable)?;
            sqlx::query!(
                "UPDATE core.invites SET provider_user_id = $2 WHERE id = $1",
                invite.id,
                id,
            )
            .execute(&mut *tx)
            .await
            .map_err(fail)?;
            id
        }
    };
    let remaining = row.seconds_left.clamp(60, 900);
    let ttl = StdDuration::from_secs(u64::try_from(remaining).unwrap_or(900));
    let code = pocket
        .one_time_access_token(&provider_id, ttl)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if row.login_code_browser_hash.is_none() {
        sqlx::query!(
            "UPDATE core.invites SET login_code_browser_hash = $2 WHERE id = $1",
            invite.id,
            &browser.hash()[..],
        )
        .execute(&mut *tx)
        .await
        .map_err(fail)?;
    }
    // The code page is only shown once the binding is stored.
    tx.commit().await.map_err(fail)?;
    let issuer = Url::parse(oidc.issuer()).map_err(fail)?;
    let redirect = (authorize.origin() == issuer.origin()).then(|| match authorize.query() {
        Some(query) => format!("{}?{query}", authorize.path()),
        None => authorize.path().to_owned(),
    });
    let location = pocket_id::login_code_url(oidc.issuer(), code.expose(), redirect.as_deref());
    Ok((
        location,
        InviteBrowser {
            value: browser,
            max_age_seconds: row.seconds_left.max(60),
        },
    ))
}

async fn find_by_subject(tx: &mut SystemTx, subject: &str) -> Result<Resolved, Failure> {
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
    Ok(Resolved {
        user_id: user.id,
        passkey_setup: false,
    })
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

/// A short label from the client: trimmed, control characters removed,
/// at most `max` characters; `None` when nothing is left.
fn clean_label(raw: &str, max: usize) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(max).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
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

    #[test]
    fn labels_are_cleaned() {
        assert_eq!(
            clean_label("  Sam's iPhone\n", 80).as_deref(),
            Some("Sam's iPhone")
        );
        assert_eq!(clean_label("\u{7}", 80), None);
        assert_eq!(clean_label("abcdef", 3).as_deref(), Some("abc"));
    }
}
