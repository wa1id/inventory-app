//! App sessions made on the server: `thuis admin app-session --user <id>
//! [--device-name <name>]` makes the session `POST /api/v1/auth/token`
//! would make for that person, without Pocket ID, and prints its token
//! once. For the iPhone app's development loop (the simulator signed in as
//! a test person against a local server) and for support.
//!
//! The person must be active (whether or not they ever signed in with
//! Pocket ID); a deactivated person, someone who has not accepted their
//! invite yet and the system identity are refused. The session is an
//! ordinary `app` session ([`session::create_app`]): 90 days after its last
//! use, listed under the person's sessions, revoked with `DELETE
//! /api/v1/sessions/{id}`. Each one writes the audit row
//! `identity.app_session.created`, by the system identity with
//! `details.via = "command_line"`.

use thuis_db::SystemTx;
use uuid::Uuid;

use super::record::{self, Entry};
use super::session::{self, CreatedSession};
use crate::acting::SYSTEM_USER_ID;
use crate::error::{Error, Result};
use crate::people::PersonStatus;

/// An app session to make.
#[derive(Debug, Clone, Copy)]
pub struct NewAppSession<'a> {
    /// Whose session.
    pub user_id: Uuid,
    /// Shown in the person's session list ("Dev iPhone"); cleaned as the
    /// app's own is (control characters dropped, 80 characters).
    pub device_name: Option<&'a str>,
}

/// A made app session.
#[derive(Debug, Clone)]
pub struct MintedAppSession {
    /// The person.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// The session and its bearer token (shown once).
    pub session: CreatedSession,
}

/// Makes an app session for an active person (system context: the command
/// line) and records it in the audit log.
pub async fn mint(tx: &mut SystemTx, new: &NewAppSession<'_>) -> Result<MintedAppSession> {
    // FOR SHARE: a deactivation running at the same time either waits for
    // this transaction (and then revokes this session with the others) or
    // has finished, and the person reads as disabled here.
    let person = sqlx::query!(
        "SELECT display_name, status, kind FROM core.users WHERE id = $1 FOR SHARE",
        new.user_id,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    if person.kind != "person" {
        return Err(Error::invalid(
            "app sessions are for people, not the system identity",
        ));
    }
    match person.status.parse::<PersonStatus>()? {
        PersonStatus::Active => {}
        PersonStatus::Disabled => {
            return Err(Error::forbidden(format!(
                "{} is deactivated; reactivate them first",
                person.display_name
            )));
        }
        PersonStatus::Invited => {
            return Err(Error::invalid(format!(
                "{} has not accepted their invite yet, so a session would not work",
                person.display_name
            )));
        }
    }
    let created = session::create_app(tx, new.user_id, new.device_name, None).await?;
    let device_name = new.device_name.and_then(|d| session::clean_label(d, 80));
    record::audit_system(
        tx,
        Entry {
            actor_id: Some(SYSTEM_USER_ID),
            action: "identity.app_session.created",
            entity: "session",
            entity_id: Some(created.id),
            via_admin: false,
            details: serde_json::json!({
                "user_id": new.user_id,
                "device_name": device_name,
                "via": "command_line",
            }),
        },
    )
    .await?;
    Ok(MintedAppSession {
        user_id: new.user_id,
        display_name: person.display_name,
        session: created,
    })
}
