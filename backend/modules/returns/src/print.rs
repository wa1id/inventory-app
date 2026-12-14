//! Printing a case's label through the kernel's printing API, the case's
//! print list, finding a print by its kernel job, and the subscription that
//! follows the job (`printing.job_updated`).

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use thuis_api::extract::{Json, Path, Query};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::{ScopedDb, ScopedTx, TxOptions};
use thuis_kernel::events::Event;
use thuis_kernel::files::FileStore;
use thuis_kernel::jobs::JobContext;
use thuis_kernel::printing::{self, Hub, JobStatus, PrintRequest, Source};
use thuis_kernel::{Access, Actor, Error, Result};
use thuis_render::Renderer;
use uuid::Uuid;

use crate::errors::{self, IdempotencyKey, recently_printed};
use crate::labels::{self, SharedRenderer};
use crate::model::{
    PrintFindQuery, ReturnsPrint, ReturnsPrintList, ReturnsPrintRequest, ReturnsPrintResult,
    ReturnsPrintStatus, ReturnsStatus, ReturnsTimelineKind, TimelineDetails,
};
use crate::store::{self, PRINT};
use crate::{PRINT_PERMISSION, READ, cases, rules};

/// Prints of a case shown at most.
pub const PRINT_LIST_LIMIT: i64 = 20;

/// The statuses that count as "printed recently" (on its way or out).
const RECENT: [&str; 4] = ["submitting", "queued", "sent", "printed"];

/// What a print request led to.
#[derive(Debug, Clone, PartialEq)]
pub enum PrintAnswer {
    /// Queued (or the same print again for a known key).
    Queued(ReturnsPrintResult),
    /// The same label, framed the same way, went to the printer less than
    /// ten minutes ago: ask the person, then send again with `confirm` and
    /// a new key.
    RecentlyPrinted {
        /// When.
        printed_at: DateTime<Utc>,
        /// How far it got: `printed`, or still on its way.
        status: ReturnsPrintStatus,
    },
}

#[derive(Debug, Clone)]
struct PrintRow {
    id: Uuid,
    space_id: Uuid,
    case_id: Uuid,
    label_id: Uuid,
    print_job_id: Option<Uuid>,
    status: String,
    copies: i16,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl PrintRow {
    fn into_print(self) -> Result<ReturnsPrint> {
        Ok(ReturnsPrint {
            id: self.id,
            case_id: self.case_id,
            label_id: self.label_id,
            print_job_id: self.print_job_id,
            status: ReturnsPrintStatus::parse(&self.status)?,
            copies: self.copies,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

async fn by_key(tx: &mut ScopedTx, person: Uuid, key: &str) -> Result<Option<PrintRow>> {
    Ok(sqlx::query_as!(
        PrintRow,
        "SELECT id, space_id, case_id, label_id, print_job_id, status, copies, created_by, \
                created_at, updated_at \
         FROM returns.prints WHERE created_by = $1 AND idempotency_key = $2 \
         ORDER BY created_at LIMIT 1",
        person,
        key,
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn by_id(tx: &mut ScopedTx, id: Uuid) -> Result<PrintRow> {
    sqlx::query_as!(
        PrintRow,
        "SELECT id, space_id, case_id, label_id, print_job_id, status, copies, created_by, \
                created_at, updated_at \
         FROM returns.prints WHERE id = $1",
        id,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("print"))
}

fn copies(input: &ReturnsPrintRequest) -> Result<u8> {
    let copies = input.copies.unwrap_or(1);
    if !(1..=5).contains(&copies) {
        return Err(
            errors::invalid("returns.copies", "copies", "copies must be 1 to 5")
                .param("min", 1)
                .param("max", 5),
        );
    }
    Ok(copies)
}

/// Sends the case's label to the printer (returns.md, "Print"): needs
/// `returns.print` and `printing.print` and editor rights in the space.
/// Idempotent per person and `key`.
#[allow(clippy::too_many_arguments)]
pub async fn print_case(
    db: &ScopedDb,
    actor: &Actor,
    hub: &Hub,
    store: &FileStore,
    renderer: &dyn Renderer,
    now: DateTime<Utc>,
    case_id: Uuid,
    key: &str,
    input: ReturnsPrintRequest,
) -> Result<PrintAnswer> {
    actor.require_permission(PRINT_PERMISSION)?;
    actor.require_permission(printing::PRINT)?;
    if !rules::valid_print_key(key) {
        return Err(errors::invalid(
            "returns.print_key",
            "Idempotency-Key",
            "the Idempotency-Key must be 1 to 100 visible ASCII characters",
        ));
    }
    let copies = copies(&input)?;

    // 1. The same key again.
    let mut tx = db.begin().await?;
    let earlier = by_key(&mut tx, actor.user_id(), key).await?;
    tx.commit().await?;
    let (row, replayed) = match earlier {
        Some(row) if row.case_id != case_id => {
            return Err(errors::invalid(
                "returns.print_key_reused",
                "Idempotency-Key",
                "This Idempotency-Key was used for another print",
            ));
        }
        Some(row) if row.print_job_id.is_some() => {
            let printer = printing::status(db, actor).await?;
            return Ok(PrintAnswer::Queued(ReturnsPrintResult {
                print: row.into_print()?,
                printer,
                replayed: true,
            }));
        }
        // Submitted before without a job (a crash, or the printer was
        // missing): try again with the same row, if the case still allows
        // this print.
        Some(row) => {
            still_printable(db, actor, case_id, &row).await?;
            (row, true)
        }
        None => match check_and_insert(db, actor, now, case_id, key, copies, &input).await? {
            Ok(row) => (row, false),
            Err(answer) => return Ok(answer),
        },
    };

    // 3. Submit the picture of the current frame.
    let label = {
        let mut tx = db.begin().await?;
        let label = store::label_row(&mut tx, row.label_id).await;
        tx.commit().await?;
        label
    };
    let submitted = match label {
        Ok(label) => match labels::rendered_png(db, actor, store, renderer, &label, false).await {
            Ok(png) => {
                printing::submit(
                    db,
                    actor,
                    hub,
                    now,
                    PrintRequest {
                        space_id: row.space_id,
                        printer_id: None,
                        source: Source::Image(png.to_vec()),
                        copies,
                        idempotency_key: format!("returns:{case_id}:{key}"),
                    },
                )
                .await
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    };
    let submitted = match submitted {
        Ok(s) => s,
        Err(e) => {
            mark_failed(db, row.id, now).await;
            return Err(e);
        }
    };

    // 4. Record the job.
    let job = submitted.job;
    let status = ReturnsPrintStatus::from(job.status);
    let mut tx = db.begin().await?;
    let recorded = sqlx::query_scalar!(
        "UPDATE returns.prints SET print_job_id = $2, status = $3, updated_at = $4 \
         WHERE id = $1 AND print_job_id IS NULL RETURNING id",
        row.id,
        job.id,
        status.as_str(),
        now,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if recorded.is_some() {
        store::timeline(
            &mut tx,
            row.space_id,
            case_id,
            ReturnsTimelineKind::PrintRequested,
            &TimelineDetails {
                print_job_id: Some(job.id),
                ..TimelineDetails::default()
            },
            now,
        )
        .await?;
        store::emit(
            &mut tx,
            "returns.print.queued",
            row.space_id,
            PRINT,
            row.id,
            json!({
                "id": row.id,
                "case_id": case_id,
                "print_job_id": job.id,
                "status": status,
            }),
        )
        .await?;
        store::audit(
            &mut tx,
            store::case_audit("returns.case.print_requested", row.space_id, case_id)
                .details(json!({
                    "case_id": case_id,
                    "space_id": row.space_id,
                    "print_id": row.id,
                    "print_job_id": job.id,
                    "copies": copies,
                }))
                .via_admin(actor.is_admin()),
        )
        .await?;
    }
    let print = by_id(&mut tx, row.id).await?.into_print()?;
    tx.commit().await?;

    // 5. Whether a label sent now would come out.
    let printer = printing::status(db, actor).await?;
    Ok(PrintAnswer::Queued(ReturnsPrintResult {
        print,
        printer,
        replayed: replayed || submitted.replayed,
    }))
}

/// A key's earlier print that never reached the printer is only sent again
/// when it still could be asked for now: the person may still print this
/// case, it is open, and its label is the one that print was of (not
/// cancelled, closed or given a new label meanwhile).
async fn still_printable(
    db: &ScopedDb,
    actor: &Actor,
    case_id: Uuid,
    row: &PrintRow,
) -> Result<()> {
    let mut tx = db.begin().await?;
    let (case, _) =
        cases::authorized(&mut tx, actor, case_id, PRINT_PERMISSION, Access::Write).await?;
    tx.commit().await?;
    if !rules::is_open(case.status()?) {
        return Err(closed());
    }
    if case.label_id != Some(row.label_id) {
        return Err(Error::conflict(
            "This return has another label now. Print it again to send that one.",
        )
        .reason("returns.label_changed"));
    }
    Ok(())
}

fn closed() -> Error {
    Error::conflict("This return is closed.").reason("returns.closed")
}

/// Step 2 in one serializable transaction: access, the case can print,
/// the ten-minute question, the new row.
async fn check_and_insert(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    key: &str,
    copies: u8,
    input: &ReturnsPrintRequest,
) -> Result<std::result::Result<PrintRow, PrintAnswer>> {
    let mut tx = db.begin_with(TxOptions::SERIALIZABLE).await?;
    let (case, _) =
        cases::authorized(&mut tx, actor, case_id, PRINT_PERMISSION, Access::Write).await?;
    if !rules::is_open(case.status()?) {
        return Err(closed());
    }
    let Some(label_id) = case.label_id else {
        return Err(Error::conflict("Add a label first.").reason("returns.no_label"));
    };
    // The latest print of this label as it is framed now (a moved frame
    // or a new label is a different print, not a repeat).
    let since = now - Duration::minutes(rules::REPRINT_CONFIRM_MINUTES);
    let recent = sqlx::query!(
        "SELECT p.created_at, p.status FROM returns.prints p \
         WHERE p.space_id = $1 AND p.case_id = $2 AND p.label_id = $3 \
           AND p.status = ANY($4) AND p.created_at > $5 \
           AND NOT EXISTS ( \
               SELECT 1 FROM returns.timeline t \
               WHERE t.space_id = p.space_id AND t.case_id = p.case_id \
                 AND t.kind = 'crop_changed' AND t.occurred_at > p.created_at) \
         ORDER BY p.created_at DESC LIMIT 1",
        case.space_id,
        case_id,
        label_id,
        &RECENT.map(str::to_owned)[..],
        since,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(recent) = recent
        && input.confirm != Some(true)
    {
        tx.commit().await?;
        return Ok(Err(PrintAnswer::RecentlyPrinted {
            printed_at: recent.created_at,
            status: ReturnsPrintStatus::parse(&recent.status)?,
        }));
    }
    let inserted = sqlx::query_as!(
        PrintRow,
        "INSERT INTO returns.prints \
             (space_id, case_id, label_id, idempotency_key, copies, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $6) \
         ON CONFLICT ON CONSTRAINT prints_key DO NOTHING \
         RETURNING id, space_id, case_id, label_id, print_job_id, status, copies, created_by, \
                   created_at, updated_at",
        case.space_id,
        case_id,
        label_id,
        key,
        i16::from(copies),
        now,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = inserted else {
        // The same key in a concurrent request: the serializable check
        // fails one of the two, so this is rare.
        return Err(Error::Unavailable(
            "This print is already on its way. Try again.".to_owned(),
        ));
    };
    tx.commit().await?;
    Ok(Ok(row))
}

/// A print that could not be submitted never blocks a reprint.
async fn mark_failed(db: &ScopedDb, id: Uuid, now: DateTime<Utc>) {
    let result = async {
        let mut tx = db.begin().await?;
        sqlx::query!(
            "UPDATE returns.prints SET status = 'failed', updated_at = $2 \
             WHERE id = $1 AND print_job_id IS NULL",
            id,
            now
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok::<_, Error>(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(print = %id, error = %e, "could not mark a print failed");
    }
}

/// A case's prints, newest first, at most 20 (`returns.read`, viewer).
pub async fn list_prints(db: &ScopedDb, actor: &Actor, case_id: Uuid) -> Result<ReturnsPrintList> {
    let mut tx = db.begin().await?;
    let (case, _) = cases::authorized(&mut tx, actor, case_id, READ, Access::Read).await?;
    let rows = sqlx::query_as!(
        PrintRow,
        "SELECT id, space_id, case_id, label_id, print_job_id, status, copies, created_by, \
                created_at, updated_at \
         FROM returns.prints WHERE space_id = $1 AND case_id = $2 \
         ORDER BY created_at DESC, id DESC LIMIT $3",
        case.space_id,
        case_id,
        PRINT_LIST_LIMIT,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ReturnsPrintList {
        prints: rows
            .into_iter()
            .map(PrintRow::into_print)
            .collect::<Result<_>>()?,
    })
}

/// The print of a kernel job (`returns.read`): how a printing notification
/// leads to its case. 404 when no visible print has that job.
pub async fn find_print(db: &ScopedDb, actor: &Actor, print_job_id: Uuid) -> Result<ReturnsPrint> {
    actor.require_permission(READ)?;
    let mut tx = db.begin().await?;
    let row = sqlx::query_as!(
        PrintRow,
        "SELECT p.id, p.space_id, p.case_id, p.label_id, p.print_job_id, p.status, p.copies, \
                p.created_by, p.created_at, p.updated_at \
         FROM returns.prints p \
         JOIN returns.cases c ON c.space_id = p.space_id AND c.id = p.case_id \
         WHERE p.print_job_id = $1 AND c.deleted_at IS NULL",
        print_job_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("print"))?;
    cases::authorized(&mut tx, actor, row.case_id, READ, Access::Read).await?;
    tx.commit().await?;
    row.into_print()
}

// ---------------------------------------------------------------------------
// Following the kernel job
// ---------------------------------------------------------------------------

/// How long a print may stay `submitting` before a job update for an
/// unknown job stops waiting for it.
const SUBMITTING_GRACE_MINUTES: i64 = 5;

/// The `print_status` subscription to `printing.job_updated`: copies the
/// job's status to its print (never backwards), and on the first `printed`
/// moves the case from `imported` to `printed`.
pub async fn on_job_updated(cx: JobContext, event: Event) -> Result<()> {
    job_updated(cx.db(), cx.now(), &event).await
}

/// [`on_job_updated`] with its parts (tests call it directly).
pub async fn job_updated(db: &ScopedDb, now: DateTime<Utc>, event: &Event) -> Result<()> {
    let (Some(job_id), Some("printing.job")) = (event.entity_id, event.entity.as_deref()) else {
        return Ok(());
    };
    let Some(status) = event
        .payload
        .get("status")
        .and_then(|s| serde_json::from_value::<JobStatus>(s.clone()).ok())
    else {
        return Ok(());
    };
    let new = ReturnsPrintStatus::from(status);
    let mut tx = db.begin().await?;
    let row = sqlx::query_as!(
        PrintRow,
        "SELECT id, space_id, case_id, label_id, print_job_id, status, copies, created_by, \
                created_at, updated_at \
         FROM returns.prints WHERE print_job_id = $1 FOR UPDATE",
        job_id,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        // The job may be ours before its id is recorded: wait for it.
        let pending = match event.space_id {
            Some(space_id) => {
                sqlx::query_scalar!(
                    r#"SELECT EXISTS (
                       SELECT 1 FROM returns.prints
                       WHERE space_id = $1 AND status = 'submitting' AND print_job_id IS NULL
                         AND created_at > $2
                   ) AS "pending!""#,
                    space_id,
                    now - Duration::minutes(SUBMITTING_GRACE_MINUTES),
                )
                .fetch_one(&mut *tx)
                .await?
            }
            None => false,
        };
        tx.commit().await?;
        return if pending {
            Err(Error::Unavailable(
                "a print of this space is still being recorded".to_owned(),
            ))
        } else {
            Ok(())
        };
    };
    let old = ReturnsPrintStatus::parse(&row.status)?;
    if new.rank() <= old.rank() {
        tx.commit().await?;
        return Ok(());
    }
    sqlx::query!(
        "UPDATE returns.prints SET status = $2, updated_at = $3 WHERE id = $1",
        row.id,
        new.as_str(),
        now,
    )
    .execute(&mut *tx)
    .await?;
    store::emit(
        &mut tx,
        "returns.print.updated",
        row.space_id,
        PRINT,
        row.id,
        json!({
            "id": row.id,
            "case_id": row.case_id,
            "print_job_id": job_id,
            "status": new,
        }),
    )
    .await?;
    match new {
        ReturnsPrintStatus::Printed => {
            let moved = sqlx::query!(
                r#"UPDATE returns.cases c
                   SET status = CASE WHEN c.status = 'imported' THEN 'printed' ELSE c.status END,
                       printed_at = $3
                   WHERE c.space_id = $1 AND c.id = $2 AND c.printed_at IS NULL
                   RETURNING new.version AS "version!", new.status AS "status!",
                             old.status AS "before!""#,
                row.space_id,
                row.case_id,
                event.at,
            )
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(moved) = moved {
                let from = ReturnsStatus::parse(&moved.before)?;
                let to = ReturnsStatus::parse(&moved.status)?;
                store::timeline(
                    &mut tx,
                    row.space_id,
                    row.case_id,
                    ReturnsTimelineKind::Printed,
                    &TimelineDetails {
                        from_status: (from != to).then_some(from),
                        to_status: (from != to).then_some(to),
                        print_job_id: Some(job_id),
                        ..TimelineDetails::default()
                    },
                    now,
                )
                .await?;
                store::emit_case(
                    &mut tx,
                    "printed",
                    row.space_id,
                    row.case_id,
                    moved.version,
                    to,
                )
                .await?;
            }
        }
        ReturnsPrintStatus::Failed | ReturnsPrintStatus::Expired => {
            store::timeline(
                &mut tx,
                row.space_id,
                row.case_id,
                ReturnsTimelineKind::PrintFailed,
                &TimelineDetails {
                    print_job_id: Some(job_id),
                    ..TimelineDetails::default()
                },
                now,
            )
            .await?;
        }
        _ => {}
    }
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// Print the case's label (one `Idempotency-Key` per tap).
#[utoipa::path(post, path = "/cases/{case_id}/print", tag = "returns", operation_id = "returns_case_print",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("Idempotency-Key" = String, Header,
         description = "1-100 visible ASCII characters, a new one per tap (a UUID)")),
    request_body = ReturnsPrintRequest,
    responses(
        (status = 202, description = "Queued (or the same print again for a known key)", body = ReturnsPrintResult),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.print or printing.print, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Closed, no label, no printer, or printed in the last ten minutes (type `/problems/recently-printed`: send again with `confirm` and a new key)", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A missing or bad Idempotency-Key, or bad copies", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "A concurrent print (retry), or label printing is not set up", body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::too_many_arguments)]
pub async fn case_print(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IdempotencyKey(key): IdempotencyKey,
    Json(input): Json<ReturnsPrintRequest>,
) -> ApiResult<Response> {
    let hub = state.services().require::<Hub>()?;
    let store = state.services().require::<FileStore>()?;
    let now = state.clock().now();
    let answer = print_case(
        &db,
        &actor,
        &hub,
        &store,
        renderer.as_ref(),
        now,
        case_id,
        &key,
        input,
    )
    .await?;
    Ok(match answer {
        PrintAnswer::Queued(result) => (StatusCode::ACCEPTED, Json(result)).into_response(),
        PrintAnswer::RecentlyPrinted { printed_at, status } => {
            recently_printed(printed_at, status.as_str(), now)
        }
    })
}

/// A case's prints, newest first (at most 20).
#[utoipa::path(get, path = "/cases/{case_id}/prints", tag = "returns", operation_id = "returns_print_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id")),
    responses(
        (status = 200, description = "The prints", body = ReturnsPrintList),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn print_list(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
) -> ApiResult<Json<ReturnsPrintList>> {
    Ok(Json(list_prints(&db, &actor, case_id).await?))
}

/// The print of a kernel print job (from a printing notification's
/// `data.job_id`).
#[utoipa::path(get, path = "/prints", tag = "returns", operation_id = "returns_print_find",
    security(("bearer" = []), ("session_cookie" = [])),
    params(PrintFindQuery),
    responses(
        (status = 200, description = "The print", body = ReturnsPrint),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No visible print has that job", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "print_job_id missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn print_find(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<PrintFindQuery>,
) -> ApiResult<Json<ReturnsPrint>> {
    Ok(Json(find_print(&db, &actor, query.print_job_id).await?))
}
