//! `GET /admin/returns`: the money waiting, the upload, and the returns,
//! newest first.

use axum::extract::multipart::{Multipart, MultipartRejection};
use axum::extract::{Extension, RawQuery, State};
use axum::response::Response;
use maud::{Html, html};
use serde::Deserialize;
use thuis_api::AppState;
use thuis_api::console::layout::{self, Tone};
use thuis_api::console::{Console, ConsoleError, ConsoleResult, time};
use thuis_kernel::SpaceScope;
use thuis_kernel::files::FileStore;
use uuid::Uuid;

use super::strings::Strings;
use super::{BASE, Household, Parts, plain, refused, show, tabs, words};
use crate::cases::list_cases;
use crate::labels::{LabelUpload, SharedRenderer, import_case};
use crate::model::{CaseListQuery, ReturnsCase, ReturnsCaseFilter, ReturnsSummary, SummaryQuery};
use crate::rules;
use crate::summary::summary;

/// What the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Show {
    Waiting,
    All,
}

impl Show {
    const ALL: [Self; 2] = [Self::Waiting, Self::All];

    fn key(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::All => "all",
        }
    }

    fn label(self, t: &Strings) -> &'static str {
        match self {
            Self::Waiting => t.show_waiting,
            Self::All => t.show_all,
        }
    }

    fn filter(self) -> ReturnsCaseFilter {
        match self {
            Self::Waiting => ReturnsCaseFilter::Waiting,
            Self::All => ReturnsCaseFilter::All,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    show: Option<String>,
    space: Option<String>,
}

/// `GET /admin/returns?show=waiting|all&space=<id>`.
pub async fn page(cx: Console, RawQuery(query): RawQuery) -> ConsoleResult<Response> {
    let t = words(&cx);
    let query: ListQuery = query
        .as_deref()
        .and_then(|q| serde_urlencoded::from_str(q).ok())
        .unwrap_or_default();
    let which = Show::ALL
        .into_iter()
        .find(|s| query.show.as_deref() == Some(s.key()))
        .unwrap_or(Show::Waiting);
    let house = Household::load(&cx).await?;
    let space = query
        .space
        .as_deref()
        .and_then(|s| s.parse::<Uuid>().ok())
        .filter(|id| house.space(*id).is_some());

    let (db, actor) = (cx.db(), cx.actor());
    // A chosen space: its own money; otherwise the household's.
    let money = summary(
        db,
        actor,
        SummaryQuery {
            scope: Some(SpaceScope::All),
            space_id: space,
        },
    )
    .await
    .map_err(plain)?;
    // Every page, newest first (as `all_pages`, with the list's own cursor).
    let mut cases = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..20 {
        let page = list_cases(
            db,
            actor,
            &CaseListQuery {
                scope: Some(SpaceScope::All),
                space_id: space,
                filter: Some(which.filter()),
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

    let link = |s: Show, sp: Option<Uuid>| {
        let mut out = format!("{BASE}?show={}", s.key());
        if let Some(sp) = sp {
            out.push_str(&format!("&space={sp}"));
        }
        out
    };
    let (empty_title, empty_hint) = match which {
        Show::Waiting => (t.no_waiting, t.no_waiting_hint),
        Show::All => (t.no_cases, t.no_cases_hint),
    };

    Ok(show(
        &cx,
        t.returns_title,
        html! {
            (layout::page_head(t.returns_title, Some(t.returns_lead), html! {}))
            (tabs(t, false))
            div.columns.returns-top {
                (money_card(t, &money))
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
                            th scope="col" { (t.col_refund) }
                            th scope="col" { (t.col_printed) }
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
    let name = rules::display_name(&c.title, c.notes.as_deref());
    html! {
        tr {
            td data-label=(t.col_return) {
                a.case-title href={ (BASE) "/" (c.id) } { (name) }
                @if name != c.title {
                    br; span.muted { (c.title) }
                }
            }
            td data-label=(t.col_refund) {
                @match c.expected_amount_cents {
                    Some(cents) => { (super::money(cents, &c.currency)) }
                    None => { span.muted { "—" } }
                }
                @if c.refund_received_on.is_some() {
                    " " (layout::pill(Tone::Good, t.received))
                }
            }
            td data-label=(t.col_printed) {
                @match c.printed_at {
                    Some(at) => { (time::date(cx.t(), at, cx.now())) }
                    None => { span.muted { (t.not_printed) } }
                }
            }
            td data-label=(t.col_space) { (house.space_label(c.space_id)) }
        }
    }
}

fn money_card(t: &Strings, money: &ReturnsSummary) -> Html {
    let totals: Vec<String> = money
        .totals
        .iter()
        .map(|m| super::money(m.waiting_cents, &m.currency))
        .collect();
    let without = money.cases_without_amount;
    html! {
        section.card.money aria-labelledby="money-h" {
            h2 #money-h { (t.money_waiting) }
            @if money.waiting_cases == 0 {
                p.big { (t.nothing_waiting) }
            } @else {
                p.amount {
                    @if !totals.is_empty() { (totals.join(" + ")) }
                    @else { (t.amount_unknown) }
                }
                p.muted { ((t.from_returns)(money.waiting_cases - without, without)) }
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
