//! Getting in with an invite: `POST /api/v1/auth/invite` ([`Identity::join`],
//! the app from build 21 on, no other service involved), or the web sheet
//! of app builds up to 20 and their code swap (`POST /api/v1/auth/token`).
//!
//! Builds up to 20 open an invite in a web sheet (`/invite/<code>
//! ?client=app`): [`Identity::join_by_redirect`] uses the invite up right
//! there and sends them back with a one-time code.
//!
//! ```text
//! app ≤ 20 ── /invite/<code>?client=app&redirect_uri&code_challenge&state ──► thuis: use the invite up
//!          ◄── 303 thuis://auth/callback?code=<60 s, one use>&state=<app state>
//!          ── POST /api/v1/auth/token {code, code_verifier} ──► app session (bearer)
//! ```
//!
//! The app's code is bound to the app's PKCE challenge: another app
//! claiming the `thuis://` scheme cannot redeem it. Drop the web sheet,
//! `/auth/token` and `core.app_auth_codes` once nobody has such a build.

use thuis_db::{SystemDb, SystemTx};
use url::Url;
use uuid::Uuid;

use super::Identity;
use super::invites;
use super::session::{self, CreatedSession};
use super::token::{self, APP_CODE_PREFIX, constant_time_eq};
use crate::error::{Error, Result};

/// The only redirect URI app builds up to 20 use.
pub const APP_REDIRECT_URI: &str = "thuis://auth/callback";
/// How long the app's one-time code works.
pub const APP_CODE_SECONDS: i32 = 60;

/// Where an app build up to 20 wants to hear back: checked parameters of
/// `/invite/<code>?client=app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRedirect {
    /// The app's PKCE S256 challenge.
    pub code_challenge: String,
    /// Echoed back to the app, if given.
    pub state: Option<String>,
}

/// Why getting in through the web sheet did not work. [`Failure::code`] is
/// what the app receives as `error=` on its redirect URI; a browser gets a
/// page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The database is unreachable; try again later.
    Unavailable,
    /// The invite is unknown, used, revoked or expired.
    InviteInvalid,
    /// The app sent unusable parameters (redirect URI, PKCE challenge).
    BadRequest,
}

impl Failure {
    /// Stable code for clients.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "temporarily_unavailable",
            Self::InviteInvalid => "invite_invalid",
            Self::BadRequest => "invalid_request",
        }
    }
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

fn fail(err: impl std::fmt::Display) -> Failure {
    tracing::error!(error = %err, "joining failed on the server");
    Failure::Unavailable
}

impl Identity {
    /// Checks the parameters of an app build up to 20: the redirect URI
    /// (exactly [`APP_REDIRECT_URI`]), a well-formed S256 challenge, a
    /// short printable state.
    pub fn app_redirect(
        &self,
        redirect_uri: Option<&str>,
        code_challenge: Option<&str>,
        code_challenge_method: Option<&str>,
        state: Option<&str>,
    ) -> Result<AppRedirect, Failure> {
        if redirect_uri != Some(APP_REDIRECT_URI) {
            return Err(Failure::BadRequest);
        }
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
        Ok(AppRedirect {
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
    /// `error=`. `app` comes from [`Identity::app_redirect`].
    pub async fn join_by_redirect(
        &self,
        db: &SystemDb,
        app: &AppRedirect,
        invite_code: &str,
    ) -> Result<String, Failure> {
        let back = |params: &[(&str, &str)]| app_location(params, app.state.as_deref());
        let mut tx = db.begin().await.map_err(fail)?;
        let Some(joined) = invites::redeem(&mut tx, invite_code).await.map_err(fail)? else {
            return Ok(back(&[("error", Failure::InviteInvalid.code())]));
        };
        let code = app_code(&mut tx, joined.user_id, &app.code_challenge).await?;
        tx.commit().await.map_err(fail)?;
        self.forget_invite_code(joined.invite_id);
        Ok(back(&[("code", code.expose())]))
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
) -> Result<token::Secret, Failure> {
    let code = token::generate(APP_CODE_PREFIX).map_err(fail)?;
    sqlx::query!(
        "INSERT INTO core.app_auth_codes \
             (code_hash, user_id, code_challenge, redirect_uri, expires_at) \
         VALUES ($1, $2, $3, $4, now() + $5::int * interval '1 second')",
        &code.hash()[..],
        user_id,
        challenge,
        APP_REDIRECT_URI,
        APP_CODE_SECONDS,
    )
    .execute(&mut **tx)
    .await
    .map_err(fail)?;
    Ok(code)
}

/// [`APP_REDIRECT_URI`] with `params` and the app's `state` added to its
/// query.
fn app_location(params: &[(&str, &str)], state: Option<&str>) -> String {
    match Url::parse(APP_REDIRECT_URI) {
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
        // A constant that parses (see the tests).
        Err(_) => APP_REDIRECT_URI.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_locations_carry_code_and_state() {
        assert_eq!(
            app_location(&[("code", "abc")], Some("s 1")),
            "thuis://auth/callback?code=abc&state=s+1"
        );
        assert_eq!(
            app_location(&[("error", "invite_invalid")], None),
            "thuis://auth/callback?error=invite_invalid"
        );
    }
}
