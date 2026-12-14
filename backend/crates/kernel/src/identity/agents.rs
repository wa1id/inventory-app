//! Agent credentials: the print agent (`printing.agent`) and thuis-backup
//! (`system.backup_report`). `thuis admin agent-token --name <name> --scope
//! <scope>` prints one token, once.
//!
//! An agent token is an `agent` session of a person (the household admin by
//! default): it is never admin, works only on agent routes
//! (`thuis_api::AgentAuth`), and holds only its scopes, which must be agent
//! scopes the person has. It lasts until revoked (`DELETE
//! /api/v1/sessions/{id}`, listed under the person's sessions).

use thuis_db::SystemTx;
use uuid::Uuid;

use super::record::{self, Entry};
use super::session::{self, CreatedSession, Lifetime, NewSession};
use crate::acting::SYSTEM_USER_ID;
use crate::actor::{AGENT_SCOPES, SessionKind};
use crate::error::{Error, Result};

/// An agent credential to create.
#[derive(Debug, Clone)]
pub struct NewAgent<'a> {
    /// Shown in the session list: "Print agent", "thuis-backup".
    pub name: &'a str,
    /// What it may do: a non-empty subset of [`AGENT_SCOPES`].
    pub scopes: &'a [&'a str],
    /// Whose credential it is; `None` = the household admin.
    pub user_id: Option<Uuid>,
}

/// A created agent credential.
#[derive(Debug, Clone)]
pub struct CreatedAgent {
    /// The person it belongs to.
    pub user_id: Uuid,
    /// The session (and its token, shown once).
    pub session: CreatedSession,
}

/// Creates an agent session (system context; the command line).
pub async fn create(tx: &mut SystemTx, new: &NewAgent<'_>) -> Result<CreatedAgent> {
    let name = new.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::invalid("an agent name needs 1 to 80 characters"));
    }
    if new.scopes.is_empty() {
        return Err(Error::invalid("give the agent at least one scope"));
    }
    if let Some(bad) = new.scopes.iter().find(|s| !AGENT_SCOPES.contains(s)) {
        return Err(Error::invalid(format!(
            "{bad} is not an agent scope (use {})",
            AGENT_SCOPES.join(" or ")
        )));
    }
    let user_id = match new.user_id {
        Some(id) => id,
        None => {
            let admins = sqlx::query_scalar!(
                "SELECT id FROM core.users \
                 WHERE is_admin AND status = 'active' AND kind = 'person' ORDER BY created_at"
            )
            .fetch_all(&mut **tx)
            .await?;
            match admins.as_slice() {
                [only] => *only,
                [] => return Err(Error::invalid("there is no active admin to own the agent")),
                _ => {
                    return Err(Error::invalid(
                        "there are several admins; choose one with --user",
                    ));
                }
            }
        }
    };
    let user = sqlx::query!(
        r#"
        SELECT u.is_admin, u.status, u.kind,
               ARRAY(
                   SELECT unnest(pr.permissions) FROM core.presets pr WHERE pr.id = u.preset_id
                   UNION
                   SELECT up.permission FROM core.user_permissions up WHERE up.user_id = u.id
               ) AS "permissions!: Vec<String>"
        FROM core.users u WHERE u.id = $1
        "#,
        user_id,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    if user.kind != "person" || user.status != "active" {
        return Err(Error::invalid("an agent belongs to an active person"));
    }
    if !user.is_admin
        && let Some(missing) = new
            .scopes
            .iter()
            .find(|s| !user.permissions.iter().any(|p| p == *s))
    {
        return Err(Error::forbidden(format!(
            "that person does not have the {missing} permission"
        )));
    }
    let created = session::create_with_lifetime(
        tx,
        &NewSession {
            user_id,
            kind: SessionKind::Agent,
            device_name: Some(name),
            platform: Some("agent"),
            expires_at: None,
            scopes: new.scopes,
        },
        Lifetime::agent(),
    )
    .await?;
    record::audit_system(
        tx,
        Entry {
            actor_id: Some(SYSTEM_USER_ID),
            action: "identity.agent_token.created",
            entity: "session",
            entity_id: Some(created.id),
            via_admin: false,
            details: serde_json::json!({
                "user_id": user_id,
                "name": name,
                "scopes": new.scopes,
                "via": "command_line",
            }),
        },
    )
    .await?;
    Ok(CreatedAgent {
        user_id,
        session: created,
    })
}
