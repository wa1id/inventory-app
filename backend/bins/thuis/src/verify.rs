use std::process::ExitCode;

use sqlx::{AssertSqlSafe, Connection, PgConnection};
use thuis_db::{Database, PoolSettings, role};
use thuis_kernel::config::{DbConfig, Env, LogConfig};
use thuis_kernel::migrations;

use crate::error::CliError;
use crate::migrate::join;
use crate::{registry, telemetry};

/// `thuis verify`: is this database complete and plausible? Used by the
/// weekly restore test against a throwaway Postgres. Connects with
/// THUIS_MIGRATION_DATABASE_URL when set (owner or superuser), else with
/// THUIS_DATABASE_URL; reads in a read-only transaction that sees every row.
/// Also checks that THUIS_DATABASE_URL's role is bound by row-level security
/// (fails when it is not; reports "not checked" when it cannot connect).
pub async fn run() -> Result<ExitCode, CliError> {
    telemetry::init(&LogConfig::load(&Env)?)?;
    let config = DbConfig::load(&Env)?;
    let url = config.migration_url.as_ref().unwrap_or(&config.url);
    let db = Database::connect(
        url.expose(),
        &PoolSettings {
            max_connections: 2,
            application_name: "thuis-verify",
            // Logs in as the owner on purpose.
            require_app_role: false,
            ..PoolSettings::default()
        },
    )
    .await?;
    let plan = migrations::plan(&registry::modules()?)?;

    let status = db.migration_status(&plan).await?;
    println!("migrations applied: {}", status.applied.len());
    println!("migrations pending: {}", join(&status.pending));
    println!("migrations failed:  {}", join(&status.failed));
    println!("migrations unknown: {}", join(&status.unknown));
    println!("migrations newer:   {}", join(&status.newer));

    let mut tx = db.system().begin_inspect().await?;
    let tables = sqlx::query_scalar!(
        r#"SELECT format('%I.%I', schemaname, tablename) AS "name!"
           FROM pg_tables
           WHERE schemaname NOT IN ('pg_catalog', 'information_schema')
           ORDER BY schemaname, tablename"#
    )
    .fetch_all(&mut *tx)
    .await?;
    println!();
    println!("{:<40} {:>10}", "table", "rows");
    for table in tables {
        // The name comes from Postgres itself, already quoted with %I.
        let rows: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *tx)
            .await?;
        println!("{table:<40} {rows:>10}");
    }
    tx.rollback().await?;
    db.close().await;

    println!();
    let role_ok = match PgConnection::connect(config.url.expose()).await {
        Ok(mut conn) => {
            let check = role::check(&mut conn).await?;
            conn.close().await.ok();
            println!("api role: {check}");
            check.is_ok()
        }
        Err(err) => {
            println!("api role: not checked (cannot connect with THUIS_DATABASE_URL: {err})");
            true
        }
    };

    if !status.is_current() {
        println!("\nNOT OK: migrations are pending, failed, or newer than this binary");
        Ok(ExitCode::FAILURE)
    } else if !role_ok {
        println!("\nNOT OK: THUIS_DATABASE_URL could bypass row-level security");
        Ok(ExitCode::FAILURE)
    } else {
        println!("\nok");
        Ok(ExitCode::SUCCESS)
    }
}
