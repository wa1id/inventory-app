//! Spaces: the Mine/Shared/All tabs, making a shared space, and one
//! space's page (rename, members with role and end date, delete, restore).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use maud::{Html, html};
use serde::Deserialize;
use thuis_kernel::authz::members::{self, Member, MemberChange, NewMember};
use thuis_kernel::authz::spaces::{self, NewSpace, Space, SpaceChange};
use thuis_kernel::people::PersonStatus;
use thuis_kernel::{Error, SpaceKind, SpaceRole, SpaceScope};
use uuid::Uuid;

use super::layout::{self, Confirm, Section, Tone};
use super::people::{everyone, id, parse_role, role_words};
use super::{BASE, Console, ConsoleError, ConsoleResult, Fields, all_pages, see_other, time};
use crate::AppState;

/// `?tab=`.
#[derive(Debug, Deserialize)]
pub struct Tab {
    tab: Option<String>,
}

/// `GET /admin/spaces?tab=mine|shared|all`.
pub async fn list(cx: Console, Query(q): Query<Tab>) -> ConsoleResult<Response> {
    let t = cx.t();
    let (tab, scope) = match q.tab.as_deref() {
        Some("mine") => ("mine", SpaceScope::Mine),
        Some("all") => ("all", SpaceScope::All),
        _ => ("shared", SpaceScope::Shared),
    };
    let (db, actor) = (cx.db(), cx.actor());
    let found =
        all_pages(|q| async move { spaces::list(db, actor, Some(scope), true, &q).await }).await?;
    let names: HashMap<Uuid, String> = everyone(&cx)
        .await?
        .into_iter()
        .map(|p| (p.id, p.display_name))
        .collect();
    let (live, deleted): (Vec<&Space>, Vec<&Space>) =
        found.iter().partition(|s| s.deleted_at.is_none());
    let tabs = [
        ("mine", t.tab_mine),
        ("shared", t.tab_shared),
        ("all", t.tab_all),
    ];
    Ok(cx.page(Section::Spaces, t.nav_spaces, html! {
        (layout::page_head(t.nav_spaces, Some(t.spaces_lead), html! {}))
        nav.tabs aria-label=(t.space_tabs) {
            @for (key, label) in tabs {
                a href={ (BASE) "/spaces?tab=" (key) } aria-current=[(key == tab).then_some("page")] { (label) }
            }
        }
        section.card aria-labelledby="spaces-h" {
            h2 #spaces-h.visually-hidden { (t.nav_spaces) }
            @if live.is_empty() {
                (layout::empty(t.no_spaces, if tab == "shared" { t.no_shared_hint } else { "" }))
            } @else {
                table.list {
                    thead { tr {
                        th scope="col" { (t.col_name) }
                        th scope="col" { (t.col_kind) }
                        th scope="col" { (t.col_owner) }
                        th scope="col" { (t.col_your_role) }
                    } }
                    tbody {
                        @for space in &live {
                            tr {
                                td data-label=(t.col_name) {
                                    a href={ (BASE) "/spaces/" (space.id) } { strong { (space.name) } }
                                }
                                td data-label=(t.col_kind) { (kind_words(&cx, space.kind)) }
                                td data-label=(t.col_owner) {
                                    @match space.owner_id.and_then(|o| names.get(&o)) {
                                        Some(name) => { (name) }
                                        None => { span.muted { "—" } }
                                    }
                                }
                                td data-label=(t.col_your_role) {
                                    @match space.role {
                                        Some(role) => { (role_words(t, role)) }
                                        None => { span.muted { (t.not_member) } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        @if !deleted.is_empty() {
            section.card aria-labelledby="deleted-h" {
                h2 #deleted-h { (t.deleted_spaces) }
                p.hint { (t.deleted_spaces_hint) }
                ul.rows {
                    @for space in &deleted {
                        li {
                            span {
                                a href={ (BASE) "/spaces/" (space.id) } { (space.name) }
                                @if let Some(at) = space.deleted_at {
                                    " " span.muted {
                                        (t.deleted_on) " " (layout::ago(&cx, at)) " · "
                                        ((t.restorable_until)(&restorable_until(&cx, at)))
                                    }
                                }
                            }
                            (layout::action_button(&cx, &format!("{BASE}/spaces/{}/restore", space.id),
                                layout::named(t.restore_space, &space.name), "button secondary", None, &[]))
                        }
                    }
                }
            }
        }
        @let action = format!("{BASE}/spaces");
        section.card aria-labelledby="new-space-h" {
            h2 #new-space-h { (t.new_shared_space) }
            form.form.inline-form method="post" action=(action) hx-post=(action) {
                (cx.csrf_field())
                div.field {
                    label for="space-name" { (t.field_space_name) }
                    input #space-name name="name" type="text" required maxlength="80" autocomplete="off";
                }
                button.button type="submit" { (t.create_space) }
            }
        }
    }))
}

/// The last day a space deleted at `at` can be restored: the daily purge
/// removes it (and everything in it) once it has been deleted for
/// [`RETENTION`](thuis_kernel::jobs::RETENTION).
fn restorable_until(cx: &Console, at: chrono::DateTime<chrono::Utc>) -> String {
    let retention = chrono::Duration::from_std(thuis_kernel::jobs::RETENTION)
        .unwrap_or_else(|_| chrono::Duration::days(30));
    time::date(cx.t(), at + retention, cx.now())
}

/// A space as people know it: a personal space is "Walid's space" (it
/// holds that person's things, whatever it is called); a shared space is
/// its name.
pub(crate) fn space_label(
    cx: &Console,
    kind: SpaceKind,
    name: &str,
    owner: Option<&str>,
) -> String {
    match (kind, owner) {
        (SpaceKind::Personal, Some(owner)) => (cx.t().personal_space_of)(owner),
        _ => name.to_owned(),
    }
}

fn kind_words(cx: &Console, kind: SpaceKind) -> &'static str {
    match kind {
        SpaceKind::Personal => cx.t().kind_personal,
        SpaceKind::Shared => cx.t().kind_shared,
    }
}

/// `POST /admin/spaces`: a new shared space.
pub async fn create(cx: Console, form: Fields) -> ConsoleResult<Response> {
    let space = spaces::create(
        cx.db(),
        cx.actor(),
        &NewSpace {
            name: form.text("name").to_owned(),
        },
    )
    .await?;
    Ok(cx.redirect(&format!("{BASE}/spaces/{}?done=space-created", space.id)))
}

/// `GET /admin/spaces/{id}`.
pub async fn page(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let t = cx.t();
    let space_id = id(&raw)?;
    let space = spaces::get(cx.db(), cx.actor(), space_id).await?;
    let base = format!("{BASE}/spaces/{space_id}");
    let members_part = members_section(&state, &cx, &space, None).await?;
    let delete = Confirm {
        id: "delete-space",
        open_label: t.delete_space,
        whose: None,
        title: &(t.delete_space_title)(&space.name),
        text: t.delete_space_text,
        action: &format!("{base}/delete"),
        confirm_label: t.delete_space,
        danger: true,
        hidden: &[("version", space.version.to_string())],
    };
    Ok(cx.page(Section::Spaces, &space.name, html! {
        p.crumbs { a href={ (BASE) "/spaces" } { (t.nav_spaces) } }
        div.page-head {
            div {
                h1 { (space.name) }
                p.lead {
                    (kind_words(&cx, space.kind))
                    @if space.deleted_at.is_some() { " " (layout::pill(Tone::Warn, t.deleted)) }
                }
            }
        }
        @if let Some(at) = space.deleted_at {
            div.card.attention {
                p {
                    (t.space_deleted_text) " "
                    span.muted {
                        (t.deleted_on) " " (layout::ago(&cx, at)) " · "
                        ((t.restorable_until)(&restorable_until(&cx, at)))
                    }
                }
                (layout::action_button(&cx, &format!("{base}/restore"), t.restore_space, "button", None, &[]))
            }
        } @else {
            section.card aria-labelledby="rename-h" {
                h2 #rename-h { (t.rename) }
                form.form.inline-form method="post" action=(base) hx-post=(base) {
                    (cx.csrf_field())
                    input type="hidden" name="version" value=(space.version);
                    div.field {
                        label for="space-name" { (t.field_space_name) }
                        input #space-name name="name" type="text" required maxlength="80" value=(space.name);
                    }
                    button.button type="submit" { (t.save_name) }
                }
            }
        }
        (members_part)
        @if space.kind == SpaceKind::Shared && space.deleted_at.is_none() {
            section.card aria-labelledby="delete-h" {
                h2 #delete-h { (t.delete_space) }
                p { (t.delete_space_hint) }
                (layout::confirm(&cx, &delete))
            }
        }
    }))
}

/// The members with their role and end date, and the add form: a
/// section htmx swaps after each change.
async fn members_section(
    state: &AppState,
    cx: &Console,
    space: &Space,
    message: Option<&str>,
) -> Result<Html, ConsoleError> {
    let t = cx.t();
    let system = state.db().system();
    let list: Vec<Member> = members::list(cx.db(), &system, cx.actor(), space.id).await?;
    // Nothing to change: a personal space has its person alone, and a
    // deleted space must be restored first (the kernel refuses both).
    let read_only = if space.deleted_at.is_some() {
        Some(t.deleted_members_hint)
    } else if space.kind == SpaceKind::Personal {
        Some(t.personal_members_hint)
    } else {
        None
    };
    if let Some(hint) = read_only {
        return Ok(html! {
            section #members.card aria-labelledby="members-h" {
                h2 #members-h { (t.members) }
                p.hint { (hint) }
                @if list.is_empty() {
                    (layout::empty(t.no_members, ""))
                } @else {
                    ul.members {
                        @for m in &list {
                            li {
                                div.member-name {
                                    strong { (m.display_name) }
                                    " " span.muted { (role_words(t, m.role)) }
                                    @if m.expired { " " (layout::pill(Tone::Warn, t.membership_ended)) }
                                    @else if let Some(at) = m.expires_at {
                                        " " span.muted { ((t.member_until)(&time::date(t, at, cx.now()))) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
    }
    let candidates: Vec<_> = everyone(cx)
        .await?
        .into_iter()
        .filter(|p| p.status != PersonStatus::Disabled && !list.iter().any(|m| m.user_id == p.id))
        .collect();
    let base = format!("{BASE}/spaces/{}", space.id);
    let add = format!("{base}/members");
    let roles = [SpaceRole::Viewer, SpaceRole::Editor, SpaceRole::Owner];
    let min_date = time::input_date(cx.now());
    Ok(html! {
        section #members.card aria-labelledby="members-h" {
            h2 #members-h { (t.members) }
            @if let Some(message) = message { (layout::notice(message)) }
            @if list.is_empty() {
                (layout::empty(t.no_members, t.no_members_hint))
            } @else {
                ul.members {
                    @for m in &list {
                        @let row = format!("m-{}", m.user_id);
                        @let url = format!("{base}/members/{}", m.user_id);
                        // One group per member, named after them, so "Access",
                        // "Until", "Save" and "Remove" say whose they are.
                        li role="group" aria-labelledby={ (row) "-name" } {
                            div.member-name {
                                strong id={ (row) "-name" } { (m.display_name) }
                                @if m.expired { " " (layout::pill(Tone::Warn, t.membership_ended)) }
                                @else if let Some(at) = m.expires_at {
                                    " " span.muted { ((t.member_until)(&time::date(t, at, cx.now()))) }
                                }
                            }
                            form.member-form method="post" action=(url) hx-post=(url) hx-target="#members" hx-swap="outerHTML" {
                                (cx.csrf_field())
                                input type="hidden" name="version" value=(m.version);
                                div.field {
                                    label for={ (row) "-role" } { (t.field_role) }
                                    select id={ (row) "-role" } name="role" {
                                        @for role in roles {
                                            option value=(role.as_str()) selected[role == m.role] { (role_words(t, role)) }
                                        }
                                    }
                                }
                                div.field {
                                    label for={ (row) "-until" } { (t.field_until) }
                                    input id={ (row) "-until" } name="until" type="date" min=(min_date)
                                        value=[m.expires_at.map(time::input_date)];
                                }
                                button.button.secondary type="submit" { (layout::named(t.save, &m.display_name)) }
                            }
                            (layout::action_button(cx, &format!("{url}/remove"), layout::named(t.remove, &m.display_name),
                                "button secondary", Some("#members"), &[]))
                        }
                    }
                }
            }
            h3 { (t.add_member) }
            @if candidates.is_empty() {
                p.muted { (t.everyone_is_member) }
            } @else {
                form.form.member-form method="post" action=(add) hx-post=(add) hx-target="#members" hx-swap="outerHTML" {
                    (cx.csrf_field())
                    div.field {
                        label for="new-member" { (t.field_person) }
                        select #new-member name="person" required {
                            @for p in &candidates { option value=(p.id) { (p.display_name) } }
                        }
                    }
                    div.field {
                        label for="new-role" { (t.field_role) }
                        select #new-role name="role" {
                            @for role in roles {
                                option value=(role.as_str()) selected[role == SpaceRole::Editor] { (role_words(t, role)) }
                            }
                        }
                    }
                    div.field {
                        label for="new-until" { (t.field_until_optional) }
                        input #new-until name="until" type="date" min=(min_date);
                    }
                    button.button type="submit" { (t.add_member) }
                }
            }
        }
    })
}

/// The end date from a form: empty → none; a date → 23:59 that day.
fn until(form: &Fields) -> Result<Option<chrono::DateTime<chrono::Utc>>, ConsoleError> {
    let raw = form.text("until");
    if raw.is_empty() {
        return Ok(None);
    }
    time::end_of_day(raw)
        .map(Some)
        .ok_or_else(|| Error::invalid("that end date is not a date").into())
}

async fn after_member_change(
    state: &AppState,
    cx: &Console,
    space_id: Uuid,
    done: &str,
    message: &'static str,
) -> ConsoleResult<Response> {
    if cx.is_htmx() {
        let space = spaces::get(cx.db(), cx.actor(), space_id).await?;
        return Ok(members_section(state, cx, &space, Some(message))
            .await?
            .into_response());
    }
    Ok(see_other(&format!("{BASE}/spaces/{space_id}?done={done}")))
}

/// `POST /admin/spaces/{id}/members`.
pub async fn add_member(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    let user_id = form
        .optional_id("person")?
        .ok_or_else(|| ConsoleError::from(Error::invalid("choose a person to add")))?;
    let role = parse_role(form.text("role")).ok_or_else(ConsoleError::stale_form)?;
    let new = NewMember {
        user_id,
        role,
        expires_at: until(&form)?,
    };
    members::add(cx.db(), &state.db().system(), cx.actor(), space_id, &new).await?;
    after_member_change(&state, &cx, space_id, "member-added", cx.t().member_added).await
}

/// `POST /admin/spaces/{id}/members/{user}`: role and end date.
pub async fn update_member(
    State(state): State<AppState>,
    cx: Console,
    Path((raw, raw_user)): Path<(String, String)>,
    form: Fields,
) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    let user_id = id(&raw_user)?;
    let change = MemberChange {
        role: Some(parse_role(form.text("role")).ok_or_else(ConsoleError::stale_form)?),
        expires_at: Some(until(&form)?),
    };
    members::update(
        cx.db(),
        &state.db().system(),
        cx.actor(),
        space_id,
        user_id,
        form.version()?,
        &change,
    )
    .await?;
    after_member_change(&state, &cx, space_id, "member-saved", cx.t().member_saved).await
}

/// `POST /admin/spaces/{id}/members/{user}/remove`.
pub async fn remove_member(
    State(state): State<AppState>,
    cx: Console,
    Path((raw, raw_user)): Path<(String, String)>,
) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    let user_id = id(&raw_user)?;
    members::remove(cx.db(), &state.db().system(), cx.actor(), space_id, user_id).await?;
    after_member_change(
        &state,
        &cx,
        space_id,
        "member-removed",
        cx.t().member_removed,
    )
    .await
}

/// `POST /admin/spaces/{id}`: rename.
pub async fn rename(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    spaces::rename(
        cx.db(),
        cx.actor(),
        space_id,
        form.version()?,
        &SpaceChange {
            name: form.text("name").to_owned(),
        },
    )
    .await?;
    Ok(cx.redirect(&format!("{BASE}/spaces/{space_id}?done=space-renamed")))
}

/// `POST /admin/spaces/{id}/delete`.
pub async fn delete(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    spaces::delete(cx.db(), cx.actor(), space_id, form.version()?).await?;
    Ok(see_other(&format!(
        "{BASE}/spaces?tab=all&done=space-deleted"
    )))
}

/// `POST /admin/spaces/{id}/restore`.
pub async fn restore(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let space_id = id(&raw)?;
    spaces::restore(cx.db(), cx.actor(), space_id).await?;
    Ok(see_other(&format!(
        "{BASE}/spaces/{space_id}?done=space-restored"
    )))
}
