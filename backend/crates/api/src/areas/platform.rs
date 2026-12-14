//! Platform routes: file upload/download, entity links, the admin audit log, system status (including the backup-status ingest endpoint for thuis-backup), settings.
//!
//! **Owner: platform workstream.** Mounted under `/api/v1`; this area owns the
//! path prefixes `/files`, `/links`, `/audit`, `/system`, `/settings`. Tag operations with `tags::PLATFORM`.
//!
//! Handlers here may use `state.db().system()` for kernel-internal work;
//! for anything done on behalf of a person, use the [`Db`](crate::Db)
//! extractor.
//!
//! | Method | Path | Who |
//! |---|---|---|
//! | `POST` | `/files?space_id=` | editors of the space (raw body, name in `X-File-Name`) |
//! | `GET` | `/files` | members (what they can see) |
//! | `GET` `PATCH` `DELETE` | `/files/{id}` | members read; editors rename and delete (`If-Match`) |
//! | `GET` | `/files/{id}/content` | members of the file's space |
//! | `POST` `GET` | `/links` | editors link; members list |
//! | `DELETE` | `/links/{id}` | editors (`If-Match`) |
//! | `GET` | `/audit` | the admin |
//! | `GET` | `/system/status` | the admin |
//! | `POST` | `/system/backup-reports` | an agent token with `system.backup_report` |
//! | `GET` | `/settings/global`, `/settings/global/{key}` | everyone signed in |
//! | `PUT` `DELETE` | `/settings/global/{key}` | the admin (`If-Match`) |
//! | `GET` | `/settings/spaces/{space_id}[/{key}]` | members of the space |
//! | `PUT` `DELETE` | `/settings/spaces/{space_id}/{key}` | owners of the space (`If-Match`) |
//! | `GET` `PUT` `DELETE` | `/settings/me[/{key}]` | the person themselves |

mod audit;
mod files;
mod links;
mod settings;
mod system;

use utoipa_axum::router::OpenApiRouter;

use crate::AppState;

/// This area's routes (relative to `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(files::routes())
        .merge(links::routes())
        .merge(audit::routes())
        .merge(system::routes())
        .merge(settings::routes())
}
