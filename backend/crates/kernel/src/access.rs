//! The access rule, in one place:
//!
//! > Allowed = admin, or (permission held AND space role high enough).
//! > Reading needs viewer, changing needs editor, sharing or deleting a space
//! > needs owner.
//!
//! Rust checks this first so errors can say why; row-level security
//! (`core.can_access`) checks the space role again as the backstop.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::Actor;

/// A member's role in a space. Ordered: `Viewer < Editor < Owner`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRole {
    /// May read.
    Viewer,
    /// May read and change.
    Editor,
    /// May also share and delete the space.
    Owner,
}

impl SpaceRole {
    /// The value stored in `core.space_members.role`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }

    /// Whether this role is high enough for `access`.
    pub fn allows(self, access: Access) -> bool {
        self >= access.minimum_role()
    }
}

impl fmt::Display for SpaceRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SpaceRole {
    type Err = UnknownRole;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "viewer" => Ok(Self::Viewer),
            "editor" => Ok(Self::Editor),
            "owner" => Ok(Self::Owner),
            other => Err(UnknownRole(other.to_owned())),
        }
    }
}

/// A role string that is not owner, editor or viewer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown space role {0:?}")]
pub struct UnknownRole(pub String);

/// A stored role the database should never hold: a bug, so a 500.
impl From<UnknownRole> for crate::Error {
    fn from(err: UnknownRole) -> Self {
        crate::Error::internal(err.to_string())
    }
}

/// Whose data a space holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpaceKind {
    /// One person's own space (one per person).
    Personal,
    /// Shared by several people (Home).
    Shared,
}

impl SpaceKind {
    /// The value stored in `core.spaces.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Shared => "shared",
        }
    }
}

impl FromStr for SpaceKind {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "personal" => Ok(Self::Personal),
            "shared" => Ok(Self::Shared),
            other => Err(crate::Error::internal(format!(
                "unknown space kind {other:?}"
            ))),
        }
    }
}

/// What someone wants to do in a space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    /// Read rows.
    Read,
    /// Create, change, delete rows.
    Write,
    /// Rename, share or delete the space itself.
    Manage,
}

impl Access {
    /// The lowest role that grants this access.
    pub fn minimum_role(self) -> SpaceRole {
        match self {
            Self::Read => SpaceRole::Viewer,
            Self::Write => SpaceRole::Editor,
            Self::Manage => SpaceRole::Owner,
        }
    }
}

/// The outcome of [`decide`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Allowed by permission and role.
    Allowed,
    /// Allowed only because the actor is the admin (audit: `via_admin`).
    AllowedViaAdmin,
    /// Not allowed; the reason is safe to show.
    Denied(String),
}

impl Decision {
    /// Whether the action may go ahead.
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed | Self::AllowedViaAdmin)
    }

    /// Whether it went ahead only because the actor is the admin: the audit
    /// log's `via_admin`.
    pub fn via_admin(&self) -> bool {
        matches!(self, Self::AllowedViaAdmin)
    }

    /// The decision, or 403 with its reason.
    pub fn require(self) -> crate::Result<Self> {
        match self {
            Self::Denied(reason) => Err(crate::Error::Forbidden(reason)),
            allowed => Ok(allowed),
        }
    }
}

/// The access rule. `role` is the actor's current (unexpired) role in the
/// space, or `None` if they are not a member. `permission` is the module
/// permission the action needs (`"returns.print"`), or `None` for kernel
/// actions that only depend on the space role.
pub fn decide(
    actor: &Actor,
    permission: Option<&str>,
    role: Option<SpaceRole>,
    access: Access,
) -> Decision {
    let has_permission = permission.is_none_or(|p| actor.permissions.contains(p));
    let role_ok = role.is_some_and(|r| r.allows(access));
    match (has_permission && role_ok, actor.is_admin) {
        (true, _) => Decision::Allowed,
        (false, true) => Decision::AllowedViaAdmin,
        (false, false) if !has_permission => Decision::Denied(format!(
            "you do not have the {} permission",
            permission.unwrap_or_default()
        )),
        (false, false) => Decision::Denied(match role {
            None => "you are not a member of this space".to_owned(),
            Some(r) => format!(
                "your role in this space ({r}) does not allow this; {} needed",
                access.minimum_role()
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::tests::actor;

    #[test]
    fn roles_are_ordered() {
        assert!(SpaceRole::Viewer.allows(Access::Read));
        assert!(!SpaceRole::Viewer.allows(Access::Write));
        assert!(SpaceRole::Editor.allows(Access::Write));
        assert!(!SpaceRole::Editor.allows(Access::Manage));
        assert!(SpaceRole::Owner.allows(Access::Manage));
        assert_eq!("editor".parse::<SpaceRole>(), Ok(SpaceRole::Editor));
        assert!("admin".parse::<SpaceRole>().is_err());
    }

    #[test]
    fn needs_both_permission_and_role() {
        let partner = actor(false, &["returns.print"]);
        let p = Some("returns.print");
        assert_eq!(
            decide(&partner, p, Some(SpaceRole::Editor), Access::Write),
            Decision::Allowed
        );
        assert!(!decide(&partner, p, Some(SpaceRole::Viewer), Access::Write).is_allowed());
        assert!(!decide(&partner, p, None, Access::Read).is_allowed());
        assert!(
            !decide(
                &partner,
                Some("returns.write"),
                Some(SpaceRole::Owner),
                Access::Read
            )
            .is_allowed()
        );
    }

    #[test]
    fn decisions_convert_to_errors_and_audit_flags() {
        let viewer = actor(false, &[]);
        let denied = decide(&viewer, None, Some(SpaceRole::Viewer), Access::Manage);
        assert!(matches!(denied.require(), Err(crate::Error::Forbidden(_))));
        let owner = decide(&viewer, None, Some(SpaceRole::Owner), Access::Manage);
        assert_eq!(owner.clone().require().unwrap(), Decision::Allowed);
        assert!(!owner.via_admin());
        let admin = decide(&actor(true, &[]), None, None, Access::Manage);
        assert!(admin.via_admin());
        let err: crate::Error = "boss".parse::<SpaceRole>().unwrap_err().into();
        assert!(matches!(err, crate::Error::Internal(_)));
    }

    #[test]
    fn admin_passes_every_check_and_it_is_recorded() {
        let admin = actor(true, &[]);
        assert_eq!(
            decide(&admin, Some("returns.print"), None, Access::Manage),
            Decision::AllowedViaAdmin
        );
        let admin_member = actor(true, &["returns.print"]);
        assert_eq!(
            decide(
                &admin_member,
                Some("returns.print"),
                Some(SpaceRole::Owner),
                Access::Write
            ),
            Decision::Allowed
        );
    }
}
