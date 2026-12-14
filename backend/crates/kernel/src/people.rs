//! Creating a person: the user row, their personal space, and their owner
//! membership of it, in one transaction. Used by `thuis admin create-user`,
//! the testkit, the people admin API (`authz::people`) and invite redemption
//! (identity).
//!
//! The rest of the people admin logic (list, edit, deactivate, grants, the
//! admin flag) is in [`authz::people`](crate::authz::people).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use thuis_db::SystemTx;

use crate::error::{Error, Result};

/// `core.users.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonStatus {
    /// Added, has not signed in yet (identity's invite flow).
    Invited,
    /// May sign in.
    Active,
    /// Deactivated: cannot sign in, every session revoked.
    Disabled,
}

impl PersonStatus {
    /// The value stored in `core.users.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Invited => "invited",
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }
}

impl fmt::Display for PersonStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PersonStatus {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "invited" => Ok(Self::Invited),
            "active" => Ok(Self::Active),
            "disabled" => Ok(Self::Disabled),
            other => Err(Error::internal(format!("unknown person status {other:?}"))),
        }
    }
}

/// Checks a display name (1-80 characters after trimming) and returns it
/// trimmed.
pub fn check_display_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::invalid("a name needs 1 to 80 characters"));
    }
    Ok(name)
}

/// Checks a locale: `nl` or `en`.
pub fn check_locale(locale: &str) -> Result<()> {
    if matches!(locale, "nl" | "en") {
        Ok(())
    } else {
        Err(Error::invalid("locale must be nl or en"))
    }
}

/// A person to create.
#[derive(Debug, Clone)]
pub struct NewUser<'a> {
    /// Shown to everyone in the household; 1-80 characters.
    pub display_name: &'a str,
    /// The household admin.
    pub is_admin: bool,
    /// `nl` or `en`.
    pub locale: &'a str,
}

/// What [`create_user`] made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatedUser {
    /// `core.users.id`.
    pub user_id: Uuid,
    /// Their personal space.
    pub personal_space_id: Uuid,
}

/// Creates a person with a personal space they own. Runs as system: nobody
/// is signed in for the bootstrap admin, and members cannot create people.
pub async fn create_user(tx: &mut SystemTx, new: &NewUser<'_>) -> Result<CreatedUser> {
    let display_name = check_display_name(new.display_name)?;
    check_locale(new.locale)?;

    let user_id = sqlx::query_scalar!(
        "INSERT INTO core.users (display_name, is_admin, locale) VALUES ($1, $2, $3) RETURNING id",
        display_name,
        new.is_admin,
        new.locale,
    )
    .fetch_one(&mut **tx)
    .await?;

    let personal_space_id = sqlx::query_scalar!(
        "INSERT INTO core.spaces (kind, name, owner_id, created_by) \
         VALUES ('personal', $1, $2, $2) RETURNING id",
        display_name,
        user_id,
    )
    .fetch_one(&mut **tx)
    .await?;

    sqlx::query!(
        "INSERT INTO core.space_members (space_id, user_id, role, created_by) \
         VALUES ($1, $2, 'owner', $2)",
        personal_space_id,
        user_id,
    )
    .execute(&mut **tx)
    .await?;

    Ok(CreatedUser {
        user_id,
        personal_space_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_round_trip_and_names_are_checked() {
        for status in [
            PersonStatus::Invited,
            PersonStatus::Active,
            PersonStatus::Disabled,
        ] {
            assert_eq!(status.as_str().parse::<PersonStatus>().unwrap(), status);
        }
        assert!("gone".parse::<PersonStatus>().is_err());
        assert_eq!(check_display_name("  Anna ").unwrap(), "Anna");
        assert!(check_display_name("   ").is_err());
        assert!(check_display_name(&"x".repeat(81)).is_err());
        assert!(check_locale("en").is_ok());
        assert!(check_locale("fr").is_err());
    }
}
