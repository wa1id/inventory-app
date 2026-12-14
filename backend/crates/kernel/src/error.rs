//! The kernel error type. Every layer converts into it; the API turns it into
//! an RFC 9457 problem response (`thuis_api::ApiError`).
//!
//! Database errors are classified here, once: a row-level security rejection
//! becomes [`Error::Forbidden`], a unique violation [`Error::Conflict`], and so
//! on. Anything unexpected stays [`Error::Database`] and is logged, never
//! shown to the client.

use thuis_db::DbError;

/// Result with the kernel [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What can go wrong, in terms a client can act on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No valid credential (401).
    #[error("sign-in required")]
    Unauthenticated,
    /// Signed in, but not allowed (403). The message says why.
    #[error("{0}")]
    Forbidden(String),
    /// The thing does not exist or is not visible to this person (404).
    #[error("{0} not found")]
    NotFound(String),
    /// Clashes with existing data (409).
    #[error("{0}")]
    Conflict(String),
    /// `If-Match` / version mismatch: someone else changed it first (412).
    #[error("{0}")]
    PreconditionFailed(String),
    /// A write that needs `If-Match` arrived without it (428).
    #[error("{0}")]
    PreconditionRequired(String),
    /// The input is wrong (422). The message says what.
    #[error("{0}")]
    Invalid(String),
    /// The request body is larger than this route accepts (413).
    #[error("{0}")]
    PayloadTooLarge(String),
    /// The request body has a content type this route does not take (415).
    #[error("{0}")]
    UnsupportedMediaType(String),
    /// The path exists, but not with this method (405).
    #[error("this method is not allowed here")]
    MethodNotAllowed,
    /// A dependency is down or busy; retrying may help (503).
    #[error("{0}")]
    Unavailable(String),
    /// An unexpected database error (500).
    #[error("database error")]
    Database(#[source] sqlx::Error),
    /// A bug or an impossible state (500).
    #[error("internal error: {0}")]
    Internal(String),
    /// Another error with a stable reason for clients ([`Error::reason`]):
    /// the status and words of `error`, plus a key the apps translate.
    #[error("{error}")]
    Reasoned {
        /// The error itself.
        error: Box<Error>,
        /// Why, for clients.
        reason: Box<Reason>,
    },
}

/// A refusal's stable reason: a key the apps map to their own words (Dutch
/// and English) and the values those words need, as strings. The problem
/// document carries them as `reason` and `params`; `detail` stays English.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    /// `<area|module>.<what>`: `returns.already_refunded`,
    /// `recognize.not_configured`.
    pub key: String,
    /// `("minutes", "3")`, `("field", "dropped_off_on")`.
    pub params: Vec<(String, String)>,
}

impl Error {
    /// 403 with a reason.
    pub fn forbidden(reason: impl Into<String>) -> Self {
        Self::Forbidden(reason.into())
    }

    /// 404 for `what` ("space", "file").
    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound(what.into())
    }

    /// 422 with a reason.
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid(reason.into())
    }

    /// 409 with a reason.
    pub fn conflict(reason: impl Into<String>) -> Self {
        Self::Conflict(reason.into())
    }

    /// 500 with an internal note (logged, not shown).
    pub fn internal(note: impl Into<String>) -> Self {
        Self::Internal(note.into())
    }

    /// The same error with a stable reason key for clients
    /// (`Error::conflict("This return is already refunded.")
    /// .reason("returns.already_refunded")`). A second call replaces the
    /// key and keeps the parameters.
    #[must_use]
    pub fn reason(self, key: impl Into<String>) -> Self {
        match self {
            Self::Reasoned { error, mut reason } => {
                reason.key = key.into();
                Self::Reasoned { error, reason }
            }
            error => Self::Reasoned {
                error: Box::new(error),
                reason: Box::new(Reason {
                    key: key.into(),
                    params: Vec::new(),
                }),
            },
        }
    }

    /// Adds a value for the reason's words (after [`Error::reason`]; on an
    /// error without a reason it does nothing).
    #[must_use]
    pub fn param(self, name: impl Into<String>, value: impl ToString) -> Self {
        match self {
            Self::Reasoned { error, mut reason } => {
                reason.params.push((name.into(), value.to_string()));
                Self::Reasoned { error, reason }
            }
            other => other,
        }
    }

    /// The error under any reason: what decides the status.
    pub fn base(&self) -> &Self {
        match self {
            Self::Reasoned { error, .. } => error.base(),
            other => other,
        }
    }

    /// [`Error::base`], owned.
    pub fn into_base(self) -> Self {
        match self {
            Self::Reasoned { error, .. } => error.into_base(),
            other => other,
        }
    }

    /// The reason, when the error has one.
    pub fn reason_of(&self) -> Option<&Reason> {
        match self {
            Self::Reasoned { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::RowNotFound => Self::NotFound("record".into()),
            sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed => {
                Self::Unavailable("the database is busy or unavailable".into())
            }
            sqlx::Error::Database(db) => match db.code().as_deref() {
                // insufficient_privilege: a row-level security WITH CHECK
                // rejection ("new row violates row-level security policy") or
                // a missing grant.
                Some("42501") => Self::Forbidden("not allowed in this space".into()),
                Some("23505") => Self::Conflict(match db.constraint() {
                    Some(c) => format!("already exists ({c})"),
                    None => "already exists".into(),
                }),
                Some("23503") => Self::Conflict(match db.constraint() {
                    Some(c) => format!("refers to a missing or still-used record ({c})"),
                    None => "refers to a missing or still-used record".into(),
                }),
                Some("23514" | "23502") => Self::Invalid(match db.constraint() {
                    Some(c) => format!("violates {c}"),
                    None => "violates a constraint".into(),
                }),
                // invalid_text_representation, string_data_right_truncation,
                // numeric_value_out_of_range, invalid_datetime_format,
                // datetime_field_overflow, character_not_in_repertoire (a NUL
                // byte in text): bad input. Other class-22 errors are bugs.
                Some("22P02" | "22001" | "22003" | "22007" | "22008" | "22021") => {
                    Self::Invalid("a value has the wrong format or is too long".into())
                }
                // serialization_failure, deadlock_detected: safe to retry.
                Some("40001" | "40P01") => Self::Unavailable("conflicting update, retry".into()),
                _ => Self::Database(err),
            },
            _ => Self::Database(err),
        }
    }
}

impl From<DbError> for Error {
    fn from(err: DbError) -> Self {
        match err {
            DbError::Sqlx(e) => e.into(),
            DbError::Migrate(e) => Self::Internal(format!("migration: {e}")),
            DbError::Plan(e) => Self::Internal(format!("migration plan: {e}")),
            err @ DbError::NewerDatabase(_) => Self::Internal(err.to_string()),
        }
    }
}
