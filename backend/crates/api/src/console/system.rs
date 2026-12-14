//! System: every status check in plain words, failed background tasks
//! with "Try again", and the activity log with filters and paging.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use maud::{Html, html};
use serde::Deserialize;
use thuis_kernel::audit::{self, AuditFilter, AuditRecord};
use thuis_kernel::authz::spaces;
use thuis_kernel::authz::spaces::Space;
use thuis_kernel::jobs::{self, JobFilter, JobStatus, JobView};
use thuis_kernel::status::{self, CheckReport, CheckStatus};
use thuis_kernel::{Error, Page, PageQuery, SpaceScope};
use uuid::Uuid;

use super::layout::{self, Section};
use super::overview::{check_tone, check_words};
use super::people::{everyone, id};
use super::spaces::space_label;
use super::strings::Strings;
use super::{BASE, Console, ConsoleResult, all_pages, see_other, time};
use crate::AppState;

/// How many activity rows a page shows.
const AUDIT_PAGE: u32 = 25;

/// The backup checks shown even before they first report.
const EXPECTED: &[&str] = &[
    "backup.dump",
    "backup.offsite",
    "backup.check",
    "backup.restore_test",
];

/// The order checks are listed in; others follow by name.
const ORDER: &[&str] = &[
    "backup.dump",
    "backup.predump",
    "backup.offsite",
    "backup.check",
    "backup.restore_test",
    "storage.files",
    "storage.database",
    "files.gc",
];

/// The activity filters (`GET /admin/system?person=&space=&what=&period=`).
#[derive(Debug, Default, Deserialize)]
pub struct Filters {
    #[serde(default)]
    person: String,
    #[serde(default)]
    space: String,
    #[serde(default)]
    what: String,
    #[serde(default)]
    period: String,
    #[serde(default)]
    after: String,
}

/// The "What" choices: a form value, the audit entity it filters on.
const WHAT: &[(&str, &str)] = &[
    ("people", "person"),
    ("invites", "invite"),
    ("devices", "session"),
    ("spaces", "space"),
    ("members", "space_member"),
    ("presets", "preset"),
    ("printing", "printing.job"),
    ("files", "core.file"),
];

/// A check's name in words.
pub fn check_name(cx: &Console, check: &str) -> String {
    (cx.t().check_name)(check).map_or_else(|| layout::humanize(check), str::to_owned)
}

/// A background task's kind in words.
pub fn job_name(cx: &Console, kind: &str) -> String {
    (cx.t().job_name)(kind).map_or_else(|| layout::humanize(kind), str::to_owned)
}

/// `GET /admin/system`.
pub async fn page(
    State(state): State<AppState>,
    cx: Console,
    Query(filters): Query<Filters>,
) -> ConsoleResult<Response> {
    let t = cx.t();
    let mut tx = cx.db().begin().await?;
    let system = status::read(&mut tx, cx.actor()).await?;
    tx.commit().await?;
    let failed = failed_jobs(&state).await?;
    let audit = audit_section(&cx, &filters).await?;
    if cx.is_htmx() {
        return Ok(audit.into_response());
    }
    Ok(cx.page(
        Section::System,
        t.nav_system,
        html! {
            (layout::page_head(t.nav_system, Some(t.system_lead), html! {}))
            section.card aria-labelledby="checks-h" {
                h2 #checks-h { (t.checks) }
                (checks(&cx, &system.checks))
            }
            (failed_section(&cx, &failed, None))
            (audit)
        },
    ))
}

fn checks(cx: &Console, reports: &[CheckReport]) -> Html {
    let t = cx.t();
    let mut names: Vec<&str> = reports.iter().map(|r| r.check.as_str()).collect();
    for expected in EXPECTED {
        if !names.contains(expected) {
            names.push(expected);
        }
    }
    names.sort_by_key(|n| (ORDER.iter().position(|o| o == n).unwrap_or(ORDER.len()), *n));
    html! {
        ul.checks-list {
            @for name in names {
                @let report = reports.iter().find(|r| r.check == name);
                @let state = report.map_or(CheckStatus::Unknown, |r| r.status);
                li {
                    div.check-head {
                        h3 { (check_name(cx, name)) }
                        (layout::pill(check_tone(state), check_words(cx, state)))
                    }
                    @match report {
                        None => { p.muted { (t.not_reported) } }
                        Some(r) => {
                            @if let Some(facts) = facts(cx, r) { p { (facts) } }
                            p {
                                @match r.last_ok_at {
                                    Some(at) => { (t.last_worked) " " (layout::ago(cx, at)) }
                                    None => { (t.never_worked) }
                                }
                                @if let Some(at) = r.last_run_at {
                                    span.muted { " · " (t.last_checked) " " (layout::ago(cx, at)) }
                                }
                            }
                            @if let Some(error) = r.last_error.as_deref() {
                                @let current = r.status.is_bad();
                                div class=(if current { "problem" } else { "muted" }) {
                                    p {
                                        @if current { (t.problem_now) } @else { (t.last_problem) }
                                        @if let Some(at) = r.last_error_at { " (" (layout::ago(cx, at)) ")" }
                                        ":"
                                    }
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

/// Sizes and free space, in words.
fn facts(cx: &Console, report: &CheckReport) -> Option<String> {
    let t = cx.t();
    let number = |key: &str| report.details.get(key).and_then(serde_json::Value::as_f64);
    match report.check.as_str() {
        "storage.files" => {
            let free = number("free_bytes")?;
            let total = number("total_bytes")?;
            let percent = number("free_percent").unwrap_or(0.0);
            Some((t.disk_free)(&size(free), &size(total), percent))
        }
        "storage.database" => Some((t.database_size)(&size(number("bytes")?))),
        _ => None,
    }
}

/// "1.2 GB".
pub fn size(bytes: f64) -> String {
    const UNITS: &[&str] = &["bytes", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes.max(0.0);
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

async fn failed_jobs(state: &AppState) -> Result<Vec<JobView>, Error> {
    let db = state.db();
    let filter = JobFilter {
        status: Some(JobStatus::Failed),
        kind: None,
    };
    let filter = &filter;
    all_pages(|q| async move { jobs::list_jobs(db, filter, &q).await }).await
}

fn failed_section(cx: &Console, failed: &[JobView], message: Option<&str>) -> Html {
    let t = cx.t();
    html! {
        section #failed-jobs.card aria-labelledby="failed-h" {
            h2 #failed-h { (t.failed_tasks) }
            @if let Some(message) = message { (layout::notice(message)) }
            @if failed.is_empty() {
                (layout::empty(t.nothing_failed, t.nothing_failed_hint))
            } @else {
                ul.rows {
                    @for job in failed {
                        li {
                            div {
                                strong { (job_name(cx, &job.kind)) }
                                p.muted {
                                    (t.failed_at) " " (layout::ago(cx, job.finished_at.unwrap_or(job.run_at)))
                                    " · " ((t.tried_times)(job.attempts))
                                }
                                @if let Some(error) = job.last_error.as_deref() {
                                    details {
                                        summary { (t.what_went_wrong) }
                                        @match job_error_words(t, error) {
                                            Some(words) => {
                                                p { (words) }
                                                details.troubleshooting {
                                                    summary { (t.troubleshooting) }
                                                    p.error-text { (error) }
                                                }
                                            }
                                            None => { p { (super::sentence(error)) } }
                                        }
                                    }
                                }
                            }
                            (layout::action_button(cx, &format!("{BASE}/system/jobs/{}/retry", job.id),
                                layout::named(t.try_again, &job_name(cx, &job.kind)),
                                "button secondary", Some("#failed-jobs"), &[]))
                        }
                    }
                }
            }
        }
    }
}

/// Why a background task failed, in words, when the reason is the job
/// runner's own (`jobs/runner.rs`: the database, a timeout, a crash, a
/// restart). `None`: the task's own message, written for people.
fn job_error_words(t: &Strings, error: &str) -> Option<&'static str> {
    let lower = error.trim().to_ascii_lowercase();
    if lower.starts_with("database error") {
        Some(t.job_error_database)
    } else if lower.starts_with("took longer than") {
        Some(t.job_error_timeout)
    } else if lower == "the job panicked" {
        Some(t.job_error_crash)
    } else if lower == "lost the lease" || lower == "the worker running it stopped responding" {
        Some(t.job_error_restart)
    } else if lower.starts_with("internal error") {
        Some(t.job_error_internal)
    } else {
        None
    }
}

/// `POST /admin/system/jobs/{id}/retry`.
pub async fn retry_job(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let job_id = id(&raw)?;
    cx.actor().require_admin()?;
    jobs::retry_job(state.db(), job_id).await?;
    if cx.is_htmx() {
        let failed = failed_jobs(&state).await?;
        return Ok(failed_section(&cx, &failed, Some(cx.t().retry_queued)).into_response());
    }
    Ok(see_other(&format!(
        "{BASE}/system?done=retry-queued#failed-jobs"
    )))
}

fn parse_id(raw: &str) -> Option<Uuid> {
    raw.trim().parse().ok()
}

async fn audit_section(cx: &Console, f: &Filters) -> Result<Html, Error> {
    let t = cx.t();
    let (db, actor) = (cx.db(), cx.actor());
    let people = everyone(cx).await?;
    let all_spaces =
        all_pages(
            |q| async move { spaces::list(db, actor, Some(SpaceScope::All), true, &q).await },
        )
        .await?;
    let names: HashMap<Uuid, &str> = people
        .iter()
        .map(|p| (p.id, p.display_name.as_str()))
        .collect();
    let spaces_by_id: HashMap<Uuid, &Space> = all_spaces.iter().map(|s| (s.id, s)).collect();
    let from = match f.period.as_str() {
        "today" => time::start_of_day(cx.now(), 0),
        "week" => time::start_of_day(cx.now(), 6),
        "month" => time::start_of_day(cx.now(), 29),
        _ => None,
    };
    let filter = AuditFilter {
        actor_id: parse_id(&f.person),
        space_id: parse_id(&f.space),
        entity: WHAT
            .iter()
            .find(|(key, _)| *key == f.what)
            .map(|(_, entity)| (*entity).to_owned()),
        from,
        ..AuditFilter::default()
    };
    let page = PageQuery {
        limit: Some(AUDIT_PAGE),
        after: parse_id(&f.after),
    };
    let mut tx = db.begin().await?;
    let rows: Page<AuditRecord> = audit::list(&mut tx, actor, &filter, &page).await?;
    tx.commit().await?;
    let filtered =
        !f.person.is_empty() || !f.space.is_empty() || !f.what.is_empty() || !f.period.is_empty();
    // Paging keeps the filters: the newest page drops only `after`.
    let page_link = |after: Option<&str>| {
        let mut pairs: Vec<(&str, &str)> = [
            ("person", f.person.as_str()),
            ("space", f.space.as_str()),
            ("what", f.what.as_str()),
            ("period", f.period.as_str()),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .collect();
        if let Some(after) = after {
            pairs.push(("after", after));
        }
        let query = serde_urlencoded::to_string(&pairs).unwrap_or_default();
        if query.is_empty() {
            format!("{BASE}/system#audit")
        } else {
            format!("{BASE}/system?{query}#audit")
        }
    };
    let older = rows
        .next_after
        .map(|after| page_link(Some(&after.to_string())));
    let newest = (!f.after.is_empty()).then(|| page_link(None));
    let what_options = [
        ("people", t.what_people),
        ("invites", t.what_invites),
        ("devices", t.what_devices),
        ("spaces", t.what_spaces),
        ("members", t.what_members),
        ("presets", t.what_presets),
        ("printing", t.what_printing),
        ("files", t.what_files),
    ];
    let periods = [
        ("today", t.period_today),
        ("week", t.period_week),
        ("month", t.period_month),
    ];
    let action = format!("{BASE}/system");
    Ok(html! {
        section #audit.card aria-labelledby="audit-h" {
            h2 #audit-h { (t.activity) }
            form.filters method="get" action={ (action) "#audit" }
                hx-get=(action) hx-target="#audit" hx-swap="outerHTML" {
                div.field {
                    label for="f-person" { (t.filter_person) }
                    select #f-person name="person" {
                        option value="" { (t.anyone) }
                        @for p in &people {
                            option value=(p.id) selected[f.person == p.id.to_string()] { (p.display_name) }
                        }
                    }
                }
                div.field {
                    label for="f-space" { (t.filter_space) }
                    select #f-space name="space" {
                        option value="" { (t.any_space) }
                        @for s in &all_spaces {
                            option value=(s.id) selected[f.space == s.id.to_string()] { (s.name) }
                        }
                    }
                }
                div.field {
                    label for="f-what" { (t.filter_what) }
                    select #f-what name="what" {
                        option value="" { (t.anything) }
                        @for (key, label) in what_options {
                            option value=(key) selected[f.what == key] { (label) }
                        }
                    }
                }
                div.field {
                    label for="f-period" { (t.filter_period) }
                    select #f-period name="period" {
                        option value="" { (t.period_all) }
                        @for (key, label) in periods {
                            option value=(key) selected[f.period == key] { (label) }
                        }
                    }
                }
                div.filter-actions {
                    button.button.secondary type="submit" { (t.show) }
                    @if filtered { a href={ (action) "#audit" } { (t.clear_filters) } }
                }
            }
            @if rows.items.is_empty() {
                (layout::empty(if filtered { t.no_activity_filtered } else { t.no_activity }, ""))
            } @else {
                table.list {
                    thead { tr {
                        th scope="col" { (t.col_when) }
                        th scope="col" { (t.col_who) }
                        th scope="col" { (t.col_what) }
                        th scope="col" { (t.col_where) }
                    } }
                    tbody {
                        @for row in &rows.items {
                            tr {
                                td data-label=(t.col_when) { (layout::ago(cx, row.at)) }
                                td data-label=(t.col_who) {
                                    @match row.actor_name.as_deref() {
                                        Some(name) => { (name) }
                                        None => { span.muted { (t.the_system) } }
                                    }
                                }
                                td data-label=(t.col_what) {
                                    (action_words(cx, &row.action))
                                    @if let Some(subject) = subject(row, &names) {
                                        ": " strong { (subject) }
                                    }
                                }
                                td data-label=(t.col_where) {
                                    @match (row.space_id.and_then(|id| spaces_by_id.get(&id)), row.space_name.as_deref()) {
                                        (Some(space), _) => {
                                            (space_label(cx, space.kind, &space.name,
                                                space.owner_id.and_then(|o| names.get(&o).copied())))
                                        }
                                        (None, Some(name)) => { (name) }
                                        (None, None) => { span.muted { "—" } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            @if newest.is_some() || older.is_some() {
                nav.pager aria-label=(t.activity_pages) {
                    @if let Some(newest) = newest {
                        a href=(newest) { (t.newest) }
                    }
                    @if let Some(older) = older {
                        a href=(older) { (t.older) }
                    }
                }
            }
        }
    })
}

/// What an entry is about: the computer a key was made for, the preset
/// that changed, or the person it concerns.
fn subject<'a>(row: &'a AuditRecord, names: &HashMap<Uuid, &'a str>) -> Option<&'a str> {
    let named = |key: &str| row.details.get(key).and_then(serde_json::Value::as_str);
    match row.action.as_str() {
        // `user_id` here is the key's owner; the computer has its own name.
        "identity.agent_token.created" => return named("name"),
        "preset.updated" => return named("name"),
        _ => {}
    }
    let person = if row.entity.as_deref() == Some("person") {
        row.entity_id
    } else {
        named("user_id").and_then(|s| s.parse().ok())
    };
    person.and_then(|p| names.get(&p).copied())
}

/// An audit action in words.
fn action_words(cx: &Console, action: &str) -> String {
    (cx.t().action_name)(action).map_or_else(|| layout::humanize(action), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_errors_read_as_sentences() {
        let t = &crate::console::strings::EN;
        for (raw, words) in [
            (
                "database error: error returned from database: canceling statement due to statement timeout",
                t.job_error_database,
            ),
            ("took longer than 300s", t.job_error_timeout),
            ("the job panicked", t.job_error_crash),
            ("lost the lease", t.job_error_restart),
            (
                "the worker running it stopped responding",
                t.job_error_restart,
            ),
            ("internal error: bad state", t.job_error_internal),
        ] {
            assert_eq!(job_error_words(t, raw), Some(words), "{raw}");
        }
        // A task's own message is already for people.
        assert_eq!(
            job_error_words(t, "Gave up after 5 tries: the network was down"),
            None
        );
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(512.0), "512 bytes");
        assert_eq!(size(1_234_000.0), "1.2 MB");
        assert_eq!(size(250_000_000_000.0), "250 GB");
        assert_eq!(size(2_000_000_000_000.0), "2.0 TB");
    }
}
