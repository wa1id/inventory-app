use sqlx::{Connection, PgConnection};
use thuis_db::migrate;
use thuis_kernel::config::{ConfigError, DbConfig, Env, LogConfig};
use thuis_kernel::migrations;

use crate::error::CliError;
use crate::{registry, telemetry};

/// `thuis migrate [--status]`.
pub async fn run(status_only: bool) -> Result<(), CliError> {
    telemetry::init(&LogConfig::load(&Env)?)?;
    let db = DbConfig::load(&Env)?;
    let url = db
        .migration_url
        .ok_or(ConfigError::Missing("THUIS_MIGRATION_DATABASE_URL"))?;
    let plan = migrations::plan(&registry::modules()?)?;
    let mut conn = PgConnection::connect(url.expose()).await?;

    if !status_only {
        let applied = migrate::run(&mut conn, &plan).await?;
        if applied.is_empty() {
            println!("nothing to apply");
        } else {
            println!("applied {}", join(&applied));
        }
    }
    let status = migrate::status(&mut conn, &plan).await?;
    println!("applied: {}", status.applied.len());
    println!("pending: {}", join(&status.pending));
    println!("failed:  {}", join(&status.failed));
    println!("unknown: {}", join(&status.unknown));
    println!("newer:   {}", join(&status.newer));
    conn.close().await?;
    Ok(())
}

pub fn join(versions: &[i64]) -> String {
    if versions.is_empty() {
        "-".to_owned()
    } else {
        versions
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}
