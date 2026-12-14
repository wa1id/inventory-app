/// Errors from the database layer.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// A query or connection failed.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    /// Applying migrations failed.
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// The migration plan is inconsistent (overlapping ranges, versions
    /// outside their range). A programming error caught at start-up.
    #[error("invalid migration plan: {0}")]
    Plan(String),
    /// The database has migrations this binary does not know, in a range it
    /// owns: a newer version ran on it. Running an older binary on a newer
    /// schema is refused; restore the dump made before the upgrade instead
    /// (deploy/README.md, "Rolling back").
    #[error(
        "the database is newer than this binary: it has migrations {} that this \
         version does not know. Do not run an older version on it: restore the \
         pre-upgrade dump (deploy/README.md, \"Rolling back\") or run the newer version",
        join(.0)
    )]
    NewerDatabase(Vec<i64>),
}

fn join(versions: &[i64]) -> String {
    versions
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
