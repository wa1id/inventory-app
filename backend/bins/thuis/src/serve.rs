use std::sync::Arc;
use std::time::Duration;

use sqlx::{Connection, PgConnection};
use thuis_api::{AppState, AppStateParts};
use thuis_db::{Database, PoolSettings, migrate, role};
use thuis_kernel::boot::{self, BackgroundTasks, Boot};
use thuis_kernel::config::{Config, DatabaseUrl, DbConfig, Env};
use thuis_kernel::services::ServicesBuilder;
use thuis_kernel::{SharedClock, SystemClock, migrations};
use tokio::net::TcpListener;

use crate::error::CliError;
use crate::{registry, render_check, telemetry};

/// `thuis serve`: migrate (if configured), check that the API's database
/// role is bound by row-level security, start the kernel areas, serve until
/// SIGTERM/Ctrl-C, then stop background work and close the pool.
///
/// The database URLs never reach the API state. The owner URL
/// (`THUIS_MIGRATION_DATABASE_URL`) is dropped right after migrating; better
/// still, run `thuis migrate` as a one-shot container and leave it unset here
/// (see CONVENTIONS.md, "ops").
pub async fn run() -> Result<(), CliError> {
    let config = Config::from_env()?;
    telemetry::init(&config.log)?;
    let DbConfig {
        url,
        migration_url,
        max_connections,
    } = DbConfig::load(&Env)?;
    let registry::Serving { modules, labels } = registry::for_serving()?;
    let plan = migrations::plan(&modules)?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        modules = ?modules,
        "starting thuis"
    );

    // In production the dump before migrating is the compose flow
    // thuis-predump -> thuis-migrate -> thuis-api (deploy/truenas/compose.yaml):
    // serve runs there without THUIS_MIGRATION_DATABASE_URL.
    match migration_url {
        Some(owner_url) => {
            let mut conn = PgConnection::connect(owner_url.expose()).await?;
            let applied = migrate::run(&mut conn, &plan).await?;
            conn.close().await?;
            // Dropped here: nothing after start-up holds the owner's URL.
            drop(owner_url);
            tracing::info!(applied = applied.len(), "migrations up to date");
        }
        None => tracing::info!(
            "THUIS_MIGRATION_DATABASE_URL is not set: not migrating; /readyz reports pending migrations"
        ),
    }

    check_app_role(&url).await?;
    // Every new pool connection is checked the same way (require_app_role).
    let db = Database::connect_lazy(
        url.expose(),
        &PoolSettings {
            max_connections,
            ..PoolSettings::default()
        },
    )?;
    drop(url);
    let clock: SharedClock = Arc::new(SystemClock);
    let info = modules.info();
    let mut services = ServicesBuilder::new();
    let mut tasks = BackgroundTasks::new();
    boot::start(&mut Boot {
        env: &Env,
        config: &config,
        db: &db,
        clock: &clock,
        modules: &info,
        services: &mut services,
        tasks: &mut tasks,
    })
    .await?;
    // Whether PDF labels work (pdfium present, the worker starts): logged,
    // and recorded as `render.pdfium` for the System page. Never stops the
    // server; without pdfium only PDF labels answer 503.
    {
        let db = db.clone();
        let now = clock.now();
        tasks.spawn("render.check", async move {
            render_check::run(&labels, &db, now).await;
        });
    }

    let bind = config.http.bind;
    let state = AppState::new(AppStateParts {
        config,
        db: db.clone(),
        clock,
        modules: Arc::new(modules),
        services: services.build(),
        migrations: plan,
    });
    let app = thuis_api::router(state);
    let listener = TcpListener::bind(bind).await?;
    tracing::info!(%bind, "listening");
    // Background work stops as soon as the signal arrives, not after the
    // server drained: open event streams (SSE, the print agent's stream) end
    // on this token, and the graceful shutdown would otherwise wait for them
    // forever. Peer addresses reach handlers as ConnectInfo (sign-in rate
    // limiting falls back to them when there is no CF-Connecting-IP).
    let stopping = tasks.cancellation();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        stopping.cancel();
    })
    .await?;

    tracing::info!("shutting down");
    tasks.shutdown(Duration::from_secs(10)).await;
    db.close().await;
    Ok(())
}

/// Refuses to serve when `THUIS_DATABASE_URL` logs in as a role that could
/// bypass row-level security. When the database is not reachable yet, start
/// anyway: the pool checks every connection before using it, and `/readyz`
/// stays not ready until one succeeds.
async fn check_app_role(url: &DatabaseUrl) -> Result<(), CliError> {
    let mut conn = match PgConnection::connect(url.expose()).await {
        Ok(conn) => conn,
        Err(err) => {
            tracing::warn!(error = %err, "database not reachable yet; its role is checked on every connection");
            return Ok(());
        }
    };
    let check = role::check(&mut conn).await?;
    conn.close().await.ok();
    if check.is_ok() {
        tracing::info!(role = %check.role, "database role is bound by row-level security");
        Ok(())
    } else {
        Err(CliError::UnsafeRole(check))
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "cannot listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}
