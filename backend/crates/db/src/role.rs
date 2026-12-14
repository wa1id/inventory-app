//! Is the API's login role really subject to row-level security?
//!
//! Every policy is worthless if `THUIS_DATABASE_URL` logs in as a superuser, a
//! `BYPASSRLS` role, the table owner, or a role that can `SET ROLE` to one of
//! those (`ALTER TABLE ... DISABLE ROW LEVEL SECURITY`). A swapped environment
//! variable would do exactly that, silently. [`check`] asks Postgres about
//! the current login; `thuis serve` refuses to start when it fails, and its
//! pool runs the same check on every new connection
//! ([`PoolSettings::require_app_role`](crate::PoolSettings::require_app_role)).

use std::fmt;

use sqlx::PgConnection;

use crate::DbError;

/// What Postgres says about the role a connection logged in as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleCheck {
    /// `current_user`.
    pub role: String,
    /// `rolsuper`: skips every policy.
    pub superuser: bool,
    /// `rolbypassrls`: skips every policy.
    pub bypassrls: bool,
    /// May `SET ROLE` to (is a member of) a superuser or `BYPASSRLS` role.
    pub member_of_privileged: bool,
    /// Is `thuis_owner` or a member of it: may disable row-level security.
    pub member_of_owner: bool,
    /// Owns a relation, a schema or the database (owners can change policies).
    pub owns_objects: bool,
}

impl RoleCheck {
    /// Why this role must not serve requests; empty when it is fine.
    pub fn problems(&self) -> Vec<&'static str> {
        let mut problems = Vec::new();
        if self.superuser {
            problems.push("is a superuser");
        }
        if self.bypassrls {
            problems.push("has BYPASSRLS");
        }
        if self.member_of_privileged {
            problems.push("is a member of a superuser or BYPASSRLS role");
        }
        if self.member_of_owner {
            problems.push("is thuis_owner or a member of it");
        }
        if self.owns_objects {
            problems.push("owns database objects");
        }
        problems
    }

    /// No problems: row-level security binds this role.
    pub fn is_ok(&self) -> bool {
        self.problems().is_empty()
    }
}

impl fmt::Display for RoleCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let problems = self.problems();
        if problems.is_empty() {
            write!(f, "role {} is bound by row-level security", self.role)
        } else {
            write!(
                f,
                "role {} {}; the API must log in as thuis_app (THUIS_DATABASE_URL)",
                self.role,
                problems.join(", ")
            )
        }
    }
}

/// Checks the role `conn` logged in as. Works for any role (reads only the
/// catalog).
pub async fn check(conn: &mut PgConnection) -> Result<RoleCheck, DbError> {
    let row = sqlx::query!(
        r#"
        SELECT r.rolname::text AS "role!",
               r.rolsuper AS "superuser!",
               r.rolbypassrls AS "bypassrls!",
               EXISTS (
                   SELECT 1 FROM pg_roles p
                   WHERE p.oid <> r.oid
                     AND (p.rolsuper OR p.rolbypassrls)
                     AND pg_has_role(r.oid, p.oid, 'MEMBER')
               ) AS "member_of_privileged!",
               coalesce(pg_has_role(r.oid, to_regrole('thuis_owner'), 'MEMBER'), false)
                   AS "member_of_owner!",
               (EXISTS (
                    SELECT 1 FROM pg_class c
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                    WHERE c.relowner = r.oid
                      AND n.nspname <> 'information_schema'
                      AND n.nspname NOT LIKE 'pg\_%'
                )
                OR EXISTS (
                    SELECT 1 FROM pg_namespace n
                    WHERE n.nspowner = r.oid
                      AND n.nspname <> 'information_schema'
                      AND n.nspname NOT LIKE 'pg\_%'
                )
                OR EXISTS (
                    SELECT 1 FROM pg_database d
                    WHERE d.datname = current_database() AND d.datdba = r.oid
                )) AS "owns_objects!"
        FROM pg_roles r
        WHERE r.rolname = current_user
        "#
    )
    .fetch_one(conn)
    .await?;
    Ok(RoleCheck {
        role: row.role,
        superuser: row.superuser,
        bypassrls: row.bypassrls,
        member_of_privileged: row.member_of_privileged,
        member_of_owner: row.member_of_owner,
        owns_objects: row.owns_objects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fine() -> RoleCheck {
        RoleCheck {
            role: "thuis_app".into(),
            superuser: false,
            bypassrls: false,
            member_of_privileged: false,
            member_of_owner: false,
            owns_objects: false,
        }
    }

    #[test]
    fn names_every_problem() {
        assert!(fine().is_ok());
        assert_eq!(
            fine().to_string(),
            "role thuis_app is bound by row-level security"
        );
        let owner = RoleCheck {
            role: "thuis_owner".into(),
            member_of_owner: true,
            owns_objects: true,
            ..fine()
        };
        assert!(!owner.is_ok());
        assert_eq!(owner.problems().len(), 2);
        assert!(owner.to_string().contains("owns database objects"));
        let root = RoleCheck {
            superuser: true,
            bypassrls: true,
            member_of_privileged: true,
            ..fine()
        };
        assert_eq!(root.problems().len(), 3);
    }
}
