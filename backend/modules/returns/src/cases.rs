//! Return cases: list, create, read, edit, delete, restore, and the person's
//! actions (drop off, refund, dispute, cancel, reopen), the drop-off receipt
//! and the timeline.
//!
//! Each operation is a public function over a [`ScopedDb`] (for the web
//! console as much as for the handlers below): it checks the permission and
//! the space role with `authz::require` first, then works in one
//! transaction that also writes the timeline entry, the audit row and the
//! outbox event.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query, etag};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::files;
use thuis_kernel::links::{self, EntityRef, NewLink};
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Access, Actor, Error, Page, PageQuery, Result, authz};
use uuid::Uuid;

use crate::model::{
    CaseListQuery, ReturnsCancel, ReturnsCarrier, ReturnsCaseCreate, ReturnsCaseDetail,
    ReturnsCaseField, ReturnsCasePage, ReturnsCaseSort, ReturnsCaseUpdate, ReturnsDispute,
    ReturnsDropOff, ReturnsPerson, ReturnsReceipt, ReturnsRefund, ReturnsStatus,
    ReturnsTimelineEntry, ReturnsTimelineKind, TimelineDetails,
};
use crate::rules::{self, Action};
use crate::store::{self, CASE, CaseRow, RECEIPT};
use crate::{READ, WRITE, errors};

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

/// A case title: 1-120 characters.
pub(crate) fn title(raw: &str) -> Result<String> {
    let title = raw.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(errors::invalid(
            "returns.title_invalid",
            "title",
            "title must be 1 to 120 characters",
        )
        .param("max", 120));
    }
    Ok(title.to_owned())
}

fn days(value: Option<i32>, field: &str) -> Result<Option<i32>> {
    match value {
        Some(d) if !(1..=365).contains(&d) => Err(errors::days_out_of_range(field)),
        other => Ok(other),
    }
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

fn tracking(raw: Option<String>) -> Result<Option<String>> {
    trimmed(raw)
        .map(|t| {
            rules::normalize_tracking(&t)
                .map_err(|m| errors::invalid("returns.tracking_invalid", "tracking_number", m))
        })
        .transpose()
}

fn currency(raw: Option<String>) -> Result<Option<String>> {
    trimmed(raw)
        .map(|c| {
            rules::normalize_currency(&c)
                .map_err(|m| errors::invalid("returns.currency_invalid", "currency", m))
        })
        .transpose()
}

/// The drop-off deadline from the shop: its days after the request.
pub(crate) fn derived_drop_off(
    requested_on: NaiveDate,
    shop_days: Option<i32>,
) -> Option<NaiveDate> {
    shop_days.and_then(|d| rules::add_days(requested_on, d))
}

fn not_after_today(day: NaiveDate, today: NaiveDate, field: &str) -> Result<NaiveDate> {
    if day > today {
        return Err(errors::invalid(
            "returns.day_in_future",
            field,
            format!("{field} can't be in the future"),
        ));
    }
    Ok(day)
}

fn note(raw: Option<String>) -> Result<Option<String>> {
    optional_text(raw, rules::NOTE_MAX_CHARS, "note")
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
    today: NaiveDate,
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
        case: row.into_case(today, actor)?,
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
pub async fn get_case(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
) -> Result<ReturnsCaseDetail> {
    let mut tx = db.begin().await?;
    authorized(&mut tx, actor, case_id, READ, Access::Read).await?;
    let detail = detail(&mut tx, actor, case_id, rules::today(now), false).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Where a page of `GET /cases` ended: what its `next_after` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListPosition {
    /// `sort=id`: after this case.
    Id(Uuid),
    /// `sort=due`: after this place in the order (rank, day key, id), not
    /// after the case itself, whose place may have moved since.
    Due { rank: i32, key: i32, id: Uuid },
}

impl ListPosition {
    /// The `next_after` text: the id, or `due.<rank>.<key>.<id>`.
    fn token(self) -> String {
        match self {
            Self::Id(id) => id.to_string(),
            Self::Due { rank, key, id } => format!("due.{rank}.{key}.{id}"),
        }
    }

    /// The position an `after` names in the `sort` order; 422
    /// `returns.list_restart` for anything a page of that order did not
    /// hand out (a bare id with `sort=due`, a token of the other order).
    fn parse(raw: &str, sort: ReturnsCaseSort) -> Result<Self> {
        let parsed = match sort {
            ReturnsCaseSort::Id => raw.parse().ok().map(Self::Id),
            ReturnsCaseSort::Due => raw.strip_prefix("due.").and_then(|rest| {
                let mut parts = rest.splitn(3, '.');
                let rank = parts
                    .next()?
                    .parse::<i32>()
                    .ok()
                    .filter(|r| (0..=3).contains(r))?;
                let key = parts.next()?.parse().ok()?;
                let id = parts.next()?.parse().ok()?;
                Some(Self::Due { rank, key, id })
            }),
        };
        parsed.ok_or_else(|| {
            errors::invalid(
                "returns.list_restart",
                "after",
                "after is not where a page of this list ended; load the first page again",
            )
        })
    }
}

/// Live cases of live spaces in scope (`returns.read`; row-level security
/// decides which spaces), by `id` or by due day (`?sort=due`). Both are
/// keyset pages: `next_after` carries the last id, or for `sort=due` the
/// last place in the order (rank, day, id), so the next page starts right
/// after it even when that case changed or went away meanwhile.
pub async fn list_cases(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    query: &CaseListQuery,
) -> Result<ReturnsCasePage> {
    actor.require_permission(READ)?;
    let today = rules::today(now);
    let page = PageQuery {
        limit: query.limit,
        after: None,
    };
    let filter = query.status.unwrap_or_default();
    let sort = query.sort.unwrap_or_default();
    let after = query
        .after
        .as_deref()
        .map(|raw| ListPosition::parse(raw, sort))
        .transpose()?;
    let (after_id, after_rank, after_key) = match after {
        None => (None, None, None),
        Some(ListPosition::Id(id)) => (Some(id), None, None),
        Some(ListPosition::Due { rank, key, id }) => (Some(id), Some(rank), Some(key)),
    };
    let mut tx = db.begin().await?;
    // `rank`, `key` for `due`: 0 late refunds (the longest late first),
    // 1 open with a next due day (that day), 2 open without one, 3 done
    // (newest first: minus the day it closed). Days count from 2000-01-01.
    let mut keyed = sqlx::query!(
        r#"
        WITH keyed AS (
            SELECT c.id,
                   CASE WHEN $7::text <> 'due' THEN 0
                        WHEN c.status IN ('refunded', 'cancelled') THEN 3
                        WHEN c.status IN ('dropped_off', 'partly_refunded')
                             AND c.refund_due_on < $4 THEN 0
                        WHEN d.due IS NOT NULL THEN 1
                        ELSE 2
                   END AS rank,
                   CASE WHEN $7::text <> 'due' THEN 0
                        WHEN c.status IN ('refunded', 'cancelled')
                          THEN DATE '2000-01-01' - coalesce(
                                   c.refunded_on,
                                   (c.cancelled_at AT TIME ZONE 'Europe/Brussels')::date,
                                   (c.updated_at AT TIME ZONE 'Europe/Brussels')::date)
                        ELSE coalesce(d.due - DATE '2000-01-01', 0)
                   END AS key
            FROM returns.cases c
            CROSS JOIN LATERAL (
                SELECT CASE
                         WHEN c.status IN ('imported', 'printed')
                              OR (c.status IN ('partly_refunded', 'disputed')
                                  AND c.dropped_off_on IS NULL)
                           THEN c.drop_off_by
                         WHEN c.status IN ('dropped_off', 'partly_refunded', 'disputed')
                           THEN c.refund_due_on
                       END AS due
            ) d
        )
        SELECT c.id, k.rank AS "rank!", k.key AS "key!"
        FROM returns.cases c
        JOIN keyed k ON k.id = c.id
        JOIN core.spaces sp ON sp.id = c.space_id AND sp.deleted_at IS NULL
        WHERE c.deleted_at IS NULL
          AND core.space_in_scope(c.space_id, $1)
          AND ($2::uuid IS NULL OR c.space_id = $2)
          AND CASE $3::text
                WHEN 'all' THEN true
                WHEN 'open' THEN c.status IN ('imported', 'printed', 'dropped_off',
                                              'partly_refunded', 'disputed')
                WHEN 'done' THEN c.status IN ('refunded', 'cancelled')
                WHEN 'overdue' THEN c.status IN ('dropped_off', 'partly_refunded')
                                    AND c.refund_due_on < $4
                ELSE c.status = $3
              END
          AND ($5::uuid IS NULL OR CASE
                WHEN $7::text = 'due'
                  THEN (k.rank, k.key, c.id) > ($8::integer, $9::integer, $5::uuid)
                ELSE c.id > $5
              END)
        ORDER BY k.rank, k.key, c.id
        LIMIT $6
        "#,
        SpaceScope::as_sql(query.scope),
        query.space_id,
        filter.as_str(),
        today,
        after_id,
        page.fetch_limit(),
        sort.as_str(),
        after_rank,
        after_key,
    )
    .fetch_all(&mut *tx)
    .await?;
    let limit = usize::try_from(page.limit()).unwrap_or(usize::MAX);
    let more = keyed.len() > limit;
    keyed.truncate(limit);
    let next_after = keyed.last().filter(|_| more).map(|last| {
        match sort {
            ReturnsCaseSort::Id => ListPosition::Id(last.id),
            ReturnsCaseSort::Due => ListPosition::Due {
                rank: last.rank,
                key: last.key,
                id: last.id,
            },
        }
        .token()
    });
    let ids: Vec<Uuid> = keyed.iter().map(|k| k.id).collect();
    let rows = store::case_rows(&mut tx, &ids).await?;
    tx.commit().await?;
    let items = rows
        .into_iter()
        .map(|r| r.into_case(today, actor))
        .collect::<Result<Vec<_>>>()?;
    Ok(ReturnsCasePage { items, next_after })
}

/// A case's timeline, oldest first (`returns.read`, viewer).
pub async fn timeline(
    db: &ScopedDb,
    actor: &Actor,
    case_id: Uuid,
    page: &PageQuery,
) -> Result<Page<ReturnsTimelineEntry>> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, case_id, READ, Access::Read).await?;
    let rows = sqlx::query!(
        r#"SELECT t.id, t.case_id, t.kind, t.occurred_at, t.created_by, t.details,
                  u.display_name AS "actor_name?"
           FROM returns.timeline t
           LEFT JOIN core.users u ON u.id = t.created_by AND u.id <> $5
           WHERE t.space_id = $1 AND t.case_id = $2 AND ($3::uuid IS NULL OR t.id > $3)
           ORDER BY t.id LIMIT $4"#,
        row.space_id,
        case_id,
        page.after,
        page.fetch_limit(),
        thuis_kernel::acting::SYSTEM_USER_ID,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let entries = rows
        .into_iter()
        .map(|r| {
            let details: TimelineDetails = serde_json::from_value(r.details).unwrap_or_default();
            Ok(ReturnsTimelineEntry {
                id: r.id,
                case_id: r.case_id,
                kind: ReturnsTimelineKind::parse(&r.kind)?,
                occurred_at: r.occurred_at,
                actor_id: r.created_by,
                actor: r.actor_name.map(|display_name| ReturnsPerson {
                    id: r.created_by,
                    display_name,
                }),
                from_status: details.from_status,
                to_status: details.to_status,
                amount_cents: details.amount_cents,
                currency: details.currency,
                date: details.date,
                print_job_id: details.print_job_id,
                reminder_kind: details.reminder_kind,
                note: details.note,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Page::from_rows(entries, page, |e| e.id))
}

// ---------------------------------------------------------------------------
// Creating
// ---------------------------------------------------------------------------

/// Who handles a new case: in a personal space always its owner; in a shared
/// space the one named (see [`store::check_owner`]), else the actor.
pub(crate) async fn new_owner(
    tx: &mut ScopedTx,
    actor: &Actor,
    space_id: Uuid,
    wanted: Option<Uuid>,
) -> Result<Uuid> {
    let space = store::space_head(tx, space_id).await?;
    if space.personal {
        let owner = space
            .owner_id
            .ok_or_else(|| Error::internal("a personal space has no owner"))?;
        if wanted.is_some_and(|w| w != owner) {
            return Err(errors::invalid(
                "returns.personal_owner",
                "owner_id",
                "a return in a personal space always belongs to that space's owner",
            ));
        }
        return Ok(owner);
    }
    match wanted {
        Some(owner) => {
            store::check_owner(tx, actor, space_id, owner).await?;
            Ok(owner)
        }
        None => Ok(actor.user_id()),
    }
}

/// Makes a case by hand (`returns.write`, editor).
pub async fn create_case(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    input: ReturnsCaseCreate,
) -> Result<ReturnsCaseDetail> {
    let today = rules::today(now);
    let title = title(&input.title)?;
    let order_ref = optional_text(input.order_ref, 80, "order_ref")?;
    let tracking = tracking(input.tracking_number)?;
    let currency = currency(input.currency)?.unwrap_or_else(|| "EUR".to_owned());
    let refund_days = days(input.refund_days, "refund_days")?;
    let expected = amount(input.expected_amount_cents)?;
    let notes = optional_text(input.notes, 2000, "notes")?;
    let requested_on = input.requested_on.unwrap_or(today);

    let mut tx = db.begin().await?;
    let decision =
        authz::require(&mut tx, actor, Some(WRITE), input.space_id, Access::Write).await?;
    let owner_id = new_owner(&mut tx, actor, input.space_id, input.owner_id).await?;
    let shop = match trimmed(input.shop_name) {
        Some(name) => Some(
            store::find_or_create_shop(&mut tx, input.space_id, &name, decision.via_admin())
                .await?,
        ),
        None => None,
    };
    // Set by the person, or the shop's days after the request (then it
    // follows the shop and the request day: `drop_off_by_set` false).
    let drop_off_by_set = input.drop_off_by.is_some();
    let drop_off_by = input
        .drop_off_by
        .or_else(|| derived_drop_off(requested_on, shop.as_ref().and_then(|s| s.drop_off_days)));
    let created = sqlx::query!(
        "INSERT INTO returns.cases \
             (space_id, owner_id, title, shop_id, order_ref, tracking_number, carrier, \
              requested_on, drop_off_by, refund_days, expected_amount_cents, currency, notes, \
              drop_off_by_set) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
         RETURNING id, version",
        input.space_id,
        owner_id,
        title,
        shop.as_ref().map(|s| s.id),
        order_ref,
        tracking,
        input.carrier.map(ReturnsCarrier::as_str),
        requested_on,
        drop_off_by,
        refund_days,
        expected,
        currency,
        notes,
        drop_off_by_set,
    )
    .fetch_one(&mut *tx)
    .await?;
    store::timeline(
        &mut tx,
        input.space_id,
        created.id,
        ReturnsTimelineKind::Created,
        &TimelineDetails {
            to_status: Some(ReturnsStatus::Imported),
            ..TimelineDetails::default()
        },
        now,
    )
    .await?;
    store::audit(
        &mut tx,
        store::case_audit("returns.case.created", input.space_id, created.id).via(&decision),
    )
    .await?;
    store::emit_case(
        &mut tx,
        "created",
        input.space_id,
        created.id,
        created.version,
        ReturnsStatus::Imported,
    )
    .await?;
    let detail = detail(&mut tx, actor, created.id, today, false).await?;
    tx.commit().await?;
    Ok(detail)
}

// ---------------------------------------------------------------------------
// Editing
// ---------------------------------------------------------------------------

/// Changes the fields present in `input` (`returns.write`, editor,
/// `If-Match`). Due dates follow; a changed expected amount on a refunded
/// or partly refunded case moves it between those two.
pub async fn update_case(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsCaseUpdate,
) -> Result<ReturnsCaseDetail> {
    let today = rules::today(now);
    let clear = |f: ReturnsCaseField| input.clear.contains(&f);
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;
    let from = row.status()?;
    let mut changed: Vec<&'static str> = Vec::new();

    // Each field: present, cleared, or kept.
    fn conflict(field: ReturnsCaseField) -> Error {
        errors::both_set_and_cleared(field.as_str())
    }

    let new_title = match &input.title {
        Some(t) => {
            let t = title(t)?;
            if t != row.title {
                changed.push("title");
            }
            t
        }
        None => row.title.clone(),
    };

    let mut shop_id = row.shop_id;
    let mut shop_refund_days = row.shop_refund_days;
    let mut shop_drop_off_days = row.shop_drop_off_days;
    if clear(ReturnsCaseField::Shop) {
        if input.shop_name.is_some() {
            return Err(conflict(ReturnsCaseField::Shop));
        }
        shop_id = None;
        shop_refund_days = None;
        shop_drop_off_days = None;
    } else if let Some(raw) = &input.shop_name {
        match trimmed(Some(raw.clone())) {
            Some(name) => {
                let shop =
                    store::find_or_create_shop(&mut tx, row.space_id, &name, decision.via_admin())
                        .await?;
                shop_id = Some(shop.id);
                shop_refund_days = shop.refund_days;
                shop_drop_off_days = shop.drop_off_days;
            }
            None => {
                shop_id = None;
                shop_refund_days = None;
                shop_drop_off_days = None;
            }
        }
    }
    if shop_id != row.shop_id {
        changed.push("shop");
    }

    macro_rules! text_field {
        ($value:expr, $field:expr, $current:expr, $check:expr) => {{
            if clear($field) {
                if $value.is_some() {
                    return Err(conflict($field));
                }
                None
            } else if let Some(raw) = $value.clone() {
                $check(Some(raw))?
            } else {
                $current.clone()
            }
        }};
    }
    let order_ref: Option<String> = text_field!(
        input.order_ref,
        ReturnsCaseField::OrderRef,
        row.order_ref,
        |v| optional_text(v, 80, "order_ref")
    );
    let tracking_number: Option<String> = text_field!(
        input.tracking_number,
        ReturnsCaseField::TrackingNumber,
        row.tracking_number,
        tracking
    );
    let notes: Option<String> = text_field!(input.notes, ReturnsCaseField::Notes, row.notes, |v| {
        optional_text(v, 2000, "notes")
    });
    for (field, old, new) in [
        ("order_ref", &row.order_ref, &order_ref),
        ("tracking_number", &row.tracking_number, &tracking_number),
        ("notes", &row.notes, &notes),
    ] {
        if old != new {
            changed.push(field);
        }
    }

    let carrier: Option<String> = if clear(ReturnsCaseField::Carrier) {
        if input.carrier.is_some() {
            return Err(conflict(ReturnsCaseField::Carrier));
        }
        None
    } else {
        input
            .carrier
            .map(|c| c.as_str().to_owned())
            .or_else(|| row.carrier.clone())
    };
    if carrier != row.carrier {
        changed.push("carrier");
    }

    if clear(ReturnsCaseField::DropOffBy) && input.drop_off_by.is_some() {
        return Err(conflict(ReturnsCaseField::DropOffBy));
    }

    let refund_days = if clear(ReturnsCaseField::RefundDays) {
        if input.refund_days.is_some() {
            return Err(conflict(ReturnsCaseField::RefundDays));
        }
        None
    } else {
        days(input.refund_days, "refund_days")?.or(row.refund_days)
    };
    if refund_days != row.refund_days {
        changed.push("refund_days");
    }

    let expected = if clear(ReturnsCaseField::ExpectedAmountCents) {
        if input.expected_amount_cents.is_some() {
            return Err(conflict(ReturnsCaseField::ExpectedAmountCents));
        }
        None
    } else {
        amount(input.expected_amount_cents)?.or(row.expected_amount_cents)
    };
    if expected != row.expected_amount_cents {
        changed.push("expected_amount_cents");
    }

    let currency = match currency(input.currency.clone())? {
        Some(c) if c != row.currency => {
            if row.refunded_amount_cents > 0 {
                return Err(errors::invalid(
                    "returns.currency_fixed",
                    "currency",
                    "the currency can't change after money came back",
                ));
            }
            changed.push("currency");
            c
        }
        _ => row.currency.clone(),
    };

    let requested_on = input.requested_on.unwrap_or(row.requested_on);
    if requested_on != row.requested_on {
        changed.push("requested_on");
    }

    let dropped_off_on = match input.dropped_off_on {
        Some(day) => {
            if row.dropped_off_on.is_none() {
                return Err(errors::invalid(
                    "returns.not_dropped_off",
                    "dropped_off_on",
                    "dropped_off_on can only be corrected once the parcel was dropped off",
                ));
            }
            let day = not_after_today(day, today, "dropped_off_on")?;
            if Some(day) != row.dropped_off_on {
                changed.push("dropped_off_on");
            }
            Some(day)
        }
        None => row.dropped_off_on,
    };

    let refunded_on = match input.refunded_on {
        Some(day) => {
            if row.refunded_on.is_none() {
                return Err(errors::invalid(
                    "returns.not_refunded",
                    "refunded_on",
                    "refunded_on can only be corrected once money came back",
                ));
            }
            let day = not_after_today(day, today, "refunded_on")?;
            if Some(day) != row.refunded_on {
                changed.push("refunded_on");
            }
            Some(day)
        }
        None => row.refunded_on,
    };

    let owner_id = match input.owner_id {
        Some(owner) if owner != row.owner_id => {
            let space = store::space_head(&mut tx, row.space_id).await?;
            if space.personal {
                return Err(errors::invalid(
                    "returns.personal_owner",
                    "owner_id",
                    "a return in a personal space always belongs to that space's owner",
                ));
            }
            store::check_owner(&mut tx, actor, row.space_id, owner).await?;
            changed.push("owner_id");
            owner
        }
        _ => row.owner_id,
    };

    // The drop-off deadline: a day the person sets stays; cleared, or
    // never set, it is the shop's days after the request and moves when
    // the shop or the request day changes.
    let (drop_off_by, drop_off_by_set) = if clear(ReturnsCaseField::DropOffBy) {
        (derived_drop_off(requested_on, shop_drop_off_days), false)
    } else if let Some(day) = input.drop_off_by {
        (Some(day), true)
    } else if row.drop_off_by_set {
        (row.drop_off_by, true)
    } else if shop_id != row.shop_id || requested_on != row.requested_on {
        (derived_drop_off(requested_on, shop_drop_off_days), false)
    } else {
        (row.drop_off_by, false)
    };
    if drop_off_by != row.drop_off_by || drop_off_by_set != row.drop_off_by_set {
        changed.push("drop_off_by");
    }

    let to = match from {
        ReturnsStatus::Refunded | ReturnsStatus::PartlyRefunded => {
            rules::refund_status(expected, row.refunded_amount_cents)
        }
        other => other,
    };
    let refund_due_on = rules::refund_due_on(
        requested_on,
        rules::effective_refund_days(refund_days, shop_refund_days),
        dropped_off_on,
    );

    if changed.is_empty() {
        let detail = detail(&mut tx, actor, case_id, today, false).await?;
        tx.commit().await?;
        return Ok(detail);
    }

    let updated = sqlx::query!(
        "UPDATE returns.cases SET \
             title = $3, shop_id = $4, order_ref = $5, tracking_number = $6, carrier = $7, \
             requested_on = $8, drop_off_by = $9, refund_days = $10, \
             expected_amount_cents = $11, currency = $12, notes = $13, owner_id = $14, \
             dropped_off_on = $15, refunded_on = $16, refund_due_on = $17, status = $18, \
             drop_off_by_set = $19 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL \
         RETURNING version",
        case_id,
        version,
        new_title,
        shop_id,
        order_ref,
        tracking_number,
        carrier,
        requested_on,
        drop_off_by,
        refund_days,
        expected,
        currency,
        notes,
        owner_id,
        dropped_off_on,
        refunded_on,
        refund_due_on,
        to.as_str(),
        drop_off_by_set,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(updated) = updated else {
        return Err(store::case_changed_or_gone(&mut tx, case_id).await);
    };
    let status_moved = to != from;
    store::timeline(
        &mut tx,
        row.space_id,
        case_id,
        ReturnsTimelineKind::Edited,
        &TimelineDetails {
            from_status: status_moved.then_some(from),
            to_status: status_moved.then_some(to),
            ..TimelineDetails::default()
        },
        now,
    )
    .await?;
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
    store::emit_case(
        &mut tx,
        "updated",
        row.space_id,
        case_id,
        updated.version,
        to,
    )
    .await?;
    let detail = detail(&mut tx, actor, case_id, today, false).await?;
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
    store::emit_case(
        &mut tx,
        "deleted",
        row.space_id,
        case_id,
        deleted.version,
        row.status()?,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Brings a deleted case back (`returns.write`, editor, `If-Match` of the
/// deleted row).
pub async fn restore_case(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
) -> Result<ReturnsCaseDetail> {
    let mut tx = db.begin().await?;
    let row = sqlx::query!(
        r#"SELECT space_id, version, status, deleted_at IS NOT NULL AS "deleted!"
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
    store::emit_case(
        &mut tx,
        "restored",
        row.space_id,
        case_id,
        restored.version,
        ReturnsStatus::parse(&row.status)?,
    )
    .await?;
    let detail = detail(&mut tx, actor, case_id, rules::today(now), false).await?;
    tx.commit().await?;
    Ok(detail)
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// The case for an action: visible, writable, the version the person saw.
async fn begin_action(
    db: &ScopedDb,
    actor: &Actor,
    case_id: Uuid,
    version: i32,
) -> Result<(ScopedTx, CaseRow, Decision, ReturnsStatus)> {
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;
    let status = row.status()?;
    Ok((tx, row, decision, status))
}

/// Timeline, audit and event of a status change, then the case.
#[allow(clippy::too_many_arguments)]
async fn finish_action(
    mut tx: ScopedTx,
    actor: &Actor,
    row: &CaseRow,
    decision: &Decision,
    now: DateTime<Utc>,
    timeline: ReturnsTimelineKind,
    details: TimelineDetails,
    audit_action: &str,
    event: &str,
    new_version: Option<i32>,
    to: ReturnsStatus,
    audit_details: serde_json::Value,
) -> Result<ReturnsCaseDetail> {
    let Some(version) = new_version else {
        return Err(store::case_changed_or_gone(&mut tx, row.id).await);
    };
    store::timeline(&mut tx, row.space_id, row.id, timeline, &details, now).await?;
    store::audit(
        &mut tx,
        store::case_audit(audit_action, row.space_id, row.id)
            .details(audit_details)
            .via(decision),
    )
    .await?;
    store::emit_case(&mut tx, event, row.space_id, row.id, version, to).await?;
    let detail = detail(&mut tx, actor, row.id, rules::today(now), false).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Links the case to its drop-off receipt, replacing an earlier one. The
/// file must be a photo or PDF of the same space that the person can see
/// (422 otherwise), and made for this: the person's own upload that nothing
/// uses yet (`files::adopt`), or a receipt this case had before. Another
/// member's file, a label file, or one linked elsewhere is refused
/// (`returns.receipt_in_use`), so linking never takes a file away from the
/// person who uploaded it. From then on the file belongs to returns: only
/// people with `returns.read` see it through `/api/v1/files`, and it goes
/// when the case is purged.
pub(crate) async fn link_receipt(
    tx: &mut ScopedTx,
    actor: &Actor,
    space_id: Uuid,
    case_id: Uuid,
    file_id: Uuid,
    field: &'static str,
) -> Result<()> {
    let file = match files::get_visible(tx, actor, file_id).await {
        Ok(file) => file,
        Err(Error::NotFound(_)) => {
            return Err(errors::invalid(
                "returns.receipt_missing",
                field,
                "there is no such file",
            ));
        }
        Err(e) => return Err(e),
    };
    if file.space_id != space_id {
        return Err(errors::invalid(
            "returns.receipt_other_space",
            field,
            "the receipt must be a file of the same space as the return",
        ));
    }
    if !(file.mime.starts_with("image/") || file.mime == "application/pdf") {
        return Err(errors::invalid(
            "returns.receipt_type",
            field,
            "the receipt must be a photo or a PDF",
        ));
    }
    let ours = file.owner_kind.as_deref() == Some(CASE)
        && store::was_receipt_of(tx, space_id, case_id, file_id).await?;
    if !ours
        && (store::label_uses(tx, space_id, file_id).await?
            || !files::adopt(tx, actor, file_id, CASE).await?)
    {
        return Err(errors::invalid(
            "returns.receipt_in_use",
            field,
            "the receipt must be a photo or PDF you uploaded for this return, \
             not someone else's file or one that is already in use",
        ));
    }
    let case = EntityRef::new(CASE, case_id);
    let target = EntityRef::new(files::ENTITY, file_id);
    for link in links::links_of(tx, &case).await? {
        if link.relation == RECEIPT && link.from == case && link.to != target {
            links::unlink(tx, link.id).await?;
        }
    }
    links::link(
        tx,
        &NewLink {
            from: case,
            to: target,
            relation: RECEIPT.to_owned(),
        },
    )
    .await?;
    Ok(())
}

/// The parcel was handed in (`returns.write`, editor, `If-Match`): sets the
/// day (default today), the refund due day, and the optional receipt.
pub async fn drop_off(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsDropOff,
) -> Result<ReturnsCaseDetail> {
    let today = rules::today(now);
    let (mut tx, row, decision, from) = begin_action(db, actor, case_id, version).await?;
    rules::check(Action::DropOff, from, row.dropped_off_on.is_some())?;
    let day = not_after_today(
        input.dropped_off_on.unwrap_or(today),
        today,
        "dropped_off_on",
    )?;
    let due = rules::refund_due_on(row.requested_on, row.effective_refund_days(), Some(day));
    // Money that came back before the drop-off keeps the case partly
    // refunded; it now waits for the rest by the due day.
    let to = match from {
        ReturnsStatus::Imported | ReturnsStatus::Printed => ReturnsStatus::DroppedOff,
        other => other,
    };
    let updated = sqlx::query_scalar!(
        "UPDATE returns.cases SET status = $3, dropped_off_on = $4, refund_due_on = $5 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version,
        to.as_str(),
        day,
        due,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_some()
        && let Some(file_id) = input.receipt_file_id
    {
        link_receipt(
            &mut tx,
            actor,
            row.space_id,
            case_id,
            file_id,
            "receipt_file_id",
        )
        .await?;
    }
    finish_action(
        tx,
        actor,
        &row,
        &decision,
        now,
        ReturnsTimelineKind::DroppedOff,
        TimelineDetails {
            from_status: (from != to).then_some(from),
            to_status: (from != to).then_some(to),
            date: Some(day),
            ..TimelineDetails::default()
        },
        "returns.case.dropped_off",
        "dropped_off",
        updated,
        to,
        json!({
            "case_id": case_id,
            "space_id": row.space_id,
            "receipt_file_id": input.receipt_file_id,
        }),
    )
    .await
}

/// Money came back (`returns.write`, editor, `If-Match`): the amount is
/// added; the case is refunded once the expected amount is reached (or was
/// never known), else partly refunded.
pub async fn refund(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsRefund,
) -> Result<ReturnsCaseDetail> {
    let today = rules::today(now);
    let (mut tx, row, decision, from) = begin_action(db, actor, case_id, version).await?;
    rules::check(Action::Refund, from, row.dropped_off_on.is_some())?;
    if input.amount_cents <= 0 {
        return Err(errors::invalid(
            "returns.amount_not_positive",
            "amount_cents",
            "amount_cents must be more than 0",
        ));
    }
    let currency = match currency(input.currency)? {
        Some(c) if c != row.currency => {
            if row.refunded_amount_cents == 0 && row.expected_amount_cents.is_none() {
                c
            } else {
                return Err(errors::invalid(
                    "returns.currency_fixed",
                    "currency",
                    format!(
                        "this return is in {}; record the refund in {}",
                        row.currency, row.currency
                    ),
                )
                .param("currency", &row.currency));
            }
        }
        _ => row.currency.clone(),
    };
    let day = not_after_today(input.refunded_on.unwrap_or(today), today, "refunded_on")?;
    let total = row
        .refunded_amount_cents
        .checked_add(input.amount_cents)
        .ok_or_else(|| {
            errors::invalid(
                "returns.amount_too_large",
                "amount_cents",
                "amount_cents is too large",
            )
        })?;
    let to = rules::refund_status(row.expected_amount_cents, total);
    let updated = sqlx::query_scalar!(
        "UPDATE returns.cases SET status = $3, refunded_amount_cents = $4, refunded_on = $5, \
             currency = $6 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version,
        to.as_str(),
        total,
        day,
        currency,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let (kind, event) = match to {
        ReturnsStatus::Refunded => (ReturnsTimelineKind::Refunded, "refunded"),
        _ => (ReturnsTimelineKind::PartlyRefunded, "partly_refunded"),
    };
    finish_action(
        tx,
        actor,
        &row,
        &decision,
        now,
        kind,
        TimelineDetails {
            from_status: Some(from),
            to_status: Some(to),
            amount_cents: Some(input.amount_cents),
            currency: Some(currency.clone()),
            date: Some(day),
            ..TimelineDetails::default()
        },
        "returns.case.refunded",
        event,
        updated,
        to,
        json!({
            "case_id": case_id,
            "space_id": row.space_id,
            "amount_cents": input.amount_cents,
            "currency": currency,
            "status": to,
        }),
    )
    .await
}

/// The person argues with the shop (`returns.write`, editor, `If-Match`).
pub async fn dispute(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsDispute,
) -> Result<ReturnsCaseDetail> {
    let today = rules::today(now);
    let (mut tx, row, decision, from) = begin_action(db, actor, case_id, version).await?;
    rules::check(Action::Dispute, from, row.dropped_off_on.is_some())?;
    let day = not_after_today(input.disputed_on.unwrap_or(today), today, "disputed_on")?;
    let note = note(input.note)?;
    let to = ReturnsStatus::Disputed;
    let updated = sqlx::query_scalar!(
        "UPDATE returns.cases SET status = $3, disputed_on = $4 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version,
        to.as_str(),
        day,
    )
    .fetch_optional(&mut *tx)
    .await?;
    finish_action(
        tx,
        actor,
        &row,
        &decision,
        now,
        ReturnsTimelineKind::Disputed,
        TimelineDetails {
            from_status: Some(from),
            to_status: Some(to),
            date: Some(day),
            note,
            ..TimelineDetails::default()
        },
        "returns.case.disputed",
        "disputed",
        updated,
        to,
        json!({ "case_id": case_id, "space_id": row.space_id }),
    )
    .await
}

/// Not returning after all (`returns.write`, editor, `If-Match`).
pub async fn cancel(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
    input: ReturnsCancel,
) -> Result<ReturnsCaseDetail> {
    let (mut tx, row, decision, from) = begin_action(db, actor, case_id, version).await?;
    rules::check(Action::Cancel, from, row.dropped_off_on.is_some())?;
    let note = note(input.note)?;
    let to = ReturnsStatus::Cancelled;
    let updated = sqlx::query_scalar!(
        "UPDATE returns.cases SET status = $3, cancelled_at = $4 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version,
        to.as_str(),
        now,
    )
    .fetch_optional(&mut *tx)
    .await?;
    finish_action(
        tx,
        actor,
        &row,
        &decision,
        now,
        ReturnsTimelineKind::Cancelled,
        TimelineDetails {
            from_status: Some(from),
            to_status: Some(to),
            note,
            ..TimelineDetails::default()
        },
        "returns.case.cancelled",
        "cancelled",
        updated,
        to,
        json!({ "case_id": case_id, "space_id": row.space_id }),
    )
    .await
}

/// Opens a cancelled or refunded case again (`returns.write`, editor,
/// `If-Match`); see [`rules::reopen_to`].
pub async fn reopen(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    version: i32,
) -> Result<ReturnsCaseDetail> {
    let (mut tx, row, decision, from) = begin_action(db, actor, case_id, version).await?;
    let to = rules::reopen_to(
        from,
        row.refunded_amount_cents,
        row.dropped_off_on.is_some(),
        row.printed_at.is_some(),
    )?;
    let updated = sqlx::query_scalar!(
        "UPDATE returns.cases SET status = $3, cancelled_at = NULL \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        case_id,
        version,
        to.as_str(),
    )
    .fetch_optional(&mut *tx)
    .await?;
    finish_action(
        tx,
        actor,
        &row,
        &decision,
        now,
        ReturnsTimelineKind::Reopened,
        TimelineDetails {
            from_status: Some(from),
            to_status: Some(to),
            ..TimelineDetails::default()
        },
        "returns.case.reopened",
        "reopened",
        updated,
        to,
        json!({ "case_id": case_id, "space_id": row.space_id, "status": to }),
    )
    .await
}

/// Sets or replaces the drop-off receipt (`returns.write`, editor; no
/// `If-Match`: the case row does not change).
pub async fn set_receipt(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    case_id: Uuid,
    input: ReturnsReceipt,
) -> Result<ReturnsCaseDetail> {
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    link_receipt(
        &mut tx,
        actor,
        row.space_id,
        case_id,
        input.file_id,
        "file_id",
    )
    .await?;
    store::audit(
        &mut tx,
        store::case_audit("returns.case.receipt_set", row.space_id, case_id)
            .details(json!({
                "case_id": case_id,
                "space_id": row.space_id,
                "file_id": input.file_id,
            }))
            .via(&decision),
    )
    .await?;
    store::emit_case(
        &mut tx,
        "updated",
        row.space_id,
        case_id,
        row.version,
        row.status()?,
    )
    .await?;
    let detail = detail(&mut tx, actor, case_id, rules::today(now), false).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Removes the receipt link (the file stays). `false` when there was none.
pub async fn remove_receipt(db: &ScopedDb, actor: &Actor, case_id: Uuid) -> Result<bool> {
    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    let case = EntityRef::new(CASE, case_id);
    let mut removed = false;
    for link in links::links_of(&mut tx, &case).await? {
        if link.relation == RECEIPT && link.from == case {
            removed |= links::unlink(&mut tx, link.id).await?;
        }
    }
    if removed {
        store::audit(
            &mut tx,
            store::case_audit("returns.case.receipt_removed", row.space_id, case_id).via(&decision),
        )
        .await?;
        store::emit_case(
            &mut tx,
            "updated",
            row.space_id,
            case_id,
            row.version,
            row.status()?,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(removed)
}

/// The case's drop-off receipt (`returns.read`, viewer): its file record,
/// and its bytes when `store` is given (at most 20 MB). `None` when the
/// case has no receipt.
pub async fn receipt(
    db: &ScopedDb,
    actor: &Actor,
    store: Option<&files::FileStore>,
    case_id: Uuid,
) -> Result<Option<(files::FileRecord, Option<bytes::Bytes>)>> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, case_id, READ, Access::Read).await?;
    // The same receipt as the case's `receipt_file_id` (`store::case_rows`).
    let Some(file_id) = row.receipt_file_id else {
        tx.commit().await?;
        return Ok(None);
    };
    let found = match store {
        Some(store) => {
            let (record, bytes) = store::read_file(
                &mut tx,
                store,
                file_id,
                thuis_render::limits::MAX_DOCUMENT_BYTES,
            )
            .await?;
            (record, Some(bytes))
        }
        None => (files::get(&mut tx, file_id).await?, None),
    };
    tx.commit().await?;
    Ok(Some(found))
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// A case detail with `ETag: "<case version>"`.
pub(crate) fn detail_response(status: StatusCode, detail: ReturnsCaseDetail) -> Response {
    let tag = etag(detail.case.version);
    (status, [(header::ETAG, tag)], Json(detail)).into_response()
}

/// Cases in scope, by id. Default `status=open`.
#[utoipa::path(get, path = "/cases", tag = "returns", operation_id = "returns_case_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(CaseListQuery),
    responses(
        (status = 200, description = "A page of cases", body = ReturnsCasePage),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter, or an `after` that is not where a page of this order ended (`returns.list_restart`: load the first page again)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_list(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<CaseListQuery>,
) -> ApiResult<Json<ReturnsCasePage>> {
    Ok(Json(
        list_cases(&db, &actor, state.clock().now(), &query).await?,
    ))
}

/// Make a case by hand (no label yet).
#[utoipa::path(post, path = "/cases", tag = "returns", operation_id = "returns_case_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = ReturnsCaseCreate,
    responses(
        (status = 201, description = "Made", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The case version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor of the space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks its rule", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_create(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Json(input): Json<ReturnsCaseCreate>,
) -> ApiResult<Response> {
    let detail = create_case(&db, &actor, state.clock().now(), input).await?;
    Ok(detail_response(StatusCode::CREATED, detail))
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
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
) -> ApiResult<Response> {
    let detail = get_case(&db, &actor, state.clock().now(), case_id).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Change a case's fields.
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
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let detail = restore_case(&db, &actor, state.clock().now(), case_id, version).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// The parcel was handed in.
#[utoipa::path(post, path = "/cases/{case_id}/drop-off", tag = "returns", operation_id = "returns_case_drop_off",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    request_body = ReturnsDropOff,
    responses(
        (status = 200, description = "Dropped off", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Not possible in this status", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A future day, or a bad receipt file", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_drop_off(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsDropOff>,
) -> ApiResult<Response> {
    let detail = drop_off(&db, &actor, state.clock().now(), case_id, version, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Money came back (several part payments add up).
#[utoipa::path(post, path = "/cases/{case_id}/refund", tag = "returns", operation_id = "returns_case_refund",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    request_body = ReturnsRefund,
    responses(
        (status = 200, description = "Recorded", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Not possible in this status", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad amount, currency or day", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_refund(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsRefund>,
) -> ApiResult<Response> {
    let detail = refund(&db, &actor, state.clock().now(), case_id, version, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Argue with the shop about the refund.
#[utoipa::path(post, path = "/cases/{case_id}/dispute", tag = "returns", operation_id = "returns_case_dispute",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    request_body = ReturnsDispute,
    responses(
        (status = 200, description = "Disputed", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Not possible in this status", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A future day or a long note", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_dispute(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsDispute>,
) -> ApiResult<Response> {
    let detail = dispute(&db, &actor, state.clock().now(), case_id, version, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Not returning after all.
#[utoipa::path(post, path = "/cases/{case_id}/cancel", tag = "returns", operation_id = "returns_case_cancel",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    request_body = ReturnsCancel,
    responses(
        (status = 200, description = "Cancelled", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Already closed", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A long note", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_cancel(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsCancel>,
) -> ApiResult<Response> {
    let detail = cancel(&db, &actor, state.clock().now(), case_id, version, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Open a cancelled or refunded case again.
#[utoipa::path(post, path = "/cases/{case_id}/reopen", tag = "returns", operation_id = "returns_case_reopen",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("If-Match" = String, Header, description = "The case version")),
    responses(
        (status = 200, description = "Open again", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Still open", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_reopen(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let detail = reopen(&db, &actor, state.clock().now(), case_id, version).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Set or replace the drop-off receipt (a file uploaded first).
#[utoipa::path(put, path = "/cases/{case_id}/receipt", tag = "returns", operation_id = "returns_case_receipt_set",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id")),
    request_body = ReturnsReceipt,
    responses(
        (status = 200, description = "Linked", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The case version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a photo or PDF of this space, or not a new upload of yours (`returns.receipt_in_use`)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_receipt_set(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    Json(input): Json<ReturnsReceipt>,
) -> ApiResult<Response> {
    let detail = set_receipt(&db, &actor, state.clock().now(), case_id, input).await?;
    Ok(detail_response(StatusCode::OK, detail))
}

/// Remove the receipt link (the file stays).
#[utoipa::path(delete, path = "/cases/{case_id}/receipt", tag = "returns", operation_id = "returns_case_receipt_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id")),
    responses(
        (status = 204, description = "No receipt any more"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_receipt_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    remove_receipt(&db, &actor, case_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What happened to a case, oldest first.
#[utoipa::path(get, path = "/cases/{case_id}/timeline", tag = "returns", operation_id = "returns_case_timeline",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"), PageQuery),
    responses(
        (status = 200, description = "A page of entries", body = Page<ReturnsTimelineEntry>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn case_timeline(
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<ReturnsTimelineEntry>>> {
    Ok(Json(timeline(&db, &actor, case_id, &page).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_positions_come_back_as_they_went_out() {
        let id = Uuid::now_v7();
        for position in [
            ListPosition::Id(id),
            ListPosition::Due {
                rank: 1,
                key: 9846,
                id,
            },
            ListPosition::Due {
                rank: 3,
                key: -9846,
                id,
            },
        ] {
            let sort = match position {
                ListPosition::Id(_) => ReturnsCaseSort::Id,
                ListPosition::Due { .. } => ReturnsCaseSort::Due,
            };
            assert_eq!(
                ListPosition::parse(&position.token(), sort).unwrap(),
                position
            );
        }
        // `sort=id` pages are the plain ids they always were.
        assert_eq!(ListPosition::Id(id).token(), id.to_string());
    }

    #[test]
    fn a_position_from_elsewhere_restarts_the_list() {
        let id = Uuid::now_v7();
        let due = ListPosition::Due {
            rank: 1,
            key: 9846,
            id,
        }
        .token();
        for (raw, sort) in [
            // A bare id is no place in the due order.
            (id.to_string(), ReturnsCaseSort::Due),
            // A due place is no id.
            (due, ReturnsCaseSort::Id),
            ("due.7.1.x".to_owned(), ReturnsCaseSort::Due),
            (format!("due.4.1.{id}"), ReturnsCaseSort::Due),
            (format!("due.1.{id}"), ReturnsCaseSort::Due),
            ("nonsense".to_owned(), ReturnsCaseSort::Id),
        ] {
            let refused = ListPosition::parse(&raw, sort).unwrap_err();
            assert_eq!(
                refused.reason_of().map(|r| r.key.as_str()),
                Some("returns.list_restart"),
                "{raw}"
            );
            assert!(matches!(refused.base(), Error::Invalid(_)), "{raw}");
        }
    }
}
