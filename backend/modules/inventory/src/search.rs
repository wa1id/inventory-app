//! Search: today's term matching (every term in the item or where it is),
//! plus Dutch stemming and a "did you mean". `/search`.

use std::collections::HashMap;

use thuis_api::extract::{Json, Query};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Result, SpaceScope};
use uuid::Uuid;

use crate::model::{
    InventoryItemHit, InventoryLocationHit, InventoryLocationKind, InventoryMatchKind,
    InventorySearchResults, SearchQuery,
};
use crate::rows;
use crate::support::require_read;
use crate::text;

/// Most items in the results.
pub const MAX_ITEMS: i64 = 200;
/// Most places and containers in the results.
pub const MAX_LOCATIONS: i64 = 30;
/// Smallest pg_trgm similarity for "did you mean".
pub const SIMILARITY: f32 = 0.4;

/// The SQL inputs of the terms: the term, its `LIKE` pattern and the
/// pattern without dashes.
struct Terms {
    terms: Vec<String>,
    patterns: Vec<String>,
    dashless: Vec<String>,
}

impl Terms {
    fn new(terms: Vec<String>) -> Self {
        let patterns = terms.iter().map(|t| text::like_pattern(t)).collect();
        let dashless = terms
            .iter()
            .map(|t| {
                let d = t.replace('-', "");
                text::like_pattern(if d.is_empty() { t } else { &d })
            })
            .collect();
        Self {
            terms,
            patterns,
            dashless,
        }
    }
}

/// Runs a search as the person `conn` acts for.
pub async fn run(
    conn: &mut ScopedTx,
    query: &str,
    scope: Option<SpaceScope>,
    space_id: Option<Uuid>,
) -> Result<InventorySearchResults> {
    if query.chars().count() > text::MAX_QUERY_CHARS {
        return Err(Error::invalid(format!(
            "q is longer than {} characters",
            text::MAX_QUERY_CHARS
        )));
    }
    let terms = text::tokenize(query);
    if terms.is_empty() {
        return Ok(InventorySearchResults {
            terms,
            locations: Vec::new(),
            items: Vec::new(),
            did_you_mean: None,
        });
    }
    let t = Terms::new(terms);
    let scope_sql = SpaceScope::as_sql(scope);

    let hits = sqlx::query!(
        r#"WITH t AS (SELECT * FROM unnest($1::text[], $2::text[], $3::text[]) AS t(term, pat, pat2)),
           cand AS (
             SELECT i.id, i.space_id, i.container_id, i.name, i.category, i.quantity,
                    c.name AS container_name, c.short_code, p.name AS place_name,
                    (SELECT bool_and(i.search_doc LIKE t.pat OR i.search_doc LIKE t.pat2
                                     OR i.search_vector @@ plainto_tsquery('pg_catalog.dutch', t.term))
                       FROM t) AS direct,
                    (SELECT bool_and(i.search_doc LIKE t.pat OR i.search_doc LIKE t.pat2
                                     OR i.search_vector @@ plainto_tsquery('pg_catalog.dutch', t.term)
                                     OR c.search_doc LIKE t.pat OR c.search_doc LIKE t.pat2
                                     OR to_tsvector('pg_catalog.dutch', c.search_doc)
                                        @@ plainto_tsquery('pg_catalog.dutch', t.term)
                                     OR p.search_doc LIKE t.pat OR p.search_doc LIKE t.pat2
                                     OR to_tsvector('pg_catalog.dutch', p.search_doc)
                                        @@ plainto_tsquery('pg_catalog.dutch', t.term))
                       FROM t) AS matched
               FROM inventory.items i
               JOIN inventory.containers c ON c.space_id = i.space_id AND c.id = i.container_id
               JOIN inventory.places p ON p.space_id = c.space_id AND p.id = c.place_id
              WHERE i.deleted_at IS NULL
                AND CASE WHEN $4::uuid IS NOT NULL THEN i.space_id = $4
                         ELSE core.space_in_scope(i.space_id, $5) END)
           SELECT id AS "id!", space_id AS "space_id!", container_id AS "container_id!",
                  name AS "name!", category, quantity AS "quantity!",
                  container_name, short_code AS "short_code!", place_name AS "place_name!",
                  coalesce(direct, false) AS "direct!"
             FROM cand
            WHERE matched
            ORDER BY coalesce(direct, false) DESC, lower(name), id
            LIMIT $6"#,
        &t.terms,
        &t.patterns,
        &t.dashless,
        space_id,
        scope_sql,
        MAX_ITEMS,
    )
    .fetch_all(&mut **conn)
    .await?;

    let locations = sqlx::query!(
        r#"WITH t AS (SELECT * FROM unnest($1::text[], $2::text[], $3::text[]) AS t(term, pat, pat2))
           SELECT kind AS "kind!", id AS "id!", space_id AS "space_id!", title AS "title!",
                  subtitle, short_code, item_count AS "item_count!"
             FROM (
               SELECT 'place' AS kind, p.id, p.space_id, p.name AS title,
                      NULL::text AS subtitle, NULL::text AS short_code,
                      (SELECT count(*) FROM inventory.items i
                         JOIN inventory.containers c2
                           ON c2.space_id = i.space_id AND c2.id = i.container_id
                        WHERE c2.space_id = p.space_id AND c2.place_id = p.id
                          AND c2.deleted_at IS NULL AND i.deleted_at IS NULL) AS item_count
                 FROM inventory.places p
                WHERE p.deleted_at IS NULL
                  AND CASE WHEN $4::uuid IS NOT NULL THEN p.space_id = $4
                           ELSE core.space_in_scope(p.space_id, $5) END
                  AND (SELECT bool_and(p.search_doc LIKE t.pat OR p.search_doc LIKE t.pat2
                                       OR to_tsvector('pg_catalog.dutch', p.search_doc)
                                          @@ plainto_tsquery('pg_catalog.dutch', t.term))
                         FROM t)
               UNION ALL
               SELECT 'container', c.id, c.space_id, coalesce(c.name, c.short_code),
                      p.name, c.short_code,
                      (SELECT count(*) FROM inventory.items i
                        WHERE i.space_id = c.space_id AND i.container_id = c.id
                          AND i.deleted_at IS NULL)
                 FROM inventory.containers c
                 JOIN inventory.places p ON p.space_id = c.space_id AND p.id = c.place_id
                WHERE c.deleted_at IS NULL
                  AND CASE WHEN $4::uuid IS NOT NULL THEN c.space_id = $4
                           ELSE core.space_in_scope(c.space_id, $5) END
                  AND (SELECT bool_and(c.search_doc LIKE t.pat OR c.search_doc LIKE t.pat2
                                       OR to_tsvector('pg_catalog.dutch', c.search_doc)
                                          @@ plainto_tsquery('pg_catalog.dutch', t.term))
                         FROM t)
             ) AS hits
            ORDER BY kind = 'place' DESC, lower(title), id
            LIMIT $6"#,
        &t.terms,
        &t.patterns,
        &t.dashless,
        space_id,
        scope_sql,
        MAX_LOCATIONS,
    )
    .fetch_all(&mut **conn)
    .await?;

    let ids: Vec<Uuid> = hits.iter().map(|h| h.id).collect();
    let mut covers: HashMap<Uuid, _> = rows::live_photos(&mut *conn, &ids)
        .await?
        .into_iter()
        .filter_map(|(item, photos)| photos.into_iter().next().map(|p| (item, p)))
        .collect();
    let items: Vec<InventoryItemHit> = hits
        .into_iter()
        .map(|h| InventoryItemHit {
            cover: covers.remove(&h.id),
            id: h.id,
            space_id: h.space_id,
            container_id: h.container_id,
            name: h.name,
            category: h.category,
            quantity: h.quantity,
            match_kind: if h.direct {
                InventoryMatchKind::Direct
            } else {
                InventoryMatchKind::Location
            },
            place_name: h.place_name,
            container_name: h.container_name,
            container_short_code: h.short_code,
        })
        .collect();
    let locations: Vec<InventoryLocationHit> = locations
        .into_iter()
        .map(|l| {
            let is_place = l.kind == "place";
            InventoryLocationHit {
                kind: if is_place {
                    InventoryLocationKind::Place
                } else {
                    InventoryLocationKind::Container
                },
                id: l.id,
                space_id: l.space_id,
                title: l.title,
                subtitle: l.subtitle,
                short_code: l.short_code,
                item_count: l.item_count,
            }
        })
        .collect();

    let did_you_mean = if items.is_empty()
        && locations.is_empty()
        && t.terms.iter().any(|term| term.chars().count() >= 3)
    {
        suggest(conn, &t.terms, scope_sql, space_id).await?
    } else {
        None
    };
    Ok(InventorySearchResults {
        terms: t.terms,
        locations,
        items,
        did_you_mean,
    })
}

/// Each term of 3 or more characters replaced by the most similar word of
/// the visible documents; `None` when nothing changes.
async fn suggest(
    conn: &mut ScopedTx,
    terms: &[String],
    scope: Option<&str>,
    space_id: Option<Uuid>,
) -> Result<Option<String>> {
    let rows = sqlx::query!(
        r#"WITH docs AS (
             SELECT i.search_doc AS doc FROM inventory.items i
              WHERE i.deleted_at IS NULL
                AND CASE WHEN $2::uuid IS NOT NULL THEN i.space_id = $2
                         ELSE core.space_in_scope(i.space_id, $3) END
             UNION ALL
             SELECT t.normalized_name FROM inventory.tags t
              WHERE t.deleted_at IS NULL
                AND CASE WHEN $2::uuid IS NOT NULL THEN t.space_id = $2
                         ELSE core.space_in_scope(t.space_id, $3) END
             UNION ALL
             SELECT p.search_doc FROM inventory.places p
              WHERE p.deleted_at IS NULL
                AND CASE WHEN $2::uuid IS NOT NULL THEN p.space_id = $2
                         ELSE core.space_in_scope(p.space_id, $3) END
             UNION ALL
             SELECT c.search_doc FROM inventory.containers c
              WHERE c.deleted_at IS NULL
                AND CASE WHEN $2::uuid IS NOT NULL THEN c.space_id = $2
                         ELSE core.space_in_scope(c.space_id, $3) END),
           words AS (
             SELECT DISTINCT w FROM docs, regexp_split_to_table(docs.doc, '\s+') AS w
              WHERE w <> '')
           SELECT q.term AS "term!", q.n AS "n!",
                  (SELECT w FROM words
                    WHERE char_length(q.term) >= 3
                      AND public.similarity(w, q.term) >= $4
                    ORDER BY public.similarity(w, q.term) DESC, w
                    LIMIT 1) AS best
             FROM unnest($1::text[]) WITH ORDINALITY AS q(term, n)
            ORDER BY q.n"#,
        terms,
        space_id,
        scope,
        SIMILARITY,
    )
    .fetch_all(&mut **conn)
    .await?;
    let mut changed = false;
    let words: Vec<String> = rows
        .into_iter()
        .map(|r| match r.best {
            Some(best) if best != r.term => {
                changed = true;
                best
            }
            _ => r.term,
        })
        .collect();
    Ok(changed.then(|| words.join(" ")))
}

/// Finds items, places and containers: every term must match the item
/// (name, category, tags, with Dutch stemming) or where it is.
#[utoipa::path(get, path = "/search", tag = "inventory", operation_id = "search_query",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SearchQuery),
    responses(
        (status = 200, description = "What matched", body = InventorySearchResults),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "q is too long, or a bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn search(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<InventorySearchResults>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let results = run(&mut tx, &query.q, query.scope, query.space_id).await?;
    tx.commit().await?;
    Ok(Json(results))
}
