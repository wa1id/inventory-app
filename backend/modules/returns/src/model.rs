//! The API's types: every request and response body, nested object and
//! enum is a named schema starting with `Returns` (returns.md, "Schemas").

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::Error;
use thuis_kernel::printing::{JobStatus, PrinterStatus};
use thuis_kernel::scope::SpaceScope;
use thuis_render::{Carrier, Fields, Guess, Rotation, SuggestionReason, Tracking, Warning};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Where a return case is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsStatus {
    /// The case exists (with or without a label).
    Imported,
    /// A label of it came out of the printer.
    Printed,
    /// The parcel was handed in.
    DroppedOff,
    /// All money back (or the amount was never known).
    Refunded,
    /// Money came back, less than expected.
    PartlyRefunded,
    /// The person is arguing with the shop.
    Disputed,
    /// Not returning after all.
    Cancelled,
}

impl ReturnsStatus {
    /// The value stored in `returns.cases.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Printed => "printed",
            Self::DroppedOff => "dropped_off",
            Self::Refunded => "refunded",
            Self::PartlyRefunded => "partly_refunded",
            Self::Disputed => "disputed",
            Self::Cancelled => "cancelled",
        }
    }

    /// For messages: "dropped off".
    pub fn words(self) -> &'static str {
        match self {
            Self::DroppedOff => "dropped off",
            Self::PartlyRefunded => "partly refunded",
            other => other.as_str(),
        }
    }

    /// From the stored value.
    pub fn parse(value: &str) -> Result<Self, Error> {
        Ok(match value {
            "imported" => Self::Imported,
            "printed" => Self::Printed,
            "dropped_off" => Self::DroppedOff,
            "refunded" => Self::Refunded,
            "partly_refunded" => Self::PartlyRefunded,
            "disputed" => Self::Disputed,
            "cancelled" => Self::Cancelled,
            other => return Err(Error::internal(format!("unknown case status {other:?}"))),
        })
    }
}

/// The parcel's carrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCarrier {
    /// bpost.
    Bpost,
    /// PostNL.
    Postnl,
    /// DHL.
    Dhl,
    /// DPD.
    Dpd,
    /// GLS.
    Gls,
    /// UPS.
    Ups,
    /// FedEx.
    Fedex,
    /// Another carrier.
    Other,
}

impl ReturnsCarrier {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bpost => "bpost",
            Self::Postnl => "postnl",
            Self::Dhl => "dhl",
            Self::Dpd => "dpd",
            Self::Gls => "gls",
            Self::Ups => "ups",
            Self::Fedex => "fedex",
            Self::Other => "other",
        }
    }

    /// From the stored value (`None` for anything unknown).
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "bpost" => Self::Bpost,
            "postnl" => Self::Postnl,
            "dhl" => Self::Dhl,
            "dpd" => Self::Dpd,
            "gls" => Self::Gls,
            "ups" => Self::Ups,
            "fedex" => Self::Fedex,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

impl From<Carrier> for ReturnsCarrier {
    fn from(c: Carrier) -> Self {
        match c {
            Carrier::Bpost => Self::Bpost,
            Carrier::Postnl => Self::Postnl,
            Carrier::Dhl => Self::Dhl,
            Carrier::Dpd => Self::Dpd,
            Carrier::Gls => Self::Gls,
            Carrier::Ups => Self::Ups,
            Carrier::Fedex => Self::Fedex,
            Carrier::Other => Self::Other,
        }
    }
}

/// A shop, as a case or template names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsShopRef {
    /// Shop id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
}

/// A person, as a case or a timeline entry names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsPerson {
    /// User id.
    pub id: Uuid,
    /// "Sara".
    pub display_name: String,
}

/// Something the person asking may do with a case now
/// (`ReturnsCase.actions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsAction {
    /// `POST .../drop-off`.
    DropOff,
    /// `POST .../refund`.
    Refund,
    /// `POST .../dispute`.
    Dispute,
    /// `POST .../cancel`.
    Cancel,
    /// `POST .../reopen`.
    Reopen,
    /// `POST .../print` (open, with a label).
    Print,
}

/// One return parcel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCase {
    /// Case id.
    pub id: Uuid,
    /// The space it lives in (a personal space or a shared one like Home).
    pub space_id: Uuid,
    /// Who handles the parcel (in a personal space: its owner).
    pub owner_id: Uuid,
    /// The same person, with their name.
    pub owner: ReturnsPerson,
    /// "Blue lamp", "Zalando order".
    pub title: String,
    /// The shop it goes back to.
    pub shop: Option<ReturnsShopRef>,
    /// The shop's order or return reference.
    pub order_ref: Option<String>,
    /// Upper case, no spaces.
    pub tracking_number: Option<String>,
    /// The carrier.
    pub carrier: Option<ReturnsCarrier>,
    /// Where it is.
    pub status: ReturnsStatus,
    /// What the person asking may do now: the status table, their
    /// permissions (`returns.write`; `returns.print` and `printing.print`
    /// for `print`) and their role in the space (editor or owner; the admin
    /// always). Empty for a viewer. The apps show these buttons and no
    /// others; the server still checks each one.
    pub actions: Vec<ReturnsAction>,
    /// The parcel still has to be handed in: imported, printed, or partly
    /// refunded before the drop-off.
    pub needs_drop_off: bool,
    /// Dropped off or partly refunded, and the refund is late (Brussels day).
    pub overdue: bool,
    /// How many days late, when overdue.
    pub days_overdue: Option<i32>,
    /// The day the return was requested.
    pub requested_on: NaiveDate,
    /// Deadline to hand the parcel in.
    pub drop_off_by: Option<NaiveDate>,
    /// A person chose `drop_off_by`; otherwise it is the request day plus
    /// the shop's drop-off days, and moves when either changes.
    pub drop_off_by_set: bool,
    /// First time a label of it came out of the printer.
    pub printed_at: Option<DateTime<Utc>>,
    /// The day it was handed in.
    pub dropped_off_on: Option<NaiveDate>,
    /// Refund days that apply (the case's, else the shop's, else 14).
    pub refund_days: i32,
    /// The case's own refund days.
    pub refund_days_override: Option<i32>,
    /// When the refund is due (after drop-off).
    pub refund_due_on: Option<NaiveDate>,
    /// The money expected back.
    pub expected_amount_cents: Option<i64>,
    /// The money received so far.
    pub refunded_amount_cents: i64,
    /// Still to come back (at least 0); `null` when the amount is unknown.
    pub waiting_amount_cents: Option<i64>,
    /// ISO 4217, upper case.
    pub currency: String,
    /// The last refund's day.
    pub refunded_on: Option<NaiveDate>,
    /// The day the dispute started.
    pub disputed_on: Option<NaiveDate>,
    /// When it was cancelled.
    pub cancelled_at: Option<DateTime<Utc>>,
    /// The current label.
    pub label_id: Option<Uuid>,
    /// The drop-off receipt (a linked file).
    pub receipt_file_id: Option<Uuid>,
    /// Free text.
    pub notes: Option<String>,
    /// The latest print request.
    pub last_print: Option<ReturnsPrint>,
    /// `last_print` was of the label and frame this return has now: a new
    /// Print within ten minutes of it asks first ("Print it again?" once
    /// `printed`, "Send it again?" while on its way). False after a new
    /// label or a moved frame.
    pub last_print_current: bool,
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

/// A guessed value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsGuess {
    /// As printed.
    pub value: String,
    /// 0.0-1.0; the app fills a field in at 0.6 or more.
    pub confidence: f32,
}

impl From<Guess> for ReturnsGuess {
    fn from(g: Guess) -> Self {
        Self {
            value: g.value,
            confidence: g.confidence,
        }
    }
}

/// A guessed tracking number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsTrackingGuess {
    /// Upper case, no spaces.
    pub number: String,
    /// The carrier, when known.
    pub carrier: Option<ReturnsCarrier>,
    /// 0.0-1.0.
    pub confidence: f32,
}

impl From<Tracking> for ReturnsTrackingGuess {
    fn from(t: Tracking) -> Self {
        Self {
            number: t.number,
            carrier: t.carrier.map(Into::into),
            confidence: t.confidence,
        }
    }
}

/// What the label's text suggests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsFields {
    /// The shop.
    pub shop: Option<ReturnsGuess>,
    /// The order or return reference.
    pub order_ref: Option<ReturnsGuess>,
    /// The tracking number.
    pub tracking: Option<ReturnsTrackingGuess>,
}

impl From<Fields> for ReturnsFields {
    fn from(f: Fields) -> Self {
        Self {
            shop: f.shop.map(Into::into),
            order_ref: f.order_ref.map(Into::into),
            tracking: f.tracking.map(Into::into),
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
    /// What the text suggested at import.
    pub fields: ReturnsFields,
    /// The template the frame came from.
    pub template_id: Option<Uuid>,
    /// The case's shop already has a saved position for a page of this
    /// size: "Remember for <shop>" replaces it (default off), else saves
    /// the first one (default on).
    pub shop_has_position: bool,
    /// The frame is the case's shop's saved position: one of the shop's
    /// live templates placed it and it has not moved since. "Remember for
    /// <shop>" is then on by default, and Next without moving the frame
    /// saves nothing (the position is already saved). False for a frame a
    /// template of another shop, or of no shop, placed.
    pub at_shop_position: bool,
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

/// What happened to a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsTimelineKind {
    /// Made from an imported label.
    Imported,
    /// Made by hand.
    Created,
    /// A new label.
    LabelAdded,
    /// The frame moved.
    CropChanged,
    /// Sent to the printer.
    PrintRequested,
    /// The label came out.
    Printed,
    /// The label did not print.
    PrintFailed,
    /// Handed in.
    DroppedOff,
    /// All money back.
    Refunded,
    /// Some money back.
    PartlyRefunded,
    /// A dispute with the shop.
    Disputed,
    /// Not returning after all.
    Cancelled,
    /// Opened again.
    Reopened,
    /// Details changed.
    Edited,
    /// A reminder went out.
    ReminderSent,
}

impl ReturnsTimelineKind {
    /// The stored value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Created => "created",
            Self::LabelAdded => "label_added",
            Self::CropChanged => "crop_changed",
            Self::PrintRequested => "print_requested",
            Self::Printed => "printed",
            Self::PrintFailed => "print_failed",
            Self::DroppedOff => "dropped_off",
            Self::Refunded => "refunded",
            Self::PartlyRefunded => "partly_refunded",
            Self::Disputed => "disputed",
            Self::Cancelled => "cancelled",
            Self::Reopened => "reopened",
            Self::Edited => "edited",
            Self::ReminderSent => "reminder_sent",
        }
    }

    /// From the stored value.
    pub fn parse(value: &str) -> Result<Self, Error> {
        serde_json::from_value(serde_json::Value::String(value.to_owned()))
            .map_err(|_| Error::internal(format!("unknown timeline kind {value:?}")))
    }
}

/// Which reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsReminderKind {
    /// The day before the drop-off deadline.
    DropOffDue,
    /// The day before the refund is due.
    RefundDue,
    /// The day after the refund was due, then weekly.
    RefundOverdue,
}

impl ReturnsReminderKind {
    /// The stored value (`returns.reminders_sent.kind`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DropOffDue => "drop_off_due",
            Self::RefundDue => "refund_due",
            Self::RefundOverdue => "refund_overdue",
        }
    }

    /// The notification kind (`returns.drop_off_due`).
    pub fn notification_kind(self) -> &'static str {
        match self {
            Self::DropOffDue => "returns.drop_off_due",
            Self::RefundDue => "returns.refund_due",
            Self::RefundOverdue => "returns.refund_overdue",
        }
    }
}

/// The details a timeline entry may carry (`returns.timeline.details`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineDetails {
    /// The status before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_status: Option<ReturnsStatus>,
    /// The status after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_status: Option<ReturnsStatus>,
    /// A refund's amount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount_cents: Option<i64>,
    /// Its currency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// The day it happened (drop-off, refund, dispute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<NaiveDate>,
    /// The kernel print job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_job_id: Option<Uuid>,
    /// Which reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder_kind: Option<ReturnsReminderKind>,
    /// A person's note (dispute, cancel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One thing that happened to a case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsTimelineEntry {
    /// Entry id.
    pub id: Uuid,
    /// Its case.
    pub case_id: Uuid,
    /// What happened.
    pub kind: ReturnsTimelineKind,
    /// When.
    pub occurred_at: DateTime<Utc>,
    /// Who did it (the system identity for automatic entries).
    pub actor_id: Uuid,
    /// The same person with their name; `null` for automatic entries
    /// (reminders, the printer).
    pub actor: Option<ReturnsPerson>,
    /// The status before.
    pub from_status: Option<ReturnsStatus>,
    /// The status after.
    pub to_status: Option<ReturnsStatus>,
    /// A refund's amount.
    pub amount_cents: Option<i64>,
    /// Its currency.
    pub currency: Option<String>,
    /// The day it happened.
    pub date: Option<NaiveDate>,
    /// The kernel print job.
    pub print_job_id: Option<Uuid>,
    /// Which reminder.
    pub reminder_kind: Option<ReturnsReminderKind>,
    /// A note.
    pub note: Option<String>,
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
    /// The shop it belongs to.
    pub shop: Option<ReturnsShopRef>,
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

/// A shop's settings in one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsShop {
    /// Shop id.
    pub id: Uuid,
    /// Its space.
    pub space_id: Uuid,
    /// Its name.
    pub name: String,
    /// Days the shop takes to refund (`null`: 14).
    pub refund_days: Option<i32>,
    /// Days after the request to hand the parcel in (`null`: no deadline).
    pub drop_off_days: Option<i32>,
    /// `refund_days`, else 14.
    pub effective_refund_days: i32,
    /// Open cases of this shop.
    pub open_cases: i64,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Row version (the `ETag`).
    pub version: i32,
}

/// Money waiting in one currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsMoney {
    /// ISO 4217.
    pub currency: String,
    /// Still expected back (open cases with an amount).
    pub waiting_cents: i64,
    /// Of that, overdue.
    pub overdue_cents: i64,
}

/// Personal or shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsSpaceKind {
    /// Someone's own space.
    Personal,
    /// A shared space, like Home.
    Shared,
}

/// The summary of one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsSpaceSummary {
    /// The space.
    pub space_id: Uuid,
    /// Personal or shared.
    pub kind: ReturnsSpaceKind,
    /// Per currency.
    pub totals: Vec<ReturnsMoney>,
    /// Open cases.
    pub open_cases: i64,
    /// Of those, overdue.
    pub overdue_cases: i64,
    /// Of those, without an expected amount (not in `totals`).
    pub cases_without_amount: i64,
}

/// "Money waiting": the home card and the top of Returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsSummary {
    /// Per currency.
    pub totals: Vec<ReturnsMoney>,
    /// Open cases.
    pub open_cases: i64,
    /// Of those, overdue.
    pub overdue_cases: i64,
    /// Still to hand in: not dropped off yet (imported, printed, or money
    /// came first).
    pub to_drop_off: i64,
    /// Of those, due within two days.
    pub drop_off_soon: i64,
    /// The nearest drop-off deadline.
    pub next_drop_off_by: Option<NaiveDate>,
    /// Open cases without an expected amount (not in `totals`).
    pub cases_without_amount: i64,
    /// Per space with open cases (personal first).
    pub spaces: Vec<ReturnsSpaceSummary>,
}

/// `POST /cases` body.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsCaseCreate {
    /// The space it goes in.
    pub space_id: Uuid,
    /// 1-120 characters.
    pub title: String,
    /// Found or created by name.
    #[serde(default)]
    pub shop_name: Option<String>,
    /// 1-80 characters.
    #[serde(default)]
    pub order_ref: Option<String>,
    /// Letters and digits (spaces are removed).
    #[serde(default)]
    pub tracking_number: Option<String>,
    /// The carrier.
    #[serde(default)]
    pub carrier: Option<ReturnsCarrier>,
    /// Default: today.
    #[serde(default)]
    pub requested_on: Option<NaiveDate>,
    /// Default: from the shop's drop-off days.
    #[serde(default)]
    pub drop_off_by: Option<NaiveDate>,
    /// 1-365 (default: the shop's, else 14).
    #[serde(default)]
    pub refund_days: Option<i32>,
    /// At least 0.
    #[serde(default)]
    pub expected_amount_cents: Option<i64>,
    /// Default EUR.
    #[serde(default)]
    pub currency: Option<String>,
    /// At most 2000 characters.
    #[serde(default)]
    pub notes: Option<String>,
    /// Shared spaces: who handles it (default: you).
    #[serde(default)]
    pub owner_id: Option<Uuid>,
}

/// A field `clear` can set to `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCaseField {
    /// The shop.
    Shop,
    /// The order reference.
    OrderRef,
    /// The tracking number.
    TrackingNumber,
    /// The carrier.
    Carrier,
    /// The drop-off deadline.
    DropOffBy,
    /// The case's own refund days.
    RefundDays,
    /// The expected amount.
    ExpectedAmountCents,
    /// The notes.
    Notes,
}

impl ReturnsCaseField {
    /// The field's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shop => "shop",
            Self::OrderRef => "order_ref",
            Self::TrackingNumber => "tracking_number",
            Self::Carrier => "carrier",
            Self::DropOffBy => "drop_off_by",
            Self::RefundDays => "refund_days",
            Self::ExpectedAmountCents => "expected_amount_cents",
            Self::Notes => "notes",
        }
    }
}

/// `PATCH /cases/{case_id}` body: only the fields present change.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsCaseUpdate {
    /// 1-120 characters.
    #[serde(default)]
    pub title: Option<String>,
    /// Found or created by name; empty clears it.
    #[serde(default)]
    pub shop_name: Option<String>,
    /// Empty clears it.
    #[serde(default)]
    pub order_ref: Option<String>,
    /// Empty clears it.
    #[serde(default)]
    pub tracking_number: Option<String>,
    /// The carrier.
    #[serde(default)]
    pub carrier: Option<ReturnsCarrier>,
    /// The day the return was requested.
    #[serde(default)]
    pub requested_on: Option<NaiveDate>,
    /// The drop-off deadline.
    #[serde(default)]
    pub drop_off_by: Option<NaiveDate>,
    /// 1-365.
    #[serde(default)]
    pub refund_days: Option<i32>,
    /// At least 0.
    #[serde(default)]
    pub expected_amount_cents: Option<i64>,
    /// Only while nothing was refunded.
    #[serde(default)]
    pub currency: Option<String>,
    /// Empty clears it.
    #[serde(default)]
    pub notes: Option<String>,
    /// Shared spaces only.
    #[serde(default)]
    pub owner_id: Option<Uuid>,
    /// A correction, only when the case has one.
    #[serde(default)]
    pub dropped_off_on: Option<NaiveDate>,
    /// A correction, only when the case has one.
    #[serde(default)]
    pub refunded_on: Option<NaiveDate>,
    /// Fields to set to `null`.
    #[serde(default)]
    pub clear: Vec<ReturnsCaseField>,
}

/// `POST /cases/{case_id}/drop-off` body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsDropOff {
    /// Default: today; not in the future.
    #[serde(default)]
    pub dropped_off_on: Option<NaiveDate>,
    /// A photo or PDF of the receipt, uploaded first to `/api/v1/files`.
    #[serde(default)]
    pub receipt_file_id: Option<Uuid>,
}

/// `POST /cases/{case_id}/refund` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsRefund {
    /// More than 0; added to what came back before.
    pub amount_cents: i64,
    /// Default: the case's.
    #[serde(default)]
    pub currency: Option<String>,
    /// Default: today; not in the future.
    #[serde(default)]
    pub refunded_on: Option<NaiveDate>,
}

/// `POST /cases/{case_id}/dispute` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsDispute {
    /// Default: today; not in the future.
    #[serde(default)]
    pub disputed_on: Option<NaiveDate>,
    /// At most 500 characters, for the timeline.
    #[serde(default)]
    pub note: Option<String>,
}

/// `POST /cases/{case_id}/cancel` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsCancel {
    /// At most 500 characters, for the timeline.
    #[serde(default)]
    pub note: Option<String>,
}

/// `PUT /cases/{case_id}/receipt` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsReceipt {
    /// A photo or PDF in the case's space.
    pub file_id: Uuid,
}

/// `POST /templates` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsTemplateCreate {
    /// The label whose frame and page become the template.
    pub label_id: Uuid,
    /// 1-80 characters. Default: the shop's name, else the case's title.
    #[serde(default)]
    pub name: Option<String>,
    /// Default: the case's shop.
    #[serde(default)]
    pub shop_name: Option<String>,
    /// "Remember for <shop>": the shop's other positions for a page of this
    /// size are removed in the same transaction, so the next label from
    /// that shop opens here. Needs a shop. Default false (just add one).
    #[serde(default)]
    pub replace_shop_positions: bool,
}

/// A template field `clear` can set to `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsTemplateField {
    /// The shop.
    Shop,
}

/// `PATCH /templates/{template_id}` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsTemplateUpdate {
    /// 1-80 characters.
    #[serde(default)]
    pub name: Option<String>,
    /// Found or created by name; empty clears it.
    #[serde(default)]
    pub shop_name: Option<String>,
    /// Fields to set to `null`.
    #[serde(default)]
    pub clear: Vec<ReturnsTemplateField>,
}

/// `POST /shops` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsShopCreate {
    /// The space.
    pub space_id: Uuid,
    /// 1-80 characters, unique per space (ignoring case and accents).
    pub name: String,
    /// 1-365 (default 14).
    #[serde(default)]
    pub refund_days: Option<i32>,
    /// 1-365 (default: no deadline).
    #[serde(default)]
    pub drop_off_days: Option<i32>,
}

/// A shop field `clear` can set to `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsShopField {
    /// Back to 14 days.
    RefundDays,
    /// No drop-off deadline.
    DropOffDays,
}

/// `PATCH /shops/{shop_id}` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReturnsShopUpdate {
    /// 1-80 characters.
    #[serde(default)]
    pub name: Option<String>,
    /// 1-365.
    #[serde(default)]
    pub refund_days: Option<i32>,
    /// 1-365.
    #[serde(default)]
    pub drop_off_days: Option<i32>,
    /// Fields to set to `null`.
    #[serde(default)]
    pub clear: Vec<ReturnsShopField>,
}

/// Which cases a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCaseFilter {
    /// Money still waiting (the default).
    #[default]
    Open,
    /// Refunded or cancelled.
    Done,
    /// Dropped off or partly refunded, and late.
    Overdue,
    /// Everything.
    All,
    /// Only imported.
    Imported,
    /// Only printed.
    Printed,
    /// Only dropped off.
    DroppedOff,
    /// Only refunded.
    Refunded,
    /// Only partly refunded.
    PartlyRefunded,
    /// Only disputed.
    Disputed,
    /// Only cancelled.
    Cancelled,
}

impl ReturnsCaseFilter {
    /// The value the list query switches on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Done => "done",
            Self::Overdue => "overdue",
            Self::All => "all",
            Self::Imported => "imported",
            Self::Printed => "printed",
            Self::DroppedOff => "dropped_off",
            Self::Refunded => "refunded",
            Self::PartlyRefunded => "partly_refunded",
            Self::Disputed => "disputed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// How `GET /cases` orders its pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReturnsCaseSort {
    /// By id: oldest first (the default; for syncing).
    #[default]
    Id,
    /// The Returns tab's order: late refunds first (longest late first),
    /// then open cases by their next due day (drop-off deadline before the
    /// drop-off, refund due day after), then open cases without one, then
    /// finished ones, newest first.
    Due,
}

impl ReturnsCaseSort {
    /// The value the list query switches on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Due => "due",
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
    /// Default `open`.
    pub status: Option<ReturnsCaseFilter>,
    /// `id` (default) or `due`.
    pub sort: Option<ReturnsCaseSort>,
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// The previous page's `next_after`, exactly as it came (with the same
    /// `sort`). Anything else is 422 `returns.list_restart`: load the first
    /// page again.
    pub after: Option<String>,
}

/// One page of `GET /cases`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ReturnsCasePage {
    /// The cases, in the order asked for.
    pub items: Vec<ReturnsCase>,
    /// Pass it as `after` for the next page; `null` on the last page.
    /// Opaque: for `sort=id` the last case's id, for `sort=due` the place
    /// in the order where this page ended (not only the case), so a case
    /// that changes or goes away between pages moves nothing else.
    pub next_after: Option<String>,
}

/// `?scope&space_id&limit&after` of the template and shop lists.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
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
    /// The case's title (default: the shop, the order reference, or the
    /// file's name).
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
