//! `/api/v1/links`: link two records of one space, list a record's links,
//! unlink.

use axum::response::{IntoResponse, Response};
use http::{StatusCode, header};
use thuis_kernel::links::{self, Link, LinksQuery, NewLink};
use thuis_kernel::{Page, PageQuery};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{IfMatch, Json, Path, Query, etag};
use crate::{ApiResult, AppState, Auth, Db, Problem};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create, list))
        .routes(routes!(delete))
}

/// Links two records of the same space (a return and its label, an item
/// and its receipt). Linking the same pair again returns the existing link.
#[utoipa::path(post, path = "/links", tag = "platform", operation_id = "platform_links_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = NewLink,
    responses(
        (status = 201, description = "Linked", body = Link),
        (status = 200, description = "They were already linked", body = Link),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "You cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "A record does not exist or is not yours to see", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not linkable, a bad relation, or different spaces", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<NewLink>,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let (link, created) = links::create(&mut tx, &actor, &body).await?;
    tx.commit().await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, [(header::ETAG, etag(link.version))], Json(link)).into_response())
}

/// A record's links (both directions), oldest first.
#[utoipa::path(get, path = "/links", tag = "platform", operation_id = "platform_links_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(LinksQuery, PageQuery),
    responses(
        (status = 200, description = "A page of links", body = Page<Link>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "You may not see this kind of record", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "The record does not exist or is not yours to see", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not a linkable kind", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<LinksQuery>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<Link>>> {
    let mut tx = db.begin().await?;
    let links = links::list(&mut tx, &actor, &query, &page).await?;
    tx.commit().await?;
    Ok(Json(links))
}

/// Removes a link (the records stay).
#[utoipa::path(delete, path = "/links/{id}", tag = "platform", operation_id = "platform_links_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Link id"),
        ("If-Match" = String, Header, description = "The version you read, like \"1\"")),
    responses(
        (status = 204, description = "Unlinked"),
        (status = 403, description = "You cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such link", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else first", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    let mut tx = db.begin().await?;
    links::delete(&mut tx, &actor, id, version).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
