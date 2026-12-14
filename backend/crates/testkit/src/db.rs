//! One database per test.
//!
//! The first test that needs a given migration set builds a template database
//! (`thuis_tpl_<fingerprint>`) under an advisory lock: it ensures the roles,
//! creates the database owned by `thuis_owner` and runs the real migration
//! runner. Every test then clones the template (`CREATE DATABASE ...
//! TEMPLATE`), which takes milliseconds, and drops its clone at the end.
//! A changed migration changes the fingerprint, so a stale template is never
//! reused. `scripts/dev-db.sh clean-test-dbs` removes old ones.

use std::str::FromStr;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};
use thuis_db::bootstrap::{self, Role};
use thuis_db::migrate::{self, MigrationPlan};
use thuis_db::{Database, ScopedDb, SessionContext, SystemDb};
use uuid::Uuid;

/// `thuis_app`'s password in dev and test clusters (`scripts/dev-db.sh` sets
/// the same).
pub const DEV_APP_PASSWORD: &str = "thuis_app_dev";
/// `thuis_owner`'s password in dev and test clusters.
pub const DEV_OWNER_PASSWORD: &str = "thuis_owner_dev";

/// Serialises template builds across test threads and processes. ASCII "thuis_tk".
const TEMPLATE_LOCK: i64 = 0x7468_7569_735f_746b;

/// A migrated database for one test.
pub struct TestDb {
    name: String,
    admin: PgConnectOptions,
    app: Database,
    superuser: PgPool,
}

impl std::fmt::Debug for TestDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestDb").field("name", &self.name).finish()
    }
}

impl TestDb {
    /// A database with the kernel migrations.
    pub async fn new() -> Self {
        let plan = MigrationPlan::new(vec![
            thuis_kernel::migrations::kernel().expect("kernel migrations"),
        ])
        .expect("kernel plan");
        Self::with_plan(&plan).await
    }

    /// A database with every migration of `plan` applied.
    pub async fn with_plan(plan: &MigrationPlan) -> Self {
        let admin = admin_options();
        let template = format!("thuis_tpl_{}", &plan.fingerprint()[..16]);
        let mut conn = PgConnection::connect_with(&admin)
            .await
            .expect("connect to THUIS_TEST_DATABASE_URL (is `scripts/dev-db.sh start` running?)");
        ensure_template(&mut conn, &admin, &template, plan).await;
        let name = format!("thuis_test_{}", Uuid::now_v7().simple());
        create_from_template(&mut conn, &name, &template).await;
        conn.close().await.ok();
        Self::open(name, admin).await
    }

    /// An empty database (no migrations), owned by `thuis_owner`. For tests of
    /// the migration runner itself.
    pub async fn empty() -> Self {
        let admin = admin_options();
        let mut conn = PgConnection::connect_with(&admin)
            .await
            .expect("connect to THUIS_TEST_DATABASE_URL (is `scripts/dev-db.sh start` running?)");
        lock(&mut conn).await;
        ensure_roles(&mut conn).await;
        unlock(&mut conn).await;
        let name = format!("thuis_test_{}", Uuid::now_v7().simple());
        exec(
            &mut conn,
            format!("CREATE DATABASE {name} OWNER thuis_owner"),
        )
        .await;
        conn.close().await.ok();
        Self::open(name, admin).await
    }

    async fn open(name: String, admin: PgConnectOptions) -> Self {
        let app = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(
                admin
                    .clone()
                    .username("thuis_app")
                    .password(DEV_APP_PASSWORD)
                    .database(&name)
                    .application_name("thuis-test-app"),
            )
            .await
            .expect("connect as thuis_app");
        let superuser = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(
                admin
                    .clone()
                    .database(&name)
                    .application_name("thuis-test-superuser"),
            )
            .await
            .expect("connect as superuser");
        Self {
            name,
            admin,
            app: Database::from_pool(app),
            superuser,
        }
    }

    /// The database name (for messages).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The `thuis_app` pool, as the API holds it.
    pub fn database(&self) -> &Database {
        &self.app
    }

    /// A [`ScopedDb`] acting for `user_id`.
    pub fn scoped(&self, user_id: Uuid, is_admin: bool) -> ScopedDb {
        self.app.scoped(SessionContext { user_id, is_admin })
    }

    /// A [`SystemDb`] (kernel-internal context).
    pub fn system(&self) -> SystemDb {
        self.app.system()
    }

    /// A superuser pool on this database: bypasses row-level security. Use it
    /// to arrange or inspect data, never to test access.
    pub fn superuser(&self) -> &PgPool {
        &self.superuser
    }

    /// A new connection that acts as the table owner (`SET ROLE
    /// thuis_owner`), for FORCE ROW LEVEL SECURITY tests and the migration
    /// runner.
    pub async fn owner_connection(&self) -> PgConnection {
        let mut conn = self.superuser_connection().await;
        exec(&mut conn, "SET ROLE thuis_owner".to_owned()).await;
        conn
    }

    /// A new superuser connection on this database.
    pub async fn superuser_connection(&self) -> PgConnection {
        PgConnection::connect_with(&self.admin.clone().database(&self.name))
            .await
            .expect("connect as superuser")
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        if std::env::var_os("THUIS_TEST_KEEP_DB").is_some() {
            eprintln!("keeping test database {}", self.name);
            return;
        }
        let name = self.name.clone();
        let admin = self.admin.clone();
        // Drop runs inside the test's runtime; do the async work on a thread
        // with its own runtime and wait for it.
        let dropped = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            runtime.block_on(async move {
                let mut conn = PgConnection::connect_with(&admin).await.ok()?;
                let dropping = sqlx::query(AssertSqlSafe(format!(
                    "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
                )))
                .execute(&mut conn);
                tokio::select! {
                    done = dropping => { done.ok()?; }
                    () = end_stuck_sign_ins(&admin) => {}
                }
                conn.close().await.ok()
            })
        })
        .join();
        if !matches!(dropped, Ok(Some(()))) {
            eprintln!("could not drop test database {}", self.name);
        }
    }
}

/// DROP DATABASE waits until every backend in the cluster has accepted a
/// ProcSignalBarrier. A backend half-way through signing in does that only
/// when its client answers, or at `authentication_timeout` (a minute). Its
/// client can be stuck: a background task of a test whose runtime is blocked
/// in this very `Drop` (or another test's), which started connecting just
/// before. Every DROP and new test database in the cluster then waits a
/// minute. So, while the DROP waits, end sign-ins that have been stuck for
/// ten seconds; their clients are gone or about to be. A real sign-in takes
/// milliseconds, but a test process run at low priority on a busy machine
/// can take a few seconds, and ending that one fails its test (57P01 at
/// start-up). Never returns.
async fn end_stuck_sign_ins(admin: &PgConnectOptions) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Ok(mut conn) = PgConnection::connect_with(admin).await {
            sqlx::query(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE backend_type = 'client backend' AND state = 'starting' \
                   AND backend_start < now() - interval '10 seconds'",
            )
            .execute(&mut conn)
            .await
            .ok();
            conn.close().await.ok();
        }
    }
}

fn admin_options() -> PgConnectOptions {
    let url = std::env::var("THUIS_TEST_DATABASE_URL").expect(
        "THUIS_TEST_DATABASE_URL is not set (it is in .cargo/config.toml; \
         run tests with cargo from the backend/ directory)",
    );
    PgConnectOptions::from_str(&url)
        .expect("THUIS_TEST_DATABASE_URL is not a valid Postgres URL")
        .application_name("thuis-testkit")
}

async fn ensure_roles(conn: &mut PgConnection) {
    bootstrap::ensure_roles(conn).await.expect("ensure roles");
    bootstrap::set_login_password(conn, Role::App, DEV_APP_PASSWORD)
        .await
        .expect("set thuis_app password");
    bootstrap::set_login_password(conn, Role::Owner, DEV_OWNER_PASSWORD)
        .await
        .expect("set thuis_owner password");
}

async fn ensure_template(
    conn: &mut PgConnection,
    admin: &PgConnectOptions,
    template: &str,
    plan: &MigrationPlan,
) {
    lock(conn).await;
    let exists = database_exists(conn, template).await;
    if !exists {
        ensure_roles(conn).await;
        let build = format!("{template}_build");
        exec(
            conn,
            format!("DROP DATABASE IF EXISTS {build} WITH (FORCE)"),
        )
        .await;
        exec(conn, format!("CREATE DATABASE {build} OWNER thuis_owner")).await;
        let mut target = PgConnection::connect_with(&admin.clone().database(&build))
            .await
            .expect("connect to template build");
        migrate::run(&mut target, plan)
            .await
            .unwrap_or_else(|e| panic!("migrations failed while building {template}: {e}"));
        target.close().await.ok();
        exec(conn, format!("ALTER DATABASE {build} RENAME TO {template}")).await;
    }
    unlock(conn).await;
}

/// Role changes and template builds are serialised cluster-wide (ALTER ROLE
/// from two sessions at once fails with "tuple concurrently updated").
async fn lock(conn: &mut PgConnection) {
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(TEMPLATE_LOCK)
        .execute(&mut *conn)
        .await
        .expect("testkit lock");
}

async fn unlock(conn: &mut PgConnection) {
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(TEMPLATE_LOCK)
        .execute(&mut *conn)
        .await
        .expect("testkit unlock");
}

async fn create_from_template(conn: &mut PgConnection, name: &str, template: &str) {
    // Postgres refuses to copy a template while another session copies it
    // ("source database is being accessed by other users"); retry briefly.
    let sql = format!("CREATE DATABASE {name} TEMPLATE {template} OWNER thuis_owner");
    for attempt in 0..50 {
        match sqlx::query(AssertSqlSafe(sql.clone()))
            .execute(&mut *conn)
            .await
        {
            Ok(_) => return,
            Err(sqlx::Error::Database(e))
                if e.code().as_deref() == Some("55006") && attempt < 49 =>
            {
                tokio::time::sleep(Duration::from_millis(20 + 10 * attempt)).await;
            }
            Err(e) => panic!("could not create {name} from {template}: {e}"),
        }
    }
}

async fn database_exists(conn: &mut PgConnection, name: &str) -> bool {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1) AS "exists!""#,
        name
    )
    .fetch_one(&mut *conn)
    .await
    .expect("query pg_database")
}

/// Runs a utility statement built from trusted, generated identifiers.
async fn exec(conn: &mut PgConnection, sql: String) {
    sqlx::query(AssertSqlSafe(sql.clone()))
        .execute(conn)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}
