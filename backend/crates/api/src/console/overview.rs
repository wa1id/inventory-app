//! `GET /admin`: the household at a glance. The cards refresh every ten
//! seconds (htmx asks for the same page and gets the cards alone); every
//! link in them has an id, so htmx keeps keyboard focus across a refresh.
//! The refresh does not count as using the session (`#overview-live`, see
//! the gate).

use axum::extract::State;
use axum::response::Response;
use maud::{Html, html};
use thuis_kernel::authz::people;
use thuis_kernel::identity::invites::{self, InviteInfo};
use thuis_kernel::jobs::{self, JobFilter, JobStatus, JobView};
use thuis_kernel::people::PersonStatus;
use thuis_kernel::printing::{self, PrinterState};
use thuis_kernel::status::{self, CheckStatus, SystemStatus};
use thuis_kernel::{Error, PageQuery};

use super::layout::{self, Section, Tone};
use super::{BASE, Console, ConsoleResult, all_pages, time};
use crate::AppState;

/// What the cards show.
struct Glance {
    active: usize,
    invited: usize,
    deactivated: usize,
    invites: Vec<InviteInfo>,
    status: SystemStatus,
    printer: PrinterState,
    printer_name: Option<String>,
    failed: Vec<JobView>,
}

async fn load(state: &AppState, cx: &Console) -> Result<Glance, Error> {
    let (db, actor) = (cx.db(), cx.actor());
    let everyone = all_pages(|q| async move { people::list(db, actor, &q).await }).await?;
    let count = |s: PersonStatus| everyone.iter().filter(|p| p.status == s).count();
    let mut tx = db.begin().await?;
    let invites = invites::list_open(&mut tx, None, 50).await?;
    let status = status::read(&mut tx, actor).await?;
    tx.commit().await?;
    let printer = printing::status(db, actor).await?;
    let failed = jobs::list_jobs(
        state.db(),
        &JobFilter {
            status: Some(JobStatus::Failed),
            kind: None,
        },
        &PageQuery {
            limit: Some(20),
            after: None,
        },
    )
    .await?
    .items;
    Ok(Glance {
        active: count(PersonStatus::Active),
        invited: count(PersonStatus::Invited),
        deactivated: count(PersonStatus::Disabled),
        invites,
        status,
        printer: printer.state,
        printer_name: printer.printer.map(|p| p.name),
        failed,
    })
}

/// `GET /admin`.
pub async fn page(State(state): State<AppState>, cx: Console) -> ConsoleResult<Response> {
    let glance = load(&state, &cx).await?;
    let t = cx.t();
    let cards = cards(&cx, &glance);
    if cx.is_htmx() {
        return Ok(axum::response::IntoResponse::into_response(cards));
    }
    Ok(cx.page(
        Section::Overview,
        t.nav_overview,
        html! {
            (layout::page_head(t.overview_title, Some(t.overview_lead), html! {
                a.button href={ (BASE) "/people/new" } { (t.add_person) }
            }))
            (cards)
        },
    ))
}

fn cards(cx: &Console, g: &Glance) -> Html {
    let t = cx.t();
    html! {
        div #overview-live.grid hx-get=(BASE) hx-trigger="every 10s" hx-swap="outerHTML" {
            section.card aria-labelledby="ov-people" {
                h2 #ov-people { (t.nav_people) }
                p.big { ((t.people_count)(g.active)) }
                @if g.invited > 0 || g.deactivated > 0 {
                    p.muted {
                        @if g.invited > 0 { ((t.waiting_count)(g.invited)) }
                        @if g.invited > 0 && g.deactivated > 0 { " · " }
                        @if g.deactivated > 0 { ((t.deactivated_count)(g.deactivated)) }
                    }
                }
                h3 { (t.open_invites) }
                @if g.invites.is_empty() {
                    p.muted { (t.no_open_invites) }
                } @else {
                    ul.plain {
                        @for invite in &g.invites {
                            li {
                                a id={ "ov-invite-" (invite.id) } href={ (BASE) "/invites/" (invite.id) } { (invite.display_name) }
                                " "
                                span.muted { ((t.works_until)(&time::until(t, invite.expires_at, cx.now()))) }
                            }
                        }
                    }
                }
                p { a #ov-see-people href={ (BASE) "/people" } { (t.see_people) } }
            }
            (backup_card(cx, &g.status))
            section.card aria-labelledby="ov-printer" {
                h2 #ov-printer { (t.printer) }
                p.big { (printer_words(cx, g.printer)) }
                @if let Some(name) = &g.printer_name {
                    p.muted { (name) }
                }
                @if g.printer != PrinterState::Ready {
                    p { (layout::pill(printer_tone(g.printer), printer_short(cx, g.printer))) }
                }
                p { a #ov-see-printing href={ (BASE) "/printing" } { (t.see_printing) } }
            }
            @if !g.failed.is_empty() {
                section.card.attention aria-labelledby="ov-failed" {
                    h2 #ov-failed { (t.failed_tasks) }
                    p.big { ((t.failed_count)(g.failed.len())) }
                    ul.plain {
                        @for job in g.failed.iter().take(3) {
                            li { (super::system::job_name(cx, &job.kind)) }
                        }
                    }
                    p { a #ov-see-failed href={ (BASE) "/system#failed-jobs" } { (t.see_failed) } }
                }
            }
        }
    }
}

fn backup_card(cx: &Console, status: &SystemStatus) -> Html {
    let t = cx.t();
    let offsite = status.checks.iter().find(|c| c.check == "backup.offsite");
    let backups: Vec<_> = status
        .checks
        .iter()
        .filter(|c| c.check.starts_with("backup."))
        .collect();
    let worst = status::overall(backups.iter().map(|c| c.status));
    let failing: Vec<_> = backups.iter().filter(|c| c.status.is_bad()).collect();
    html! {
        section.card aria-labelledby="ov-backups" {
            h2 #ov-backups { (t.backups) }
            p.big {
                @match offsite.and_then(|c| c.last_ok_at) {
                    Some(at) => { (t.last_offsite) " " (layout::ago(cx, at)) }
                    None => { (t.no_offsite_yet) }
                }
            }
            p { (layout::pill(check_tone(worst), check_words(cx, worst))) }
            @for check in &failing {
                p.problem {
                    (super::system::check_name(cx, &check.check)) ": "
                    @match check.last_ok_at {
                        Some(at) => { (t.last_worked) " " (layout::ago(cx, at)) }
                        None => { (t.never_worked) }
                    }
                }
            }
            p { a #ov-see-system href={ (BASE) "/system" } { (t.see_system) } }
        }
    }
}

/// A check's state in words.
pub fn check_words(cx: &Console, status: CheckStatus) -> &'static str {
    let t = cx.t();
    match status {
        CheckStatus::Ok => t.check_ok,
        CheckStatus::Unknown => t.check_unknown,
        CheckStatus::Warning => t.check_warning,
        CheckStatus::Failed => t.check_failed,
    }
}

/// A check's state as a colour.
pub fn check_tone(status: CheckStatus) -> Tone {
    match status {
        CheckStatus::Ok => Tone::Good,
        CheckStatus::Unknown => Tone::Neutral,
        CheckStatus::Warning => Tone::Warn,
        CheckStatus::Failed => Tone::Bad,
    }
}

/// The printer in a sentence.
pub fn printer_words(cx: &Console, state: PrinterState) -> &'static str {
    let t = cx.t();
    match state {
        PrinterState::Ready => t.printer_ready,
        PrinterState::PrinterOff => t.printer_off,
        PrinterState::ComputerOff => t.printer_no_computer,
        PrinterState::NotSetUp => t.printer_not_set_up,
    }
}

/// The printer in a word or two.
pub fn printer_short(cx: &Console, state: PrinterState) -> &'static str {
    let t = cx.t();
    match state {
        PrinterState::Ready => t.ready,
        PrinterState::PrinterOff | PrinterState::ComputerOff => t.not_ready,
        PrinterState::NotSetUp => t.not_set_up,
    }
}

/// The printer as a colour.
pub fn printer_tone(state: PrinterState) -> Tone {
    match state {
        PrinterState::Ready => Tone::Good,
        PrinterState::PrinterOff | PrinterState::ComputerOff => Tone::Warn,
        PrinterState::NotSetUp => Tone::Neutral,
    }
}
