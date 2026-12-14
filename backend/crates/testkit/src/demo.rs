//! A tiny module for tests: one permission pair, one migration
//! (`migrations/demo/9000_demo_notes.sql`, a space-scoped table with the
//! standard columns and policies), a few routes, a manifest entry. Also the
//! smallest complete example of the module contract.

use axum::http::StatusCode;
use thuis_api::extract::Json;
use thuis_api::{AgentAuth, ApiResult, AppState, Auth, Db};
use thuis_kernel::{ClientEntry, ManifestContext, Module, ModuleMigrations, Permission};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

/// Version range reserved for test-only modules.
pub const DEMO_RANGE: std::ops::RangeInclusive<i64> = 9000..=9099;

/// The demo module (key `demo`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DemoModule;

/// Its permissions.
pub const PERMISSIONS: &[Permission] = &[
    Permission::new("demo.read", "See demo notes"),
    Permission::new("demo.write", "Write demo notes"),
];

impl Module<AppState> for DemoModule {
    fn key(&self) -> &'static str {
        "demo"
    }

    fn permissions(&self) -> &'static [Permission] {
        PERMISSIONS
    }

    fn migrations(&self) -> Option<ModuleMigrations> {
        Some(ModuleMigrations {
            range: DEMO_RANGE,
            migrator: sqlx::migrate!("migrations/demo"),
        })
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::new()
            .routes(routes!(ping))
            .routes(routes!(create_note))
            .routes(routes!(agent_whoami))
    }

    fn manifest(&self, cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: if cx.locale == "nl" { "Proef" } else { "Demo" }.into(),
            icon: "note.text".into(),
            order: 100,
            home_card: false,
        }
    }
}

/// `GET /api/v1/demo/ping` response.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Ping {
    /// The caller.
    pub user_id: Uuid,
    /// Notes the caller can see (row-level security decides).
    pub visible_notes: i64,
}

/// Counts the notes the caller may see; needs `demo.read`.
#[utoipa::path(get, path = "/ping", tag = "demo", operation_id = "demo_ping_get",
    security(("bearer" = [])),
    responses((status = 200, body = Ping)))]
pub async fn ping(Auth(actor): Auth, Db(db): Db) -> ApiResult<Json<Ping>> {
    actor.require_permission("demo.read")?;
    let mut tx = db.begin().await?;
    // Runtime query: the demo schema exists only in test databases, not in
    // the dev database the query macros check against.
    let visible_notes: i64 = sqlx::query_scalar("SELECT count(*) FROM demo.notes")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(Ping {
        user_id: actor.user_id(),
        visible_notes,
    }))
}

/// `POST /api/v1/demo/notes` body.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct NewNote {
    /// Where the note goes.
    pub space_id: Uuid,
    /// The text.
    pub body: String,
    /// Ignored for people who are not the admin: the database stamps the
    /// acting person.
    pub created_by: Option<Uuid>,
}

/// `POST /api/v1/demo/notes` response.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Note {
    /// Note id.
    pub id: Uuid,
    /// Its space.
    pub space_id: Uuid,
    /// Who wrote it, as stored.
    pub created_by: Uuid,
}

/// Creates a note; needs `demo.write` and editor rights in the space.
#[utoipa::path(post, path = "/notes", tag = "demo", operation_id = "demo_notes_create",
    security(("bearer" = [])),
    request_body = NewNote,
    responses((status = 201, body = Note)))]
pub async fn create_note(
    Auth(actor): Auth,
    Db(db): Db,
    Json(new): Json<NewNote>,
) -> ApiResult<(StatusCode, Json<Note>)> {
    actor.require_permission("demo.write")?;
    let mut tx = db.begin().await?;
    let (id, created_by): (Uuid, Uuid) = sqlx::query_as(
        "INSERT INTO demo.notes (space_id, body, created_by) \
         VALUES ($1, $2, coalesce($3, core.current_user_id())) RETURNING id, created_by",
    )
    .bind(new.space_id)
    .bind(new.body)
    .bind(new.created_by)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(Note {
            id,
            space_id: new.space_id,
            created_by,
        }),
    ))
}

/// `GET /api/v1/demo/agent` response.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct AgentWhoami {
    /// Always false for agents.
    pub is_admin: bool,
    /// The agent's scopes.
    pub permissions: Vec<String>,
}

/// An agent-only route (no explicit operation id: the registry prefixes the
/// function name with `demo_`).
#[utoipa::path(get, path = "/agent", tag = "demo",
    security(("bearer" = [])),
    responses((status = 200, body = AgentWhoami)))]
pub async fn agent_whoami(AgentAuth(agent): AgentAuth) -> ApiResult<Json<AgentWhoami>> {
    Ok(Json(AgentWhoami {
        is_admin: agent.is_admin(),
        permissions: agent.permissions().iter().cloned().collect(),
    }))
}
