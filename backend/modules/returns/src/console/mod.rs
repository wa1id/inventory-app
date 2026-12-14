//! The returns pages of the admin web console, under `/admin/returns`
//! (CONVENTIONS.md §13, "Modules adding pages"): the list with the money
//! waiting and the upload, a case with its label, details, actions and
//! timeline, the frame editor, and the shops with their saved positions.
//!
//! Every page calls the same functions as the JSON handlers, with the
//! admin's `ScopedDb` (`cx.db()`); nothing here writes SQL. Words are in
//! [`strings`]; times and days are Europe/Brussels; money is euros as
//! people write it.

mod case;
mod editor;
mod list;
mod shops;
pub mod strings;

use std::collections::HashMap;

use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Extension};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Router, body::Bytes};
use chrono::NaiveDate;
use maud::{Html, html};
use thuis_api::AppState;
use thuis_api::console::layout::{self, Tone};
use thuis_api::console::{Console, ConsoleError, Section, all_pages};
use thuis_kernel::authz::{people, spaces};
use thuis_kernel::{ConsolePages, Error, SpaceKind, SpaceScope};
use thuis_render::limits::MAX_DOCUMENT_BYTES;
use uuid::Uuid;

use crate::labels::SharedRenderer;
use crate::model::ReturnsStatus;
use strings::Strings;

/// Where the pages live.
pub const BASE: &str = "/admin/returns";

/// The navigation entry of these pages.
pub const SECTION: Section = Section::Module("returns");

/// The largest upload (label file or receipt) a page takes: the label
/// limit plus room for the form around it.
const UPLOAD_LIMIT: usize = MAX_DOCUMENT_BYTES + 256 * 1024;

/// The pages, for [`crate::ReturnsModule`]'s `console()`.
pub fn pages(renderer: SharedRenderer) -> ConsolePages<AppState> {
    let upload = || DefaultBodyLimit::max(UPLOAD_LIMIT);
    ConsolePages {
        title: strings::EN.nav,
        router: Router::new()
            .route("/", get(list::page))
            .route("/upload", post(list::upload).layer(upload()))
            .route("/shops", get(shops::page))
            .route("/shops/{id}", post(shops::update))
            .route("/templates/{id}/delete", post(shops::delete_template_post))
            .route("/labels/{id}/pages/{page}", get(editor::page_picture))
            .route("/labels/{id}/preview", get(case::label_picture))
            .route("/{id}", get(case::page).post(case::save))
            .route("/{id}/label", get(editor::page).post(editor::save))
            .route("/{id}/labels", post(case::add_label).layer(upload()))
            .route("/{id}/print", post(case::print))
            .route("/{id}/drop-off", post(case::drop_off).layer(upload()))
            .route(
                "/{id}/receipt",
                get(case::receipt).post(case::add_receipt).layer(upload()),
            )
            .route("/{id}/receipt/remove", post(case::remove_receipt))
            .route("/{id}/refund", post(case::refund))
            .route("/{id}/dispute", post(case::dispute))
            .route("/{id}/cancel", post(case::cancel))
            .route("/{id}/reopen", post(case::reopen))
            .layer(Extension(renderer)),
    }
}

/// The words for whoever is signed in.
fn words(cx: &Console) -> &'static Strings {
    strings::for_locale(cx.actor().locale())
}

/// A page of these pages, with the module's own words for `?done=`.
fn show(cx: &Console, title: &str, content: Html) -> axum::response::Response {
    let flash = cx.done_key().and_then(|key| (words(cx).done)(&key));
    cx.page_with_flash(SECTION, title, flash, content)
}

/// An id from the address; anything else is a page that does not exist.
fn id(raw: &str) -> Result<Uuid, ConsoleError> {
    raw.parse()
        .map_err(|_| ConsoleError::from(Error::not_found("return")))
}

/// A kernel or module refusal in plain words: the module's own sentences
/// stay, messages that name API fields get the form's words.
fn plain(err: Error) -> ConsoleError {
    let t = &strings::EN;
    match err {
        Error::Invalid(m) => {
            ConsoleError::new(StatusCode::UNPROCESSABLE_ENTITY, invalid_words(t, &m))
        }
        Error::PayloadTooLarge(_) => {
            ConsoleError::new(StatusCode::PAYLOAD_TOO_LARGE, t.err_too_large)
        }
        Error::UnsupportedMediaType(m) => {
            ConsoleError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, sentence(&m))
        }
        // The renderer's words ("Label printing isn't set up on the
        // server.", "This file took too long to prepare. Try again.").
        Error::Unavailable(m) if m.ends_with('.') && !m.contains('_') => {
            ConsoleError::new(StatusCode::SERVICE_UNAVAILABLE, m)
        }
        other => ConsoleError::from(other),
    }
}

/// The words for a 422 from the returns module or the renderer.
fn invalid_words(t: &Strings, message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    let known: &[(&str, &str)] = &[
        ("title must be", t.err_title),
        ("order_ref must be", t.err_order),
        ("notes must be", t.err_notes),
        ("note must be", t.err_note),
        ("tracking_number must be", t.err_tracking),
        ("refund_days must be", t.err_days),
        ("drop_off_days must be", t.err_days),
        ("a shop name must be", t.err_shop_name),
        (
            "dropped_off_on can't be in the future",
            t.err_future_drop_off,
        ),
        ("refunded_on can't be in the future", t.err_future_refund),
        ("disputed_on can't be in the future", t.err_future_dispute),
        ("amount_cents must be more than 0", t.err_amount_zero),
        ("amount_cents is too large", t.err_amount),
        ("expected_amount_cents must be", t.err_amount_negative),
        ("name must be 1 to 80", t.err_name),
        // The frame's rules (render's `Crop::new` and `check_page`).
        ("the frame", t.err_frame),
        ("rotation must be", t.err_frame),
        ("that page doesn't exist", t.err_frame),
    ];
    if let Some((_, words)) = known.iter().find(|(prefix, _)| lower.starts_with(prefix)) {
        return (*words).to_owned();
    }
    if message.contains('_') || lower.contains("idempotency") || lower.contains(" pt") {
        return t.err_other.to_owned();
    }
    sentence(message)
}

/// A message as a sentence: capital first letter, full stop.
fn sentence(message: &str) -> String {
    let mut chars = message.trim().chars();
    let mut out: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Money as people read it: "€59.95", "€1,234.50"; another currency after
/// the number ("12.00 USD").
pub(crate) fn money(cents: i64, currency: &str) -> String {
    let negative = cents < 0;
    let cents = cents.unsigned_abs();
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if negative { "-" } else { "" };
    let number = format!("{grouped}.{:02}", cents % 100);
    if currency.eq_ignore_ascii_case("EUR") {
        format!("{sign}€{number}")
    } else {
        format!("{sign}{number} {currency}")
    }
}

/// An amount as typed ("59.95", "59,95", "€ 1.234,50", "60"): cents.
/// `Ok(None)` when empty, `Err` when it is not an amount.
pub(crate) fn parse_amount(raw: &str) -> Result<Option<i64>, ()> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '€')
        .collect();
    let cleaned = cleaned
        .strip_suffix("EUR")
        .or_else(|| cleaned.strip_prefix("EUR"))
        .unwrap_or(&cleaned)
        .to_owned();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if !cleaned
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return Err(());
    }
    // The last separator followed by one or two digits is the decimal
    // point; every other separator groups thousands.
    let (whole, fraction) = match cleaned.rfind(['.', ',']) {
        Some(i) if cleaned.len() - i - 1 <= 2 => (&cleaned[..i], &cleaned[i + 1..]),
        _ => (cleaned.as_str(), ""),
    };
    let whole: String = whole.chars().filter(char::is_ascii_digit).collect();
    if whole.is_empty() && fraction.is_empty() {
        return Err(());
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().map_err(|_| ())?
    };
    let fraction: i64 = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<i64>().map_err(|_| ())? * 10,
        _ => fraction.parse().map_err(|_| ())?,
    };
    whole
        .checked_mul(100)
        .and_then(|w| w.checked_add(fraction))
        .map(Some)
        .ok_or(())
}

/// The amount for an `input`: "59.95" (no currency sign).
fn amount_input(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// A `YYYY-MM-DD` date input; `Ok(None)` when empty.
fn parse_day(raw: &str) -> Result<Option<NaiveDate>, ()> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| ())
}

/// A number of days 1-365; `Ok(None)` when empty.
fn parse_days(raw: &str) -> Result<Option<i32>, ()> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    match raw.parse::<i32>() {
        Ok(days) if (1..=365).contains(&days) => Ok(Some(days)),
        _ => Err(()),
    }
}

/// A form value that must be there (a hidden field the page rendered).
fn required<T: std::str::FromStr>(raw: &str) -> Result<T, ConsoleError> {
    raw.trim().parse().map_err(|_| ConsoleError::stale_form())
}

fn refused(message: &str) -> ConsoleError {
    ConsoleError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
}

/// A case's status in words.
fn status_words(t: &Strings, status: ReturnsStatus) -> &'static str {
    match status {
        ReturnsStatus::Imported => t.status_imported,
        ReturnsStatus::Printed => t.status_printed,
        ReturnsStatus::DroppedOff => t.status_dropped_off,
        ReturnsStatus::PartlyRefunded => t.status_partly_refunded,
        ReturnsStatus::Disputed => t.status_disputed,
        ReturnsStatus::Refunded => t.status_refunded,
        ReturnsStatus::Cancelled => t.status_cancelled,
    }
}

fn status_tone(status: ReturnsStatus) -> Tone {
    match status {
        ReturnsStatus::Refunded => Tone::Good,
        ReturnsStatus::PartlyRefunded | ReturnsStatus::Disputed => Tone::Warn,
        ReturnsStatus::Imported
        | ReturnsStatus::Printed
        | ReturnsStatus::DroppedOff
        | ReturnsStatus::Cancelled => Tone::Neutral,
    }
}

/// A case's status as pills: its status, and "Refund late" when it is.
fn status_pills(t: &Strings, status: ReturnsStatus, overdue: bool) -> Html {
    html! {
        (layout::pill(status_tone(status), status_words(t, status)))
        @if overdue { " " (layout::pill(Tone::Bad, t.refund_late)) }
    }
}

/// A space the admin can see, with what people call it.
#[derive(Debug, Clone)]
struct SpaceName {
    id: Uuid,
    kind: SpaceKind,
    owner_id: Option<Uuid>,
    /// "House", or "Alice's space" for a personal one.
    label: String,
}

/// Who and where, for naming people and spaces on a page.
#[derive(Debug, Default)]
struct Household {
    people: HashMap<Uuid, String>,
    spaces: Vec<SpaceName>,
}

impl Household {
    async fn load(cx: &Console) -> Result<Self, ConsoleError> {
        let (db, actor) = (cx.db(), cx.actor());
        let people: HashMap<Uuid, String> =
            all_pages(|q| async move { people::list(db, actor, &q).await })
                .await?
                .into_iter()
                .map(|p| (p.id, p.display_name))
                .collect();
        let found = all_pages(|q| async move {
            spaces::list(db, actor, Some(SpaceScope::All), false, &q).await
        })
        .await?;
        let mut spaces: Vec<SpaceName> = found
            .into_iter()
            .map(|s| {
                let owner = s.owner_id.and_then(|o| people.get(&o));
                let label = match (s.kind, owner) {
                    (SpaceKind::Personal, Some(name)) => (cx.t().personal_space_of)(name),
                    _ => s.name.clone(),
                };
                SpaceName {
                    id: s.id,
                    kind: s.kind,
                    owner_id: s.owner_id,
                    label,
                }
            })
            .collect();
        // The admin's own space first, then shared spaces, then everyone
        // else's, each by name.
        let me = actor.user_id();
        spaces.sort_by(|a, b| {
            let rank = |s: &SpaceName| match (s.kind, s.owner_id == Some(me)) {
                (SpaceKind::Personal, true) => 0,
                (SpaceKind::Shared, _) => 1,
                (SpaceKind::Personal, false) => 2,
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        Ok(Self { people, spaces })
    }

    fn person(&self, t: &Strings, id: Uuid) -> String {
        if id == thuis_kernel::acting::SYSTEM_USER_ID {
            return t.the_system.to_owned();
        }
        self.people
            .get(&id)
            .cloned()
            .unwrap_or_else(|| t.someone.to_owned())
    }

    fn space(&self, id: Uuid) -> Option<&SpaceName> {
        self.spaces.iter().find(|s| s.id == id)
    }

    fn space_label(&self, id: Uuid) -> &str {
        self.space(id).map_or("—", |s| s.label.as_str())
    }

    /// Where the admin can put a new return: their own space and the
    /// shared spaces.
    fn upload_spaces(&self, me: Uuid) -> impl Iterator<Item = &SpaceName> {
        self.spaces
            .iter()
            .filter(move |s| s.kind == SpaceKind::Shared || s.owner_id == Some(me))
    }
}

/// The two pages of the section, as tabs.
fn tabs(t: &Strings, shops: bool) -> Html {
    html! {
        nav.tabs aria-label=(t.returns_title) {
            a href=(BASE) aria-current=[(!shops).then_some("page")] { (t.tab_returns) }
            a href={ (BASE) "/shops" } aria-current=[shops.then_some("page")] { (t.tab_shops) }
        }
    }
}

// ---------------------------------------------------------------------------
// Uploads (multipart; htmx sends the CSRF token in its header)
// ---------------------------------------------------------------------------

/// A file sent with a form.
#[derive(Debug, Clone)]
struct FilePart {
    name: Option<String>,
    bytes: Bytes,
}

/// A multipart form: its text fields and one file.
#[derive(Debug, Default)]
struct Parts {
    fields: Vec<(String, String)>,
    file: Option<FilePart>,
}

impl Parts {
    /// Reads every part; the file is `file_field` (an empty file input
    /// counts as none). The route's body limit bounds what is read.
    async fn read(mut multipart: Multipart, file_field: &str) -> Result<Self, ConsoleError> {
        let mut parts = Self::default();
        while let Some(field) = multipart.next_field().await.map_err(multipart_error)? {
            let name = field.name().unwrap_or_default().to_owned();
            if name == file_field {
                let file_name = field.file_name().map(str::to_owned);
                let bytes = field.bytes().await.map_err(multipart_error)?;
                if !bytes.is_empty() && parts.file.is_none() {
                    parts.file = Some(FilePart {
                        name: file_name.filter(|n| !n.trim().is_empty()),
                        bytes,
                    });
                }
            } else {
                let value = field.text().await.map_err(multipart_error)?;
                parts.fields.push((name, value));
            }
        }
        Ok(parts)
    }

    fn text(&self, name: &str) -> &str {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map_or("", |(_, v)| v.trim())
    }
}

fn multipart_error(err: MultipartError) -> ConsoleError {
    let t = &strings::EN;
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ConsoleError::new(StatusCode::PAYLOAD_TOO_LARGE, t.err_too_large)
    } else {
        ConsoleError::new(StatusCode::UNPROCESSABLE_ENTITY, t.err_upload_broken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_reads_as_euros() {
        assert_eq!(money(5995, "EUR"), "€59.95");
        assert_eq!(money(123_450, "EUR"), "€1,234.50");
        assert_eq!(money(100_000_000, "EUR"), "€1,000,000.00");
        assert_eq!(money(5, "EUR"), "€0.05");
        assert_eq!(money(1200, "USD"), "12.00 USD");
    }

    #[test]
    fn amounts_as_people_type_them() {
        assert_eq!(parse_amount("59.95"), Ok(Some(5995)));
        assert_eq!(parse_amount("59,95"), Ok(Some(5995)));
        assert_eq!(parse_amount("€ 59,9"), Ok(Some(5990)));
        assert_eq!(parse_amount("60"), Ok(Some(6000)));
        assert_eq!(parse_amount("1.234,50"), Ok(Some(123_450)));
        assert_eq!(parse_amount("1,234.50"), Ok(Some(123_450)));
        assert_eq!(parse_amount("1.234"), Ok(Some(123_400)));
        assert_eq!(parse_amount(" "), Ok(None));
        assert_eq!(parse_amount("12 EUR"), Ok(Some(1200)));
        assert_eq!(parse_amount("abc"), Err(()));
        assert_eq!(parse_amount("-5"), Err(()));
        assert_eq!(parse_amount(","), Err(()));
        assert_eq!(amount_input(5995), "59.95");
    }

    #[test]
    fn days_and_dates() {
        assert_eq!(parse_days("14"), Ok(Some(14)));
        assert_eq!(parse_days(""), Ok(None));
        assert_eq!(parse_days("0"), Err(()));
        assert_eq!(parse_days("366"), Err(()));
        assert_eq!(parse_days("x"), Err(()));
        assert_eq!(
            parse_day("2026-12-14"),
            Ok(NaiveDate::from_ymd_opt(2026, 12, 14))
        );
        assert_eq!(parse_day("14/12/2026"), Err(()));
    }

    #[test]
    fn refusals_in_plain_words() {
        let t = &strings::EN;
        assert_eq!(
            invalid_words(t, "tracking_number must be 6 to 40 letters and digits"),
            t.err_tracking
        );
        assert_eq!(
            invalid_words(
                t,
                "the frame's short side must be 36-2880 pt (scale 800 % to 10 %)"
            ),
            t.err_frame
        );
        assert_eq!(invalid_words(t, "something_new happened"), t.err_other);
        assert_eq!(
            invalid_words(t, "the receipt must be a photo or a PDF"),
            "The receipt must be a photo or a PDF."
        );
    }
}
