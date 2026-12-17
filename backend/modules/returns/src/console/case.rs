//! `/admin/returns/{id}`: one return. Its label exactly as it prints, with
//! Print (and "Print again?" within ten minutes); the refund (its amount,
//! and whether it came); and the note and amount, editable.

use axum::extract::multipart::{Multipart, MultipartRejection};
use axum::extract::{Extension, Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use maud::{Html, html};
use thuis_api::AppState;
use thuis_api::console::layout::{self, Confirm, Tone};
use thuis_api::console::{Console, ConsoleError, ConsoleResult, Fields, time};
use thuis_kernel::files::FileStore;
use thuis_kernel::printing::{self, Hub, PrinterState, PrinterStatus};
use uuid::Uuid;

use super::strings::Strings;
use super::{
    BASE, Household, Parts, amount_input, id, money, parse_amount, plain, refused, show, words,
};
use crate::cases::{self, get_case};
use crate::labels::{self, LabelUpload, SharedRenderer, add_label as add_label_file};
use crate::model::{
    ReturnsCase, ReturnsCaseDetail, ReturnsCaseField, ReturnsCaseUpdate, ReturnsLabel,
    ReturnsPrint, ReturnsPrintRequest, ReturnsPrintStatus, ReturnsWarning, ReturnsWarningKind,
};
use crate::print::{PrintAnswer, print_case};
use crate::rules;

/// Everything the page shows.
struct View {
    detail: ReturnsCaseDetail,
    printer: Option<PrinterStatus>,
    house: Household,
}

impl View {
    async fn load(cx: &Console, case_id: Uuid) -> Result<Self, ConsoleError> {
        let (db, actor) = (cx.db(), cx.actor());
        let detail = get_case(db, actor, case_id).await.map_err(plain)?;
        let printer = if actor.has_permission(printing::PRINT) {
            Some(printing::status(db, actor).await?)
        } else {
            None
        };
        Ok(Self {
            detail,
            printer,
            house: Household::load(cx).await?,
        })
    }
}

fn case_path(id: Uuid) -> String {
    format!("{BASE}/{id}")
}

/// `GET /admin/returns/{id}`.
pub async fn page(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    let view = View::load(&cx, case_id).await?;
    Ok(render(&cx, &view, None))
}

fn render(cx: &Console, view: &View, ask: Option<Asked>) -> Response {
    let t = words(cx);
    let c = &view.detail.case;
    let name = rules::display_name(&c.title, c.notes.as_deref());
    let space = view.house.space_label(c.space_id);
    // The import's name next to the space, when the note names the return.
    let lead = if name == c.title {
        space.to_owned()
    } else {
        format!("{} · {space}", c.title)
    };
    let pills = html! {
        @if c.refund_received_on.is_some() {
            (layout::pill(Tone::Good, t.pill_received))
        } @else if c.printed_at.is_none() {
            (layout::pill(Tone::Neutral, t.not_printed))
        }
    };
    show(
        cx,
        name,
        html! {
            p.crumbs { a href=(BASE) { (t.back_to_returns) } }
            (layout::page_head(name, Some(&lead), pills))
            div.columns.case-top {
                (label_card(cx, view, ask, None))
                (refund_card(cx, t, view))
            }
            (details_card(cx, t, view))
        },
    )
}

// ---------------------------------------------------------------------------
// The label and printing
// ---------------------------------------------------------------------------

/// A print the ten-minute question is about: when it was sent, and whether
/// it came out (`printed`) or is still on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    at: DateTime<Utc>,
    printed: bool,
}

/// The last print, when a new Print would ask first: of this label and
/// frame, on its way or out, less than ten minutes ago (as the module's
/// check).
fn recent_print(c: &ReturnsCase, now: DateTime<Utc>) -> Option<Asked> {
    recent(c.last_print.as_ref(), c.last_print_current, now)
}

fn recent(print: Option<&ReturnsPrint>, current: bool, now: DateTime<Utc>) -> Option<Asked> {
    let print = print.filter(|_| current)?;
    let recent = matches!(
        print.status,
        ReturnsPrintStatus::Submitting
            | ReturnsPrintStatus::Queued
            | ReturnsPrintStatus::Sent
            | ReturnsPrintStatus::Printed
    ) && now - print.created_at < Duration::minutes(rules::REPRINT_CONFIRM_MINUTES);
    recent.then_some(Asked {
        at: print.created_at,
        printed: print.status == ReturnsPrintStatus::Printed,
    })
}

/// The question's words: printed, or sent and not out yet.
fn asked_words(
    t: &Strings,
    asked: Asked,
    now: DateTime<Utc>,
) -> (&'static str, String, &'static str) {
    let minutes = (now - asked.at).num_minutes().max(0);
    if asked.printed {
        (
            t.print_again_title,
            (t.printed_minutes_ago)(minutes),
            t.print_again,
        )
    } else {
        (
            t.send_again_title,
            (t.sent_minutes_ago)(minutes),
            t.send_again,
        )
    }
}

fn print_status_words(t: &Strings, status: ReturnsPrintStatus) -> (&'static str, Tone) {
    match status {
        ReturnsPrintStatus::Submitting => (t.print_submitting, Tone::Neutral),
        ReturnsPrintStatus::Queued => (t.print_queued, Tone::Neutral),
        ReturnsPrintStatus::Sent => (t.print_sent, Tone::Neutral),
        ReturnsPrintStatus::Printed => (t.print_printed, Tone::Good),
        ReturnsPrintStatus::Failed => (t.print_failed, Tone::Bad),
        ReturnsPrintStatus::Expired => (t.print_expired, Tone::Warn),
        ReturnsPrintStatus::Cancelled => (t.print_cancelled, Tone::Warn),
    }
}

fn warning_words(t: &Strings, w: &ReturnsWarning) -> String {
    match w.kind {
        ReturnsWarningKind::SmallerThanActualSize => {
            (t.warn_smaller)(w.scale_percent.unwrap_or(0.0))
        }
        ReturnsWarningKind::LowResolution => t.warn_blurry.to_owned(),
        ReturnsWarningKind::ExtendsBeyondPage => t.warn_outside.to_owned(),
        ReturnsWarningKind::Blank => t.warn_blank.to_owned(),
    }
}

fn printer_words(t: &Strings, state: PrinterState) -> &'static str {
    match state {
        PrinterState::Ready => t.print,
        PrinterState::PrinterOff => t.printer_off,
        PrinterState::ComputerOff => t.computer_off,
        PrinterState::NotSetUp => t.printer_not_set_up,
    }
}

/// The label card (`#label`): also what Print swaps in (htmx), with
/// `notice` after a print and the question when `ask` is set.
fn label_card(cx: &Console, view: &View, ask: Option<Asked>, notice: Option<&str>) -> Html {
    let t = words(cx);
    let c = &view.detail.case;
    html! {
        section.card #label aria-labelledby="label-h" {
            h2 #label-h { (t.label_heading) }
            @if let Some(notice) = notice { (layout::notice(notice)) }
            @match &view.detail.label {
                Some(label) => {
                    (label_preview(t, label))
                    p.file-name.muted { (label.file_name) }
                    @if !label.warnings.is_empty() {
                        ul.warnings {
                            @for w in &label.warnings {
                                li { (warning_words(t, w)) }
                            }
                        }
                    }
                    @let (button, note) = print_controls(cx, t, view, ask);
                    div.button-row.label-actions {
                        (button)
                        a.button.secondary href={ (case_path(c.id)) "/label" } { (t.change_position) }
                    }
                    (note)
                    @if let Some(print) = &c.last_print {
                        @let (words_, tone) = print_status_words(t, print.status);
                        p.last-print {
                            span.muted { (t.last_print) ": " }
                            (layout::pill(tone, words_)) " "
                            span.muted { (layout::ago(cx, print.created_at)) }
                        }
                    }
                }
                None => {
                    (layout::empty(t.no_label, t.no_label_hint))
                    (file_form(cx, &format!("{}/labels", case_path(c.id)), "add-label", "file", t.label_file, t.add_label_file,
                        ".pdf,.png,.jpg,.jpeg,application/pdf,image/png,image/jpeg"))
                }
            }
        }
    }
}

fn label_preview(t: &Strings, label: &ReturnsLabel) -> Html {
    html! {
        figure.label-preview {
            img src={ (BASE) "/labels/" (label.id) "/preview?v=" (label.version) }
                alt=(t.label_alt) width="812" height="1218";
        }
    }
}

/// The Print button (or what stands in for it) and the words under it.
fn print_controls(cx: &Console, t: &Strings, view: &View, ask: Option<Asked>) -> (Html, Html) {
    let c = &view.detail.case;
    let action = format!("{}/print", case_path(c.id));
    let Some(printer) = &view.printer else {
        return (html! {}, html! { p.muted { (t.no_print_permission) } });
    };
    if !printer.ready {
        let hint = if printer.state == PrinterState::NotSetUp {
            t.printer_set_up_first
        } else {
            t.printer_waits_hint
        };
        return (
            html! { button.button #print type="button" disabled { (printer_words(t, printer.state)) } },
            html! { p.hint { (hint) } },
        );
    }
    if let Some(asked) = ask {
        // The server asked: the same label went out less than ten
        // minutes ago.
        let (title, text, again) = asked_words(t, asked, cx.now());
        return (
            print_form(cx, &action, again, true),
            html! {
                p.ask role="alert" { strong { (title) } " " (text) }
            },
        );
    }
    match recent_print(c, cx.now()) {
        Some(asked) => {
            let (title, text, again) = asked_words(t, asked, cx.now());
            let key = Uuid::new_v4().to_string();
            (
                layout::confirm(
                    cx,
                    &Confirm {
                        id: "print-again",
                        // "Print" until a print has come out.
                        open_label: if asked.printed {
                            t.print_again
                        } else {
                            t.print
                        },
                        whose: None,
                        title,
                        text: &text,
                        action: &action,
                        confirm_label: again,
                        danger: false,
                        hidden: &[("key", key), ("confirm", "1".to_owned())],
                    },
                ),
                html! {},
            )
        }
        None => (print_form(cx, &action, t.print, false), html! {}),
    }
}

fn print_form(cx: &Console, action: &str, label: &str, confirm: bool) -> Html {
    html! {
        form.inline method="post" action=(action)
            hx-post=(action) hx-target="#label" hx-swap="outerHTML" hx-disabled-elt="find button" {
            (cx.csrf_field())
            input type="hidden" name="key" value=(Uuid::new_v4());
            @if confirm { input type="hidden" name="confirm" value="1"; }
            button.button #print type="submit" { (label) }
        }
    }
}

/// A form that sends one file (htmx, multipart: the CSRF token goes in the
/// header).
#[allow(clippy::too_many_arguments)]
fn file_form(
    cx: &Console,
    action: &str,
    id: &str,
    field: &str,
    label: &str,
    button: &str,
    accept: &str,
) -> Html {
    let _ = cx;
    let input_id = format!("{id}-file");
    html! {
        form.file-form id=(id) method="post" action=(action) enctype="multipart/form-data"
            hx-post=(action) hx-encoding="multipart/form-data" hx-disabled-elt="find button" {
            div.field {
                label for=(input_id) { (label) }
                input id=(input_id) type="file" name=(field) accept=(accept) required;
            }
            button.button.secondary type="submit" { (button) }
        }
    }
}

// ---------------------------------------------------------------------------
// The refund and the details
// ---------------------------------------------------------------------------

/// The refund card (`#refund`): the amount, and the refund-received mark
/// with its undo.
fn refund_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let c = &view.detail.case;
    let action = format!("{}/refund-received", case_path(c.id));
    let today = time::today(cx.now());
    html! {
        section.card #refund aria-labelledby="refund-h" {
            h2 #refund-h { (t.refund_heading) }
            dl.facts {
                div {
                    dt { (t.field_refund_amount) }
                    dd { @match c.expected_amount_cents {
                        Some(cents) => { (money(cents, &c.currency)) }
                        None => { span.muted { (t.not_filled_in) } }
                    } }
                }
            }
            @match c.refund_received_on {
                None => {
                    form.inline method="post" action=(action) {
                        (cx.csrf_field())
                        input type="hidden" name="version" value=(c.version);
                        input type="hidden" name="received" value="1";
                        button.button type="submit" { (t.mark_received) }
                    }
                }
                Some(day) => {
                    p { ((t.received_on)(&time::day(cx.t(), day, today))) }
                    form.inline method="post" action=(action) {
                        (cx.csrf_field())
                        input type="hidden" name="version" value=(c.version);
                        input type="hidden" name="received" value="0";
                        button.button.secondary type="submit" { (t.undo) }
                    }
                }
            }
        }
    }
}

/// The details card (`#details`): the note and the refund amount.
fn details_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let c = &view.detail.case;
    html! {
        section.card #details aria-labelledby="details-h" {
            h2 #details-h { (t.details_heading) }
            form.form method="post" action=(case_path(c.id)) {
                (cx.csrf_field())
                input type="hidden" name="version" value=(c.version);
                div.form-grid {
                    div.field.wide {
                        label for="f-notes" { (t.field_note) }
                        textarea #f-notes name="notes" rows="3" maxlength="2000" aria-describedby="f-notes-hint" {
                            (c.notes.as_deref().unwrap_or_default())
                        }
                        p.hint #f-notes-hint { (t.field_note_hint) }
                    }
                    div.field {
                        label for="f-expected" { (t.field_refund_amount) }
                        input #f-expected type="text" name="expected" inputmode="decimal" autocomplete="off"
                            value=[c.expected_amount_cents.map(amount_input)] aria-describedby="f-expected-hint";
                        p.hint #f-expected-hint { (t.field_expected_hint) }
                    }
                }
                div.form-actions {
                    button.button type="submit" { (t.save_changes) }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Forms
// ---------------------------------------------------------------------------

/// `POST /admin/returns/{id}` (`version`, `notes`, `expected`): the note
/// and the refund amount; an empty field clears it.
pub async fn save(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let version = form.version()?;
    let mut input = ReturnsCaseUpdate::default();
    // Browsers send a text area's line breaks as CR LF.
    match form.text("notes").replace("\r\n", "\n") {
        notes if notes.trim().is_empty() => input.clear.push(ReturnsCaseField::Notes),
        notes => input.notes = Some(notes),
    }
    match parse_amount(form.text("expected")).map_err(|()| refused(t.err_amount))? {
        Some(cents) => input.expected_amount_cents = Some(cents),
        None => input.clear.push(ReturnsCaseField::ExpectedAmountCents),
    }
    cases::update_case(cx.db(), cx.actor(), cx.now(), case_id, version, input)
        .await
        .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=saved", case_path(case_id))))
}

/// `POST /admin/returns/{id}/refund-received` (`version`, `received`:
/// `1` marks the refund as received, `0` undoes it).
pub async fn refund_received(
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    let version = form.version()?;
    let received = match form.text("received") {
        "1" => true,
        "0" => false,
        _ => return Err(ConsoleError::stale_form()),
    };
    let input = ReturnsCaseUpdate {
        refund_received: Some(received),
        ..ReturnsCaseUpdate::default()
    };
    cases::update_case(cx.db(), cx.actor(), cx.now(), case_id, version, input)
        .await
        .map_err(plain)?;
    let done = if received {
        "refund-received"
    } else {
        "refund-waiting"
    };
    Ok(cx.redirect(&format!("{}?done={done}#refund", case_path(case_id))))
}

/// `POST /admin/returns/{id}/print` (`key`, `confirm`).
pub async fn print(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let key = match form.text("key") {
        "" => Uuid::new_v4().to_string(),
        key => key.to_owned(),
    };
    let hub = state.services().require::<Hub>()?;
    let store = state.services().require::<FileStore>()?;
    let answer = print_case(
        cx.db(),
        cx.actor(),
        &hub,
        &store,
        renderer.as_ref(),
        state.clock().now(),
        case_id,
        &key,
        ReturnsPrintRequest {
            copies: Some(1),
            confirm: Some(form.text("confirm") == "1"),
        },
    )
    .await
    .map_err(plain)?;
    match answer {
        PrintAnswer::Queued(result) => {
            let done = if result.printer.ready {
                "print-sent"
            } else {
                "print-waiting"
            };
            if cx.is_htmx() {
                let view = View::load(&cx, case_id).await?;
                return Ok(label_card(&cx, &view, None, (t.done)(done)).into_response());
            }
            Ok(cx.redirect(&format!("{}?done={done}", case_path(case_id))))
        }
        PrintAnswer::RecentlyPrinted { printed_at, status } => {
            let view = View::load(&cx, case_id).await?;
            let asked = Asked {
                at: printed_at,
                printed: status == ReturnsPrintStatus::Printed,
            };
            if cx.is_htmx() {
                return Ok(label_card(&cx, &view, Some(asked), None).into_response());
            }
            Ok(render(&cx, &view, Some(asked)))
        }
    }
}

/// `POST /admin/returns/{id}/labels` (multipart: `file`): a new label for
/// the return, then its frame.
pub async fn add_label(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path(raw): Path<String>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let parts = Parts::read(multipart.map_err(|_| ConsoleError::stale_form())?, "file").await?;
    let file = parts.file.ok_or_else(|| refused(t.choose_file))?;
    let store = state.services().require::<FileStore>()?;
    let (upload, media) = LabelUpload::new(file.bytes, file.name).map_err(plain)?;
    add_label_file(
        cx.db(),
        cx.actor(),
        &store,
        renderer.as_ref(),
        state.clock().now(),
        case_id,
        upload,
        media,
    )
    .await
    .map_err(plain)?;
    Ok(cx.redirect(&format!("{}/label", case_path(case_id))))
}

/// `GET /admin/returns/labels/{id}/preview`: the label exactly as it
/// prints (the page asks with `?v=<label version>`).
pub async fn label_picture(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let label_id = id(&raw)?;
    let store = state.services().require::<FileStore>()?;
    let (png, _) = labels::label_preview(cx.db(), cx.actor(), &store, renderer.as_ref(), label_id)
        .await
        .map_err(plain)?;
    Ok(png_response(png, "private, max-age=3600"))
}

/// A PNG with its cache rule.
pub(super) fn png_response(png: bytes::Bytes, cache: &'static str) -> Response {
    let mut response = (StatusCode::OK, png).into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_counts_ten_minutes() {
        let now = Utc::now();
        let print = |minutes: i64, status| ReturnsPrint {
            id: Uuid::nil(),
            case_id: Uuid::nil(),
            label_id: Uuid::nil(),
            print_job_id: None,
            status,
            copies: 1,
            created_by: Uuid::nil(),
            created_at: now - Duration::minutes(minutes),
            updated_at: now,
        };
        let printed = recent(Some(&print(3, ReturnsPrintStatus::Printed)), true, now).unwrap();
        assert!(printed.printed);
        let waiting = recent(Some(&print(1, ReturnsPrintStatus::Queued)), true, now).unwrap();
        assert!(!waiting.printed, "on its way: \"Send it again?\"");
        let (_, text, again) = asked_words(&super::super::strings::EN, waiting, now);
        assert!(text.contains("hasn't come out yet"), "{text}");
        assert_eq!(again, "Send again");
        assert!(recent(Some(&print(11, ReturnsPrintStatus::Printed)), true, now).is_none());
        assert!(recent(Some(&print(3, ReturnsPrintStatus::Failed)), true, now).is_none());
        // Another label or a moved frame since: no question.
        assert!(recent(Some(&print(3, ReturnsPrintStatus::Printed)), false, now).is_none());
        assert!(recent(None, true, now).is_none());
    }
}
