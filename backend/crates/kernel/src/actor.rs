//! The authenticated person behind a request.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::db::SessionContext;
use crate::error::Error;

/// How a session signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// The iPhone/iPad app (bearer token).
    App,
    /// The web console (cookie).
    Web,
    /// The print agent (bearer token, printing only).
    Agent,
}

impl SessionKind {
    /// The value stored in `core.sessions.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Web => "web",
            Self::Agent => "agent",
        }
    }
}

impl fmt::Display for SessionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SessionKind {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "app" => Ok(Self::App),
            "web" => Ok(Self::Web),
            "agent" => Ok(Self::Agent),
            other => Err(Error::internal(format!("unknown session kind {other:?}"))),
        }
    }
}

/// Permissions an `agent` session may hold at most: the print agent fetches
/// and acknowledges print jobs, thuis-backup reports its runs. An agent is
/// never admin and never holds more than its session's `scopes` or its user.
pub const AGENT_SCOPES: &[&str] = &["printing.agent", "system.backup_report"];

/// The signed-in person and session, resolved from the bearer token or cookie.
///
/// Only the kernel builds one (from a real session), and nobody can change
/// one: the fields are private, so module code cannot forge an admin.
///
/// ```compile_fail
/// fn forge(actor: &mut thuis_kernel::Actor) {
///     actor.is_admin = true; // error: field `is_admin` is private
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub(crate) user_id: Uuid,
    pub(crate) display_name: String,
    pub(crate) is_admin: bool,
    pub(crate) locale: String,
    pub(crate) session_id: Uuid,
    pub(crate) session_kind: SessionKind,
    pub(crate) permissions: BTreeSet<String>,
}

/// What the session lookup found, before the session kind narrows it.
#[derive(Debug, Clone)]
pub(crate) struct ActorParts {
    pub(crate) user_id: Uuid,
    pub(crate) display_name: String,
    /// `core.users.is_admin`.
    pub(crate) user_is_admin: bool,
    pub(crate) locale: String,
    pub(crate) session_id: Uuid,
    pub(crate) session_kind: SessionKind,
    /// The user's permissions: preset plus extra grants.
    pub(crate) user_permissions: BTreeSet<String>,
    /// `core.sessions.scopes` (agents only).
    pub(crate) scopes: Vec<String>,
}

impl Actor {
    /// Builds the actor for a session. App and web sessions carry the user's
    /// rights. An agent session carries only its scopes that are agent
    /// scopes and that its user holds, and is never admin, so a token on a
    /// desktop or in a backup container is not a household-admin token.
    pub(crate) fn from_parts(parts: ActorParts) -> Self {
        let (is_admin, permissions) = match parts.session_kind {
            SessionKind::App | SessionKind::Web => (parts.user_is_admin, parts.user_permissions),
            SessionKind::Agent => (
                false,
                parts
                    .scopes
                    .into_iter()
                    .filter(|scope| {
                        AGENT_SCOPES.contains(&scope.as_str())
                            && (parts.user_is_admin || parts.user_permissions.contains(scope))
                    })
                    .collect(),
            ),
        };
        Self {
            user_id: parts.user_id,
            display_name: parts.display_name,
            is_admin,
            locale: parts.locale,
            session_id: parts.session_id,
            session_kind: parts.session_kind,
            permissions,
        }
    }

    /// `core.users.id`.
    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    /// For logs and audit details.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// The household admin passes every check. Always false for agents.
    pub fn is_admin(&self) -> bool {
        self.is_admin
    }

    /// `nl` or `en`.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// `core.sessions.id`.
    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    /// How this session signed in.
    pub fn session_kind(&self) -> SessionKind {
        self.session_kind
    }

    /// Whether this is an agent credential (print agent, thuis-backup).
    pub fn is_agent(&self) -> bool {
        self.session_kind == SessionKind::Agent
    }

    /// Effective permissions: the preset's plus the extra ones (for agents:
    /// their scopes). Does not list everything for the admin; use
    /// [`Actor::has_permission`].
    pub fn permissions(&self) -> &BTreeSet<String> {
        &self.permissions
    }

    /// The row-level security context for this person.
    pub fn session_context(&self) -> SessionContext {
        SessionContext {
            user_id: self.user_id,
            is_admin: self.is_admin,
        }
    }

    /// Admin, or the permission is held.
    pub fn has_permission(&self, key: &str) -> bool {
        self.is_admin || self.permissions.contains(key)
    }

    /// [`Actor::has_permission`] or 403.
    pub fn require_permission(&self, key: &str) -> Result<(), Error> {
        if self.has_permission(key) {
            Ok(())
        } else {
            Err(Error::forbidden(format!(
                "you do not have the {key} permission"
            )))
        }
    }

    /// The admin, or 403.
    pub fn require_admin(&self) -> Result<(), Error> {
        if self.is_admin {
            Ok(())
        } else {
            Err(Error::forbidden("only the household admin can do this"))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn actor(is_admin: bool, permissions: &[&str]) -> Actor {
        Actor {
            user_id: Uuid::now_v7(),
            display_name: "Test".into(),
            is_admin,
            locale: "nl".into(),
            session_id: Uuid::now_v7(),
            session_kind: SessionKind::App,
            permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    fn parts(kind: SessionKind, user_is_admin: bool, user: &[&str], scopes: &[&str]) -> ActorParts {
        ActorParts {
            user_id: Uuid::now_v7(),
            display_name: "Agent".into(),
            user_is_admin,
            locale: "nl".into(),
            session_id: Uuid::now_v7(),
            session_kind: kind,
            user_permissions: user.iter().map(|p| (*p).to_owned()).collect(),
            scopes: scopes.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    #[test]
    fn agents_are_never_admin_and_hold_only_their_scopes() {
        // The admin's print agent: printing only, not admin.
        let agent = Actor::from_parts(parts(
            SessionKind::Agent,
            true,
            &[],
            &["printing.agent", "returns.write"],
        ));
        assert!(!agent.is_admin());
        assert!(agent.is_agent());
        assert!(agent.has_permission("printing.agent"));
        assert!(!agent.has_permission("returns.write"));
        assert!(!agent.session_context().is_admin);

        // A member's agent never holds more than the member.
        let agent = Actor::from_parts(parts(
            SessionKind::Agent,
            false,
            &["returns.read"],
            &["printing.agent"],
        ));
        assert!(agent.permissions().is_empty());

        // App sessions carry the user's rights.
        let app = Actor::from_parts(parts(SessionKind::App, true, &["returns.read"], &[]));
        assert!(app.is_admin() && app.has_permission("anything.at_all"));
    }

    #[test]
    fn admin_has_every_permission() {
        assert!(actor(true, &[]).has_permission("returns.print"));
        assert!(!actor(false, &[]).has_permission("returns.print"));
        assert!(
            actor(false, &["returns.print"])
                .require_permission("returns.print")
                .is_ok()
        );
        assert!(actor(false, &[]).require_admin().is_err());
    }
}
