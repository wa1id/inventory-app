//! Keyset pagination for list endpoints: `?limit=50&after=<id>`, answered with
//! `{ "items": [...], "next_after": "<id>" | null }`.
//!
//! IDs are UUIDv7 (time-ordered), so `ORDER BY id` is creation order and
//! `WHERE id > $after` is a stable cursor:
//!
//! ```ignore
//! let rows = query_as!(Row, "SELECT ... FROM m.t WHERE ($1::uuid IS NULL OR id > $1)
//!                            AND deleted_at IS NULL ORDER BY id LIMIT $2",
//!                      page.after, page.fetch_limit()).fetch_all(&mut *tx).await?;
//! Ok(Json(Page::from_rows(rows, &page, |r| r.id)))
//! ```

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Default page size.
pub const DEFAULT_LIMIT: u32 = 50;
/// Largest page size a client may ask for.
pub const MAX_LIMIT: u32 = 200;

/// `?limit=&after=`.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// Return rows after this id (the previous page's `next_after`).
    pub after: Option<Uuid>,
}

impl PageQuery {
    /// The page size, clamped to 1..=200.
    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
    }

    /// The SQL `LIMIT`: one more than the page size, to know if there is more.
    pub fn fetch_limit(&self) -> i64 {
        i64::from(self.limit()) + 1
    }
}

/// One page of a list.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Page<T> {
    /// The rows, in order.
    pub items: Vec<T>,
    /// Pass as `after` for the next page; `null` on the last page.
    pub next_after: Option<Uuid>,
}

impl<T> Page<T> {
    /// Builds a page from up to `fetch_limit()` rows.
    pub fn from_rows(mut rows: Vec<T>, query: &PageQuery, id: impl Fn(&T) -> Uuid) -> Self {
        let limit = usize::try_from(query.limit()).unwrap_or(usize::MAX);
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next_after = if more { rows.last().map(id) } else { None };
        Self {
            items: rows,
            next_after,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_clamped() {
        assert_eq!(PageQuery::default().limit(), 50);
        assert_eq!(
            PageQuery {
                limit: Some(0),
                after: None
            }
            .limit(),
            1
        );
        assert_eq!(
            PageQuery {
                limit: Some(5000),
                after: None
            }
            .fetch_limit(),
            201
        );
    }

    #[test]
    fn next_after_is_set_only_when_more_rows_exist() {
        let ids: Vec<Uuid> = (0..4).map(|_| Uuid::now_v7()).collect();
        let query = PageQuery {
            limit: Some(3),
            after: None,
        };
        let page = Page::from_rows(ids.clone(), &query, |id| *id);
        assert_eq!(page.items, ids[..3]);
        assert_eq!(page.next_after, Some(ids[2]));
        let last = Page::from_rows(ids[..2].to_vec(), &query, |id| *id);
        assert_eq!(last.next_after, None);
    }
}
