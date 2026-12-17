//! Reading and writing the module's rows, always inside the caller's
//! `ScopedTx`, so row-level security applies to every statement.

use bytes::Bytes;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thuis_kernel::audit::{self, AuditEntry};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::events::{self, NewEvent};
use thuis_kernel::files::{self, ContentHash, FileRecord, FileStore};
use thuis_kernel::{Actor, Error, Result, printing};
use thuis_render::limits::FRAME_WIDTH_PT;
use thuis_render::template::{self, Signature};
use thuis_render::{Crop, Rect, Warning};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::model::{
    ReturnsCase, ReturnsCrop, ReturnsCropSource, ReturnsLabel, ReturnsPage, ReturnsPageSuggestion,
    ReturnsPrint, ReturnsPrintStatus, ReturnsSuggestionReason, ReturnsWarning, rotation,
};
use crate::{labels, rules};

/// The entity kind of a case (events, audit, links).
pub const CASE: &str = "returns.case";
/// The entity kind of a label.
pub const LABEL: &str = "returns.label";
/// The entity kind of a print.
pub const PRINT: &str = "returns.print";
/// The entity kind of a template.
pub const TEMPLATE: &str = "returns.template";

/// A case row with its latest print.
#[derive(Debug, Clone)]
pub(crate) struct CaseRow {
    pub id: Uuid,
    pub space_id: Uuid,
    pub title: String,
    pub notes: Option<String>,
    pub expected_amount_cents: Option<i64>,
    pub currency: String,
    pub refund_received_on: Option<NaiveDate>,
    pub printed_at: Option<DateTime<Utc>>,
    pub label_id: Option<Uuid>,
    pub print_id: Option<Uuid>,
    pub print_label_id: Option<Uuid>,
    pub print_job_id: Option<Uuid>,
    pub print_status: Option<String>,
    pub print_copies: Option<i16>,
    pub print_created_by: Option<Uuid>,
    pub print_created_at: Option<DateTime<Utc>>,
    pub print_updated_at: Option<DateTime<Utc>>,
    pub print_current: Option<bool>,
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub version: i32,
    /// The person reading it may write in the case's space (an editor or
    /// owner there, or the admin: `core.can_access(space, true)`).
    pub can_write: bool,
}

impl CaseRow {
    /// What `actor`, the person this row was read for, may do with the
    /// case: the same checks `authz::require` makes for each action.
    pub fn rights(&self, actor: &Actor) -> rules::Rights {
        rules::Rights {
            write: self.can_write && actor.has_permission(crate::WRITE),
            print: self.can_write
                && actor.has_permission(crate::PRINT_PERMISSION)
                && actor.has_permission(printing::PRINT),
        }
    }

    /// The API view for `actor` (the person this row was read for), with
    /// the actions they may take.
    pub fn into_case(self, actor: &Actor) -> Result<ReturnsCase> {
        let rights = self.rights(actor);
        let last_print = match (
            self.print_id,
            self.print_label_id,
            self.print_status.as_deref(),
            self.print_copies,
            self.print_created_by,
            self.print_created_at,
            self.print_updated_at,
        ) {
            (
                Some(id),
                Some(label_id),
                Some(status),
                Some(copies),
                Some(created_by),
                Some(created_at),
                Some(updated_at),
            ) => Some(ReturnsPrint {
                id,
                case_id: self.id,
                label_id,
                print_job_id: self.print_job_id,
                status: ReturnsPrintStatus::parse(status)?,
                copies,
                created_by,
                created_at,
                updated_at,
            }),
            _ => None,
        };
        Ok(ReturnsCase {
            id: self.id,
            space_id: self.space_id,
            title: self.title,
            notes: self.notes,
            expected_amount_cents: self.expected_amount_cents,
            currency: self.currency,
            refund_received_on: self.refund_received_on,
            printed_at: self.printed_at,
            actions: rules::actions(rights, self.label_id.is_some()),
            label_id: self.label_id,
            last_print_current: last_print.is_some() && self.print_current == Some(true),
            last_print,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
            deleted_at: self.deleted_at,
            version: self.version,
        })
    }
}

/// Live cases by id, in the order of `ids` (invisible ones are left out).
pub(crate) async fn case_rows(tx: &mut ScopedTx, ids: &[Uuid]) -> Result<Vec<CaseRow>> {
    let rows = sqlx::query_as!(
        CaseRow,
        r#"
        SELECT c.id, c.space_id, c.title, c.notes, c.expected_amount_cents, c.currency,
               c.refund_received_on, c.printed_at, c.label_id,
               p.id AS "print_id?", p.label_id AS "print_label_id?",
               p.print_job_id AS "print_job_id?", p.status AS "print_status?",
               p.copies AS "print_copies?", p.created_by AS "print_created_by?",
               p.created_at AS "print_created_at?", p.updated_at AS "print_updated_at?",
               -- Of the label and frame the case has now: the frame has not
               -- moved since the print was asked for.
               (p.label_id = c.label_id AND EXISTS (
                    SELECT 1 FROM returns.labels l
                    WHERE l.space_id = c.space_id AND l.id = p.label_id
                      AND (l.framed_at IS NULL OR l.framed_at <= p.created_at)
               )) AS "print_current?",
               c.created_by, c.created_at, c.updated_at, c.deleted_at, c.version,
               core.can_access(c.space_id, true) AS "can_write!"
        FROM returns.cases c
        LEFT JOIN LATERAL (
            SELECT pr.id, pr.label_id, pr.print_job_id, pr.status, pr.copies, pr.created_by,
                   pr.created_at, pr.updated_at
            FROM returns.prints pr
            WHERE pr.space_id = c.space_id AND pr.case_id = c.id
            ORDER BY pr.created_at DESC, pr.id DESC
            LIMIT 1
        ) p ON true
        WHERE c.id = ANY($1) AND c.deleted_at IS NULL
        ORDER BY array_position($1, c.id)
        "#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows)
}

/// One live case, or 404.
pub(crate) async fn case_row(tx: &mut ScopedTx, id: Uuid) -> Result<CaseRow> {
    case_rows(tx, &[id])
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("return"))
}

/// After an update matched nothing: 412 when the case is still there (with
/// another version), 404 when it is gone.
pub(crate) async fn case_changed_or_gone(tx: &mut ScopedTx, id: Uuid) -> Error {
    let found = sqlx::query_scalar!(
        "SELECT version FROM returns.cases WHERE id = $1 AND deleted_at IS NULL",
        id
    )
    .fetch_optional(&mut **tx)
    .await;
    match found {
        Ok(Some(_)) => changed(),
        Ok(None) => Error::not_found("return"),
        Err(e) => e.into(),
    }
}

/// The 412 every versioned write uses.
pub(crate) fn changed() -> Error {
    Error::PreconditionFailed("Someone else changed this first. Reload it and try again.".into())
}

/// 412 unless `expected` is the row's version.
pub(crate) fn check_version(expected: i32, actual: i32) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(changed())
    }
}

/// Where the label was found on a page at import (`pages[i].suggested`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredSuggestion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub rotation: u16,
    pub reason: ReturnsSuggestionReason,
}

impl StoredSuggestion {
    /// From the renderer's suggestion.
    pub fn of(suggestion: &thuis_render::Suggestion) -> Self {
        let rect = suggestion.crop.rect();
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            rotation: suggestion.crop.rotation().degrees(),
            reason: suggestion.reason.into(),
        }
    }

    /// The API view.
    pub fn api(self) -> ReturnsPageSuggestion {
        ReturnsPageSuggestion {
            rect: Rect::new(self.x, self.y, self.width, self.height).into(),
            rotation: self.rotation,
            reason: self.reason,
        }
    }
}

/// One page as stored in `returns.labels.pages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredPage {
    pub index: u32,
    pub width: f64,
    pub height: f64,
    pub has_text: bool,
    pub source_width_px: Option<u32>,
    pub source_height_px: Option<u32>,
    pub signature: Signature,
    /// Labels imported before 4001 have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<StoredSuggestion>,
}

impl StoredPage {
    /// The page's size in crop space.
    pub fn size(&self) -> thuis_render::Size {
        thuis_render::Size::new(self.width, self.height)
    }
}

/// A label row with its file.
#[derive(Debug, Clone)]
pub(crate) struct LabelRow {
    pub id: Uuid,
    pub case_id: Uuid,
    pub space_id: Uuid,
    pub file_id: Uuid,
    pub file_name: Option<String>,
    pub media_type: String,
    pub pages: serde_json::Value,
    pub crop_page_index: i32,
    pub crop_x: f64,
    pub crop_y: f64,
    pub crop_width: f64,
    pub crop_height: f64,
    pub crop_rotation: i16,
    pub crop_source: String,
    pub suggestion_reason: Option<String>,
    pub template_id: Option<Uuid>,
    pub rendered_file_id: Option<Uuid>,
    pub warnings: serde_json::Value,
    /// A live saved position of the space matches the page the frame is
    /// on (always when `at_saved_position`).
    pub has_saved_position: bool,
    /// A saved position placed the frame, it is still saved, and nobody has
    /// moved the frame since.
    pub at_saved_position: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
}

impl LabelRow {
    /// Its pages.
    pub fn pages(&self) -> Result<Vec<StoredPage>> {
        serde_json::from_value(self.pages.clone())
            .map_err(|e| Error::internal(format!("label {} has unreadable pages: {e}", self.id)))
    }

    /// One page, or 422.
    pub fn page(&self, index: u32) -> Result<StoredPage> {
        self.pages()?
            .into_iter()
            .find(|p| p.index == index)
            .ok_or_else(crate::errors::no_such_page)
    }

    /// The stored frame.
    pub fn crop(&self) -> Result<Crop> {
        let page_index = u32::try_from(self.crop_page_index)
            .map_err(|_| Error::internal("a label has a negative page index"))?;
        let degrees = u16::try_from(self.crop_rotation)
            .map_err(|_| Error::internal("a label has a negative rotation"))?;
        Crop::new(
            page_index,
            Rect::new(self.crop_x, self.crop_y, self.crop_width, self.crop_height),
            rotation(degrees)?,
        )
        .map_err(|e| Error::internal(format!("label {} has a bad crop: {e}", self.id)))
    }

    /// The API view.
    pub fn into_label(self) -> Result<ReturnsLabel> {
        let pages = self
            .pages()?
            .into_iter()
            .map(|p| ReturnsPage {
                index: p.index,
                width: p.width,
                height: p.height,
                has_text: p.has_text,
                source_width_px: p.source_width_px,
                source_height_px: p.source_height_px,
                suggested: p.suggested.map(StoredSuggestion::api),
            })
            .collect();
        let warnings: Vec<Warning> = serde_json::from_value(self.warnings.clone())
            .map_err(|e| Error::internal(format!("label {} has bad warnings: {e}", self.id)))?;
        let short = self.crop_width.min(self.crop_height);
        Ok(ReturnsLabel {
            id: self.id,
            case_id: self.case_id,
            space_id: self.space_id,
            file_id: self.file_id,
            file_name: self.file_name.unwrap_or_else(|| "label".to_owned()),
            media_type: self.media_type,
            pages,
            crop: ReturnsCrop {
                page_index: u32::try_from(self.crop_page_index).unwrap_or_default(),
                rect: Rect::new(self.crop_x, self.crop_y, self.crop_width, self.crop_height).into(),
                rotation: u16::try_from(self.crop_rotation).unwrap_or_default(),
                scale_percent: if short > 0.0 {
                    FRAME_WIDTH_PT / short * 100.0
                } else {
                    0.0
                },
                source: ReturnsCropSource::parse(&self.crop_source)?,
                suggestion_reason: self
                    .suggestion_reason
                    .as_deref()
                    .and_then(ReturnsSuggestionReason::parse),
            },
            warnings: warnings.into_iter().map(ReturnsWarning::from).collect(),
            template_id: self.template_id,
            has_saved_position: self.has_saved_position,
            at_saved_position: self.at_saved_position,
            rendered: self.rendered_file_id.is_some(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        })
    }
}

/// One live label, or 404.
pub(crate) async fn label_row(tx: &mut ScopedTx, id: Uuid) -> Result<LabelRow> {
    let r = sqlx::query!(
        r#"
        SELECT l.id, l.case_id, l.space_id, l.file_id,
               f.original_name AS "file_name?", l.media_type, l.pages, l.crop_page_index, l.crop_x, l.crop_y,
               l.crop_width, l.crop_height, l.crop_rotation, l.crop_source, l.suggestion_reason,
               l.template_id, rf.id AS "rendered_file_id?", l.warnings,
               (t.id IS NOT NULL AND t.deleted_at IS NULL) AS "template_live!",
               l.created_at, l.updated_at, l.version
        FROM returns.labels l
        JOIN returns.cases c ON c.space_id = l.space_id AND c.id = l.case_id
                            AND c.deleted_at IS NULL
        LEFT JOIN core.files f ON f.space_id = l.space_id AND f.id = l.file_id
        LEFT JOIN core.files rf ON rf.space_id = l.space_id AND rf.id = l.rendered_file_id
                               AND rf.deleted_at IS NULL
        LEFT JOIN returns.templates t ON t.space_id = l.space_id AND t.id = l.template_id
        WHERE l.id = $1 AND l.deleted_at IS NULL
        "#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("label"))?;
    let at_saved_position = r.crop_source == ReturnsCropSource::Template.as_str()
        && r.template_id.is_some()
        && r.template_live;
    let mut row = LabelRow {
        id: r.id,
        case_id: r.case_id,
        space_id: r.space_id,
        file_id: r.file_id,
        file_name: r.file_name,
        media_type: r.media_type,
        pages: r.pages,
        crop_page_index: r.crop_page_index,
        crop_x: r.crop_x,
        crop_y: r.crop_y,
        crop_width: r.crop_width,
        crop_height: r.crop_height,
        crop_rotation: r.crop_rotation,
        crop_source: r.crop_source,
        suggestion_reason: r.suggestion_reason,
        template_id: r.template_id,
        rendered_file_id: r.rendered_file_id,
        warnings: r.warnings,
        has_saved_position: at_saved_position,
        at_saved_position,
        created_at: r.created_at,
        updated_at: r.updated_at,
        version: r.version,
    };
    if !at_saved_position {
        row.has_saved_position = has_saved_position(tx, &row).await?;
    }
    Ok(row)
}

/// Whether a live saved position of the label's space matches the page its
/// frame is on, as the import matches them ([`labels::candidates`],
/// [`template::best_match`]).
async fn has_saved_position(tx: &mut ScopedTx, row: &LabelRow) -> Result<bool> {
    let Ok(index) = u32::try_from(row.crop_page_index) else {
        return Ok(false);
    };
    let Some(page) = row.pages()?.into_iter().find(|p| p.index == index) else {
        return Ok(false);
    };
    let candidates = labels::candidates(tx, row.space_id).await?;
    Ok(template::best_match(
        &page.signature,
        candidates.iter().map(|c| (c.id, &c.signature)),
    )
    .is_some())
}

/// After a label update matched nothing: 412 or 404.
pub(crate) async fn label_changed_or_gone(tx: &mut ScopedTx, id: Uuid) -> Error {
    let found = sqlx::query_scalar!(
        "SELECT version FROM returns.labels WHERE id = $1 AND deleted_at IS NULL",
        id
    )
    .fetch_optional(&mut **tx)
    .await;
    match found {
        Ok(Some(_)) => changed(),
        Ok(None) => Error::not_found("label"),
        Err(e) => e.into(),
    }
}

/// Writes an outbox event about one of the module's rows.
pub(crate) async fn emit(
    tx: &mut ScopedTx,
    event_type: &str,
    space_id: Uuid,
    entity: &str,
    id: Uuid,
    payload: serde_json::Value,
) -> Result<()> {
    events::emit(
        tx,
        &NewEvent::new(event_type)
            .in_space(space_id)
            .about(entity, id)
            .payload(payload),
    )
    .await?;
    Ok(())
}

/// `returns.case.<what>` with `{id, version}`.
pub(crate) async fn emit_case(
    tx: &mut ScopedTx,
    what: &str,
    space_id: Uuid,
    id: Uuid,
    version: i32,
) -> Result<()> {
    emit(
        tx,
        &format!("returns.case.{what}"),
        space_id,
        CASE,
        id,
        json!({ "id": id, "version": version }),
    )
    .await
}

/// Records an action of the person `tx` acts for (no `RETURNING`: members
/// cannot read the audit log back).
pub(crate) async fn audit(tx: &mut ScopedTx, entry: AuditEntry) -> Result<()> {
    audit::record(tx, entry).await
}

/// A stored file's record and bytes (at most `limit` bytes).
pub(crate) async fn read_file(
    tx: &mut ScopedTx,
    store: &FileStore,
    file_id: Uuid,
    limit: usize,
) -> Result<(FileRecord, Bytes)> {
    let record = files::get(tx, file_id).await?;
    let bytes = read_blob(store, &record.hash()?, limit).await?;
    Ok((record, bytes))
}

/// A blob's bytes, at most `limit`.
pub(crate) async fn read_blob(
    store: &FileStore,
    hash: &ContentHash,
    limit: usize,
) -> Result<Bytes> {
    let file = store.open(hash).await?;
    let mut out = Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    file.take(cap)
        .read_to_end(&mut out)
        .await
        .map_err(|e| Error::internal(format!("reading a stored file: {e}")))?;
    if out.len() > limit {
        return Err(crate::errors::too_large());
    }
    Ok(Bytes::from(out))
}

/// The audit entry of an action on a case, with its ids.
pub(crate) fn case_audit(action: &str, space_id: Uuid, case_id: Uuid) -> AuditEntry {
    AuditEntry::new(action)
        .entity(CASE, case_id)
        .space(space_id)
        .details(json!({ "case_id": case_id, "space_id": space_id }))
}
