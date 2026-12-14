//! Label files: importing one as a new case, adding one to a case, moving
//! the frame, and the two previews (the page, and exactly what prints).
//!
//! Rendering goes through [`Renderer`] only, never while a database
//! connection is held: the file is read in a short transaction, rendered,
//! then written in another one that checks the row version again.

use std::cmp::Reverse;
use std::sync::Arc;

use axum::Extension;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::{Bytes, BytesMut};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query, etag};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::files::sniff::{self, Sniff};
use thuis_kernel::files::{self, ContentHash, FileStore, FileType, NewFile, name};
use thuis_kernel::{Access, Actor, Error, Result, authz};
use thuis_render::limits::{
    MAX_DOCUMENT_BYTES, PREVIEW_DEFAULT_PX, PREVIEW_MAX_PX, PREVIEW_MIN_PX,
};
use thuis_render::template::{self, Signature};
use thuis_render::{
    Crop, Document, Fields, LabelBitmap, MediaType, PageInfo, Rect, RenderError, Renderer,
    Rotation, Suggestion, SuggestionReason, extract_fields,
};
use uuid::Uuid;

use crate::cases::{self, detail_response};
use crate::errors::{self, render_error};
use crate::model::{
    ImportQuery, PreviewQuery, ReturnsCaseDetail, ReturnsCropInput, ReturnsCropSource,
    ReturnsLabel, ReturnsPageSuggestion, ReturnsStatus, ReturnsSuggestionReason,
    ReturnsTimelineKind, TimelineDetails, rotation,
};
use crate::rules;
use crate::store::{self, CASE, LABEL, LabelRow, StoredPage, StoredSuggestion};
use crate::{READ, WRITE};

/// The renderer the module was built with.
pub type SharedRenderer = Arc<dyn Renderer>;

/// Confidence from which a guessed field fills a new case.
pub const FIELD_CONFIDENCE: f32 = 0.6;

/// The name of the stored printable picture.
const RENDERED_NAME: &str = "label.png";

// ---------------------------------------------------------------------------
// Upload
// ---------------------------------------------------------------------------

/// The title of a return nothing else names, in the importer's language
/// (it is stored as data, so it is written once, in their words).
pub fn fallback_title(locale: &str) -> &'static str {
    if locale == "en" { "Return" } else { "Retour" }
}

/// A label file as uploaded.
#[derive(Debug, Clone)]
pub struct LabelUpload {
    /// The bytes (at most 20 MiB).
    pub bytes: Bytes,
    /// The `X-File-Name`, decoded.
    pub file_name: Option<String>,
}

impl LabelUpload {
    /// A PDF, PNG or JPEG of at most 20 MiB, sniffed from its first bytes:
    /// 413, 415 or 422 (empty) otherwise.
    pub fn new(bytes: Bytes, file_name: Option<String>) -> Result<(Self, MediaType)> {
        if bytes.is_empty() {
            return Err(Error::invalid("The file is empty.").reason("returns.file_empty"));
        }
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(errors::too_large());
        }
        let media = match sniff::sniff(&bytes[..bytes.len().min(64)]) {
            Sniff::Binary(FileType::Pdf) => MediaType::Pdf,
            Sniff::Binary(FileType::Png) => MediaType::Png,
            Sniff::Binary(FileType::Jpeg) => MediaType::Jpeg,
            _ => return Err(errors::unsupported_type()),
        };
        Ok((Self { bytes, file_name }, media))
    }
}

/// The `X-File-Name` header, percent-decoded.
pub(crate) fn file_name(headers: &HeaderMap) -> Result<Option<String>> {
    headers
        .get(name::FILENAME_HEADER)
        .map(|v| {
            v.to_str()
                .map_err(|_| {
                    errors::invalid(
                        "returns.file_name_invalid",
                        "X-File-Name",
                        "X-File-Name must be percent-encoded",
                    )
                })
                .and_then(name::decode_header)
        })
        .transpose()
}

/// Reads a request body of at most 20 MiB (413 beyond, checked against
/// `Content-Length` first).
pub(crate) async fn read_body(headers: &HeaderMap, body: Body) -> Result<Bytes> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let max = u64::try_from(MAX_DOCUMENT_BYTES).unwrap_or(u64::MAX);
    if declared.is_some_and(|d| d > max) {
        return Err(errors::too_large());
    }
    let mut stream = body.into_data_stream();
    let mut out = BytesMut::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| {
            Error::invalid("The upload was interrupted.").reason("returns.upload_interrupted")
        })?;
        if out.len() + chunk.len() > MAX_DOCUMENT_BYTES {
            return Err(errors::too_large());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out.freeze())
}

// ---------------------------------------------------------------------------
// Preparing a label (no connection held)
// ---------------------------------------------------------------------------

/// A live template of the space, as the matcher needs it.
#[derive(Debug, Clone)]
struct Candidate {
    id: Uuid,
    shop_id: Option<Uuid>,
    signature: Signature,
    rect: Rect,
    rotation: i16,
}

async fn candidates(tx: &mut ScopedTx, space_id: Uuid) -> Result<Vec<Candidate>> {
    let rows = sqlx::query!(
        "SELECT id, shop_id, signature, crop_x, crop_y, crop_width, crop_height, crop_rotation \
         FROM returns.templates \
         WHERE space_id = $1 AND deleted_at IS NULL \
         ORDER BY GREATEST(last_used_at, created_at) DESC, id DESC \
         LIMIT 200",
        space_id
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let signature = serde_json::from_value(r.signature).ok()?;
            Some(Candidate {
                id: r.id,
                shop_id: r.shop_id,
                signature,
                rect: Rect::new(r.crop_x, r.crop_y, r.crop_width, r.crop_height),
                rotation: r.crop_rotation,
            })
        })
        .collect())
}

/// Where the frame came from.
#[derive(Debug, Clone, Copy)]
struct Origin {
    source: ReturnsCropSource,
    reason: Option<ReturnsSuggestionReason>,
    template_id: Option<Uuid>,
    template_shop_id: Option<Uuid>,
}

/// Everything about a new label that needs the renderer.
#[derive(Debug, Clone)]
struct Prepared {
    media: MediaType,
    pages: Vec<StoredPage>,
    crop: Crop,
    origin: Origin,
    fields: Fields,
    label: LabelBitmap,
}

fn upright_for(size: thuis_render::Size) -> Rotation {
    if size.is_landscape() {
        Rotation::Clockwise90
    } else {
        Rotation::Upright
    }
}

/// Pages asked where their label is, from the first: a label file of more
/// pages is instructions after the label, and each ask costs a worker.
/// Other pages are asked when Fit needs them ([`page_suggestion`]).
pub const SUGGESTED_PAGES: u32 = 4;

/// See [`label_likeness`].
type Likeness = (bool, bool, bool, bool, Reverse<usize>, Reverse<u32>);

/// How much a page with this suggestion looks like the label page of a
/// file (the greatest wins). In order: a page that is label-sized itself
/// (A6, 4 x 6 in: the shop's label page next to an A4 instructions page);
/// a drawn label outline; a tracking number in its text; printed content
/// found over nothing found; less text (instructions are sentences, a
/// label is codes and an address, or only a picture); then the earlier
/// page.
fn label_likeness(page: &PageInfo, reason: SuggestionReason) -> Likeness {
    let text = page.text.chars().filter(|c| !c.is_whitespace()).count();
    (
        page.size.is_label_sized(),
        reason == SuggestionReason::LabelOutline,
        extract_fields(&page.text).tracking.is_some(),
        reason == SuggestionReason::ContentBounds,
        Reverse(text),
        Reverse(page.index),
    )
}

/// The page that looks most like the label, with what was found on it.
fn label_page<'a>(
    pages: &'a [PageInfo],
    suggestions: &'a [Option<Suggestion>],
) -> Option<&'a Suggestion> {
    pages
        .iter()
        .zip(suggestions)
        .filter_map(|(page, s)| s.as_ref().map(|s| (page, s)))
        .max_by_key(|(page, s)| label_likeness(page, s.reason))
        .map(|(_, s)| s)
}

/// Where the label is on each of the first [`SUGGESTED_PAGES`] pages. A
/// page the renderer cannot answer for (too heavy, too slow, damaged) is
/// left out rather than failing the file: the label may well be on
/// another page, and the chosen page is rendered anyway. After a page
/// that took too long the rest are not asked (the person is waiting). A
/// busy or missing renderer fails the import, as the label render would.
async fn suggest_pages(
    renderer: &dyn Renderer,
    doc: &Document,
    pages: &[PageInfo],
) -> Result<Vec<Option<Suggestion>>> {
    let mut found = Vec::new();
    for page in pages.iter().take(SUGGESTED_PAGES as usize) {
        match renderer.suggest_crop(doc, page.index).await {
            Ok(suggestion) => found.push(suggestion),
            Err(e @ (RenderError::Busy | RenderError::RendererUnavailable(_))) => {
                return Err(render_error(e));
            }
            Err(e) => {
                tracing::warn!(page = page.index, error = %e, "no frame suggestion for this page");
                found.push(None);
                if matches!(e, RenderError::Timeout { .. }) {
                    break;
                }
            }
        }
    }
    Ok(found)
}

/// The frame of a live template of this layout, on the first page that
/// has one.
fn template_frame(pages: &[PageInfo], templates: &[Candidate]) -> Option<(Crop, Origin)> {
    for page in pages {
        let signature = template::signature(page);
        let found = template::best_match(&signature, templates.iter().map(|t| (t, &t.signature)));
        let Some((t, _)) = found else { continue };
        let Some(rot) = u16::try_from(t.rotation)
            .ok()
            .and_then(Rotation::from_degrees)
        else {
            continue;
        };
        let Ok(crop) = Crop::new(page.index, t.rect, rot) else {
            continue;
        };
        if crop.check_page(page.size).is_err() {
            continue;
        }
        return Some((
            crop,
            Origin {
                source: ReturnsCropSource::Template,
                reason: None,
                template_id: Some(t.id),
                template_shop_id: t.shop_id,
            },
        ));
    }
    None
}

async fn prepare(
    renderer: &dyn Renderer,
    upload: &LabelUpload,
    media: MediaType,
    templates: &[Candidate],
) -> Result<Prepared> {
    let doc = Document::new(upload.bytes.clone(), media).map_err(render_error)?;
    let inspection = renderer.inspect(&doc).await.map_err(render_error)?;
    let first = inspection
        .pages
        .first()
        .ok_or_else(|| render_error(RenderError::Unreadable))?;

    // A saved position of this layout decides the frame. Else where the
    // label is on each of the first pages: the page that looks most like
    // the label (not the instructions page that often comes first) is
    // framed where its label was found, and every page keeps what was
    // found on it for Fit.
    let chosen = template_frame(&inspection.pages, templates);
    let suggestions = match chosen {
        Some(_) => Vec::new(),
        None => suggest_pages(renderer, &doc, &inspection.pages).await?,
    };
    let pages: Vec<StoredPage> = inspection
        .pages
        .iter()
        .enumerate()
        .map(|(i, p)| StoredPage {
            index: p.index,
            width: p.size.width,
            height: p.size.height,
            has_text: !p.text.trim().is_empty(),
            source_width_px: p.source_pixels.map(|s| s.width),
            source_height_px: p.source_pixels.map(|s| s.height),
            signature: template::signature(p),
            suggested: suggestions
                .get(i)
                .and_then(Option::as_ref)
                .map(StoredSuggestion::of),
        })
        .collect();
    let (crop, origin) = match chosen {
        Some(found) => found,
        None => match label_page(&inspection.pages, &suggestions) {
            Some(s) => (
                s.crop,
                Origin {
                    source: ReturnsCropSource::Suggested,
                    reason: Some(s.reason.into()),
                    template_id: None,
                    template_shop_id: None,
                },
            ),
            None => (
                Crop::fit(first.index, first.size, upright_for(first.size)),
                Origin {
                    source: ReturnsCropSource::Suggested,
                    reason: Some(ReturnsSuggestionReason::WholePage),
                    template_id: None,
                    template_shop_id: None,
                },
            ),
        },
    };

    let page_text = inspection
        .pages
        .iter()
        .find(|p| p.index == crop.page_index())
        .map(|p| p.text.as_str())
        .unwrap_or_default();
    let mut fields = extract_fields(page_text);
    if fields == Fields::default() {
        let all: Vec<&str> = inspection.pages.iter().map(|p| p.text.as_str()).collect();
        fields = extract_fields(&all.join("\n"));
    }

    let label = renderer
        .render_label(&doc, &crop)
        .await
        .map_err(render_error)?;
    Ok(Prepared {
        media,
        pages,
        crop,
        origin,
        fields,
        label,
    })
}

// ---------------------------------------------------------------------------
// Storing a label
// ---------------------------------------------------------------------------

/// A live label in the space whose file has this content, with its case.
async fn same_file(
    tx: &mut ScopedTx,
    space_id: Uuid,
    hash: &ContentHash,
    case_id: Option<Uuid>,
) -> Result<Option<(Uuid, Uuid)>> {
    let row = sqlx::query!(
        "SELECT l.id, l.case_id \
         FROM returns.labels l \
         JOIN core.files f ON f.space_id = l.space_id AND f.id = l.file_id \
         JOIN returns.cases c ON c.space_id = l.space_id AND c.id = l.case_id \
         WHERE l.space_id = $1 AND f.sha256 = $2 \
           AND ($3::uuid IS NULL OR l.case_id = $3) \
           AND l.deleted_at IS NULL AND c.deleted_at IS NULL \
         ORDER BY l.created_at, l.id \
         LIMIT 1",
        space_id,
        hash.as_bytes().as_slice(),
        case_id,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| (r.id, r.case_id)))
}

/// Stores both files and inserts the label row (version 1) of `case_id`.
#[allow(clippy::too_many_arguments)]
async fn insert_label(
    tx: &mut ScopedTx,
    store: &FileStore,
    space_id: Uuid,
    case_id: Uuid,
    upload: &LabelUpload,
    prepared: &Prepared,
    original: files::StagedBlob,
    rendered: files::StagedBlob,
    now: DateTime<Utc>,
) -> Result<Uuid> {
    let file = files::create(
        tx,
        store,
        original,
        NewFile {
            space_id,
            name: upload.file_name.as_deref(),
            owner: Some(CASE),
        },
    )
    .await?;
    let png = files::create(
        tx,
        store,
        rendered,
        NewFile {
            space_id,
            name: Some(RENDERED_NAME),
            owner: Some(CASE),
        },
    )
    .await?;
    let pages = serde_json::to_value(&prepared.pages)
        .map_err(|e| Error::internal(format!("label pages: {e}")))?;
    let fields = serde_json::to_value(&prepared.fields)
        .map_err(|e| Error::internal(format!("label fields: {e}")))?;
    let warnings = serde_json::to_value(prepared.label.warnings())
        .map_err(|e| Error::internal(format!("label warnings: {e}")))?;
    let page_count =
        i32::try_from(prepared.pages.len()).map_err(|_| Error::internal("too many pages"))?;
    let rect = prepared.crop.rect();
    let id = sqlx::query_scalar!(
        "INSERT INTO returns.labels \
             (space_id, case_id, file_id, media_type, page_count, pages, crop_page_index, \
              crop_x, crop_y, crop_width, crop_height, crop_rotation, crop_source, \
              suggestion_reason, template_id, fields, rendered_file_id, warnings, black_dots) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18, $19) \
         RETURNING id",
        space_id,
        case_id,
        file.id,
        prepared.media.mime(),
        page_count,
        pages,
        i32::try_from(prepared.crop.page_index()).unwrap_or_default(),
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        i16::try_from(prepared.crop.rotation().degrees()).unwrap_or_default(),
        prepared.origin.source.as_str(),
        prepared.origin.reason.map(ReturnsSuggestionReason::as_str),
        prepared.origin.template_id,
        fields,
        png.id,
        warnings,
        i32::try_from(prepared.label.black_dots()).ok(),
    )
    .fetch_one(&mut **tx)
    .await?;
    if let Some(template_id) = prepared.origin.template_id {
        sqlx::query!(
            "UPDATE returns.templates SET use_count = use_count + 1, last_used_at = $2 \
             WHERE id = $1 AND deleted_at IS NULL",
            template_id,
            now,
        )
        .execute(&mut **tx)
        .await?;
    }
    store::emit(
        tx,
        "returns.label.created",
        space_id,
        LABEL,
        id,
        json!({ "id": id, "case_id": case_id, "version": 1 }),
    )
    .await?;
    Ok(id)
}

/// A guess good enough to fill a field in.
fn confident<T>(value: Option<T>, confidence: impl Fn(&T) -> f32) -> Option<T> {
    value.filter(|v| confidence(v) >= FIELD_CONFIDENCE)
}

/// The file name without its extension.
fn stem(name: Option<&str>) -> Option<String> {
    let name = name?.trim();
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s).trim();
    (!stem.is_empty()).then(|| stem.chars().take(120).collect())
}

/// What an import stored.
#[derive(Debug, Clone)]
pub struct Imported {
    /// The case and its label.
    pub detail: ReturnsCaseDetail,
    /// `false` when the file was already imported (nothing was stored).
    pub created: bool,
}

/// Checks that `actor` may add labels in `space_id` (before reading a body).
pub async fn check_write(db: &ScopedDb, actor: &Actor, space_id: Uuid) -> Result<()> {
    let mut tx = db.begin().await?;
    authz::require(&mut tx, actor, Some(WRITE), space_id, Access::Write).await?;
    tx.commit().await?;
    Ok(())
}

/// Imports a label file as a new case (returns.md, "Import"): the same file
/// again returns its case with `already_imported`.
#[allow(clippy::too_many_arguments)]
pub async fn import_case(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    now: DateTime<Utc>,
    space_id: Uuid,
    title: Option<String>,
    upload: LabelUpload,
    media: MediaType,
) -> Result<Imported> {
    let today = rules::today(now);
    let title = cases::trimmed(title)
        .map(|t| cases::title(&t))
        .transpose()?;
    let hash = ContentHash::of(&upload.bytes);

    let mut tx = db.begin().await?;
    authz::require(&mut tx, actor, Some(WRITE), space_id, Access::Write).await?;
    if let Some((_, case_id)) = same_file(&mut tx, space_id, &hash, None).await? {
        let detail = cases::detail(&mut tx, actor, case_id, today, true).await?;
        tx.commit().await?;
        return Ok(Imported {
            detail,
            created: false,
        });
    }
    let templates = candidates(&mut tx, space_id).await?;
    tx.commit().await?;

    let prepared = prepare(renderer, &upload, media, &templates).await?;
    let original = store.stage_bytes(&upload.bytes).await?;
    let rendered = store.stage_bytes(prepared.label.png()).await?;

    let mut tx = db.begin().await?;
    let decision = authz::require(&mut tx, actor, Some(WRITE), space_id, Access::Write).await?;
    files::store::lock(&mut tx, &hash).await?;
    if let Some((_, case_id)) = same_file(&mut tx, space_id, &hash, None).await? {
        let detail = cases::detail(&mut tx, actor, case_id, today, true).await?;
        tx.commit().await?;
        return Ok(Imported {
            detail,
            created: false,
        });
    }
    let owner_id = cases::new_owner(&mut tx, actor, space_id, None).await?;

    let fields = &prepared.fields;
    let template_shop = match prepared.origin.template_shop_id {
        Some(id) => store::shop_by_id(&mut tx, id).await?,
        None => None,
    };
    let shop = match template_shop {
        Some(shop) => Some(shop),
        None => match confident(fields.shop.as_ref(), |g| g.confidence) {
            Some(guess) => match store::shop_name(&guess.value) {
                Ok(name) => Some(
                    store::find_or_create_shop(&mut tx, space_id, &name, decision.via_admin())
                        .await?,
                ),
                Err(_) => None,
            },
            None => None,
        },
    };
    let order_ref = confident(fields.order_ref.as_ref(), |g| g.confidence)
        .map(|g| g.value.trim().to_owned())
        .filter(|v| !v.is_empty() && v.chars().count() <= 80);
    let tracking = confident(fields.tracking.as_ref(), |t| t.confidence);
    let tracking_number = tracking.and_then(|t| rules::normalize_tracking(&t.number).ok());
    let carrier = tracking
        .and_then(|t| t.carrier)
        .map(|c| crate::model::ReturnsCarrier::from(c).as_str());
    let title = title
        .or_else(|| shop.as_ref().map(|s| s.name.clone()))
        .or_else(|| order_ref.clone())
        .or_else(|| stem(upload.file_name.as_deref()))
        .unwrap_or_else(|| fallback_title(actor.locale()).to_owned());
    let drop_off_by = cases::derived_drop_off(today, shop.as_ref().and_then(|s| s.drop_off_days));

    let case_id = sqlx::query_scalar!(
        "INSERT INTO returns.cases \
             (space_id, owner_id, title, shop_id, order_ref, tracking_number, carrier, \
              requested_on, drop_off_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         RETURNING id",
        space_id,
        owner_id,
        title,
        shop.as_ref().map(|s| s.id),
        order_ref,
        tracking_number,
        carrier,
        today,
        drop_off_by,
    )
    .fetch_one(&mut *tx)
    .await?;
    let label_id = insert_label(
        &mut tx, store, space_id, case_id, &upload, &prepared, original, rendered, now,
    )
    .await?;
    let version = sqlx::query_scalar!(
        "UPDATE returns.cases SET label_id = $2 WHERE id = $1 RETURNING version",
        case_id,
        label_id,
    )
    .fetch_one(&mut *tx)
    .await?;
    store::timeline(
        &mut tx,
        space_id,
        case_id,
        ReturnsTimelineKind::Imported,
        &TimelineDetails {
            to_status: Some(ReturnsStatus::Imported),
            ..TimelineDetails::default()
        },
        now,
    )
    .await?;
    store::audit(
        &mut tx,
        store::case_audit("returns.case.imported", space_id, case_id)
            .details(json!({
                "case_id": case_id,
                "space_id": space_id,
                "label_id": label_id,
                "template_id": prepared.origin.template_id,
            }))
            .via(&decision),
    )
    .await?;
    store::emit_case(
        &mut tx,
        "created",
        space_id,
        case_id,
        version,
        ReturnsStatus::Imported,
    )
    .await?;
    let detail = cases::detail(&mut tx, actor, case_id, today, false).await?;
    tx.commit().await?;
    Ok(Imported {
        detail,
        created: true,
    })
}

/// Adds a label file to a case; it becomes the case's label (earlier ones
/// stay). The same file on the same case returns that label.
#[allow(clippy::too_many_arguments)]
pub async fn add_label(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    now: DateTime<Utc>,
    case_id: Uuid,
    upload: LabelUpload,
    media: MediaType,
) -> Result<(ReturnsLabel, bool)> {
    let hash = ContentHash::of(&upload.bytes);
    let mut tx = db.begin().await?;
    let (row, _) = cases::authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    if let Some((label_id, _)) = same_file(&mut tx, row.space_id, &hash, Some(case_id)).await? {
        let label = store::label_row(&mut tx, label_id).await?.into_label()?;
        tx.commit().await?;
        return Ok((label, false));
    }
    let templates = candidates(&mut tx, row.space_id).await?;
    tx.commit().await?;

    let prepared = prepare(renderer, &upload, media, &templates).await?;
    let original = store.stage_bytes(&upload.bytes).await?;
    let rendered = store.stage_bytes(prepared.label.png()).await?;

    let mut tx = db.begin().await?;
    let (row, decision) = cases::authorized(&mut tx, actor, case_id, WRITE, Access::Write).await?;
    files::store::lock(&mut tx, &hash).await?;
    if let Some((label_id, _)) = same_file(&mut tx, row.space_id, &hash, Some(case_id)).await? {
        let label = store::label_row(&mut tx, label_id).await?.into_label()?;
        tx.commit().await?;
        return Ok((label, false));
    }
    let label_id = insert_label(
        &mut tx,
        store,
        row.space_id,
        case_id,
        &upload,
        &prepared,
        original,
        rendered,
        now,
    )
    .await?;
    let version = sqlx::query_scalar!(
        "UPDATE returns.cases SET label_id = $2 WHERE id = $1 AND deleted_at IS NULL \
         RETURNING version",
        case_id,
        label_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("return"))?;
    store::timeline(
        &mut tx,
        row.space_id,
        case_id,
        ReturnsTimelineKind::LabelAdded,
        &TimelineDetails::default(),
        now,
    )
    .await?;
    store::audit(
        &mut tx,
        store::case_audit("returns.label.added", row.space_id, case_id)
            .entity(LABEL, label_id)
            .details(json!({
                "case_id": case_id,
                "space_id": row.space_id,
                "label_id": label_id,
                "template_id": prepared.origin.template_id,
            }))
            .via(&decision),
    )
    .await?;
    store::emit_case(
        &mut tx,
        "updated",
        row.space_id,
        case_id,
        version,
        row.status()?,
    )
    .await?;
    let label = store::label_row(&mut tx, label_id).await?.into_label()?;
    tx.commit().await?;
    Ok((label, true))
}

// ---------------------------------------------------------------------------
// Reading and changing a label
// ---------------------------------------------------------------------------

/// A visible label and the decision to `access` it.
pub(crate) async fn authorized(
    tx: &mut ScopedTx,
    actor: &Actor,
    label_id: Uuid,
    permission: &str,
    access: Access,
) -> Result<(LabelRow, Decision)> {
    let row = store::label_row(tx, label_id).await?;
    let decision = authz::require(tx, actor, Some(permission), row.space_id, access).await?;
    Ok((row, decision))
}

/// One label (`returns.read`, viewer).
pub async fn get_label(db: &ScopedDb, actor: &Actor, label_id: Uuid) -> Result<ReturnsLabel> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, label_id, READ, Access::Read).await?;
    tx.commit().await?;
    row.into_label()
}

fn media_of(row: &LabelRow) -> Result<MediaType> {
    MediaType::from_mime(&row.media_type).ok_or_else(|| {
        Error::internal(format!(
            "label {} has media type {}",
            row.id, row.media_type
        ))
    })
}

/// Whether `input` is the label's stored frame (to a thousandth of a
/// point, what the forms carry).
pub(crate) fn same_frame(row: &LabelRow, input: &ReturnsCropInput) -> bool {
    let close = |a: f64, b: f64| (a - b).abs() < 0.001;
    i64::from(input.page_index) == i64::from(row.crop_page_index)
        && i64::from(input.rotation) == i64::from(row.crop_rotation)
        && close(input.rect.x, row.crop_x)
        && close(input.rect.y, row.crop_y)
        && close(input.rect.width, row.crop_width)
        && close(input.rect.height, row.crop_height)
}

/// Moves a label's frame (`returns.write`, editor, `If-Match` of the
/// label): checks it, renders it, stores the new picture. The frame it
/// already has changes nothing (same version, no timeline entry).
#[allow(clippy::too_many_arguments)]
pub async fn set_crop(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    now: DateTime<Utc>,
    label_id: Uuid,
    version: i32,
    input: ReturnsCropInput,
) -> Result<ReturnsLabel> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, label_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;
    // The same frame again (Next without moving anything): nothing changes,
    // so a template-placed label stays the template's.
    if same_frame(&row, &input) {
        tx.commit().await?;
        return row.into_label();
    }
    let (_, bytes) = store::read_file(&mut tx, store, row.file_id, MAX_DOCUMENT_BYTES).await?;
    tx.commit().await?;

    let rot = rotation(input.rotation)?;
    let page = row.page(input.page_index)?;
    let crop = Crop::new(input.page_index, input.rect.into(), rot).map_err(render_error)?;
    crop.check_page(page.size()).map_err(render_error)?;
    let doc = Document::new(bytes, media_of(&row)?).map_err(render_error)?;
    let label = renderer
        .render_label(&doc, &crop)
        .await
        .map_err(render_error)?;
    let staged = store.stage_bytes(label.png()).await?;

    let mut tx = db.begin().await?;
    let (row, decision) = authorized(&mut tx, actor, label_id, WRITE, Access::Write).await?;
    store::check_version(version, row.version)?;
    let png = files::create(
        &mut tx,
        store,
        staged,
        NewFile {
            space_id: row.space_id,
            name: Some(RENDERED_NAME),
            owner: Some(CASE),
        },
    )
    .await?;
    let warnings = serde_json::to_value(label.warnings())
        .map_err(|e| Error::internal(format!("label warnings: {e}")))?;
    let rect = crop.rect();
    let updated = sqlx::query_scalar!(
        "UPDATE returns.labels SET crop_page_index = $3, crop_x = $4, crop_y = $5, \
             crop_width = $6, crop_height = $7, crop_rotation = $8, crop_source = 'person', \
             suggestion_reason = NULL, template_id = NULL, rendered_file_id = $9, \
             warnings = $10, black_dots = $11 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL \
         RETURNING version",
        label_id,
        version,
        i32::try_from(crop.page_index()).unwrap_or_default(),
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        i16::try_from(crop.rotation().degrees()).unwrap_or_default(),
        png.id,
        warnings,
        i32::try_from(label.black_dots()).ok(),
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(new_version) = updated else {
        return Err(store::label_changed_or_gone(&mut tx, label_id).await);
    };
    if let Some(old) = row.rendered_file_id {
        sqlx::query!(
            "UPDATE core.files SET deleted_at = now() WHERE id = $1 AND deleted_at IS NULL",
            old
        )
        .execute(&mut *tx)
        .await?;
    }
    store::timeline(
        &mut tx,
        row.space_id,
        row.case_id,
        ReturnsTimelineKind::CropChanged,
        &TimelineDetails::default(),
        now,
    )
    .await?;
    store::audit(
        &mut tx,
        store::case_audit("returns.label.crop_changed", row.space_id, row.case_id)
            .entity(LABEL, label_id)
            .details(json!({
                "case_id": row.case_id,
                "space_id": row.space_id,
                "label_id": label_id,
            }))
            .via(&decision),
    )
    .await?;
    store::emit(
        &mut tx,
        "returns.label.crop_changed",
        row.space_id,
        LABEL,
        label_id,
        json!({ "id": label_id, "case_id": row.case_id, "version": new_version }),
    )
    .await?;
    let label = store::label_row(&mut tx, label_id).await?.into_label()?;
    tx.commit().await?;
    Ok(label)
}

/// A whole page as a PNG whose longest side is `max_px`.
#[derive(Debug, Clone)]
pub struct PagePicture {
    /// The PNG.
    pub png: Bytes,
    /// `"<file sha256>-<page>-<max_px>"`.
    pub etag: String,
}

/// The page's preview (`returns.read`, viewer). `max_px` 64-2048 (422);
/// `None` when `if_none_match` names the current picture.
#[allow(clippy::too_many_arguments)]
pub async fn page_preview(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    label_id: Uuid,
    page_index: u32,
    max_px: Option<u32>,
    if_none_match: Option<&str>,
) -> Result<Option<PagePicture>> {
    let max_px = max_px.unwrap_or(PREVIEW_DEFAULT_PX);
    if !(PREVIEW_MIN_PX..=PREVIEW_MAX_PX).contains(&max_px) {
        return Err(errors::invalid(
            "returns.preview_size",
            "max_px",
            format!("max_px must be {PREVIEW_MIN_PX} to {PREVIEW_MAX_PX}"),
        )
        .param("min", PREVIEW_MIN_PX)
        .param("max", PREVIEW_MAX_PX));
    }
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, label_id, READ, Access::Read).await?;
    row.page(page_index)?;
    let record = files::get(&mut tx, row.file_id).await?;
    let tag = format!("\"{}-{page_index}-{max_px}\"", record.sha256);
    if if_none_match.is_some_and(|v| v.split(',').any(|t| t.trim() == tag)) {
        tx.commit().await?;
        return Ok(None);
    }
    let bytes = store::read_blob(store, &record.hash()?, MAX_DOCUMENT_BYTES).await?;
    tx.commit().await?;
    let doc = Document::new(bytes, media_of(&row)?).map_err(render_error)?;
    let preview = renderer
        .page_preview(&doc, page_index, max_px)
        .await
        .map_err(render_error)?;
    Ok(Some(PagePicture {
        png: preview.png,
        etag: tag,
    }))
}

/// Where Fit puts the frame on a page (`returns.read`, viewer): the label
/// found there at import (`pages[i].suggested`), else asked of the
/// renderer now (pages after the first few, a label a template placed, a
/// label stored before suggestions were kept), else, on a blank page, the
/// whole page. Nothing is stored: the label's version stays as it is.
pub async fn page_suggestion(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    label_id: Uuid,
    page_index: u32,
) -> Result<ReturnsPageSuggestion> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, label_id, READ, Access::Read).await?;
    let page = row.page(page_index)?;
    if let Some(found) = page.suggested {
        tx.commit().await?;
        return Ok(found.api());
    }
    let (_, bytes) = store::read_file(&mut tx, store, row.file_id, MAX_DOCUMENT_BYTES).await?;
    tx.commit().await?;
    let doc = Document::new(bytes, media_of(&row)?).map_err(render_error)?;
    let found = renderer
        .suggest_crop(&doc, page_index)
        .await
        .map_err(render_error)?;
    let suggestion = found.unwrap_or_else(|| Suggestion {
        crop: Crop::fit(page_index, page.size(), upright_for(page.size())),
        reason: SuggestionReason::WholePage,
    });
    Ok(StoredSuggestion::of(&suggestion).api())
}

/// The printable picture of the label's current frame: the stored one, or
/// rendered again (and stored when `store_missing` and the person may
/// write) when it is missing.
pub(crate) async fn rendered_png(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    row: &LabelRow,
    store_missing: bool,
) -> Result<Bytes> {
    if let Some(file_id) = row.rendered_file_id {
        let mut tx = db.begin().await?;
        let found = match store::read_file(&mut tx, store, file_id, MAX_DOCUMENT_BYTES).await {
            Ok((_, png)) => Some(png),
            Err(Error::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        tx.commit().await?;
        if let Some(png) = found {
            return Ok(png);
        }
    }
    let mut tx = db.begin().await?;
    let (_, bytes) = store::read_file(&mut tx, store, row.file_id, MAX_DOCUMENT_BYTES).await?;
    tx.commit().await?;
    let doc = Document::new(bytes, media_of(row)?).map_err(render_error)?;
    let crop = row.crop()?;
    let label = renderer
        .render_label(&doc, &crop)
        .await
        .map_err(render_error)?;
    let png = label.png().clone();
    if store_missing {
        let staged = store.stage_bytes(&png).await?;
        let mut tx = db.begin().await?;
        let writable = authz::require(&mut tx, actor, Some(WRITE), row.space_id, Access::Write)
            .await
            .is_ok();
        if writable {
            let file = files::create(
                &mut tx,
                store,
                staged,
                NewFile {
                    space_id: row.space_id,
                    name: Some(RENDERED_NAME),
                    owner: Some(CASE),
                },
            )
            .await?;
            let warnings = serde_json::to_value(label.warnings())
                .map_err(|e| Error::internal(format!("label warnings: {e}")))?;
            sqlx::query!(
                "UPDATE returns.labels SET rendered_file_id = $3, warnings = $4, black_dots = $5 \
                 WHERE id = $1 AND version = $2 AND deleted_at IS NULL",
                row.id,
                row.version,
                file.id,
                warnings,
                i32::try_from(label.black_dots()).ok(),
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    Ok(png)
}

/// The label exactly as it prints, 812 x 1218 (`returns.read`, viewer).
pub async fn label_preview(
    db: &ScopedDb,
    actor: &Actor,
    store: &FileStore,
    renderer: &dyn Renderer,
    label_id: Uuid,
) -> Result<(Bytes, i32)> {
    let mut tx = db.begin().await?;
    let (row, _) = authorized(&mut tx, actor, label_id, READ, Access::Read).await?;
    tx.commit().await?;
    let png = rendered_png(db, actor, store, renderer, &row, true).await?;
    Ok((png, row.version))
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn label_response(status: StatusCode, label: ReturnsLabel) -> Response {
    let tag = etag(label.version);
    (status, [(header::ETAG, tag)], Json(label)).into_response()
}

fn png_response(png: Bytes, tag: &str, cache: &'static str) -> Result<Response> {
    let tag = HeaderValue::from_str(tag).map_err(|_| Error::internal("a bad ETag"))?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/png")),
            (header::ETAG, tag),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        ],
        png,
    )
        .into_response())
}

/// Import a label file (PDF, PNG or JPEG) as a new case.
#[utoipa::path(post, path = "/cases/import", tag = "returns", operation_id = "returns_case_import",
    security(("bearer" = []), ("session_cookie" = [])),
    params(ImportQuery,
        ("X-File-Name" = Option<String>, Header,
         description = "The file's name, percent-encoded UTF-8"),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The label file: PDF, PNG or JPEG, at most 20 MB"),
    responses(
        (status = 201, description = "A new case with its label", body = ReturnsCaseDetail,
         headers(("ETag" = String, description = "The case version"))),
        (status = 200, description = "This file was imported before: that case (`already_imported`)", body = ReturnsCaseDetail),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor of the space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Larger than 20 MB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a PDF, PNG or JPEG", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty, damaged, protected, or too many pages", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::too_many_arguments)]
pub async fn case_import(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<ImportQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let name = file_name(&headers)?;
    check_write(&db, &actor, query.space_id).await?;
    let bytes = read_body(&headers, body).await?;
    let (upload, media) = LabelUpload::new(bytes, name)?;
    let imported = import_case(
        &db,
        &actor,
        &store,
        renderer.as_ref(),
        state.clock().now(),
        query.space_id,
        query.title,
        upload,
        media,
    )
    .await?;
    let status = if imported.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(detail_response(status, imported.detail))
}

/// Add a label file to a case; it becomes the case's label.
#[utoipa::path(post, path = "/cases/{case_id}/labels", tag = "returns", operation_id = "returns_label_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("case_id" = Uuid, Path, description = "Case id"),
        ("X-File-Name" = Option<String>, Header,
         description = "The file's name, percent-encoded UTF-8"),
        ("Content-Length" = Option<u64>, Header, description = "The size, checked before reading")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "The label file: PDF, PNG or JPEG, at most 20 MB"),
    responses(
        (status = 201, description = "The new label", body = ReturnsLabel,
         headers(("ETag" = String, description = "The label version, for the crop's If-Match"))),
        (status = 200, description = "This file is already a label of the case", body = ReturnsLabel),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such case", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Larger than 20 MB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a PDF, PNG or JPEG", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Empty, damaged, protected, or too many pages", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::too_many_arguments)]
pub async fn label_create(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(case_id): Path<Uuid>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let name = file_name(&headers)?;
    {
        let mut tx = db.begin().await?;
        cases::authorized(&mut tx, &actor, case_id, WRITE, Access::Write).await?;
        tx.commit().await?;
    }
    let bytes = read_body(&headers, body).await?;
    let (upload, media) = LabelUpload::new(bytes, name)?;
    let (label, created) = add_label(
        &db,
        &actor,
        &store,
        renderer.as_ref(),
        state.clock().now(),
        case_id,
        upload,
        media,
    )
    .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(label_response(status, label))
}

/// One label with its pages, frame and warnings.
#[utoipa::path(get, path = "/labels/{label_id}", tag = "returns", operation_id = "returns_label_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("label_id" = Uuid, Path, description = "Label id")),
    responses(
        (status = 200, description = "The label", body = ReturnsLabel,
         headers(("ETag" = String, description = "The label version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn label_get(
    Auth(actor): Auth,
    Db(db): Db,
    Path(label_id): Path<Uuid>,
) -> ApiResult<Response> {
    let label = get_label(&db, &actor, label_id).await?;
    Ok(label_response(StatusCode::OK, label))
}

/// Move the frame that prints.
#[utoipa::path(put, path = "/labels/{label_id}/crop", tag = "returns", operation_id = "returns_label_crop_set",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("label_id" = Uuid, Path, description = "Label id"),
        ("If-Match" = String, Header, description = "The label version")),
    request_body = ReturnsCropInput,
    responses(
        (status = 200, description = "The label with its new frame and warnings", body = ReturnsLabel,
         headers(("ETag" = String, description = "The new label version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "The frame breaks a rule (its message says which)", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::too_many_arguments)]
pub async fn label_crop_set(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(label_id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsCropInput>,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let label = set_crop(
        &db,
        &actor,
        &store,
        renderer.as_ref(),
        state.clock().now(),
        label_id,
        version,
        input,
    )
    .await?;
    Ok(label_response(StatusCode::OK, label))
}

/// Where Fit puts the frame on a page: the label found there (worked out
/// now when the import did not look at this page), or the whole page.
#[utoipa::path(get, path = "/labels/{label_id}/pages/{page_index}/suggestion", tag = "returns",
    operation_id = "returns_label_page_suggestion",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("label_id" = Uuid, Path, description = "Label id"),
        ("page_index" = u32, Path, description = "0-based page")),
    responses(
        (status = 200, description = "The frame Fit snaps to on this page", body = ReturnsPageSuggestion,
         headers(("Cache-Control" = String, description = "private, max-age=86400"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "No such page", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn label_page_suggestion(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path((label_id, page_index)): Path<(Uuid, u32)>,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let suggestion =
        page_suggestion(&db, &actor, &store, renderer.as_ref(), label_id, page_index).await?;
    Ok((
        [(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=86400"),
        )],
        Json(suggestion),
    )
        .into_response())
}

/// A whole page of the label file, for placing the frame.
#[utoipa::path(get, path = "/labels/{label_id}/pages/{page_index}/preview", tag = "returns",
    operation_id = "returns_label_page_preview",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("label_id" = Uuid, Path, description = "Label id"),
        ("page_index" = u32, Path, description = "0-based page"),
        PreviewQuery,
        ("If-None-Match" = Option<String>, Header, description = "A cached picture's ETag")),
    responses(
        (status = 200, description = "The page", content_type = "image/png", body = Vec<u8>,
         headers(("ETag" = String, description = "\"<file sha256>-<page>-<max_px>\""),
                 ("Cache-Control" = String, description = "private, max-age=86400"))),
        (status = 304, description = "Unchanged"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "No such page, or max_px out of range", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::too_many_arguments)]
pub async fn label_page_preview(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path((label_id, page_index)): Path<(Uuid, u32)>,
    Query(query): Query<PreviewQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    let picture = page_preview(
        &db,
        &actor,
        &store,
        renderer.as_ref(),
        label_id,
        page_index,
        query.max_px,
        if_none_match,
    )
    .await?;
    match picture {
        Some(p) => Ok(png_response(p.png, &p.etag, "private, max-age=86400")?),
        None => Ok(StatusCode::NOT_MODIFIED.into_response()),
    }
}

/// The label exactly as it prints: a 1-bit picture of 812 x 1218 dots.
#[utoipa::path(get, path = "/labels/{label_id}/preview", tag = "returns", operation_id = "returns_label_preview",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("label_id" = Uuid, Path, description = "Label id"),
        ("If-None-Match" = Option<String>, Header, description = "A cached picture's ETag")),
    responses(
        (status = 200, description = "What prints", content_type = "image/png", body = Vec<u8>,
         headers(("ETag" = String, description = "The label version"),
                 ("Cache-Control" = String, description = "private, no-cache"))),
        (status = 304, description = "Unchanged"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "Label printing is not set up, or rendering took too long", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn label_preview_get(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(label_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let store = state.services().require::<FileStore>()?;
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    // A cheap check first: the version is the picture's identity.
    {
        let mut tx = db.begin().await?;
        let (row, _) = authorized(&mut tx, &actor, label_id, READ, Access::Read).await?;
        tx.commit().await?;
        let tag = format!("\"{}\"", row.version);
        if row.rendered_file_id.is_some()
            && if_none_match
                .as_deref()
                .is_some_and(|v| v.split(',').any(|t| t.trim() == tag))
        {
            return Ok(StatusCode::NOT_MODIFIED.into_response());
        }
    }
    let (png, _) = label_preview(&db, &actor, &store, renderer.as_ref(), label_id).await?;
    // Storing a missing picture moves the version: tag what is stored now.
    let mut tx = db.begin().await?;
    let version = store::label_row(&mut tx, label_id).await?.version;
    tx.commit().await?;
    Ok(png_response(
        png,
        &format!("\"{version}\""),
        "private, no-cache",
    )?)
}
