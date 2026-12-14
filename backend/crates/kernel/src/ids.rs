//! Identifiers.
//!
//! Every id is a UUID. New rows get a UUIDv7 (time-ordered), either from the
//! column default `uuidv7()` (Postgres 18) or from [`new_id`] when the id is
//! needed before the insert (for example when the row is not readable back
//! under row-level security, see `core.jobs`). Imported inventory ids stay
//! UUIDv4 so printed QR labels keep working.
//!
//! The aliases document intent at function boundaries; they are plain
//! [`Uuid`]s so they work with the sqlx macros without overrides.

pub use uuid::Uuid;

/// A person (`core.users.id`).
pub type UserId = Uuid;
/// A space (`core.spaces.id`).
pub type SpaceId = Uuid;
/// A session (`core.sessions.id`).
pub type SessionId = Uuid;
/// A stored file (`core.files.id`).
pub type FileId = Uuid;

/// A new time-ordered id (UUIDv7).
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_ids_are_v7_and_ordered() {
        let a = super::new_id();
        let b = super::new_id();
        assert_eq!(a.get_version_num(), 7);
        assert!(a < b);
    }
}
