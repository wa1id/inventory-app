//! `/admin/returns/{id}`: one return. Its label exactly as it prints, with
//! Print (and "Print again?" within ten minutes); the money; what happened
//! next (dropped off with an optional receipt, money received, dispute,
//! cancel, reopen); the details, editable; the receipt; and the timeline
//! with who did what.

use axum::extract::multipart::{Multipart, MultipartRejection};
use axum::extract::{Extension, Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use maud::{Html, html};
use thuis_api::AppState;
use thuis_api::console::layout::{self, Confirm, Tone};
use thuis_api::console::{Console, ConsoleError, ConsoleResult, Fields, all_pages, time};
use thuis_kernel::files::{self, FileRecord, FileStore, NewFile};
use thuis_kernel::printing::{self, Hub, PrinterState, PrinterStatus};
use thuis_kernel::{Error, PageQuery};
use uuid::Uuid;

use super::list::due_words;
use super::strings::Strings;
use super::{
    BASE, FilePart, Household, Parts, amount_input, id, money, parse_amount, parse_day, parse_days,
    plain, refused, required, show, status_pills, words,
};
use crate::cases::{self, get_case};
use crate::labels::{self, LabelUpload, SharedRenderer, add_label as add_label_file};
use crate::model::{
    ReturnsAction, ReturnsCancel, ReturnsCarrier, ReturnsCase, ReturnsCaseDetail, ReturnsCaseField,
    ReturnsCaseUpdate, ReturnsDispute, ReturnsDropOff, ReturnsLabel, ReturnsPrint,
    ReturnsPrintRequest, ReturnsPrintStatus, ReturnsReceipt, ReturnsRefund, ReturnsReminderKind,
    ReturnsTimelineEntry, ReturnsTimelineKind, ReturnsWarning, ReturnsWarningKind,
};
use crate::print::{PrintAnswer, print_case};
use crate::rules;

/// Everything the page shows.
struct View {
    detail: ReturnsCaseDetail,
    timeline: Vec<ReturnsTimelineEntry>,
    printer: Option<PrinterStatus>,
    receipt: Option<FileRecord>,
    house: Household,
}

impl View {
    async fn load(cx: &Console, case_id: Uuid) -> Result<Self, ConsoleError> {
        let (db, actor, now) = (cx.db(), cx.actor(), cx.now());
        let detail = get_case(db, actor, now, case_id).await.map_err(plain)?;
        let timeline =
            all_pages(|q: PageQuery| async move { cases::timeline(db, actor, case_id, &q).await })
                .await
                .map_err(plain)?;
        let printer = if actor.has_permission(printing::PRINT) {
            Some(printing::status(db, actor).await?)
        } else {
            None
        };
        let receipt = cases::receipt(db, actor, None, case_id)
            .await
            .map_err(plain)?
            .map(|(record, _)| record);
        Ok(Self {
            detail,
            timeline,
            printer,
            receipt,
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
    let space = view.house.space(c.space_id);
    let shared = space.is_some_and(|s| s.kind == thuis_kernel::SpaceKind::Shared);
    let mut lead = Vec::new();
    if let Some(shop) = &c.shop {
        lead.push(shop.name.clone());
    }
    lead.push(view.house.space_label(c.space_id).to_owned());
    if shared {
        lead.push((t.handled_by)(&view.house.person(t, c.owner_id)));
    }
    let lead = lead.join(" · ");
    show(
        cx,
        &c.title,
        html! {
            p.crumbs { a href=(BASE) { (t.back_to_returns) } }
            (layout::page_head(&c.title, Some(&lead), status_pills(t, c.status, c.overdue)))
            div.columns.case-top {
                (label_card(cx, view, ask, None))
                div.stack {
                    (money_card(cx, t, view))
                    (actions_card(cx, t, view))
                    @if c.dropped_off_on.is_some() || view.receipt.is_some() {
                        (receipt_card(cx, t, view))
                    }
                }
            }
            (details_card(cx, t, view))
            (timeline_card(cx, t, view))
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
    let open = rules::is_open(c.status);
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
                    @if open {
                        @let (button, note) = print_controls(cx, t, view, ask);
                        div.button-row.label-actions {
                            (button)
                            a.button.secondary href={ (case_path(c.id)) "/label" } { (t.change_position) }
                        }
                        (note)
                    } @else {
                        p.muted { (t.closed_no_print) }
                    }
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
                    @if open {
                        (layout::empty(t.no_label, t.no_label_hint))
                        (file_form(cx, &format!("{}/labels", case_path(c.id)), "add-label", "file", t.label_file, t.add_label_file,
                            ".pdf,.png,.jpg,.jpeg,application/pdf,image/png,image/jpeg"))
                    } @else {
                        p.muted { (t.no_label) }
                    }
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
// Money, actions, receipt
// ---------------------------------------------------------------------------

fn money_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let c = &view.detail.case;
    let today = time::today(cx.now());
    let (due, tone) = due_words(cx, t, c);
    html! {
        section.card aria-labelledby="money-h" {
            h2 #money-h { (t.money_heading) }
            dl.facts {
                div {
                    dt { (t.expected_back) }
                    dd { @match c.expected_amount_cents {
                        Some(cents) => { (money(cents, &c.currency)) }
                        None => { span.muted { (t.amount_unknown) } }
                    } }
                }
                div {
                    dt { (t.received) }
                    dd { (money(c.refunded_amount_cents, &c.currency)) }
                }
                @if rules::is_open(c.status) {
                    @if let Some(waiting) = c.waiting_amount_cents {
                        div {
                            dt { (t.still_waiting) }
                            dd.big { (money(waiting, &c.currency)) }
                        }
                    }
                }
            }
            @if !due.is_empty() {
                p class=(if tone == Tone::Bad { "problem" } else { "" }) { (due) }
            }
            @if rules::is_open(c.status) {
                @match c.refund_due_on {
                    Some(day) => {
                        p.hint {
                            ((t.refund_due_line)(&time::day(cx.t(), day, today), c.refund_days))
                        }
                    }
                    None => { p.hint { ((t.refund_due_after_drop_off)(c.refund_days)) } }
                }
            }
        }
    }
}

/// A button that opens a dialog with a form of its own fields.
struct FormDialog<'a> {
    id: &'a str,
    open_label: &'a str,
    title: &'a str,
    text: &'a str,
    action: String,
    confirm_label: &'a str,
    danger: bool,
    /// Sent by htmx as multipart (it holds a file input).
    multipart: bool,
}

fn form_dialog(cx: &Console, d: &FormDialog<'_>, fields: Html) -> Html {
    let t = words(cx);
    let title_id = format!("{}-title", d.id);
    let text_id = format!("{}-text", d.id);
    let form_id = format!("{}-form", d.id);
    let open_class = if d.danger {
        "button danger"
    } else {
        "button secondary"
    };
    let confirm_class = if d.danger { "button danger" } else { "button" };
    html! {
        button class=(open_class) type="button" data-dialog=(d.id) aria-haspopup="dialog" { (d.open_label) }
        dialog id=(d.id) aria-labelledby=(title_id) aria-describedby=(text_id) {
            h2 id=(title_id) { (d.title) }
            p id=(text_id) { (d.text) }
            @if d.multipart {
                form.form id=(form_id) method="post" action=(d.action) enctype="multipart/form-data"
                    hx-post=(d.action) hx-encoding="multipart/form-data" hx-disabled-elt="find button" {
                    (fields)
                }
            } @else {
                form.form id=(form_id) method="post" action=(d.action) {
                    (cx.csrf_field())
                    (fields)
                }
            }
            div.dialog-actions {
                form method="dialog" {
                    button.button.secondary type="submit" { (t.cancel) }
                }
                button class=(confirm_class) type="submit" form=(form_id) { (d.confirm_label) }
            }
        }
    }
}

fn actions_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let c = &view.detail.case;
    let base = case_path(c.id);
    let today = time::today(cx.now());
    let today_input = today.format("%Y-%m-%d").to_string();
    let version = c.version.to_string();
    // What the module allows now (the same list the app gets); Print has
    // its own place on the label card.
    let can = |action: ReturnsAction| c.actions.contains(&action);
    let any = c.actions.iter().any(|a| *a != ReturnsAction::Print);
    html! {
        section.card aria-labelledby="actions-h" {
            h2 #actions-h { (t.actions_heading) }
            @if !any {
                p.muted { (t.nothing_to_do) }
            } @else {
                div.button-row role="group" aria-labelledby="actions-h" {
                    @if can(ReturnsAction::DropOff) {
                        (form_dialog(cx, &FormDialog {
                            id: "drop-off",
                            open_label: t.dropped_off_button,
                            title: t.dropped_off_title,
                            text: t.dropped_off_text,
                            action: format!("{base}/drop-off"),
                            confirm_label: t.save,
                            danger: false,
                            multipart: true,
                        }, html! {
                            input type="hidden" name="version" value=(version);
                            div.field {
                                label for="drop-off-day" { (t.field_day) }
                                input #drop-off-day type="date" name="dropped_off_on" value=(today_input) max=(today_input) required;
                            }
                            div.field {
                                label for="drop-off-receipt" { (t.field_receipt) }
                                input #drop-off-receipt type="file" name="receipt" accept="image/*,application/pdf" aria-describedby="drop-off-receipt-hint";
                                p.hint #drop-off-receipt-hint { (t.field_receipt_hint) }
                            }
                        }))
                    }
                    @if can(ReturnsAction::Refund) {
                        (form_dialog(cx, &FormDialog {
                            id: "refund",
                            open_label: t.refunded_button,
                            title: t.refunded_title,
                            text: t.refunded_text,
                            action: format!("{base}/refund"),
                            confirm_label: t.save,
                            danger: false,
                            multipart: false,
                        }, html! {
                            input type="hidden" name="version" value=(version);
                            div.field {
                                label for="refund-amount" { (t.field_amount) }
                                input #refund-amount type="text" name="amount" inputmode="decimal" autocomplete="off" required
                                    value=[c.waiting_amount_cents.filter(|w| *w > 0).map(amount_input)];
                            }
                            div.field {
                                label for="refund-day" { (t.field_day) }
                                input #refund-day type="date" name="refunded_on" value=(today_input) max=(today_input) required;
                            }
                        }))
                    }
                    @if can(ReturnsAction::Dispute) {
                        (form_dialog(cx, &FormDialog {
                            id: "dispute",
                            open_label: t.dispute_button,
                            title: t.dispute_title,
                            text: t.dispute_text,
                            action: format!("{base}/dispute"),
                            confirm_label: t.dispute_button,
                            danger: false,
                            multipart: false,
                        }, html! {
                            input type="hidden" name="version" value=(version);
                            div.field {
                                label for="dispute-day" { (t.field_day) }
                                input #dispute-day type="date" name="disputed_on" value=(today_input) max=(today_input) required;
                            }
                            div.field {
                                label for="dispute-note" { (t.field_note) }
                                textarea #dispute-note name="note" rows="3" maxlength="500" {}
                            }
                        }))
                    }
                    @if can(ReturnsAction::Reopen) {
                        (layout::action_button(cx, &format!("{base}/reopen"), t.reopen_button, "button secondary", None,
                            &[("version", version.clone())]))
                    }
                    @if can(ReturnsAction::Cancel) {
                        (form_dialog(cx, &FormDialog {
                            id: "cancel-return",
                            open_label: t.cancel_button,
                            title: t.cancel_title,
                            text: t.cancel_text,
                            action: format!("{base}/cancel"),
                            confirm_label: t.cancel_button,
                            danger: true,
                            multipart: false,
                        }, html! {
                            input type="hidden" name="version" value=(version);
                            div.field {
                                label for="cancel-note" { (t.field_note) }
                                textarea #cancel-note name="note" rows="3" maxlength="500" {}
                            }
                        }))
                    }
                }
            }
        }
    }
}

/// Whether a browser shows this file type as a picture.
fn shows_inline(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/webp")
}

fn receipt_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let base = case_path(view.detail.case.id);
    html! {
        section.card #receipt aria-labelledby="receipt-h" {
            h2 #receipt-h { (t.receipt_heading) }
            @match &view.receipt {
                Some(file) => {
                    @if shows_inline(&file.mime) {
                        p { a href={ (base) "/receipt" } { img.receipt src={ (base) "/receipt" } alt=(t.receipt_alt); } }
                    } @else {
                        p { a href={ (base) "/receipt" } { (t.open_receipt) } " " span.muted { "(" (file.name) ")" } }
                    }
                    (layout::confirm(cx, &Confirm {
                        id: "remove-receipt",
                        open_label: t.remove_receipt,
                        whose: None,
                        title: t.remove_receipt_title,
                        text: t.remove_receipt_text,
                        action: &format!("{base}/receipt/remove"),
                        confirm_label: t.remove_receipt,
                        danger: true,
                        hidden: &[],
                    }))
                }
                None => {
                    p.muted { (t.no_receipt) }
                    (file_form(cx, &format!("{base}/receipt"), "add-receipt", "receipt", t.field_receipt, t.add_receipt,
                        "image/*,application/pdf"))
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Details
// ---------------------------------------------------------------------------

const CARRIERS: [ReturnsCarrier; 8] = [
    ReturnsCarrier::Bpost,
    ReturnsCarrier::Postnl,
    ReturnsCarrier::Dhl,
    ReturnsCarrier::Dpd,
    ReturnsCarrier::Gls,
    ReturnsCarrier::Ups,
    ReturnsCarrier::Fedex,
    ReturnsCarrier::Other,
];

fn carrier_name(t: &Strings, carrier: ReturnsCarrier) -> &'static str {
    match carrier {
        ReturnsCarrier::Bpost => "bpost",
        ReturnsCarrier::Postnl => "PostNL",
        ReturnsCarrier::Dhl => "DHL",
        ReturnsCarrier::Dpd => "DPD",
        ReturnsCarrier::Gls => "GLS",
        ReturnsCarrier::Ups => "UPS",
        ReturnsCarrier::Fedex => "FedEx",
        ReturnsCarrier::Other => t.carrier_other,
    }
}

/// The carrier's own page for a tracking number (letters and digits
/// only, as stored).
pub(crate) fn tracking_url(carrier: Option<ReturnsCarrier>, number: &str) -> Option<String> {
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(match carrier? {
        ReturnsCarrier::Bpost => {
            format!("https://track.bpost.cloud/btr/web/#/search?itemCode={number}&lang=en")
        }
        ReturnsCarrier::Postnl => format!("https://postnl.nl/tracktrace/?B={number}&D=BE&T=C"),
        ReturnsCarrier::Dhl => {
            format!("https://www.dhl.com/be-en/home/tracking.html?tracking-id={number}")
        }
        ReturnsCarrier::Dpd => format!("https://tracking.dpd.de/status/en_BE/parcel/{number}"),
        ReturnsCarrier::Gls => {
            format!("https://gls-group.com/BE/en/parcel-tracking?match={number}")
        }
        ReturnsCarrier::Ups => format!("https://www.ups.com/track?tracknum={number}"),
        ReturnsCarrier::Fedex => format!("https://www.fedex.com/fedextrack/?trknbr={number}"),
        ReturnsCarrier::Other => return None,
    })
}

fn day_input(day: Option<NaiveDate>) -> Option<String> {
    day.map(|d| d.format("%Y-%m-%d").to_string())
}

fn details_card(cx: &Console, t: &Strings, view: &View) -> Html {
    let c = &view.detail.case;
    let today_input = time::today(cx.now()).format("%Y-%m-%d").to_string();
    let track = c
        .tracking_number
        .as_deref()
        .and_then(|n| tracking_url(c.carrier, n));
    let shop_days = c
        .refund_days_override
        .map_or(c.refund_days, |_| c.refund_days);
    html! {
        section.card #details aria-labelledby="details-h" {
            h2 #details-h { (t.details_heading) }
            form.form method="post" action=(case_path(c.id)) {
                (cx.csrf_field())
                input type="hidden" name="version" value=(c.version);
                div.form-grid {
                    div.field {
                        label for="f-title" { (t.field_title) }
                        input #f-title type="text" name="title" value=(c.title) maxlength="120" required;
                    }
                    div.field {
                        label for="f-shop" { (t.field_shop) }
                        input #f-shop type="text" name="shop" value=[c.shop.as_ref().map(|s| s.name.as_str())] maxlength="80" autocomplete="off";
                    }
                    div.field {
                        label for="f-order" { (t.field_order) }
                        input #f-order type="text" name="order_ref" value=[c.order_ref.as_deref()] maxlength="80" autocomplete="off";
                    }
                    div.field {
                        label for="f-tracking" { (t.field_tracking) }
                        input #f-tracking type="text" name="tracking_number" value=[c.tracking_number.as_deref()] maxlength="60" autocomplete="off" spellcheck="false";
                        @if let Some(url) = &track {
                            p.hint { a href=(url) rel="noopener noreferrer" target="_blank" { (t.track_parcel) } }
                        }
                    }
                    div.field {
                        label for="f-carrier" { (t.field_carrier) }
                        select #f-carrier name="carrier" {
                            option value="" selected[c.carrier.is_none()] { (t.carrier_none) }
                            @for carrier in CARRIERS {
                                option value=(carrier.as_str()) selected[c.carrier == Some(carrier)] { (carrier_name(t, carrier)) }
                            }
                        }
                    }
                    div.field {
                        label for="f-expected" { (t.field_expected) }
                        input #f-expected type="text" name="expected" inputmode="decimal" autocomplete="off"
                            value=[c.expected_amount_cents.map(amount_input)] aria-describedby="f-expected-hint";
                        p.hint #f-expected-hint { (t.field_expected_hint) }
                    }
                    div.field {
                        label for="f-requested" { (t.field_requested_on) }
                        input #f-requested type="date" name="requested_on" value=(c.requested_on.format("%Y-%m-%d")) max=(today_input) required;
                    }
                    div.field {
                        label for="f-drop-by" { (t.field_drop_off_by) }
                        // The day as shown: saving it unchanged leaves a
                        // day from the shop following the shop.
                        input type="hidden" name="drop_off_by_was" value=[day_input(c.drop_off_by)];
                        @if c.drop_off_by.is_some() && !c.drop_off_by_set {
                            input #f-drop-by type="date" name="drop_off_by" value=[day_input(c.drop_off_by)] aria-describedby="f-drop-by-hint";
                            p.hint #f-drop-by-hint { (t.field_drop_off_by_from_shop) }
                        } @else {
                            input #f-drop-by type="date" name="drop_off_by" value=[day_input(c.drop_off_by)];
                        }
                    }
                    div.field {
                        label for="f-days" { (t.field_refund_days) }
                        input #f-days type="number" name="refund_days" min="1" max="365" inputmode="numeric"
                            value=[c.refund_days_override] placeholder=(shop_days) aria-describedby="f-days-hint";
                        p.hint #f-days-hint { ((t.field_refund_days_hint)(shop_days)) }
                    }
                    @if let Some(day) = c.dropped_off_on {
                        div.field {
                            label for="f-dropped" { (t.field_dropped_off_on) }
                            input #f-dropped type="date" name="dropped_off_on" value=(day.format("%Y-%m-%d")) max=(today_input);
                        }
                    }
                    @if let Some(day) = c.refunded_on {
                        div.field {
                            label for="f-refunded" { (t.field_refunded_on) }
                            input #f-refunded type="date" name="refunded_on" value=(day.format("%Y-%m-%d")) max=(today_input);
                        }
                    }
                    div.field.wide {
                        label for="f-notes" { (t.field_notes) }
                        textarea #f-notes name="notes" rows="3" maxlength="2000" { (c.notes.as_deref().unwrap_or_default()) }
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
// Timeline
// ---------------------------------------------------------------------------

fn event_words(cx: &Console, t: &Strings, e: &ReturnsTimelineEntry) -> String {
    let today = time::today(cx.now());
    let amount = || {
        e.amount_cents
            .map(|a| money(a, e.currency.as_deref().unwrap_or("EUR")))
            .unwrap_or_default()
    };
    match e.kind {
        ReturnsTimelineKind::Imported => t.ev_imported.to_owned(),
        ReturnsTimelineKind::Created => t.ev_created.to_owned(),
        ReturnsTimelineKind::LabelAdded => t.ev_label_added.to_owned(),
        ReturnsTimelineKind::CropChanged => t.ev_crop_changed.to_owned(),
        ReturnsTimelineKind::PrintRequested => t.ev_print_requested.to_owned(),
        ReturnsTimelineKind::Printed => t.ev_printed.to_owned(),
        ReturnsTimelineKind::PrintFailed => t.ev_print_failed.to_owned(),
        ReturnsTimelineKind::DroppedOff => (t.ev_dropped_off)(
            &e.date
                .map(|d| time::day(cx.t(), d, today))
                .unwrap_or_default(),
        ),
        ReturnsTimelineKind::Refunded => (t.ev_refunded)(&amount()),
        ReturnsTimelineKind::PartlyRefunded => (t.ev_partly_refunded)(&amount()),
        ReturnsTimelineKind::Disputed => t.ev_disputed.to_owned(),
        ReturnsTimelineKind::Cancelled => t.ev_cancelled.to_owned(),
        ReturnsTimelineKind::Reopened => t.ev_reopened.to_owned(),
        ReturnsTimelineKind::Edited => t.ev_edited.to_owned(),
        ReturnsTimelineKind::ReminderSent => match e.reminder_kind {
            Some(ReturnsReminderKind::DropOffDue) => t.ev_reminder_drop_off.to_owned(),
            Some(ReturnsReminderKind::RefundDue) => t.ev_reminder_refund_due.to_owned(),
            Some(ReturnsReminderKind::RefundOverdue) => t.ev_reminder_refund_late.to_owned(),
            None => t.ev_reminder.to_owned(),
        },
    }
}

fn timeline_card(cx: &Console, t: &Strings, view: &View) -> Html {
    html! {
        section.card aria-labelledby="timeline-h" {
            h2 #timeline-h { (t.timeline_heading) }
            ol.timeline {
                @for e in view.timeline.iter().rev() {
                    li {
                        span.when { (layout::moment(cx, e.occurred_at)) }
                        span.what {
                            strong { (view.house.person(t, e.actor_id)) } " · " (event_words(cx, t, e))
                            @if let Some(note) = &e.note { br; q { (note) } }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// `POST /admin/returns/{id}`: the details.
pub async fn save(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let version = form.version()?;
    let mut input = ReturnsCaseUpdate {
        title: Some(form.text("title").to_owned()),
        ..ReturnsCaseUpdate::default()
    };
    let text = |name: &str, field: ReturnsCaseField, clear: &mut Vec<ReturnsCaseField>| {
        let value = form.text(name);
        if value.is_empty() {
            clear.push(field);
            None
        } else {
            Some(value.to_owned())
        }
    };
    let mut clear = Vec::new();
    input.shop_name = text("shop", ReturnsCaseField::Shop, &mut clear);
    input.order_ref = text("order_ref", ReturnsCaseField::OrderRef, &mut clear);
    input.tracking_number = text(
        "tracking_number",
        ReturnsCaseField::TrackingNumber,
        &mut clear,
    );
    input.notes = text("notes", ReturnsCaseField::Notes, &mut clear);
    match form.text("carrier") {
        "" => clear.push(ReturnsCaseField::Carrier),
        raw => {
            input.carrier = Some(ReturnsCarrier::parse(raw).ok_or_else(ConsoleError::stale_form)?);
        }
    }
    match parse_amount(form.text("expected")).map_err(|()| refused(t.err_amount))? {
        Some(cents) => input.expected_amount_cents = Some(cents),
        None => clear.push(ReturnsCaseField::ExpectedAmountCents),
    }
    input.requested_on = Some(
        parse_day(form.text("requested_on"))
            .ok()
            .flatten()
            .ok_or_else(|| refused(t.err_day))?,
    );
    // The drop-off day goes only when the person changed it: the form
    // always holds the day shown, and sending a day from the shop back
    // would make it one the person chose, which no longer follows the
    // shop or the request day.
    let shown = parse_day(form.text("drop_off_by_was")).map_err(|()| ConsoleError::stale_form())?;
    match parse_day(form.text("drop_off_by")).map_err(|()| refused(t.err_day))? {
        day if day == shown => {}
        Some(day) => input.drop_off_by = Some(day),
        None => clear.push(ReturnsCaseField::DropOffBy),
    }
    match parse_days(form.text("refund_days")).map_err(|()| refused(t.err_days))? {
        Some(days) => input.refund_days = Some(days),
        None => clear.push(ReturnsCaseField::RefundDays),
    }
    input.dropped_off_on =
        parse_day(form.text("dropped_off_on")).map_err(|()| refused(t.err_day))?;
    input.refunded_on = parse_day(form.text("refunded_on")).map_err(|()| refused(t.err_day))?;
    input.clear = clear;
    cases::update_case(cx.db(), cx.actor(), cx.now(), case_id, version, input)
        .await
        .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=saved", case_path(case_id))))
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

/// The version field of a multipart form.
fn version_of(parts: &Parts) -> Result<i32, ConsoleError> {
    required(parts.text("version"))
}

/// Stores an uploaded receipt in the case's space; its file id.
async fn store_receipt(
    state: &AppState,
    cx: &Console,
    space_id: Uuid,
    file: FilePart,
) -> Result<FileRecord, ConsoleError> {
    let store = state.services().require::<FileStore>()?;
    let staged = store.stage_bytes(&file.bytes).await.map_err(plain)?;
    let mut tx = cx.db().begin().await?;
    let decision = files::check_upload(&mut tx, cx.actor(), space_id)
        .await
        .map_err(plain)?;
    let record = files::upload(
        &mut tx,
        &store,
        staged,
        NewFile {
            space_id,
            name: file.name.as_deref(),
            owner: Some(crate::store::CASE),
        },
        &decision,
    )
    .await
    .map_err(plain)?;
    tx.commit().await?;
    Ok(record)
}

/// Takes back a receipt file that could not be linked (best effort).
async fn forget_file(cx: &Console, file: &FileRecord) {
    let result: Result<(), Error> = async {
        let mut tx = cx.db().begin().await?;
        files::delete(&mut tx, cx.actor(), file.id, file.version).await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(file = %file.id, error = %e, "could not remove an unused receipt");
    }
}

/// `POST /admin/returns/{id}/drop-off` (multipart: `version`,
/// `dropped_off_on`, optional `receipt`).
pub async fn drop_off(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let parts = Parts::read(
        multipart.map_err(|_| ConsoleError::stale_form())?,
        "receipt",
    )
    .await?;
    let version = version_of(&parts)?;
    let day = parse_day(parts.text("dropped_off_on")).map_err(|()| refused(t.err_day))?;
    let receipt = match parts.file {
        Some(file) => {
            let case = get_case(cx.db(), cx.actor(), cx.now(), case_id)
                .await
                .map_err(plain)?;
            Some(store_receipt(&state, &cx, case.case.space_id, file).await?)
        }
        None => None,
    };
    let result = cases::drop_off(
        cx.db(),
        cx.actor(),
        cx.now(),
        case_id,
        version,
        ReturnsDropOff {
            dropped_off_on: day,
            receipt_file_id: receipt.as_ref().map(|r| r.id),
        },
    )
    .await;
    if let Err(err) = result {
        if let Some(file) = &receipt {
            forget_file(&cx, file).await;
        }
        return Err(plain(err));
    }
    Ok(cx.redirect(&format!("{}?done=dropped-off", case_path(case_id))))
}

/// `POST /admin/returns/{id}/receipt` (multipart: `receipt`).
pub async fn add_receipt(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
    multipart: Result<Multipart, MultipartRejection>,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let parts = Parts::read(
        multipart.map_err(|_| ConsoleError::stale_form())?,
        "receipt",
    )
    .await?;
    let file = parts.file.ok_or_else(|| refused(t.choose_file))?;
    let case = get_case(cx.db(), cx.actor(), cx.now(), case_id)
        .await
        .map_err(plain)?;
    let record = store_receipt(&state, &cx, case.case.space_id, file).await?;
    if let Err(err) = cases::set_receipt(
        cx.db(),
        cx.actor(),
        cx.now(),
        case_id,
        ReturnsReceipt { file_id: record.id },
    )
    .await
    {
        forget_file(&cx, &record).await;
        return Err(plain(err));
    }
    Ok(cx.redirect(&format!("{}?done=receipt-added", case_path(case_id))))
}

/// `POST /admin/returns/{id}/receipt/remove`.
pub async fn remove_receipt(
    cx: Console,
    Path(raw): Path<String>,
    _form: Fields,
) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    cases::remove_receipt(cx.db(), cx.actor(), case_id)
        .await
        .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=receipt-removed", case_path(case_id))))
}

/// `GET /admin/returns/{id}/receipt`: the receipt file (pictures shown,
/// anything else downloaded).
pub async fn receipt(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    let store = state.services().require::<FileStore>()?;
    let (record, bytes) = cases::receipt(cx.db(), cx.actor(), Some(&store), case_id)
        .await
        .map_err(plain)?
        .ok_or_else(|| ConsoleError::from(Error::not_found("receipt")))?;
    let mut response = bytes.unwrap_or_default().into_response();
    let headers = response.headers_mut();
    let mime = HeaderValue::from_str(&record.mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    headers.insert(CONTENT_TYPE, mime);
    let disposition = files::name::content_disposition(&record.name);
    let disposition = if shows_inline(&record.mime) {
        disposition.replacen("attachment", "inline", 1)
    } else {
        disposition
    };
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(CONTENT_DISPOSITION, value);
    }
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(response)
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

/// `POST /admin/returns/{id}/refund` (`version`, `amount`, `refunded_on`).
pub async fn refund(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let version = form.version()?;
    let amount = parse_amount(form.text("amount"))
        .map_err(|()| refused(t.err_amount))?
        .ok_or_else(|| refused(t.err_amount))?;
    if amount <= 0 {
        return Err(refused(t.err_amount_zero));
    }
    let day = parse_day(form.text("refunded_on")).map_err(|()| refused(t.err_day))?;
    cases::refund(
        cx.db(),
        cx.actor(),
        cx.now(),
        case_id,
        version,
        ReturnsRefund {
            amount_cents: amount,
            currency: None,
            refunded_on: day,
        },
    )
    .await
    .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=refunded", case_path(case_id))))
}

/// `POST /admin/returns/{id}/dispute` (`version`, `disputed_on`, `note`).
pub async fn dispute(
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let version = form.version()?;
    let day = parse_day(form.text("disputed_on")).map_err(|()| refused(t.err_day))?;
    let note = Some(form.text("note").to_owned()).filter(|n| !n.is_empty());
    cases::dispute(
        cx.db(),
        cx.actor(),
        cx.now(),
        case_id,
        version,
        ReturnsDispute {
            disputed_on: day,
            note,
        },
    )
    .await
    .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=disputed", case_path(case_id))))
}

/// `POST /admin/returns/{id}/cancel` (`version`, `note`).
pub async fn cancel(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    let version = form.version()?;
    let note = Some(form.text("note").to_owned()).filter(|n| !n.is_empty());
    cases::cancel(
        cx.db(),
        cx.actor(),
        cx.now(),
        case_id,
        version,
        ReturnsCancel { note },
    )
    .await
    .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=cancelled", case_path(case_id))))
}

/// `POST /admin/returns/{id}/reopen` (`version`).
pub async fn reopen(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let case_id = id(&raw)?;
    let version = form.version()?;
    cases::reopen(cx.db(), cx.actor(), cx.now(), case_id, version)
        .await
        .map_err(plain)?;
    Ok(cx.redirect(&format!("{}?done=reopened", case_path(case_id))))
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
    fn carriers_link_to_their_tracking_page() {
        assert_eq!(
            tracking_url(Some(ReturnsCarrier::Ups), "1Z999AA10123456784").as_deref(),
            Some("https://www.ups.com/track?tracknum=1Z999AA10123456784")
        );
        assert_eq!(tracking_url(Some(ReturnsCarrier::Other), "ABC123"), None);
        assert_eq!(tracking_url(None, "ABC123"), None);
        assert_eq!(tracking_url(Some(ReturnsCarrier::Dhl), "AB C"), None);
        assert_eq!(tracking_url(Some(ReturnsCarrier::Dhl), "x\"><"), None);
    }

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
