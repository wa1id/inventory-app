use thuis_kernel::config::ConfigError;
use thuis_kernel::module::RegistryError;

/// Everything a command can fail with.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// Bad or missing environment.
    #[error("configuration: {0}")]
    Config(#[from] ConfigError),
    /// A module failed to register.
    #[error("modules: {0}")]
    Registry(#[from] RegistryError),
    /// Kernel logic.
    #[error(transparent)]
    Kernel(#[from] thuis_kernel::Error),
    /// Database layer.
    #[error("database: {0}")]
    Db(#[from] thuis_db::DbError),
    /// Direct database access.
    #[error("database: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// Sockets, files.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Output encoding.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// THUIS_DATABASE_URL logs in as a role that could bypass row-level
    /// security.
    #[error("refusing to serve: {0}")]
    UnsafeRole(thuis_db::RoleCheck),
    /// The OpenAPI document is not valid for the client generator.
    #[error("OpenAPI document: {0}")]
    OpenApi(String),
}
