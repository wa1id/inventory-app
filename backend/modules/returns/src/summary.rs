//! "Money waiting": the home card and the top of the Returns tab.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use thuis_api::extract::{Json, Query};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::ScopedDb;
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Actor, Result};
use uuid::Uuid;

use crate::model::{
    ReturnsMoney, ReturnsSpaceKind, ReturnsSpaceSummary, ReturnsStatus, ReturnsSummary,
    SummaryQuery,
};
use crate::{READ, rules};

/// One open case, as the summary counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCase {
    /// Its space.
    pub space_id: Uuid,
    /// Whether that space is someone's personal one.
    pub personal: bool,
    /// Its status (open).
    pub status: ReturnsStatus,
    /// ISO 4217.
    pub currency: String,
    /// The money expected back.
    pub expected_amount_cents: Option<i64>,
    /// Received so far.
    pub refunded_amount_cents: i64,
    /// The drop-off deadline.
    pub drop_off_by: Option<NaiveDate>,
    /// When the refund is due.
    pub refund_due_on: Option<NaiveDate>,
}

#[derive(Debug, Default)]
struct Tally {
    money: BTreeMap<String, (i64, i64)>,
    open: i64,
    overdue: i64,
}

impl Tally {
    fn add(&mut self, case: &OpenCase, waiting: Option<i64>, overdue: bool) {
        self.open += 1;
        if overdue {
            self.overdue += 1;
        }
        if let Some(waiting) = waiting {
            let entry = self.money.entry(case.currency.clone()).or_default();
            entry.0 = entry.0.saturating_add(waiting);
            if overdue {
                entry.1 = entry.1.saturating_add(waiting);
            }
        }
    }

    fn totals(&self) -> Vec<ReturnsMoney> {
        self.money
            .iter()
            .map(|(currency, (waiting, overdue))| ReturnsMoney {
                currency: currency.clone(),
                waiting_cents: *waiting,
                overdue_cents: *overdue,
            })
            .collect()
    }
}

/// The summary of these open cases on Brussels day `today` (pure; the
/// tests pin it down).
pub fn summarize(cases: &[OpenCase], today: NaiveDate) -> ReturnsSummary {
    let soon = rules::add_days(today, 2).unwrap_or(today);
    let mut all = Tally::default();
    let mut spaces: BTreeMap<(bool, Uuid), Tally> = BTreeMap::new();
    let mut to_drop_off = 0;
    let mut drop_off_soon = 0;
    let mut next_drop_off_by: Option<NaiveDate> = None;
    let mut without_amount = 0;
    for case in cases.iter().filter(|c| rules::is_open(c.status)) {
        let waiting = rules::waiting_cents(
            case.status,
            case.expected_amount_cents,
            case.refunded_amount_cents,
        );
        let overdue = rules::days_overdue(case.status, case.refund_due_on, today).is_some();
        all.add(case, waiting, overdue);
        spaces
            .entry((!case.personal, case.space_id))
            .or_default()
            .add(case, waiting, overdue);
        if case.expected_amount_cents.is_none() {
            without_amount += 1;
        }
        if matches!(
            case.status,
            ReturnsStatus::Imported | ReturnsStatus::Printed
        ) {
            to_drop_off += 1;
            if let Some(by) = case.drop_off_by {
                if by <= soon {
                    drop_off_soon += 1;
                }
                next_drop_off_by = Some(next_drop_off_by.map_or(by, |n| n.min(by)));
            }
        }
    }
    ReturnsSummary {
        totals: all.totals(),
        open_cases: all.open,
        overdue_cases: all.overdue,
        to_drop_off,
        drop_off_soon,
        next_drop_off_by,
        cases_without_amount: without_amount,
        spaces: spaces
            .into_iter()
            .map(|((shared, space_id), tally)| ReturnsSpaceSummary {
                space_id,
                kind: if shared {
                    ReturnsSpaceKind::Shared
                } else {
                    ReturnsSpaceKind::Personal
                },
                totals: tally.totals(),
                open_cases: tally.open,
                overdue_cases: tally.overdue,
            })
            .collect(),
    }
}

/// Money waiting over the open cases in scope (`returns.read`).
pub async fn summary(
    db: &ScopedDb,
    actor: &Actor,
    now: DateTime<Utc>,
    scope: Option<SpaceScope>,
) -> Result<ReturnsSummary> {
    actor.require_permission(READ)?;
    let mut tx = db.begin().await?;
    let rows = sqlx::query!(
        r#"
        SELECT c.space_id, s.kind AS space_kind, c.status, c.currency, c.expected_amount_cents,
               c.refunded_amount_cents, c.drop_off_by, c.refund_due_on
        FROM returns.cases c
        JOIN core.spaces s ON s.id = c.space_id
        WHERE c.deleted_at IS NULL AND core.space_in_scope(c.space_id, $1)
          AND c.status IN ('imported', 'printed', 'dropped_off', 'partly_refunded', 'disputed')
        "#,
        SpaceScope::as_sql(scope),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let cases = rows
        .into_iter()
        .map(|r| {
            Ok(OpenCase {
                space_id: r.space_id,
                personal: r.space_kind == "personal",
                status: ReturnsStatus::parse(&r.status)?,
                currency: r.currency,
                expected_amount_cents: r.expected_amount_cents,
                refunded_amount_cents: r.refunded_amount_cents,
                drop_off_by: r.drop_off_by,
                refund_due_on: r.refund_due_on,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(summarize(&cases, rules::today(now)))
}

/// Money waiting, per currency and per space.
#[utoipa::path(get, path = "/summary", tag = "returns", operation_id = "returns_summary_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SummaryQuery),
    responses(
        (status = 200, description = "The summary", body = ReturnsSummary),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn summary_get(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SummaryQuery>,
) -> ApiResult<Json<ReturnsSummary>> {
    Ok(Json(
        summary(&db, &actor, state.clock().now(), query.scope).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn case(space: u128, personal: bool, status: ReturnsStatus, currency: &str) -> OpenCase {
        OpenCase {
            space_id: Uuid::from_u128(space),
            personal,
            status,
            currency: currency.to_owned(),
            expected_amount_cents: Some(5000),
            refunded_amount_cents: 0,
            drop_off_by: None,
            refund_due_on: None,
        }
    }

    #[test]
    fn totals_per_currency_and_space() {
        let today = day(2026, 12, 14);
        let mut late = case(2, false, ReturnsStatus::DroppedOff, "EUR");
        late.refund_due_on = Some(day(2026, 12, 10));
        let mut partly = case(2, false, ReturnsStatus::PartlyRefunded, "EUR");
        partly.refunded_amount_cents = 2000;
        partly.refund_due_on = Some(day(2026, 12, 20));
        let mut soon = case(1, true, ReturnsStatus::Imported, "USD");
        soon.drop_off_by = Some(day(2026, 12, 16));
        let mut later = case(1, true, ReturnsStatus::Printed, "EUR");
        later.drop_off_by = Some(day(2026, 12, 30));
        later.expected_amount_cents = None;
        let done = case(1, true, ReturnsStatus::Refunded, "EUR");

        let s = summarize(&[late, partly, soon, later, done], today);
        assert_eq!(s.open_cases, 4);
        assert_eq!(s.overdue_cases, 1);
        assert_eq!(s.to_drop_off, 2);
        assert_eq!(s.drop_off_soon, 1);
        assert_eq!(s.next_drop_off_by, Some(day(2026, 12, 16)));
        assert_eq!(s.cases_without_amount, 1);
        assert_eq!(
            s.totals,
            vec![
                ReturnsMoney {
                    currency: "EUR".into(),
                    waiting_cents: 8000,
                    overdue_cents: 5000
                },
                ReturnsMoney {
                    currency: "USD".into(),
                    waiting_cents: 5000,
                    overdue_cents: 0
                },
            ]
        );
        // Personal first, then shared.
        assert_eq!(s.spaces.len(), 2);
        assert_eq!(s.spaces[0].kind, ReturnsSpaceKind::Personal);
        assert_eq!(s.spaces[0].open_cases, 2);
        assert_eq!(s.spaces[1].kind, ReturnsSpaceKind::Shared);
        assert_eq!(s.spaces[1].overdue_cases, 1);
        assert_eq!(s.spaces[1].totals[0].waiting_cents, 8000);
    }

    #[test]
    fn nothing_open_is_all_zero() {
        let s = summarize(&[], day(2026, 1, 1));
        assert_eq!(s.open_cases, 0);
        assert!(s.totals.is_empty() && s.spaces.is_empty());
        assert_eq!(s.next_drop_off_by, None);
    }
}
