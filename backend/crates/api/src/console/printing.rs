//! Printing: is the printer ready, a test label, recent print jobs, and
//! the print computer's connection. All of it refreshes every ten seconds
//! (`#printing-live`): focus stays on the control that had it (every
//! control in it has an id), an open "What went wrong" stays open
//! (`console.js`), and the test label's confirmation goes to the page's
//! message area, outside the refreshed part.

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use maud::{Html, html};
use std::collections::HashMap;

use thuis_kernel::authz::spaces::Space;
use thuis_kernel::authz::{people, spaces};
use thuis_kernel::printing::{
    self, Hub, JobStatus, PrintRequest, PrinterConnection, PrinterState, PrinterStatus, RecentJob,
    Source, SourceType,
};
use thuis_kernel::{Error, SpaceScope};
use uuid::Uuid;

use super::layout::{self, Section, Tone};
use super::overview::{printer_short, printer_tone, printer_words};
use super::spaces::space_label;
use super::strings::Strings;
use super::{BASE, Console, ConsoleResult, Fields, all_pages, see_other};
use crate::AppState;

/// How many recent jobs the page lists.
const RECENT: i64 = 15;

struct Desk {
    status: PrinterStatus,
    connections: Vec<PrinterConnection>,
    jobs: Vec<RecentJob>,
    /// The spaces of those jobs, by id ("Walid's space" for a personal one).
    places: HashMap<Uuid, String>,
}

async fn load(cx: &Console) -> Result<Desk, Error> {
    let (db, actor) = (cx.db(), cx.actor());
    let jobs = printing::recent(db, actor, RECENT).await?;
    let mut places = HashMap::new();
    if !jobs.is_empty() {
        let all: Vec<Space> =
            all_pages(
                |q| async move { spaces::list(db, actor, Some(SpaceScope::All), true, &q).await },
            )
            .await?;
        let names: HashMap<Uuid, String> = super::people::everyone(cx)
            .await?
            .into_iter()
            .map(|p| (p.id, p.display_name))
            .collect();
        for space in &all {
            let owner = space
                .owner_id
                .and_then(|o| names.get(&o))
                .map(String::as_str);
            places.insert(space.id, space_label(cx, space.kind, &space.name, owner));
        }
    }
    Ok(Desk {
        status: printing::status(db, actor).await?,
        connections: printing::connections(db, actor).await?,
        jobs,
        places,
    })
}

/// `GET /admin/printing`.
pub async fn page(cx: Console) -> ConsoleResult<Response> {
    let t = cx.t();
    let desk = load(&cx).await?;
    let live = live(&cx, &desk);
    if cx.is_htmx() {
        return Ok(live.into_response());
    }
    Ok(cx.page(
        Section::Printing,
        t.nav_printing,
        html! {
            (layout::page_head(t.nav_printing, Some(t.printing_lead), html! {}))
            (live)
        },
    ))
}

/// Status with the test button, recent jobs and the print computer:
/// refreshed by htmx, and what "Print test label" swaps in.
fn live(cx: &Console, desk: &Desk) -> Html {
    let t = cx.t();
    let state = desk.status.state;
    let action = format!("{BASE}/printing/test");
    html! {
        div #printing-live hx-get={ (BASE) "/printing" } hx-trigger="every 10s" hx-swap="outerHTML" {
            section.card aria-labelledby="printer-h" {
                h2 #printer-h { (t.printer) }
                p.big { (printer_words(cx, state)) }
                p {
                    @if state != PrinterState::Ready {
                        (layout::pill(printer_tone(state), printer_short(cx, state))) " "
                    }
                    @if let Some(printer) = &desk.status.printer {
                        span.muted {
                            (printer.name)
                            @if let Some(model) = model_words(&printer.name, &printer.model) { " · " (model) }
                            @if let Some(at) = printer.last_seen_at { " · " (t.last_heard) " " (layout::ago(cx, at)) }
                        }
                    }
                }
                form.inline method="post" action=(action) hx-post=(action) hx-target="#printing-live" hx-swap="outerHTML" {
                    (cx.csrf_field())
                    input type="hidden" name="key" value=(Uuid::new_v4());
                    button #print-test.button type="submit" { (t.print_test_label) }
                }
                @if !desk.status.ready {
                    p.hint { (t.test_label_hint) }
                }
            }
            section.card aria-labelledby="jobs-h" {
                h2 #jobs-h { (t.recent_prints) }
                @if desk.jobs.is_empty() {
                    (layout::empty(t.no_prints, t.no_prints_hint))
                } @else {
                    table.list {
                        thead { tr {
                            th scope="col" { (t.col_when) }
                            th scope="col" { (t.col_what) }
                            th scope="col" { (t.col_who) }
                            th scope="col" { (t.col_where) }
                            th scope="col" { (t.col_status) }
                        } }
                        tbody {
                            @for job in &desk.jobs {
                                tr {
                                    td data-label=(t.col_when) { (layout::ago(cx, job.job.created_at)) }
                                    td data-label=(t.col_what) {
                                        (source_words(cx, job.job.source_type))
                                        @if job.job.copies > 1 { " " span.muted { ((t.copies)(job.job.copies)) } }
                                    }
                                    td data-label=(t.col_who) {
                                        @match job.created_by_name.as_deref() {
                                            Some(name) => { (name) }
                                            None => { span.muted { "—" } }
                                        }
                                    }
                                    td data-label=(t.col_where) {
                                        @match desk.places.get(&job.job.space_id).map(String::as_str).or(job.space_name.as_deref()) {
                                            Some(space) => { (space) }
                                            None => { span.muted { "—" } }
                                        }
                                    }
                                    td data-label=(t.col_status) {
                                        (layout::pill(job_tone(job.job.status), job_words(cx, job.job.status)))
                                        @if let Some(error) = job.job.error.as_deref() {
                                            @let why = format!("job-{}-why", job.job.id);
                                            details id=(why) {
                                                summary id={ (why) "-s" } { (t.what_went_wrong) }
                                                @let (words, raw) = print_error_words(t, error);
                                                p { (words) }
                                                @if raw {
                                                    @let raw_id = format!("job-{}-raw", job.job.id);
                                                    details.troubleshooting id=(raw_id) {
                                                        summary id={ (raw_id) "-s" } { (t.troubleshooting) }
                                                        p.error-text { (error) }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            (computer_section(cx, &desk.connections))
        }
    }
}

/// Why a label did not print, in words. The print agent's refusals
/// (`bins/thuis-print-agent/src/cups.rs`, `QueueState::refusal`) and the
/// kernel's "did not report back" (`printing/housekeeping.rs`) are known;
/// anything else is the print computer's own message, shown under a
/// general sentence (`true`: show the raw text too).
pub fn print_error_words(t: &Strings, error: &str) -> (&'static str, bool) {
    let lower = error.trim().to_ascii_lowercase();
    if lower.starts_with("the printer is off or not connected") {
        (t.print_error_off, false)
    } else if lower.starts_with("the printer is stopped") {
        (t.print_error_paused, false)
    } else if lower.starts_with("the printer queue does not exist") {
        (t.print_error_missing, false)
    } else if lower.starts_with("the print agent did not report back") {
        (t.print_error_no_answer, false)
    } else if lower.starts_with("lp ")
        || lower.starts_with("lp:")
        || lower.starts_with("cannot start")
        || lower.starts_with("could not hand the label")
    {
        (t.print_error_lp, true)
    } else {
        (t.print_error_other, true)
    }
}

/// The printer's model as people write it (`gk420d` → "GK420d"); `None`
/// when there is none or it only repeats the name.
fn model_words(name: &str, model: &str) -> Option<String> {
    let model = model.trim();
    if model.is_empty() || model.eq_ignore_ascii_case(name.trim()) {
        return None;
    }
    // Zebra writes its models in capitals with a lower-case last letter
    // for the variant (GK420d, ZD421t); CUPS reports them in lower case.
    let looks_like_code = model.chars().all(|c| c.is_ascii_alphanumeric())
        && model.chars().any(|c| c.is_ascii_digit())
        && !model.chars().any(|c| c.is_ascii_uppercase());
    if !looks_like_code {
        return Some(model.to_owned());
    }
    let mut out = model.to_ascii_uppercase();
    if model.ends_with(|c: char| c.is_ascii_alphabetic())
        && model
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|c| c.is_ascii_digit())
    {
        out.pop();
        out.extend(model.chars().last());
    }
    Some(out)
}

fn computer_section(cx: &Console, connections: &[PrinterConnection]) -> Html {
    let t = cx.t();
    html! {
        section.card aria-labelledby="computer-h" {
            h2 #computer-h { (t.print_computer) }
            @if connections.is_empty() {
                p { (t.no_print_computer) }
            } @else {
                ul.rows {
                    @for c in connections {
                        li {
                            div {
                                strong { (c.computer_name.as_deref().unwrap_or(t.unnamed_computer)) }
                                " " span.muted { "· " (c.printer.name) }
                                p.muted {
                                    @match c.printer.last_seen_at {
                                        Some(at) => { (t.last_heard) " " (layout::ago(cx, at)) }
                                        None => { (t.never_heard) }
                                    }
                                }
                            }
                            @if c.online {
                                (layout::pill(Tone::Good, t.connected))
                            } @else if c.computer_signed_in {
                                (layout::pill(Tone::Warn, t.not_connected))
                            } @else {
                                (layout::pill(Tone::Bad, t.signed_out))
                            }
                        }
                    }
                }
            }
            h3 { (t.connect_computer) }
            ol.steps {
                li { (t.connect_step_1) }
                li { (t.connect_step_2) " " code { "thuis admin agent-token --name \"" (t.example_computer) "\"" } }
                li { (t.connect_step_3) }
            }
            p.hint { (t.connect_hint) }
        }
    }
}

fn source_words(cx: &Console, source: SourceType) -> &'static str {
    let t = cx.t();
    match source {
        SourceType::Test => t.test_label,
        SourceType::Image | SourceType::Zpl => t.label,
    }
}

fn job_words(cx: &Console, status: JobStatus) -> &'static str {
    let t = cx.t();
    match status {
        JobStatus::Queued => t.print_waiting,
        JobStatus::Sent => t.print_sent,
        JobStatus::Printed => t.print_done,
        JobStatus::Failed => t.print_failed,
        JobStatus::Expired => t.print_expired,
        JobStatus::Cancelled => t.print_cancelled,
    }
}

fn job_tone(status: JobStatus) -> Tone {
    match status {
        JobStatus::Printed => Tone::Good,
        JobStatus::Queued | JobStatus::Sent => Tone::Neutral,
        JobStatus::Expired | JobStatus::Cancelled => Tone::Warn,
        JobStatus::Failed => Tone::Bad,
    }
}

/// `POST /admin/printing/test`: a test label, for the admin's own space.
pub async fn test_label(
    State(state): State<AppState>,
    cx: Console,
    form: Fields,
) -> ConsoleResult<Response> {
    let (db, actor) = (cx.db(), cx.actor());
    let me = people::get(db, actor, actor.user_id()).await?;
    let space_id = me
        .personal_space_id
        .ok_or_else(|| Error::conflict("you have no personal space to print for"))?;
    let key = match form.text("key") {
        "" => Uuid::new_v4().to_string(),
        key => key.to_owned(),
    };
    let hub = state.services().require::<Hub>()?;
    printing::submit(
        db,
        actor,
        &hub,
        state.clock().now(),
        PrintRequest {
            space_id,
            printer_id: None,
            source: Source::Test,
            copies: 1,
            idempotency_key: key,
        },
    )
    .await?;
    if cx.is_htmx() {
        let desk = load(&cx).await?;
        // The confirmation goes to `#flash`: the next refresh would take
        // it out of the live part.
        return Ok(html! {
            (live(&cx, &desk))
            (layout::flash(cx.t().test_label_sent))
        }
        .into_response());
    }
    Ok(see_other(&format!("{BASE}/printing?done=test-sent")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::strings::EN;

    #[test]
    fn print_errors_read_as_sentences() {
        // The print agent's refusals, word for word (cups.rs).
        for (raw, words) in [
            ("the printer is off or not connected", EN.print_error_off),
            (
                "the printer is stopped in CUPS (cupsenable starts it again)",
                EN.print_error_paused,
            ),
            (
                "the printer queue does not exist on this computer",
                EN.print_error_missing,
            ),
            (
                "The print agent did not report back.",
                EN.print_error_no_answer,
            ),
        ] {
            assert_eq!(print_error_words(&EN, raw), (words, false), "{raw}");
        }
        assert_eq!(
            print_error_words(&EN, "lp failed (exit status: 1)"),
            (EN.print_error_lp, true)
        );
        assert_eq!(
            print_error_words(&EN, "something new"),
            (EN.print_error_other, true)
        );
    }

    #[test]
    fn models_read_as_written() {
        assert_eq!(model_words("Zebra", "gk420d").as_deref(), Some("GK420d"));
        assert_eq!(model_words("Zebra", "zd421").as_deref(), Some("ZD421"));
        assert_eq!(
            model_words("Zebra", "Zebra GK420d").as_deref(),
            Some("Zebra GK420d")
        );
        assert_eq!(model_words("Zebra", "zebra"), None);
        assert_eq!(model_words("Zebra", " "), None);
    }
}
