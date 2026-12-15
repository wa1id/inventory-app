//! `GET /admin/returns`: the money waiting, the upload, and the returns,
//! late ones first, then by the next day something is due.

use axum::extract::multipart::{Multipart, MultipartRejection};
use axum::extract::{Extension, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDate;
use maud::{Html, html};
use serde::Deserialize;
use thuis_api::AppState;
use thuis_api::console::layout::{self, Tone};
use thuis_api::console::{Console, ConsoleError, ConsoleResult, time};
use thuis_kernel::SpaceScope;
use thuis_kernel::files::FileStore;
use uuid::Uuid;

use super::strings::Strings;
use super::{BASE, Household, Parts, plain, refused, show, status_pills, tabs, words};
use crate::cases::list_cases;
use crate::labels::{LabelUpload, SharedRenderer, import_case};
use crate::model::{
    CaseListQuery, ReturnsCase, ReturnsCaseFilter, ReturnsCaseSort, ReturnsMoney, ReturnsStatus,
    ReturnsSummary, SummaryQuery,
};
use crate::rules;
use crate::summary::summary;

/// What the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    Open,
    Late,
    Done,
    All,
}

impl Show {
    const ALL: [Self; 4] = [Self::Open, Self::Late, Self::Done, Self::All];

    fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Late => "late",
            Self::Done => "done",
            Self::All => "all",
        }
    }

    fn label(self, t: &Strings) -> &'static str {
        match self {
            Self::Open => t.show_open,
            Self::Late => t.show_late,
            Self::Done => t.show_done,
            Self::All => t.show_all,
        }
    }

    fn filter(self) -> ReturnsCaseFilter {
        match self {
            Self::Open => ReturnsCaseFilter::Open,
            Self::Late => ReturnsCaseFilter::Overdue,
            Self::Done => ReturnsCaseFilter::Done,
            Self::All => ReturnsCaseFilter::All,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    show: Option<String>,
    space: Option<String>,
}

/// Late first (most days late first), then open returns by the next day
/// something is due (refund, else drop-off), then open ones without a
/// day, then closed ones, newest change first.
/// What is due, in words, and whether it needs attention.
pub(super) fn due_words(cx: &Console, t: &Strings, c: &ReturnsCase) -> (String, Tone) {
    let today = time::today(cx.now());
    let day = |d: NaiveDate| time::day(cx.t(), d, today);
    if c.overdue {
        return (
            (t.days_late)(i64::from(c.days_overdue.unwrap_or(1))),
            Tone::Bad,
        );
    }
    if c.needs_drop_off {
        // Imported or printed, or money came before the drop-off.
        return match c.drop_off_by {
            Some(d) if d < today => ((t.drop_off_passed)(&day(d)), Tone::Warn),
            Some(d) => ((t.drop_off_by)(&day(d)), Tone::Neutral),
            None => (String::new(), Tone::Neutral),
        };
    }
    match c.status {
        ReturnsStatus::Imported | ReturnsStatus::Printed => (String::new(), Tone::Neutral),
        ReturnsStatus::DroppedOff | ReturnsStatus::PartlyRefunded | ReturnsStatus::Disputed => {
            match c.refund_due_on {
                Some(d) => ((t.refund_due)(&day(d)), Tone::Neutral),
                None => (String::new(), Tone::Neutral),
            }
        }
        ReturnsStatus::Refunded => match c.refunded_on {
            Some(d) => ((t.refunded_on)(&day(d)), Tone::Good),
            None => (String::new(), Tone::Good),
        },
        ReturnsStatus::Cancelled => match c.cancelled_at {
            Some(at) => (
                (t.cancelled_on)(&time::date(cx.t(), at, cx.now())),
                Tone::Neutral,
            ),
            None => (String::new(), Tone::Neutral),
        },
    }
}

/// `GET /admin/returns?show=open|late|done|all&space=<id>`.
pub async fn page(cx: Console, RawQuery(query): RawQuery) -> ConsoleResult<Response> {
    let t = words(&cx);
    let query: ListQuery = query
        .as_deref()
        .and_then(|q| serde_urlencoded::from_str(q).ok())
        .unwrap_or_default();
    let which = Show::ALL
        .into_iter()
        .find(|s| query.show.as_deref() == Some(s.key()))
        .unwrap_or(Show::Open);
    let house = Household::load(&cx).await?;
    let space = query
        .space
        .as_deref()
        .and_then(|s| s.parse::<Uuid>().ok())
        .filter(|id| house.space(*id).is_some());

    let (db, actor, now) = (cx.db(), cx.actor(), cx.now());
    let money = summary(
        db,
        actor,
        now,
        SummaryQuery {
            scope: Some(SpaceScope::All),
            space_id: None,
        },
    )
    .await
    .map_err(plain)?;
    // Every page in `sort=due` order (as `all_pages`, with the list's own
    // cursor).
    let mut cases = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..20 {
        let page = list_cases(
            db,
            actor,
            now,
            &CaseListQuery {
                scope: Some(SpaceScope::All),
                space_id: space,
                status: Some(which.filter()),
                sort: Some(ReturnsCaseSort::Due),
                limit: Some(100),
                after: after.take(),
            },
        )
        .await
        .map_err(plain)?;
        cases.extend(page.items);
        match page.next_after {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    // With sort=due a case that changed between two pages can come back at
    // its new place: keep only its last copy, the newest.
    let mut seen = std::collections::HashSet::new();
    let mut cases: Vec<_> = cases
        .into_iter()
        .rev()
        .filter(|c| seen.insert(c.id))
        .collect();
    cases.reverse();

    let link = |s: Show, sp: Option<Uuid>| {
        let mut out = format!("{BASE}?show={}", s.key());
        if let Some(sp) = sp {
            out.push_str(&format!("&space={sp}"));
        }
        out
    };
    let (empty_title, empty_hint) = match which {
        Show::Open => (t.no_open, t.no_open_hint),
        Show::Late => (t.no_late, t.no_late_hint),
        Show::Done => (t.no_done, ""),
        Show::All => (t.no_cases, t.no_cases_hint),
    };

    Ok(show(
        &cx,
        t.returns_title,
        html! {
            (layout::page_head(t.returns_title, Some(t.returns_lead), html! {}))
            (tabs(t, false))
            div.columns.returns-top {
                (money_card(&cx, t, &money, space))
                (upload_card(&cx, t, &house, space))
            }
            section.card aria-labelledby="cases-h" {
                h2 #cases-h { (t.cases_heading) }
                div.list-head {
                    nav.tabs.small aria-label=(t.show_label) {
                        @for s in Show::ALL {
                            a href=(link(s, space)) aria-current=[(s == which).then_some("page")] { (s.label(t)) }
                        }
                    }
                    @if house.spaces.len() > 1 {
                        form.space-filter method="get" action=(BASE) {
                            input type="hidden" name="show" value=(which.key());
                            label for="space" { (t.space_label) }
                            select #space name="space" {
                                option value="" { (t.all_spaces) }
                                @for s in &house.spaces {
                                    option value=(s.id) selected[Some(s.id) == space] { (s.label) }
                                }
                            }
                            button.button.secondary type="submit" { (t.filter) }
                        }
                    }
                }
                @if cases.is_empty() {
                    (layout::empty(empty_title, empty_hint))
                } @else {
                    table.list.cases {
                        thead { tr {
                            th scope="col" { (t.col_return) }
                            th scope="col" { (t.col_status) }
                            th scope="col" { (t.col_due) }
                            th scope="col" { (t.col_waiting) }
                            th scope="col" { (t.col_space) }
                        } }
                        tbody {
                            @for c in &cases {
                                (case_row(&cx, t, &house, c))
                            }
                        }
                    }
                }
            }
        },
    ))
}

fn case_row(cx: &Console, t: &Strings, house: &Household, c: &ReturnsCase) -> Html {
    let (due, tone) = due_words(cx, t, c);
    html! {
        tr {
            td data-label=(t.col_return) {
                a.case-title href={ (BASE) "/" (c.id) } { (c.title) }
                @match &c.shop {
                    Some(shop) if shop.name != c.title => { br; span.muted { (shop.name) } }
                    Some(_) => {}
                    None => { br; span.muted { (t.no_shop) } }
                }
            }
            td data-label=(t.col_status) { (status_pills(t, c.status, c.overdue)) }
            td data-label=(t.col_due) {
                @if due.is_empty() {
                    span.muted { "—" }
                } @else if tone == Tone::Bad {
                    span.problem { (due) }
                } @else {
                    (due)
                }
            }
            td data-label=(t.col_waiting) {
                @match c.waiting_amount_cents {
                    Some(cents) if rules::is_open(c.status) => { (super::money(cents, &c.currency)) }
                    None if rules::is_open(c.status) => { span.muted { (t.amount_unknown) } }
                    _ => { span.muted { "—" } }
                }
            }
            td data-label=(t.col_space) { (house.space_label(c.space_id)) }
        }
    }
}

fn totals_line(totals: &[ReturnsMoney], overdue: bool) -> String {
    let parts: Vec<String> = totals
        .iter()
        .map(|m| {
            let cents = if overdue {
                m.overdue_cents
            } else {
                m.waiting_cents
            };
            super::money(cents, &m.currency)
        })
        .collect();
    parts.join(" + ")
}

fn money_card(cx: &Console, t: &Strings, money: &ReturnsSummary, space: Option<Uuid>) -> Html {
    let _ = cx;
    // A chosen space: its own totals; otherwise the household's.
    let (totals, open, late, without) =
        match space.and_then(|id| money.spaces.iter().find(|s| s.space_id == id)) {
            Some(s) => (
                s.totals.clone(),
                s.open_cases,
                s.overdue_cases,
                s.cases_without_amount,
            ),
            None if space.is_some() => (Vec::new(), 0, 0, 0),
            None => (
                money.totals.clone(),
                money.open_cases,
                money.overdue_cases,
                money.cases_without_amount,
            ),
        };
    let waiting: Vec<ReturnsMoney> = totals
        .iter()
        .filter(|m| m.waiting_cents > 0)
        .cloned()
        .collect();
    let late_money: Vec<ReturnsMoney> = totals
        .iter()
        .filter(|m| m.overdue_cents > 0)
        .cloned()
        .collect();
    html! {
        section.card.money aria-labelledby="money-h" {
            h2 #money-h { (t.money_waiting) }
            @if open == 0 {
                p.big { (t.nothing_waiting) }
            } @else {
                p.amount {
                    @if !waiting.is_empty() { (totals_line(&waiting, false)) }
                    @else if without > 0 { (t.amount_unknown) }
                    @else { (super::money(0, "EUR")) }
                }
                p.muted { ((t.from_returns)(open - without, without)) }
                @if late > 0 {
                    p.problem { ((t.late_money)(&totals_line(&late_money, true), late)) }
                }
                @if space.is_none() {
                    @if money.to_drop_off > 0 {
                        p {
                            ((t.to_drop_off)(money.to_drop_off))
                            @if money.drop_off_soon > 0 { " " ((t.drop_off_soon)(money.drop_off_soon)) }
                        }
                    }
                }
            }
        }
    }
}

fn upload_card(cx: &Console, t: &Strings, house: &Household, space: Option<Uuid>) -> Html {
    let me = cx.actor().user_id();
    let choices: Vec<_> = house.upload_spaces(me).collect();
    let chosen = space
        .filter(|id| choices.iter().any(|s| s.id == *id))
        .or_else(|| choices.first().map(|s| s.id));
    let action = format!("{BASE}/upload");
    html! {
        section.card.upload aria-labelledby="upload-h" {
            h2 #upload-h { (t.add_return) }
            form #upload.form.dropzone method="post" action=(action) enctype="multipart/form-data"
                hx-post=(action) hx-encoding="multipart/form-data" hx-disabled-elt="find button"
                data-drop {
                p.hint { (t.add_return_text) }
                div.field {
                    label for="upload-space" { (t.for_space) }
                    select #upload-space name="space_id" {
                        @for s in &choices {
                            option value=(s.id) selected[Some(s.id) == chosen] { (s.label) }
                        }
                    }
                }
                div.field {
                    label for="upload-file" { (t.label_file) }
                    input #upload-file type="file" name="file"
                        accept=".pdf,.png,.jpg,.jpeg,application/pdf,image/png,image/jpeg";
                }
                div.form-actions {
                    button.button type="submit" { (t.upload) }
                    span.uploading role="status" { (t.uploading) }
                }
                p.drop-here aria-hidden="true" { (t.drop_here) }
            }
        }
    }
}

/// `POST /admin/returns/upload` (multipart: `space_id`, `file`): a new
/// return from the label file, then its frame editor. The same file again
/// leads to the return it already made.
pub async fn upload(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    multipart: Result<Multipart, MultipartRejection>,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let multipart = multipart.map_err(|_| ConsoleError::stale_form())?;
    let parts = Parts::read(multipart, "file").await?;
    let space_id: Uuid = parts
        .text("space_id")
        .parse()
        .map_err(|_| refused(t.choose_space))?;
    let file = parts.file.ok_or_else(|| refused(t.choose_file))?;
    let store = state.services().require::<FileStore>()?;
    let (upload, media) = LabelUpload::new(file.bytes, file.name).map_err(plain)?;
    let imported = import_case(
        cx.db(),
        cx.actor(),
        &store,
        renderer.as_ref(),
        state.clock().now(),
        space_id,
        None,
        upload,
        media,
    )
    .await
    .map_err(plain)?;
    let id = imported.detail.case.id;
    Ok(if imported.created {
        cx.redirect(&format!("{BASE}/{id}/label"))
    } else {
        cx.redirect(&format!("{BASE}/{id}?done=already-imported"))
    })
}
