//! Return cases: list, read, change the note, the refund amount and the
//! refund-received mark, delete and restore.
//!
//! Each operation is a public function over a [`ScopedDb`] (for the web
//! console as much as for the handlers below): it checks the permission and
//! the space role with `authz::require` first, then works in one
//! transaction that also writes the audit row and the outbox event.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query, etag};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Access, Actor, Error, PageQuery, Result, authz};
use uuid::Uuid;

use crate::model::{
    CaseListQuery, ReturnsCaseDetail, ReturnsCaseField, ReturnsCasePage, ReturnsCaseUpdate,
};
use crate::rules;
use crate::store::{self, CaseRow};
use crate::{READ, WRITE, errors};

/// The longest note, in characters.
pub const NOTES_MAX_CHARS: usize = 2000;
/// The longest title, in characters.
pub const TITLE_MAX_CHARS: usize = 120;

// ---------------------------------------------------------------------------
// Input rules
// ---------------------------------------------------------------------------

/// Trimmed; an empty string means "none".
pub(crate) fn trimmed(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Optional text of at most `max` characters.
pub(crate) fn optional_text(
    raw: Option<String>,
    max: usize,
    field: &str,
) -> Result<Option<String>> {
    match trimmed(raw) {
        Some(text) if text.chars().count() > max => Err(errors::invalid(
            "returns.too_long",
            field,
            format!("{field} must be at most {max} characters"),
        )
        .param("max", max)),
        other => Ok(other),
    }
}

/// A case title: 1-120 characters on one line.
pub(crate) fn title(raw: &str) -> Result<String> {
    let title = raw.trim();
    if title.is_empty() || title.chars().count() > TITLE_MAX_CHARS || title.contains(['\n', '\r']) {
        return Err(errors::invalid(
            "returns.title_invalid",
            "title",
            "title must be 1 to 120 characters on one line",
        )
        .param("max", TITLE_MAX_CHARS));
    }
    Ok(title.to_owned())
}

fn amount(value: Option<i64>) -> Result<Option<i64>> {
    match value {
        Some(a) if a < 0 => Err(errors::invalid(
            "returns.amount_negative",
            "expected_amount_cents",
            "expected_amount_cents must be 0 or more",
        )),
        other => Ok(other),
    }
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// A case with its current label, as `actor` (the person `tx` acts for)
/// sees it.
pub(crate) async fn detail(
    tx: &mut ScopedTx,
    actor: &Actor,
    case_id: Uuid,
    already_imported: bool,
) -> Result<ReturnsCaseDetail> {
    let row = store::case_row(tx, case_id).await?;
    let label = match row.label_id {
        Some(label_id) => match store::label_row(tx, label_id).await {
            Ok(label) => Some(label.into_label()?),
            Err(Error::NotFound(_)) => None,
            Err(e) => return Err(e),
        },
        None => None,
    };
    Ok(ReturnsCaseDetail {
        case: row.into_case(actor)?,
        label,
        already_imported,
    })
}

/// A visible case and the decision to `access` it (404 when invisible, 403
/// without the permission or role).
pub(crate) async fn authorized(
    tx: &mut ScopedTx,
    actor: &Actor,
    case_id: Uuid,
    permission: &str,
    access: Access,
) -> Result<(CaseRow, Decision)> {
    let row = store::case_row(tx, case_id).await?;
    let decision = authz::require(tx, actor, Some(permission), row.space_id, access).await?;
    Ok((row, decision))
}

/// One case with its label (`returns.read`, viewer).
pub async fn get_case(db: &ScopedDb, actor: &Actor, case_id: Uuid) -> Result<ReturnsCaseDetail> {
    let mut tx = db.begin().await?;
    authorized(&mut tx, actor, case_id, READ, Access::Read).await?;
    let detail = detail(&mut tx, actor, case_id, false).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Live cases of live spaces in scope (`returns.read`; row-level security
/// decides which spaces), newest first: `?filter=waiting` only those whose
/// refund was not marked as received. Keyset pages: `next_after` is the
/// last case's id; any other `after` is 422 `returns.list_restart`.
pub async fn list_cases(
    db: &ScopedDb,
    actor: &Actor,
    query: &CaseListQuery,
) -> Result<ReturnsCasePage> {
    actor.require_permission(READ)?;
    let page = PageQuery {
        limit: query.limit,
        after: None,
    };
    let filter = query.filter.unwrap_or_default();
    let after = query
        .after
        .as_deref()
        .map(|raw| {
            raw.parse::<Uuid>().map_err(|_| {
                errors::invalid(
                    "returns.list_restart",
                    "after",
                    "after is not where a page of this list ended; load the first page again",
                )
            })
        })
        .transpose()?;
    let mut tx = db.begin().await?;
    let mut ids = sqlx::query_scalar!(
        r#"
        SELECT c.id
        FROM returns.cases c
        JOIN core.spaces sp ON sp.id = c.space_id AND sp.deleted_at IS NULL
        WHERE c.deleted_at IS NULL
          AND core.space_in_scope(c.space_id, $1)
          AND ($2::uuid IS NULL OR c.space_id = $2)
          AND ($3::text = 'all' OR c.refund_received_on IS NULL)
          AND ($4::uuid IS NULL OR c.id < $4)
        ORDER BY c.id DESC
        LIMIT $5
        "#,
        SpaceScope::as_sql(query.scope),
        query.space_id,
        filter.as_str(),
        after,
        page.fetch_limit(),
    )
    .fetch_all(&mut *tx)
    .await?;
    let limit = usize::try_from(page.limit()).unwrap_or(usize::MAX);
    let more = ids.len() > limit;
    ids.truncate(limit);
    let next_after = ids.last().filter(|_| more).map(Uuid::to_string);
    let rows = store::case_rows(&mut tx, &ids).await?;
    tx.commit().await?;
    let items = rows
        .into_iter()
        .map(|r| r.into_case(actor))
        .collect::<Result<Vec<_>>>()?;
    Ok(ReturnsCasePage { items, next_after })
}

// ---------------------------------------------------------------------------
// Editing
// ---------------------------------------------------------------------------

/// Changes what `input` gives (`returns.write`, editor, `If-Match`): the
/// note, the refund amount, the refund-received mark (`true` sets today in
/// Brussels unless a day is already set; `false` clears it). Nothing
/// changes, and nothing is recorded, when every value is the same.
pub async fn update_case(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsCaseUpdate,
) -> Result<ReturnsCaseDetail> {
    let clear = |f: ReturnsCaseField| input.clear.contains(&f);
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;

    let notes = if clear(ReturnsCaseField::Notes) {
        if input.notes.is_some() {
            return Err(errors::both_set_and_cleared(
                ReturnsCaseField::Notes.as_str(),
            ));
        }
        None
    } else if input.notes.is_some() {
        optional_text(input.notes.clone(), NOTES_MAX_CHARS, "notes")?
    } else {
        row.notes.clone()
    };
    let expected = if clear(ReturnsCaseField::ExpectedAmountCents) {
        if input.expected_amount_cents.is_some() {
            return Err(errors::both_set_and_cleared(
                ReturnsCaseField::ExpectedAmountCents.as_str(),
            ));
        }
        None
    } else if input.expected_amount_cents.is_some() {
        amount(input.expected_amount_cents)?
    } else {
        row.expected_amount_cents
    };
    let received_on = match input.refund_received {
        Some(true) => row.refund_received_on.or(Some(rules::today(now))),
        Some(false) => None,
        None => row.refund_received_on,
    };

    let mut changed: Vec<&'static str> = Vec::new();
    if notes != row.notes {
        changed.push("notes");
    }
    if expected != row.expected_amount_cents {
        changed.push("expected_amount_cents");
    }
    if received_on != row.refund_received_on {
        changed.push("refund_received");
    }
    if changed.is_empty() {
        let detail = detail(&mut tx, actor, case_id, false).await?;
        tx.commit().await?;
        return Ok(detail);
    }

    let updated = sqlx::query!(
        "UPDATE returns.cases SET notes = $3, expected_amount_cents = $4, refund_received_on = $5 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL \
         RETURNING version",
        case_id,
        version,
        notes,
        expected,
        received_on,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(updated) = updated else {
        return Err(store::case_changed_or_gone(&mut tx, case_id).await);
    };
    store::audit(
        &mut tx,
        store::case_audit("returns.case.updated", row.space_id, case_id)
            .details(json!({
                "case_id": case_id,
                "space_id": row.space_id,
                "fields": changed,
            }))
            .via(&decision),
    )
    .await?;
    store::emit_case(&mut tx, "updated", row.space_id, case_id, updated.version).await?;
    let detail = detail(&mut tx, actor, case_id, false).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Soft-deletes a case (`returns.write`, editor, `If-Match`).
pub async fn delete_case(db: &ScopedDb, actor: &Actor, case_id: Uuid, version: i32) -> Result<()> {
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;
    let deleted = sqlx::query!(
        "UPDATE returns.cases SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(deleted) = deleted else {
        return Err(store::case_changed_or_gone(&mut tx, case_id).await);
    };
    store::audit(
        &mut tx,
        store::case_audit("returns.case.deleted", row.space_id, case_id).via(&decision),
    )
    .await?;
    store::emit_case(&mut tx, "deleted", row.space_id, case_id, deleted.version).await?;
    tx.commit().await?;
    Ok(())
}

/// Brings a deleted case back (`returns.write`, editor, `If-Match` of the
/// deleted row).
pub async fn restore_case(
    db: &ScopedDb,
    actor: &Actor,
    case_id: Uuid,
    version: i32,
) -> Result<ReturnsCaseDetail> {
    let mut tx = db.begin().await?;
    let row = sqlx::query!(
        r#"SELECT space_id, version, deleted_at IS NOT NULL AS "deleted!"
           FROM returns.cases WHERE id = $1"#,
        case_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("return"))?;
    let decision = authz::require(&mut tx, actor, Some(WRITE), row.space_id, Access::Write).await?;
    if !row.deleted {
        return Err(Error::conflict("This return isn't deleted.").reason("returns.not_deleted"));
    }
    store::check_version(version, row.version)?;
    let restored = sqlx::query!(
        "UPDATE returns.cases SET deleted_at = NULL \
         WHERE id = $1 AND version = $2 AND deleted_at IS NOT NULL RETURNING version",
        case_id,
        version
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(store::changed)?;
    store::audit(
        &mut tx,
        store::case_audit("returns.case.restored", row.space_id, case_id).via(&decision),
    )
    .await?;
    store::emit_case(&mut tx, "restored", row.space_id, case_id, restored.version).await?;
    let detail = detail(&mut tx, actor, case_id, false).await?;
    tx.commit().await?;
    Ok(detail)
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// A case detail with `ETag: "<case version>"`.
pub(crate) fn detail_response(status: StatusCode, detail: ReturnsCaseDetail) -> Response {
    let tag = etag(detail.case.version);
    (status, [(header::ETAG, tag)], Json(detail)).into_response()
}

/// Cases in scope, newest first. Default `filter=all`.
#[utoipa::path(get, path = "/cases", tag = "returns", operation_id = "returns_case_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(CaseListQuery),
    responses(
        (status = 200, description = "A page of cases", body = ReturnsCasePage),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter, or an `after` that is not where a page of this list ended (`returns.list_restart`: load the first page again)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<CaseListQuery>,
) -> ApiResult<Json<ReturnsCasePage>> {
    Ok(Json(list_cases(&db, &actor, &query).await?))
}

/// One case with its label.
#[utoipa::path(get, path = "/cases/{case_id}", tag = "returns", operation_id = "returns_case_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id")),
    responses(
        (status = 200, description = "The case", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The case version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case, or not visible", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
) -> ApiResult<Response> {
    let detail = get_case(&db, &actor, case_id).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Change the note, the refund amount or the refund-received mark.
#[utoipa::path(patch, path = "/cases/{case_id}", tag = "returns", operation_id = "returns_case_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version you edited: `\"3\"`")),
    request_body = ReturnsCaseUpdate,
    responses(
        (status = 200, description = "Changed", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks its rule", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_update(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsCaseUpdate>,
) -> ApiResult<Response> {
    let detail = update_case(&db, &actor, state.clock().now(), case_id, version, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Delete a case (restorable).
#[utoipa::path(delete, path = "/cases/{case_id}", tag = "returns", operation_id = "returns_case_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    delete_case(&db, &actor, case_id, version).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Bring a deleted case back.
#[utoipa::path(post, path = "/cases/{case_id}/restore", tag = "returns", operation_id = "returns_case_restore",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The deleted case's version")),
    responses(
        (status = 200, description = "Restored", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The case is not deleted", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_restore(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let detail = restore_case(&db, &actor, case_id, version).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_line_of_at_most_120_characters() {
        assert_eq!(title("  Zalando ").unwrap(), "Zalando");
        assert_eq!(title(&"x".repeat(120)).unwrap().chars().count(), 120);
        for bad in ["", "   ", "two\nlines", "cr\rhere"] {
            let refused = title(bad).unwrap_err();
            assert_eq!(
                refused.reason_of().map(|r| r.key.as_str()),
                Some("returns.title_invalid"),
                "{bad:?}"
            );
        }
        assert!(title(&"x".repeat(121)).is_err());
    }

    #[test]
    fn notes_are_trimmed_and_at_most_2000_characters() {
        assert_eq!(
            optional_text(Some("  Lamp\nbox \n".into()), NOTES_MAX_CHARS, "notes").unwrap(),
            Some("Lamp\nbox".into())
        );
        assert_eq!(
            optional_text(Some(" \n ".into()), NOTES_MAX_CHARS, "notes").unwrap(),
            None
        );
        // Characters, not bytes.
        assert!(optional_text(Some("é".repeat(2000)), NOTES_MAX_CHARS, "notes").is_ok());
        let refused = optional_text(Some("é".repeat(2001)), NOTES_MAX_CHARS, "notes").unwrap_err();
        assert_eq!(
            refused.reason_of().map(|r| r.key.as_str()),
            Some("returns.too_long")
        );
    }
}
