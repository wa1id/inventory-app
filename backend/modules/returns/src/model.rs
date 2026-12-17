//! The API's types: every request and response body, nested object and
//! enum is a named schema starting with `Returns` (returns.md, "Schemas").

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::Error;
use thuis_kernel::printing::{JobStatus, PrinterStatus};
use thuis_kernel::scope::SpaceScope;
use thuis_render::{Rotation, SuggestionReason, Warning};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Something the person asking may do with a case now
/// (`ReturnsCase.actions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsAction {
    /// Change the note, the refund amount and the refund-received mark;
    /// add a label, move the frame, save a position; delete and restore.
    Edit,
    /// `POST .../print` (the case has a label).
    Print,
}

/// One return: a label to print, an optional note, an optional refund
/// amount and a "refund received" mark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCase {
    /// Case id.
    pub id: Uuid,
    /// The space it lives in (a personal space or a shared one like Home).
    pub space_id: Uuid,
    /// The name the import gave (the shop on the label, else the file's
    /// name, else "Return"). Read-only. The lists name a return by the first
    /// line of `notes` that is not blank, else by this.
    pub title: String,
    /// The person's note, at most 2000 characters.
    pub notes: Option<String>,
    /// The refund the person expects, in cents of `currency`.
    pub expected_amount_cents: Option<i64>,
    /// ISO 4217, upper case. Read-only.
    pub currency: String,
    /// The day (Europe/Brussels) the person marked the refund as received;
    /// `null` while it is still to come.
    pub refund_received_on: Option<NaiveDate>,
    /// When a print of its label first came out.
    pub printed_at: Option<DateTime<Utc>>,
    /// The current label.
    pub label_id: Option<Uuid>,
    /// The latest print request.
    pub last_print: Option<ReturnsPrint>,
    /// `last_print` was of the label and frame this return has now: a new
    /// Print within ten minutes of it asks first ("Print it again?" once
    /// `printed`, "Send it again?" while on its way). False after a new
    /// label or a moved frame.
    pub last_print_current: bool,
    /// What the person asking may do now: their permissions
    /// (`returns.write`; `returns.print` and `printing.print` for `print`)
    /// and their role in the space (editor or owner; the admin always), and
    /// for `print` a label. Empty for a viewer. The apps show these buttons
    /// and no others; the server still checks each one.
    pub actions: Vec<ReturnsAction>,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Soft-deleted when set.
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version (the `ETag`).
    pub version: i32,
}

/// A case with its current label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCaseDetail {
    /// The case.
    pub case: ReturnsCase,
    /// Its current label.
    pub label: Option<ReturnsLabel>,
    /// The upload was a file already imported into this space: nothing new
    /// was stored and this is that case.
    pub already_imported: bool,
}

/// A rectangle in crop space (points, origin top left, y down).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsRect {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl From<thuis_render::Rect> for ReturnsRect {
    fn from(r: thuis_render::Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

impl From<ReturnsRect> for thuis_render::Rect {
    fn from(r: ReturnsRect) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}

/// A frame to print, as the app sends it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsCropInput {
    /// 0-based page.
    pub page_index: u32,
    /// The frame: 2:3 upright, 3:2 when rotated 90 or 270 degrees.
    pub rect: ReturnsRect,
    /// Clockwise degrees: 0, 90, 180 or 270.
    #[schema(minimum = 0, maximum = 270, multiple_of = 90)]
    pub rotation: u16,
}

/// Where a crop came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCropSource {
    /// Found on the page by the renderer.
    Suggested,
    /// A saved template of this layout.
    Template,
    /// Placed by a person.
    Person,
}

impl ReturnsCropSource {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Suggested => "suggested",
            Self::Template => "template",
            Self::Person => "person",
        }
    }

    /// From the stored value.
    pub fn parse(value: &str) -> Result<Self, Error> {
        Ok(match value {
            "suggested" => Self::Suggested,
            "template" => Self::Template,
            "person" => Self::Person,
            other => return Err(Error::internal(format!("unknown crop source {other:?}"))),
        })
    }
}

/// Why a frame was suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsSuggestionReason {
    /// The largest frame that fits the page.
    WholePage,
    /// A drawn "cut here" box.
    LabelOutline,
    /// Everything printed on the page.
    ContentBounds,
}

impl ReturnsSuggestionReason {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WholePage => "whole_page",
            Self::LabelOutline => "label_outline",
            Self::ContentBounds => "content_bounds",
        }
    }

    /// From the stored value (`None` for anything unknown).
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "whole_page" => Self::WholePage,
            "label_outline" => Self::LabelOutline,
            "content_bounds" => Self::ContentBounds,
            _ => return None,
        })
    }
}

impl From<SuggestionReason> for ReturnsSuggestionReason {
    fn from(r: SuggestionReason) -> Self {
        match r {
            SuggestionReason::WholePage => Self::WholePage,
            SuggestionReason::LabelOutline => Self::LabelOutline,
            SuggestionReason::ContentBounds => Self::ContentBounds,
        }
    }
}

/// A label's frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCrop {
    /// 0-based page.
    pub page_index: u32,
    /// The frame in crop space.
    pub rect: ReturnsRect,
    /// Clockwise degrees: 0, 90, 180 or 270.
    #[schema(minimum = 0, maximum = 270, multiple_of = 90)]
    pub rotation: u16,
    /// Printed size relative to the source: 100 = actual size.
    pub scale_percent: f64,
    /// Where the frame came from.
    pub source: ReturnsCropSource,
    /// Why it was suggested (suggested crops only).
    pub suggestion_reason: Option<ReturnsSuggestionReason>,
}

/// Where the label is on a page: what Fit snaps to (`pages[i].suggested`,
/// and `GET /labels/{id}/pages/{i}/suggestion` for any page).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPageSuggestion {
    /// The frame in crop space.
    pub rect: ReturnsRect,
    /// Clockwise degrees: 0, 90, 180 or 270.
    #[schema(minimum = 0, maximum = 270, multiple_of = 90)]
    pub rotation: u16,
    /// How it was found.
    pub reason: ReturnsSuggestionReason,
}

/// One page of a label file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPage {
    /// 0-based.
    pub index: u32,
    /// Width in crop space (points).
    pub width: f64,
    /// Height in crop space (points).
    pub height: f64,
    /// The page has text (PDFs; images never do).
    pub has_text: bool,
    /// Images: pixels across.
    pub source_width_px: Option<u32>,
    /// Images: pixels down.
    pub source_height_px: Option<u32>,
    /// The label found on this page at import (its outline or what is
    /// printed). `null` when the import did not look at this page (after
    /// the first 4, a label a saved position placed, labels imported before
    /// this was kept) or found nothing: Fit then asks `GET
    /// /labels/{id}/pages/{i}/suggestion`, which always has an answer.
    pub suggested: Option<ReturnsPageSuggestion>,
}

/// What a warning is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsWarningKind {
    /// A PDF label printed below 90 % of its size: barcodes may not scan.
    SmallerThanActualSize,
    /// An image with fewer than 812 pixels across the label: may be blurry.
    LowResolution,
    /// Part of the frame lies outside the page (printed white).
    ExtendsBeyondPage,
    /// The label is (almost) white.
    Blank,
}

/// Something to know before printing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsWarning {
    /// What it is about.
    pub kind: ReturnsWarningKind,
    /// `smaller_than_actual_size`: the scale.
    pub scale_percent: Option<f64>,
    /// `low_resolution`: source pixels across the label.
    pub source_pixels: Option<u32>,
}

impl From<Warning> for ReturnsWarning {
    fn from(w: Warning) -> Self {
        let (kind, scale_percent, source_pixels) = match w {
            Warning::SmallerThanActualSize { scale_percent } => (
                ReturnsWarningKind::SmallerThanActualSize,
                Some(scale_percent),
                None,
            ),
            Warning::LowResolution { source_pixels } => {
                (ReturnsWarningKind::LowResolution, None, Some(source_pixels))
            }
            Warning::ExtendsBeyondPage => (ReturnsWarningKind::ExtendsBeyondPage, None, None),
            Warning::Blank => (ReturnsWarningKind::Blank, None, None),
        };
        Self {
            kind,
            scale_percent,
            source_pixels,
        }
    }
}

/// A label file of a case, with its frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsLabel {
    /// Label id.
    pub id: Uuid,
    /// Its case.
    pub case_id: Uuid,
    /// Its space.
    pub space_id: Uuid,
    /// The file as imported (`/api/v1/files/{id}`).
    pub file_id: Uuid,
    /// That file's name.
    pub file_name: String,
    /// `application/pdf`, `image/png` or `image/jpeg`.
    pub media_type: String,
    /// Its pages.
    pub pages: Vec<ReturnsPage>,
    /// The frame that prints.
    pub crop: ReturnsCrop,
    /// About the last rendered label: show them under the preview.
    pub warnings: Vec<ReturnsWarning>,
    /// The template the frame came from.
    pub template_id: Option<Uuid>,
    /// A saved position of the space matches the page the frame is on:
    /// "Replace the saved position for labels like this one" (default off
    /// unless `at_saved_position`), else "Remember this position ..."
    /// (default on). Always true when `at_saved_position` is.
    pub has_saved_position: bool,
    /// A saved position placed the frame, it is still saved, and nobody has
    /// moved the frame since. Next without moving the frame then saves
    /// nothing (the position is already saved).
    pub at_saved_position: bool,
    /// The printable picture is ready (the preview needs no rendering).
    pub rendered: bool,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Row version (the `ETag`, `If-Match` of the crop).
    pub version: i32,
}

/// Where a print request is: the kernel's job states plus `submitting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsPrintStatus {
    /// Being handed to the printer queue.
    Submitting,
    /// Waiting for the print agent (at most two minutes).
    Queued,
    /// The agent took it.
    Sent,
    /// The label came out.
    Printed,
    /// It did not print.
    Failed,
    /// Nobody picked it up in time.
    Expired,
    /// Cancelled before printing.
    Cancelled,
}

impl ReturnsPrintStatus {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submitting => "submitting",
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Printed => "printed",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }

    /// From the stored value.
    pub fn parse(value: &str) -> Result<Self, Error> {
        Ok(match value {
            "submitting" => Self::Submitting,
            "queued" => Self::Queued,
            "sent" => Self::Sent,
            "printed" => Self::Printed,
            "failed" => Self::Failed,
            "expired" => Self::Expired,
            "cancelled" => Self::Cancelled,
            other => return Err(Error::internal(format!("unknown print status {other:?}"))),
        })
    }

    /// How far along: later states never go back to earlier ones.
    pub fn rank(self) -> u8 {
        match self {
            Self::Submitting => 0,
            Self::Queued => 1,
            Self::Sent => 2,
            Self::Printed | Self::Failed | Self::Expired | Self::Cancelled => 3,
        }
    }
}

impl From<JobStatus> for ReturnsPrintStatus {
    fn from(s: JobStatus) -> Self {
        match s {
            JobStatus::Queued => Self::Queued,
            JobStatus::Sent => Self::Sent,
            JobStatus::Printed => Self::Printed,
            JobStatus::Failed => Self::Failed,
            JobStatus::Expired => Self::Expired,
            JobStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// One print request of a case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPrint {
    /// Print id.
    pub id: Uuid,
    /// Its case.
    pub case_id: Uuid,
    /// The label printed.
    pub label_id: Uuid,
    /// The kernel's print job (`/api/v1/printing/jobs/{id}`), once queued.
    pub print_job_id: Option<Uuid>,
    /// Where it is.
    pub status: ReturnsPrintStatus,
    /// Copies.
    pub copies: i16,
    /// Who asked.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// The answer to a print request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPrintResult {
    /// The print.
    pub print: ReturnsPrint,
    /// Whether a label sent now would print: show "Printer is off" at once
    /// when `ready` is false (the job still waits two minutes).
    pub printer: PrinterStatus,
    /// This Idempotency-Key was seen before: the same print, nothing new.
    pub replayed: bool,
}

/// A case's prints, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPrintList {
    /// At most 20.
    pub prints: Vec<ReturnsPrint>,
}

/// `POST /cases/{case_id}/print` body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsPrintRequest {
    /// 1-5 (default 1).
    #[serde(default)]
    pub copies: Option<u8>,
    /// Print even though this label was printed in the last ten minutes.
    #[serde(default)]
    pub confirm: Option<bool>,
}

/// A saved frame for a label layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsTemplate {
    /// Template id.
    pub id: Uuid,
    /// Its space.
    pub space_id: Uuid,
    /// "Zalando A4".
    pub name: String,
    /// The page it was made on, in points.
    pub page_width: f64,
    /// The page it was made on, in points.
    pub page_height: f64,
    /// The frame.
    pub rect: ReturnsRect,
    /// Clockwise degrees: 0, 90, 180 or 270.
    #[schema(minimum = 0, maximum = 270, multiple_of = 90)]
    pub rotation: u16,
    /// 100 = actual size.
    pub scale_percent: f64,
    /// How often an import used it.
    pub use_count: i32,
    /// When an import last used it.
    pub last_used_at: Option<DateTime<Utc>>,
    /// Who made it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Row version (the `ETag`).
    pub version: i32,
}

/// Money still to come back in one currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsMoney {
    /// ISO 4217.
    pub currency: String,
    /// The refund amounts of the returns still waiting for their refund.
    pub waiting_cents: i64,
}

/// The refund still to come: the home card and the top of Returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsSummary {
    /// Per currency, for the waiting returns with a refund amount.
    pub totals: Vec<ReturnsMoney>,
    /// Returns whose refund was not marked as received.
    pub waiting_cases: i64,
    /// Of those, without a refund amount (not in `totals`).
    pub cases_without_amount: i64,
}

/// A field `clear` can set to `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCaseField {
    /// The note.
    Notes,
    /// The refund amount.
    ExpectedAmountCents,
}

impl ReturnsCaseField {
    /// The field's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notes => "notes",
            Self::ExpectedAmountCents => "expected_amount_cents",
        }
    }
}

/// `PATCH /cases/{case_id}` body: only the fields present change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsCaseUpdate {
    /// At most 2000 characters, trimmed; empty clears it.
    #[serde(default)]
    pub notes: Option<String>,
    /// The refund amount in cents, at least 0.
    #[serde(default)]
    pub expected_amount_cents: Option<i64>,
    /// `true`: mark the refund as received today (Brussels), unless it
    /// already is; `false`: still waiting.
    #[serde(default)]
    pub refund_received: Option<bool>,
    /// Fields to set to `null`.
    #[serde(default)]
    pub clear: Vec<ReturnsCaseField>,
}

/// `POST /templates` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsTemplateCreate {
    /// The label whose frame and page become the saved position.
    pub label_id: Uuid,
    /// 1-80 characters, one line. Default: the return's name.
    #[serde(default)]
    pub name: Option<String>,
}

/// Which cases a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCaseFilter {
    /// The refund was not marked as received.
    Waiting,
    /// Every case (the default).
    #[default]
    All,
}

impl ReturnsCaseFilter {
    /// The value the list query switches on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::All => "all",
        }
    }
}

/// `GET /cases` query.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CaseListQuery {
    /// `mine`, `shared` or `all` (default: your personal space and the
    /// shared ones).
    pub scope: Option<SpaceScope>,
    /// Only this space.
    pub space_id: Option<Uuid>,
    /// `waiting` or `all` (default `all`).
    pub filter: Option<ReturnsCaseFilter>,
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// The previous page's `next_after`, exactly as it came. Anything else
    /// is 422 `returns.list_restart`: load the first page again.
    pub after: Option<String>,
}

/// One page of `GET /cases`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCasePage {
    /// The cases, newest first.
    pub items: Vec<ReturnsCase>,
    /// Pass it as `after` for the next page (the last case's id); `null` on
    /// the last page.
    pub next_after: Option<String>,
}

/// Which saved positions the console lists
/// ([`crate::templates::list_templates`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct SpaceListQuery {
    /// `mine`, `shared` or `all`.
    pub scope: Option<SpaceScope>,
    /// Only this space.
    pub space_id: Option<Uuid>,
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// The previous page's `next_after`.
    pub after: Option<Uuid>,
}

/// `POST /cases/import` query.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImportQuery {
    /// The space the case goes in.
    pub space_id: Uuid,
    /// The case's title (default: the shop on the label, else the file's
    /// name).
    pub title: Option<String>,
}

/// `GET /labels/{label_id}/pages/{page_index}/preview` query.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PreviewQuery {
    /// The picture's longest side, 64-2048 (default 1200).
    pub max_px: Option<u32>,
}

/// `GET /prints` query.
#[derive(Debug, Clone, Copy, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PrintFindQuery {
    /// The kernel print job (`data.job_id` of a printing notification).
    pub print_job_id: Uuid,
}

/// `GET /summary` query.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SummaryQuery {
    /// `mine`, `shared` or `all` (default: your personal space and the
    /// shared ones).
    pub scope: Option<SpaceScope>,
    /// Only this space (within `scope`): every figure then describes it
    /// alone. A space outside the scope, one you cannot see or one that
    /// does not exist counts nothing (all zeros), as `GET /cases` answers
    /// an empty page for it.
    pub space_id: Option<Uuid>,
}

/// A rotation from its degrees, or 422.
pub fn rotation(degrees: u16) -> Result<Rotation, Error> {
    Rotation::from_degrees(degrees).ok_or_else(|| {
        Error::invalid("rotation must be 0, 90, 180 or 270").reason("returns.frame_invalid")
    })
}
