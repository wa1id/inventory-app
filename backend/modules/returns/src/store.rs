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
use thuis_render::template::Signature;
use thuis_render::{Crop, Fields, Rect, Warning};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::model::{
    ReturnsCarrier, ReturnsCase, ReturnsCrop, ReturnsCropSource, ReturnsFields, ReturnsLabel,
    ReturnsPage, ReturnsPageSuggestion, ReturnsPerson, ReturnsPrint, ReturnsPrintStatus,
    ReturnsShopRef, ReturnsStatus, ReturnsSuggestionReason, ReturnsTimelineKind, ReturnsWarning,
    TimelineDetails, rotation,
};
use crate::rules;

/// The entity kind of a case (events, audit, links).
pub const CASE: &str = "returns.case";
/// The entity kind of a label.
pub const LABEL: &str = "returns.label";
/// The entity kind of a print.
pub const PRINT: &str = "returns.print";
/// The entity kind of a template.
pub const TEMPLATE: &str = "returns.template";
/// The entity kind of a shop.
pub const SHOP: &str = "returns.shop";
/// The link relation of a drop-off receipt.
pub const RECEIPT: &str = "receipt";

/// A case row with its shop, receipt and latest print.
#[derive(Debug, Clone)]
pub(crate) struct CaseRow {
    pub id: Uuid,
    pub space_id: Uuid,
    pub owner_id: Uuid,
    pub owner_name: String,
    pub title: String,
    pub shop_id: Option<Uuid>,
    pub shop_name: Option<String>,
    pub shop_refund_days: Option<i32>,
    pub shop_drop_off_days: Option<i32>,
    pub order_ref: Option<String>,
    pub tracking_number: Option<String>,
    pub carrier: Option<String>,
    pub status: String,
    pub requested_on: NaiveDate,
    pub drop_off_by: Option<NaiveDate>,
    pub drop_off_by_set: bool,
    pub printed_at: Option<DateTime<Utc>>,
    pub dropped_off_on: Option<NaiveDate>,
    pub refund_days: Option<i32>,
    pub refund_due_on: Option<NaiveDate>,
    pub expected_amount_cents: Option<i64>,
    pub refunded_amount_cents: i64,
    pub currency: String,
    pub refunded_on: Option<NaiveDate>,
    pub disputed_on: Option<NaiveDate>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub label_id: Option<Uuid>,
    pub notes: Option<String>,
    pub receipt_file_id: Option<Uuid>,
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
    /// The stored status.
    pub fn status(&self) -> Result<ReturnsStatus> {
        ReturnsStatus::parse(&self.status)
    }

    /// Refund days that apply.
    pub fn effective_refund_days(&self) -> i32 {
        rules::effective_refund_days(self.refund_days, self.shop_refund_days)
    }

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
    /// overdue computed for `today` and the actions they may take.
    pub fn into_case(self, today: NaiveDate, actor: &Actor) -> Result<ReturnsCase> {
        let rights = self.rights(actor);
        let status = self.status()?;
        let days_overdue = rules::days_overdue(status, self.refund_due_on, today);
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
        let dropped_off = self.dropped_off_on.is_some();
        Ok(ReturnsCase {
            id: self.id,
            space_id: self.space_id,
            owner_id: self.owner_id,
            owner: ReturnsPerson {
                id: self.owner_id,
                display_name: self.owner_name.clone(),
            },
            actions: rules::actions(status, dropped_off, self.label_id.is_some(), rights),
            needs_drop_off: rules::needs_drop_off(status, dropped_off),
            refund_days: self.effective_refund_days(),
            shop: match (self.shop_id, self.shop_name) {
                (Some(id), Some(name)) => Some(ReturnsShopRef { id, name }),
                _ => None,
            },
            title: self.title,
            order_ref: self.order_ref,
            tracking_number: self.tracking_number,
            carrier: self.carrier.as_deref().and_then(ReturnsCarrier::parse),
            status,
            overdue: days_overdue.is_some(),
            days_overdue,
            requested_on: self.requested_on,
            drop_off_by: self.drop_off_by,
            drop_off_by_set: self.drop_off_by_set,
            printed_at: self.printed_at,
            dropped_off_on: self.dropped_off_on,
            refund_days_override: self.refund_days,
            refund_due_on: self.refund_due_on,
            expected_amount_cents: self.expected_amount_cents,
            refunded_amount_cents: self.refunded_amount_cents,
            waiting_amount_cents: rules::waiting_cents(
                status,
                self.expected_amount_cents,
                self.refunded_amount_cents,
            ),
            currency: self.currency,
            refunded_on: self.refunded_on,
            disputed_on: self.disputed_on,
            cancelled_at: self.cancelled_at,
            label_id: self.label_id,
            receipt_file_id: self.receipt_file_id,
            notes: self.notes,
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
        SELECT c.id, c.space_id, c.owner_id, coalesce(o.display_name, '') AS "owner_name!",
               c.title, c.shop_id,
               s.name AS "shop_name?", s.refund_days AS "shop_refund_days?",
               s.drop_off_days AS "shop_drop_off_days?",
               c.order_ref, c.tracking_number, c.carrier, c.status, c.requested_on,
               c.drop_off_by, c.drop_off_by_set, c.printed_at, c.dropped_off_on, c.refund_days, c.refund_due_on,
               c.expected_amount_cents, c.refunded_amount_cents, c.currency, c.refunded_on,
               c.disputed_on, c.cancelled_at, c.label_id, c.notes,
               r.file_id AS "receipt_file_id?",
               p.id AS "print_id?", p.label_id AS "print_label_id?",
               p.print_job_id AS "print_job_id?", p.status AS "print_status?",
               p.copies AS "print_copies?", p.created_by AS "print_created_by?",
               p.created_at AS "print_created_at?", p.updated_at AS "print_updated_at?",
               (p.label_id = c.label_id AND NOT EXISTS (
                    SELECT 1 FROM returns.timeline t
                    WHERE t.space_id = c.space_id AND t.case_id = c.id
                      AND t.kind = 'crop_changed' AND t.occurred_at > p.created_at
               )) AS "print_current?",
               c.created_by, c.created_at, c.updated_at, c.deleted_at, c.version,
               core.can_access(c.space_id, true) AS "can_write!"
        FROM returns.cases c
        LEFT JOIN core.users o ON o.id = c.owner_id
        LEFT JOIN returns.shops s ON s.space_id = c.space_id AND s.id = c.shop_id
        LEFT JOIN LATERAL (
            -- The receipt: the newest live receipt link to a live file that
            -- belongs to returns. Only returns' own code makes those (the
            -- links API refuses files of a module), so a link made through
            -- POST /api/v1/links to a plain upload never shows as one.
            SELECT l.to_id AS file_id
            FROM core.entity_links l
            JOIN core.files f ON f.space_id = l.space_id AND f.id = l.to_id AND f.deleted_at IS NULL
                             AND f.owner_kind = 'returns.case'
            WHERE l.space_id = c.space_id AND l.from_kind = 'returns.case' AND l.from_id = c.id
              AND l.to_kind = 'core.file' AND l.relation = 'receipt' AND l.deleted_at IS NULL
            ORDER BY l.created_at DESC, l.id DESC
            LIMIT 1
        ) r ON true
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

/// Whether `file_id` is, or was, this case's receipt (a live or removed
/// receipt link from it).
pub(crate) async fn was_receipt_of(
    tx: &mut ScopedTx,
    space_id: Uuid,
    case_id: Uuid,
    file_id: Uuid,
) -> Result<bool> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM core.entity_links
                WHERE space_id = $1 AND from_kind = 'returns.case' AND from_id = $2
                  AND to_kind = 'core.file' AND to_id = $3 AND relation = 'receipt'
           ) AS "found!""#,
        space_id,
        case_id,
        file_id,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// Whether a label (of any case, deleted or not) uses `file_id` as its file
/// or its rendered picture: such a file is never a receipt.
pub(crate) async fn label_uses(tx: &mut ScopedTx, space_id: Uuid, file_id: Uuid) -> Result<bool> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM returns.labels
                WHERE space_id = $1 AND (file_id = $2 OR rendered_file_id = $2)
           ) AS "found!""#,
        space_id,
        file_id,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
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
    pub fields: serde_json::Value,
    pub rendered_file_id: Option<Uuid>,
    pub warnings: serde_json::Value,
    pub shop_has_position: bool,
    pub at_shop_position: bool,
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
        let fields: Fields = serde_json::from_value(self.fields.clone()).unwrap_or_default();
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
            fields: ReturnsFields::from(fields),
            template_id: self.template_id,
            shop_has_position: self.shop_has_position,
            at_shop_position: self.at_shop_position,
            rendered: self.rendered_file_id.is_some(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        })
    }
}

/// One live label, or 404.
pub(crate) async fn label_row(tx: &mut ScopedTx, id: Uuid) -> Result<LabelRow> {
    sqlx::query_as!(
        LabelRow,
        r#"
        SELECT l.id, l.case_id, l.space_id, l.file_id,
               f.original_name AS "file_name?", l.media_type, l.pages, l.crop_page_index, l.crop_x, l.crop_y,
               l.crop_width, l.crop_height, l.crop_rotation, l.crop_source, l.suggestion_reason,
               l.template_id, l.fields, rf.id AS "rendered_file_id?", l.warnings,
               EXISTS (
                   SELECT 1 FROM returns.templates t
                   WHERE t.space_id = l.space_id AND t.shop_id = c.shop_id
                     AND t.deleted_at IS NULL
                     AND abs((t.signature->>'width_pt')::float8
                             - (l.pages -> l.crop_page_index -> 'signature' ->> 'width_pt')::float8) <= 0.5
                     AND abs((t.signature->>'height_pt')::float8
                             - (l.pages -> l.crop_page_index -> 'signature' ->> 'height_pt')::float8) <= 0.5
               ) AS "shop_has_position!",
               (l.crop_source = 'template' AND EXISTS (
                   SELECT 1 FROM returns.templates t
                   WHERE t.space_id = l.space_id AND t.id = l.template_id
                     AND t.shop_id = c.shop_id AND t.deleted_at IS NULL
               )) AS "at_shop_position!",
               l.created_at, l.updated_at, l.version
        FROM returns.labels l
        JOIN returns.cases c ON c.space_id = l.space_id AND c.id = l.case_id
                            AND c.deleted_at IS NULL
        LEFT JOIN core.files f ON f.space_id = l.space_id AND f.id = l.file_id
        LEFT JOIN core.files rf ON rf.space_id = l.space_id AND rf.id = l.rendered_file_id
                               AND rf.deleted_at IS NULL
        WHERE l.id = $1 AND l.deleted_at IS NULL
        "#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("label"))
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

/// Appends to a case's timeline.
pub(crate) async fn timeline(
    tx: &mut ScopedTx,
    space_id: Uuid,
    case_id: Uuid,
    kind: ReturnsTimelineKind,
    details: &TimelineDetails,
    at: DateTime<Utc>,
) -> Result<()> {
    let details = serde_json::to_value(details)
        .map_err(|e| Error::internal(format!("timeline details: {e}")))?;
    sqlx::query!(
        "INSERT INTO returns.timeline (space_id, case_id, kind, details, occurred_at) \
         VALUES ($1, $2, $3, $4, $5)",
        space_id,
        case_id,
        kind.as_str(),
        details,
        at,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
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

/// `returns.case.<what>` with `{id, version, status}`.
pub(crate) async fn emit_case(
    tx: &mut ScopedTx,
    what: &str,
    space_id: Uuid,
    id: Uuid,
    version: i32,
    status: ReturnsStatus,
) -> Result<()> {
    emit(
        tx,
        &format!("returns.case.{what}"),
        space_id,
        CASE,
        id,
        json!({ "id": id, "version": version, "status": status }),
    )
    .await
}

/// Records an action of the person `tx` acts for (no `RETURNING`: members
/// cannot read the audit log back).
pub(crate) async fn audit(tx: &mut ScopedTx, entry: AuditEntry) -> Result<()> {
    audit::record(tx, entry).await
}

/// A shop as the case code needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShopHead {
    pub id: Uuid,
    pub name: String,
    pub refund_days: Option<i32>,
    pub drop_off_days: Option<i32>,
}

/// Checks a shop name: trimmed, 1-80 characters.
pub(crate) fn shop_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    let normalized = rules::normalize_shop_name(name);
    if name.chars().count() > 80 || normalized.is_empty() {
        return Err(crate::errors::invalid(
            "returns.shop_name_invalid",
            "shop_name",
            "a shop name must be 1 to 80 characters",
        )
        .param("max", 80));
    }
    Ok(name.to_owned())
}

/// The live shop of this name in the space (case and accents ignored), made
/// when there is none (with its audit row and event).
pub(crate) async fn find_or_create_shop(
    tx: &mut ScopedTx,
    space_id: Uuid,
    raw_name: &str,
    via_admin: bool,
) -> Result<ShopHead> {
    let name = shop_name(raw_name)?;
    let normalized = rules::normalize_shop_name(&name);
    if let Some(found) = shop_by_name(tx, space_id, &normalized).await? {
        return Ok(found);
    }
    let inserted = sqlx::query_as!(
        ShopHead,
        "INSERT INTO returns.shops (space_id, name, normalized_name) VALUES ($1, $2, $3) \
         ON CONFLICT (space_id, normalized_name) WHERE deleted_at IS NULL DO NOTHING \
         RETURNING id, name, refund_days, drop_off_days",
        space_id,
        name,
        normalized,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(shop) = inserted else {
        return shop_by_name(tx, space_id, &normalized)
            .await?
            .ok_or_else(crate::errors::shop_changed);
    };
    audit(
        tx,
        AuditEntry::new("returns.shop.created")
            .entity(SHOP, shop.id)
            .space(space_id)
            .details(json!({ "shop_id": shop.id, "space_id": space_id }))
            .via_admin(via_admin),
    )
    .await?;
    emit(
        tx,
        "returns.shop.created",
        space_id,
        SHOP,
        shop.id,
        json!({ "id": shop.id, "version": 1 }),
    )
    .await?;
    Ok(shop)
}

async fn shop_by_name(
    tx: &mut ScopedTx,
    space_id: Uuid,
    normalized: &str,
) -> Result<Option<ShopHead>> {
    Ok(sqlx::query_as!(
        ShopHead,
        "SELECT id, name, refund_days, drop_off_days FROM returns.shops \
         WHERE space_id = $1 AND normalized_name = $2 AND deleted_at IS NULL",
        space_id,
        normalized,
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// A shop by id (deleted ones too: cases keep their link).
pub(crate) async fn shop_by_id(tx: &mut ScopedTx, id: Uuid) -> Result<Option<ShopHead>> {
    Ok(sqlx::query_as!(
        ShopHead,
        "SELECT id, name, refund_days, drop_off_days FROM returns.shops WHERE id = $1",
        id,
    )
    .fetch_optional(&mut **tx)
    .await?)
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

/// Whether `actor` may be named as the person handling cases in the shared
/// space `space_id`: yourself when you hold `returns.read`; anyone else only
/// when the household admin asks (members cannot see each other's
/// memberships), and then an active person with an unexpired membership who
/// holds `returns.read` or is an admin.
pub(crate) async fn check_owner(
    tx: &mut ScopedTx,
    actor: &Actor,
    space_id: Uuid,
    owner_id: Uuid,
) -> Result<()> {
    if owner_id == actor.user_id() {
        return if actor.has_permission("returns.read") {
            Ok(())
        } else {
            Err(crate::errors::invalid(
                "returns.owner_invalid",
                "owner_id",
                "owner_id must be someone who can see returns in this space",
            ))
        };
    }
    if !actor.is_admin() {
        return Err(crate::errors::invalid(
            "returns.owner_admin_only",
            "owner_id",
            "only the household admin can hand a return to someone else",
        ));
    }
    let ok = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT 1
            FROM core.space_members m
            JOIN core.users u ON u.id = m.user_id
            WHERE m.space_id = $1 AND m.user_id = $2
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND u.status = 'active' AND u.kind = 'person'
              AND (u.is_admin OR 'returns.read' = ANY (core.effective_permissions(u.id)))
        ) AS "ok!"
        "#,
        space_id,
        owner_id,
    )
    .fetch_one(&mut **tx)
    .await?;
    if ok {
        Ok(())
    } else {
        Err(crate::errors::invalid(
            "returns.owner_invalid",
            "owner_id",
            "owner_id must be a member of this space who can see returns",
        ))
    }
}

/// A space's kind and, for a personal space, its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpaceHead {
    pub personal: bool,
    pub owner_id: Option<Uuid>,
}

/// The space as the acting person sees it, or 404.
pub(crate) async fn space_head(tx: &mut ScopedTx, space_id: Uuid) -> Result<SpaceHead> {
    let row = sqlx::query!(
        "SELECT kind, owner_id FROM core.spaces WHERE id = $1 AND deleted_at IS NULL",
        space_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("space"))?;
    Ok(SpaceHead {
        personal: row.kind == "personal",
        owner_id: row.owner_id,
    })
}
