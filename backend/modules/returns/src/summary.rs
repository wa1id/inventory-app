//! The refund still to come: the home card and the top of the Returns tab.

use thuis_api::extract::{Json, Query};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::db::ScopedDb;
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Actor, Result};

use crate::READ;
use crate::model::{ReturnsMoney, ReturnsSummary, SummaryQuery};

/// The waiting returns of one currency, as the summary query groups them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyGroup {
    /// ISO 4217.
    pub currency: String,
    /// Returns whose refund was not marked as received.
    pub cases: i64,
    /// Of those, with a refund amount.
    pub with_amount: i64,
    /// The sum of those amounts.
    pub waiting_cents: i64,
}

/// The summary of the groups: one total per currency that has a refund
/// amount (in the groups' order), every waiting return counted, and those
/// without an amount apart.
pub fn summarize(groups: &[CurrencyGroup]) -> ReturnsSummary {
    ReturnsSummary {
        totals: groups
            .iter()
            .filter(|g| g.with_amount > 0)
            .map(|g| ReturnsMoney {
                currency: g.currency.clone(),
                waiting_cents: g.waiting_cents,
            })
            .collect(),
        waiting_cases: groups.iter().map(|g| g.cases).sum(),
        cases_without_amount: groups.iter().map(|g| g.cases - g.with_amount).sum(),
    }
}

/// The refund still to come over the live returns in scope whose refund
/// was not marked as received, or in one space of it (`returns.read`;
/// row-level security decides which spaces, as for the case list).
pub async fn summary(db: &ScopedDb, actor: &Actor, query: SummaryQuery) -> Result<ReturnsSummary> {
    actor.require_permission(READ)?;
    let mut tx = db.begin().await?;
    let groups = sqlx::query_as!(
        CurrencyGroup,
        r#"
        SELECT c.currency AS "currency!",
               count(*) AS "cases!",
               count(c.expected_amount_cents) AS "with_amount!",
               coalesce(sum(c.expected_amount_cents), 0)::bigint AS "waiting_cents!"
          FROM returns.cases c
          JOIN core.spaces s ON s.id = c.space_id AND s.deleted_at IS NULL
         WHERE c.deleted_at IS NULL
           AND c.refund_received_on IS NULL
           AND core.space_in_scope(c.space_id, $1)
           AND ($2::uuid IS NULL OR c.space_id = $2)
         GROUP BY c.currency
         ORDER BY c.currency
        "#,
        SpaceScope::as_sql(query.scope),
        query.space_id,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(summarize(&groups))
}

/// The refund still to come, per currency; with `space_id`, of that space
/// only.
#[utoipa::path(get, path = "/summary", tag = "returns", operation_id = "returns_summary_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SummaryQuery),
    responses(
        (status = 200, description = "The summary", body = ReturnsSummary),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A `scope` or `space_id` that is not one", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn summary_get(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SummaryQuery>,
) -> ApiResult<Json<ReturnsSummary>> {
    Ok(Json(summary(&db, &actor, query).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(currency: &str, cases: i64, with_amount: i64, waiting_cents: i64) -> CurrencyGroup {
        CurrencyGroup {
            currency: currency.to_owned(),
            cases,
            with_amount,
            waiting_cents,
        }
    }

    #[test]
    fn totals_per_currency() {
        let summary = summarize(&[group("EUR", 2, 2, 8995 + 1250), group("USD", 1, 1, 4000)]);
        assert_eq!(
            summary.totals,
            vec![
                ReturnsMoney {
                    currency: "EUR".into(),
                    waiting_cents: 10245,
                },
                ReturnsMoney {
                    currency: "USD".into(),
                    waiting_cents: 4000,
                },
            ]
        );
        assert_eq!(summary.waiting_cases, 3);
        assert_eq!(summary.cases_without_amount, 0);
    }

    #[test]
    fn returns_without_an_amount_count_apart() {
        // Two EUR returns, one with an amount; a GBP one without.
        let summary = summarize(&[group("EUR", 2, 1, 5995), group("GBP", 1, 0, 0)]);
        assert_eq!(
            summary.totals,
            vec![ReturnsMoney {
                currency: "EUR".into(),
                waiting_cents: 5995,
            }],
            "a currency without any amount has no total"
        );
        assert_eq!(summary.waiting_cases, 3);
        assert_eq!(summary.cases_without_amount, 2);
    }

    #[test]
    fn an_amount_of_zero_is_an_amount() {
        let summary = summarize(&[group("EUR", 1, 1, 0)]);
        assert_eq!(summary.totals.len(), 1);
        assert_eq!(summary.cases_without_amount, 0);
    }

    #[test]
    fn nothing_waiting_is_all_zero() {
        let summary = summarize(&[]);
        assert_eq!(
            summary,
            ReturnsSummary {
                totals: Vec::new(),
                waiting_cases: 0,
                cases_without_amount: 0,
            }
        );
    }
}
