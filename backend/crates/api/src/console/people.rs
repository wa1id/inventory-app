//! People: the list, open invites, adding someone (an invite with a QR
//! code), and one person's page (details, extra permissions, admin,
//! deactivate, devices, a sign-in QR code for a new phone).

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use maud::{Html, html};
use thuis_kernel::authz::people::{self, EffectivePermissions, Person, PersonChange};
use thuis_kernel::authz::presets::{self, Preset};
use thuis_kernel::authz::spaces;
use thuis_kernel::authz::sync::{self, RegisteredPermission};
use thuis_kernel::identity::invites::{
    self, FoundInvite, InviteInfo, InviteState, Invitee, SpaceGrant,
};
use thuis_kernel::identity::session::{self, Revoked, SessionInfo};
use thuis_kernel::identity::{Identity, qr};
use thuis_kernel::people::PersonStatus;
use thuis_kernel::{Error, SessionKind, SpaceRole, SpaceScope};
use uuid::Uuid;

use super::layout::{self, Confirm, Section, Tone};
use super::strings::Strings;
use super::{BASE, Console, ConsoleError, ConsoleResult, Fields, all_pages, see_other, time};
use crate::AppState;

/// A path id; anything else is a page that does not exist.
pub(crate) fn id(raw: &str) -> Result<Uuid, ConsoleError> {
    raw.parse()
        .map_err(|_| ConsoleError::from(Error::not_found("page")))
}

/// Everyone (households are small).
pub(crate) async fn everyone(cx: &Console) -> Result<Vec<Person>, Error> {
    let (db, actor) = (cx.db(), cx.actor());
    all_pages(|q| async move { people::list(db, actor, &q).await }).await
}

/// A status in words.
pub fn status_words(t: &Strings, status: PersonStatus) -> &'static str {
    match status {
        PersonStatus::Active => t.status_active,
        PersonStatus::Invited => t.status_invited,
        PersonStatus::Disabled => t.status_disabled,
    }
}

fn status_tone(status: PersonStatus) -> Tone {
    match status {
        PersonStatus::Active => Tone::Good,
        PersonStatus::Invited => Tone::Neutral,
        PersonStatus::Disabled => Tone::Warn,
    }
}

/// A role in words.
pub fn role_words(t: &Strings, role: SpaceRole) -> &'static str {
    match role {
        SpaceRole::Viewer => t.role_viewer,
        SpaceRole::Editor => t.role_editor,
        SpaceRole::Owner => t.role_owner,
    }
}

/// `viewer`/`editor`/`owner` from a form.
pub fn parse_role(raw: &str) -> Option<SpaceRole> {
    match raw {
        "viewer" => Some(SpaceRole::Viewer),
        "editor" => Some(SpaceRole::Editor),
        "owner" => Some(SpaceRole::Owner),
        _ => None,
    }
}

/// `GET /admin/people`.
pub async fn list(State(state): State<AppState>, cx: Console) -> ConsoleResult<Response> {
    let t = cx.t();
    let everyone = everyone(&cx).await?;
    let invites_part = invites_section(&state, &cx, None).await?;
    Ok(cx.page(Section::People, t.nav_people, html! {
        (layout::page_head(t.nav_people, Some(t.people_lead), html! {
            a.button href={ (BASE) "/people/new" } { (t.add_person) }
        }))
        section.card aria-labelledby="people-h" {
            h2 #people-h.visually-hidden { (t.nav_people) }
            @if everyone.is_empty() {
                (layout::empty(t.no_people, t.no_people_hint))
            } @else {
                table.list {
                    thead { tr {
                        th scope="col" { (t.col_name) }
                        th scope="col" { (t.col_preset) }
                        th scope="col" { (t.col_last_seen) }
                        th scope="col" { (t.col_status) }
                    } }
                    tbody {
                        @for p in &everyone {
                            tr {
                                td data-label=(t.col_name) {
                                    a href={ (BASE) "/people/" (p.id) } { strong { (p.display_name) } }
                                    @if p.is_admin { " " span.badge { (t.admin_badge) } }
                                }
                                td data-label=(t.col_preset) {
                                    @match &p.preset {
                                        Some(preset) => { (preset.name) }
                                        None => { span.muted { (t.no_preset) } }
                                    }
                                }
                                td data-label=(t.col_last_seen) {
                                    @match p.last_seen_at {
                                        Some(at) => { (layout::ago(&cx, at)) }
                                        None => { span.muted { (t.never) } }
                                    }
                                }
                                td data-label=(t.col_status) {
                                    (layout::pill(status_tone(p.status), status_words(t, p.status)))
                                }
                            }
                        }
                    }
                }
            }
        }
        (invites_part)
    }))
}

/// The open invites, as a section htmx can swap.
async fn invites_section(
    state: &AppState,
    cx: &Console,
    message: Option<&str>,
) -> Result<Html, ConsoleError> {
    let t = cx.t();
    let mut tx = cx.db().begin().await?;
    let open = invites::list_open(&mut tx, None, 100).await?;
    tx.commit().await?;
    let identity = state.services().require::<Identity>()?;
    Ok(html! {
        section #invites.card aria-labelledby="invites-h" {
            h2 #invites-h { (t.open_invites) }
            @if let Some(message) = message { (layout::notice(message)) }
            @if open.is_empty() {
                (layout::empty(t.no_open_invites, t.no_open_invites_hint))
            } @else {
                table.list {
                    thead { tr {
                        th scope="col" { (t.col_for) }
                        th scope="col" { (t.col_kind) }
                        th scope="col" { (t.col_works_until) }
                        th scope="col" { span.visually-hidden { (t.col_actions) } }
                    } }
                    tbody {
                        @for invite in &open {
                            tr {
                                td data-label=(t.col_for) { strong { (invite.display_name) } }
                                td data-label=(t.col_kind) {
                                    @if invite.new_person { (t.invite_new) } @else { (t.invite_link) }
                                }
                                td data-label=(t.col_works_until) {
                                    (time::until(t, invite.expires_at, cx.now()))
                                }
                                td.row-actions {
                                    @if identity.invite_code(invite.id).is_some() {
                                        a.button.secondary href={ (BASE) "/invites/" (invite.id) } {
                                            (layout::named(t.show_qr, &invite.display_name))
                                        }
                                    }
                                    (layout::action_button(cx, &format!("{BASE}/invites/{}/cancel", invite.id),
                                        layout::named(t.cancel_invite, &invite.display_name),
                                        "button secondary", Some("#invites"), &[]))
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

/// `GET /admin/people/new`.
pub async fn new_form(cx: Console) -> ConsoleResult<Response> {
    let t = cx.t();
    let (db, actor) = (cx.db(), cx.actor());
    let presets = presets::list(db, actor).await?;
    let shared =
        all_pages(
            |q| async move { spaces::list(db, actor, Some(SpaceScope::Shared), false, &q).await },
        )
        .await?;
    let action = format!("{BASE}/people/new");
    Ok(cx.page(
        Section::People,
        t.add_person,
        html! {
            (layout::page_head(t.add_person, Some(t.add_person_lead), html! {}))
            form.card.form method="post" action=(action) hx-post=(action) {
                (cx.csrf_field())
                div.field {
                    label for="name" { (t.field_name) }
                    input #name name="name" type="text" required maxlength="80" autocomplete="off";
                }
                div.field {
                    label for="locale" { (t.field_language) }
                    select #locale name="locale" {
                        option value="nl" selected { (t.lang_nl) }
                        option value="en" { (t.lang_en) }
                    }
                }
                div.field {
                    label for="preset" { (t.field_preset) }
                    select #preset name="preset" aria-describedby="preset-hint" {
                        option value="" { (t.no_preset) }
                        @for preset in &presets {
                            option value=(preset.id) { (preset.name) }
                        }
                    }
                    p #preset-hint.hint { (t.preset_hint) }
                }
                fieldset.field {
                    legend { (t.field_spaces) }
                    @if shared.is_empty() {
                        p.muted { (t.no_shared_spaces) }
                    } @else {
                        p.hint { (t.spaces_hint) }
                        @for space in &shared {
                            div.space-pick {
                                label for={ "space-" (space.id) } { (space.name) }
                                select id={ "space-" (space.id) } name={ "space-" (space.id) } {
                                    option value="" { (t.role_none) }
                                    option value="viewer" { (t.role_viewer) }
                                    option value="editor" { (t.role_editor) }
                                    option value="owner" { (t.role_owner) }
                                }
                            }
                        }
                    }
                }
                div.form-actions {
                    button.button type="submit" { (t.add_person) }
                    a.button.secondary href={ (BASE) "/people" } { (t.cancel) }
                }
            }
        },
    ))
}

/// `POST /admin/people/new`: makes the person and their invite, then
/// shows the QR code.
pub async fn create(
    State(state): State<AppState>,
    cx: Console,
    form: Fields,
) -> ConsoleResult<Response> {
    let name = form.text("name");
    let locale = match form.text("locale") {
        "en" => "en",
        _ => "nl",
    };
    let preset_id = form.optional_id("preset")?;
    let mut grants = Vec::new();
    for (key, value) in form.pairs() {
        if let Some(raw) = key.strip_prefix("space-")
            && let (Ok(space_id), Some(role)) = (raw.parse::<Uuid>(), parse_role(value))
        {
            grants.push(SpaceGrant {
                space_id,
                role,
                expires_at: None,
            });
        }
    }
    let invitee = Invitee::NewPerson {
        display_name: name,
        locale,
        preset_id,
        spaces: &grants,
    };
    let invite = make_invite(&state, &cx, &invitee).await?;
    Ok(cx.redirect(&format!("{BASE}/invites/{invite}")))
}

/// Creates an invite the way `POST /api/v1/invites` does (system context
/// for the new person and their memberships; the audit row names the
/// admin) and remembers its code so the QR code can be shown.
async fn make_invite(
    state: &AppState,
    cx: &Console,
    invitee: &Invitee<'_>,
) -> Result<Uuid, ConsoleError> {
    cx.actor().require_admin()?;
    let identity = state.services().require::<Identity>()?;
    let mut tx = state.db().system().begin().await?;
    let created =
        invites::create(&mut tx, identity.origin(), cx.actor().user_id(), invitee).await?;
    tx.commit().await?;
    let id = created.id;
    identity.remember_invite_code(created.id, created.code, created.expires_at);
    Ok(id)
}

/// `GET /admin/invites/{id}`: the QR code, the link and until when it
/// works.
pub async fn invite(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let t = cx.t();
    let invite_id = id(&raw)?;
    let identity = state.services().require::<Identity>()?;
    let mut tx = cx.db().begin().await?;
    let found = invites::get(&mut tx, invite_id).await?;
    tx.commit().await?;
    let Some(FoundInvite { info, state: now }) = found else {
        return Err(Error::not_found("invite").into());
    };
    let person_page = format!("{BASE}/people/{}", info.user_id);
    let new_invite = format!("{person_page}/link");
    if now != InviteState::Open {
        identity.forget_invite_code(invite_id);
        let person = people::get(cx.db(), cx.actor(), info.user_id).await?;
        return Ok(cx.page(
            Section::People,
            t.invite_gone_title,
            html! {
                (layout::page_head(t.invite_gone_title, None, html! {}))
                div.card {
                    p { (t.invite_gone_text) }
                    div.form-actions {
                        @if person.status == PersonStatus::Invited {
                            (layout::action_button(&cx, &new_invite, t.make_new_invite, "button", None, &[]))
                        }
                        a.button.secondary href=(person_page) { ((t.back_to_person)(&person.display_name)) }
                    }
                }
            },
        ));
    }
    let title = (t.invite_for)(&info.display_name);
    let code = identity.invite_code(invite_id);
    let cancel = Confirm {
        id: "cancel-invite",
        open_label: t.cancel_invite,
        whose: None,
        title: t.cancel_invite_title,
        text: t.cancel_invite_text,
        action: &format!("{BASE}/invites/{invite_id}/cancel"),
        confirm_label: t.cancel_invite,
        danger: true,
        hidden: &[],
    };
    Ok(cx.page(Section::People, &title, html! {
        (layout::page_head(&title, None, html! {}))
        div.card.invite {
            @match code {
                Some(code) => {
                    @let url = invites::invite_url(identity.origin(), &code);
                    @let svg = qr::svg(&url)?;
                    @let src = format!("data:image/svg+xml;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(svg.as_bytes()));
                    div.qr {
                        img src=(src) width="280" height="280" alt=(t.qr_alt);
                    }
                    div.invite-text {
                        p.big { ((t.works_once_until)(&time::until(t, info.expires_at, cx.now()))) }
                        p { ((if info.new_person { t.invite_scan_new } else { t.invite_scan_link })(&info.display_name)) }
                        div.field {
                            label for="invite-link" { (t.invite_link_label) }
                            div.copy-row {
                                input #invite-link type="text" readonly value=(url);
                                button.button.secondary type="button" data-copy="invite-link" data-copied=(t.copied) { (t.copy_link) }
                            }
                        }
                    }
                }
                None => {
                    div.invite-text {
                        p { ((t.works_once_until)(&time::until(t, info.expires_at, cx.now()))) }
                        p { (t.qr_not_available) }
                        (layout::action_button(&cx, &new_invite, t.make_new_invite, "button", None, &[]))
                    }
                }
            }
        }
        div.form-actions {
            a.button href={ (BASE) "/people" } { (t.done_button) }
            (layout::confirm(&cx, &cancel))
        }
    }))
}

/// `POST /admin/invites/{id}/cancel`.
pub async fn cancel_invite(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let invite_id = id(&raw)?;
    let mut tx = cx.db().begin().await?;
    invites::revoke(&mut tx, invite_id, cx.actor().user_id()).await?;
    tx.commit().await?;
    state
        .services()
        .require::<Identity>()?
        .forget_invite_code(invite_id);
    if cx.is_htmx() {
        let part = invites_section(&state, &cx, Some(cx.t().invite_cancelled)).await?;
        return Ok(part.into_response());
    }
    Ok(see_other(&format!("{BASE}/people?done=invite-cancelled")))
}

/// Everything the person page shows.
struct Profile {
    person: Person,
    permissions: EffectivePermissions,
    registered: Vec<RegisteredPermission>,
    presets: Vec<Preset>,
    devices: Vec<SessionInfo>,
    invite: Option<InviteInfo>,
    /// How many active admins the household has.
    active_admins: usize,
}

async fn profile(cx: &Console, person_id: Uuid) -> Result<Profile, Error> {
    let (db, actor) = (cx.db(), cx.actor());
    let person = people::get(db, actor, person_id).await?;
    let active_admins = everyone(cx)
        .await?
        .iter()
        .filter(|p| p.is_admin && p.status == PersonStatus::Active)
        .count();
    let permissions = people::effective_permissions(db, actor, person_id).await?;
    let registered = sync::registered(db, actor).await?;
    let presets = presets::list(db, actor).await?;
    let mut tx = db.begin().await?;
    let devices = session::list(&mut tx, person_id, actor.session_id(), None, 100).await?;
    let invite = invites::list_open(&mut tx, None, 100)
        .await?
        .into_iter()
        .find(|i| i.user_id == person_id);
    tx.commit().await?;
    Ok(Profile {
        person,
        permissions,
        registered,
        presets,
        devices,
        invite,
        active_admins,
    })
}

/// `GET /admin/people/{id}`.
pub async fn page(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let t = cx.t();
    let person_id = id(&raw)?;
    let p = profile(&cx, person_id).await?;
    let person = &p.person;
    let base = format!("{BASE}/people/{person_id}");
    let new_invite = format!("{base}/link");
    let is_me = person_id == cx.actor().user_id();
    let identity = state.services().require::<Identity>()?;
    let qr_shown = p
        .invite
        .as_ref()
        .is_some_and(|i| identity.invite_code(i.id).is_some());
    let deactivate = Confirm {
        id: "deactivate",
        open_label: t.deactivate,
        whose: None,
        title: &(t.deactivate_title)(&person.display_name),
        text: t.deactivate_text,
        action: &format!("{base}/deactivate"),
        confirm_label: t.deactivate,
        danger: true,
        hidden: &[],
    };
    let remove_admin_title = if is_me {
        t.remove_admin_self_title.to_owned()
    } else {
        (t.remove_admin_title)(&person.display_name)
    };
    let remove_admin = Confirm {
        id: "remove-admin",
        open_label: t.remove_admin,
        whose: None,
        title: &remove_admin_title,
        text: if is_me {
            t.remove_admin_self_text
        } else {
            t.remove_admin_text
        },
        action: &format!("{base}/admin"),
        confirm_label: t.remove_admin,
        danger: true,
        hidden: &[("make", "no".to_owned())],
    };
    let make_admin = Confirm {
        id: "make-admin",
        open_label: t.make_admin,
        whose: None,
        title: &(t.make_admin_title)(&person.display_name),
        text: t.make_admin_confirm,
        action: &format!("{base}/admin"),
        confirm_label: t.make_admin,
        danger: false,
        hidden: &[("make", "yes".to_owned())],
    };
    let only_admin =
        person.is_admin && person.status == PersonStatus::Active && p.active_admins <= 1;
    Ok(cx.page(Section::People, &person.display_name, html! {
        p.crumbs { a href={ (BASE) "/people" } { (t.nav_people) } }
        div.page-head {
            div {
                h1 { (person.display_name) }
                p.lead {
                    (layout::pill(status_tone(person.status), status_words(t, person.status)))
                    @if person.is_admin { " " span.badge { (t.admin_badge) } }
                    @if let Some(at) = person.last_seen_at {
                        " " span.muted { (t.last_seen) " " (layout::ago(&cx, at)) }
                    }
                }
            }
        }
        @if let Some(invite) = &p.invite {
            div.card.attention {
                p {
                    ((t.invite_waiting)(&time::until(t, invite.expires_at, cx.now())))
                    @if qr_shown {
                        " " a href={ (BASE) "/invites/" (invite.id) } { (t.show_qr) }
                    }
                }
                @if !qr_shown {
                    p { (t.qr_not_available) }
                    (layout::action_button(&cx, &new_invite, t.make_new_invite, "button", None, &[]))
                }
            }
        } @else if person.status == PersonStatus::Invited {
            div.card.attention {
                p { (t.invite_closed) }
                (layout::action_button(&cx, &new_invite, t.make_new_invite, "button", None, &[]))
            }
        }
        div.columns {
            section.card aria-labelledby="details-h" {
                h2 #details-h { (t.details) }
                form.form method="post" action=(base) hx-post=(base) {
                    (cx.csrf_field())
                    input type="hidden" name="version" value=(person.version);
                    div.field {
                        label for="name" { (t.field_name) }
                        input #name name="name" type="text" required maxlength="80" value=(person.display_name);
                    }
                    div.field {
                        label for="locale" { (t.field_language) }
                        select #locale name="locale" {
                            option value="nl" selected[person.locale == "nl"] { (t.lang_nl) }
                            option value="en" selected[person.locale == "en"] { (t.lang_en) }
                        }
                    }
                    div.field {
                        label for="preset" { (t.field_preset) }
                        select #preset name="preset" {
                            option value="" selected[person.preset.is_none()] { (t.no_preset) }
                            @for preset in &p.presets {
                                option value=(preset.id)
                                    selected[person.preset.as_ref().is_some_and(|r| r.id == preset.id)] {
                                    (preset.name)
                                }
                            }
                        }
                    }
                    div.form-actions { button.button type="submit" { (t.save_changes) } }
                }
            }
            (permissions_section(&cx, &p, None))
        }
        section.card aria-labelledby="admin-h" {
            h2 #admin-h { (t.admin_section) }
            @if person.is_admin {
                p { ((t.is_admin_text)(&person.display_name)) }
                @if only_admin {
                    p.muted {
                        @if is_me { (t.only_admin_me) } @else { ((t.only_admin)(&person.display_name)) }
                    }
                } @else {
                    (layout::confirm(&cx, &remove_admin))
                }
            } @else if person.status == PersonStatus::Disabled {
                p { (t.make_admin_text) }
                p.muted { (t.reactivate_first) }
            } @else {
                p { (t.make_admin_text) }
                (layout::confirm(&cx, &make_admin))
            }
        }
        (devices_section(&cx, &p, &base))
        div.columns {
            @if person.status != PersonStatus::Invited {
                section.card aria-labelledby="phone-h" {
                    h2 #phone-h { (t.phone_title) }
                    p { (t.phone_text) }
                    @if person.status == PersonStatus::Disabled {
                        p.muted { (t.reactivate_first) }
                    } @else {
                        (layout::action_button(&cx, &new_invite, t.phone_button, "button secondary", None, &[]))
                    }
                }
            }
            section.card aria-labelledby="access-h" {
                h2 #access-h { (t.access_title) }
                @if person.status == PersonStatus::Disabled {
                    p { (t.reactivate_text) }
                    (layout::action_button(&cx, &format!("{base}/reactivate"), t.reactivate, "button", None, &[]))
                } @else if is_me {
                    p.muted { (t.cannot_deactivate_self) }
                } @else {
                    p { (t.deactivate_hint) }
                    (layout::confirm(&cx, &deactivate))
                }
            }
        }
    }))
}

/// The extra permissions, grouped by module, as a section htmx swaps.
fn permissions_section(cx: &Console, p: &Profile, message: Option<&str>) -> Html {
    let t = cx.t();
    let person = &p.person;
    let action = format!("{BASE}/people/{}/permissions", person.id);
    let groups = group_permissions(&p.registered, &p.permissions.extra_permissions);
    let preset_name = person.preset.as_ref().map(|r| r.name.as_str());
    html! {
        section #permissions.card aria-labelledby="perm-h" {
            h2 #perm-h { (t.extra_permissions) }
            @if let Some(message) = message { (layout::notice(message)) }
            @if person.is_admin {
                p.muted { (t.admin_has_all) }
            }
            @if groups.is_empty() {
                (layout::empty(t.no_permissions, t.no_permissions_hint))
            } @else {
                form.form method="post" action=(action) hx-post=(action) hx-target="#permissions" hx-swap="outerHTML" {
                    (cx.csrf_field())
                    p.hint { (t.extra_permissions_hint) }
                    @for (module, perms) in &groups {
                        fieldset.checks {
                            legend { (layout::humanize(module)) }
                            @for perm in perms {
                                @let from_preset = p.permissions.preset_permissions.contains(&perm.key);
                                @let extra = p.permissions.extra_permissions.contains(&perm.key);
                                @let box_id = format!("perm-{}", perm.key.replace('.', "-"));
                                div.check {
                                    @if from_preset {
                                        input id=(box_id) type="checkbox" checked disabled;
                                        @if extra { input type="hidden" name="permission" value=(perm.key); }
                                    } @else {
                                        input id=(box_id) type="checkbox" name="permission" value=(perm.key) checked[extra];
                                    }
                                    label for=(box_id) {
                                        (perm.description)
                                        @if from_preset {
                                            @if let Some(name) = preset_name {
                                                " " span.muted { ((t.comes_with)(name)) }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div.form-actions { button.button type="submit" { (t.save_permissions) } }
                }
            }
        }
    }
}

/// People's permissions by module: agent scopes never, retired ones only
/// while still held.
fn group_permissions<'a>(
    registered: &'a [RegisteredPermission],
    held: &[String],
) -> BTreeMap<&'a str, Vec<&'a RegisteredPermission>> {
    let mut groups: BTreeMap<&str, Vec<&RegisteredPermission>> = BTreeMap::new();
    for perm in registered {
        if perm.agent_scope || (perm.retired && !held.contains(&perm.key)) {
            continue;
        }
        groups.entry(perm.module.as_str()).or_default().push(perm);
    }
    groups
}

/// What kind of device, in words ("Thuis app", "Web browser").
fn device_kind(t: &Strings, device: &SessionInfo) -> &'static str {
    match device.kind {
        SessionKind::App => t.device_app,
        SessionKind::Web => t.device_web,
        SessionKind::Agent => t.device_agent,
    }
}

/// The name the device gave itself; else its kind.
fn device_name(t: &Strings, device: &SessionInfo) -> String {
    match device.device_name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => device_kind(t, device).to_owned(),
    }
}

fn devices_section(cx: &Console, p: &Profile, base: &str) -> Html {
    let t = cx.t();
    devices_list(cx, &p.devices, t.devices_of_person, |d| {
        format!("{base}/devices/{}/sign-out", d.id)
    })
}

/// A person's signed-in devices with "Sign out" on each.
pub(crate) fn devices_list(
    cx: &Console,
    devices: &[SessionInfo],
    title: &str,
    sign_out_url: impl Fn(&SessionInfo) -> String,
) -> Html {
    let t = cx.t();
    html! {
        section.card aria-labelledby="devices-h" {
            h2 #devices-h { (title) }
            @if devices.is_empty() {
                (layout::empty(t.no_devices, t.no_devices_hint))
            } @else {
                table.list {
                    thead { tr {
                        th scope="col" { (t.col_device) }
                        th scope="col" { (t.col_signed_in) }
                        th scope="col" { (t.col_last_used) }
                        th scope="col" { span.visually-hidden { (t.col_actions) } }
                    } }
                    tbody {
                        @for d in devices {
                            tr {
                                td data-label=(t.col_device) {
                                    strong { (device_name(t, d)) }
                                    @if d.device_name.as_deref().is_some_and(|n| !n.trim().is_empty()) {
                                        " " span.muted { "(" (device_kind(t, d)) ")" }
                                    }
                                    @if d.current { " " span.badge { (t.this_device) } }
                                }
                                td data-label=(t.col_signed_in) { (layout::ago(cx, d.created_at)) }
                                td data-label=(t.col_last_used) {
                                    @match d.last_seen_at {
                                        Some(at) => { (layout::ago(cx, at)) }
                                        None => { span.muted { (t.never) } }
                                    }
                                }
                                td.row-actions {
                                    @let name = device_name(t, d);
                                    @if d.kind == SessionKind::Agent {
                                        // A connected computer (the print agent): signing it
                                        // out stops printing, so it asks first.
                                        @let dialog_id = format!("disconnect-{}", d.id);
                                        @let title = (t.disconnect_title)(&name);
                                        (layout::confirm(cx, &Confirm {
                                            id: &dialog_id,
                                            open_label: t.disconnect,
                                            whose: Some(&name),
                                            title: &title,
                                            text: t.disconnect_text,
                                            action: &sign_out_url(d),
                                            confirm_label: t.disconnect,
                                            danger: true,
                                            hidden: &[],
                                        }))
                                    } @else {
                                        (layout::action_button(cx, &sign_out_url(d), layout::named(t.sign_out, &name),
                                            "button secondary", None, &[]))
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

/// `POST /admin/people/{id}`: name, language, preset.
pub async fn update(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    let change = PersonChange {
        display_name: Some(form.text("name").to_owned()),
        locale: Some(
            match form.text("locale") {
                "en" => "en",
                _ => "nl",
            }
            .to_owned(),
        ),
        preset_id: Some(form.optional_id("preset")?),
    };
    people::update(cx.db(), cx.actor(), person_id, form.version()?, &change).await?;
    Ok(cx.redirect(&format!("{BASE}/people/{person_id}?done=saved")))
}

/// `POST /admin/people/{id}/permissions`: the ticked boxes become the
/// person's extra permissions (grants and revokes through the kernel).
pub async fn permissions(
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    let (db, actor) = (cx.db(), cx.actor());
    let current = people::effective_permissions(db, actor, person_id).await?;
    let wanted: Vec<&str> = form.all("permission");
    for key in &wanted {
        if !current.extra_permissions.iter().any(|k| k == key) {
            people::grant(db, actor, person_id, key).await?;
        }
    }
    for key in &current.extra_permissions {
        if !wanted.contains(&key.as_str()) {
            people::revoke(db, actor, person_id, key).await?;
        }
    }
    if cx.is_htmx() {
        let p = profile(&cx, person_id).await?;
        return Ok(permissions_section(&cx, &p, Some(cx.t().permissions_saved)).into_response());
    }
    Ok(see_other(&format!(
        "{BASE}/people/{person_id}?done=permissions-saved"
    )))
}

/// `POST /admin/people/{id}/admin` (`make=yes|no`).
pub async fn admin(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    let make = match form.text("make") {
        "yes" => true,
        "no" => false,
        _ => return Err(ConsoleError::stale_form()),
    };
    people::set_admin(cx.db(), cx.actor(), person_id, make).await?;
    let done = if make { "admin-made" } else { "admin-removed" };
    Ok(see_other(&format!("{BASE}/people/{person_id}?done={done}")))
}

/// `POST /admin/people/{id}/deactivate`: also signs them out everywhere.
pub async fn deactivate(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    people::deactivate(cx.db(), cx.actor(), person_id).await?;
    Ok(see_other(&format!(
        "{BASE}/people/{person_id}?done=deactivated"
    )))
}

/// `POST /admin/people/{id}/reactivate`.
pub async fn reactivate(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    people::reactivate(cx.db(), cx.actor(), person_id).await?;
    Ok(see_other(&format!(
        "{BASE}/people/{person_id}?done=reactivated"
    )))
}

/// `POST /admin/people/{id}/link`: an invite that signs this person in on
/// the phone that scans it.
pub async fn link(
    State(state): State<AppState>,
    cx: Console,
    Path(raw): Path<String>,
) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    let invite = make_invite(&state, &cx, &Invitee::Existing { user_id: person_id }).await?;
    Ok(see_other(&format!("{BASE}/invites/{invite}")))
}

/// `POST /admin/people/{id}/devices/{session}/sign-out`.
pub async fn sign_out_device(
    cx: Console,
    Path((raw, raw_session)): Path<(String, String)>,
) -> ConsoleResult<Response> {
    let person_id = id(&raw)?;
    let session_id = id(&raw_session)?;
    let mut tx = cx.db().begin().await?;
    let outcome = session::revoke(&mut tx, cx.actor().user_id(), session_id).await?;
    tx.commit().await?;
    match outcome {
        Revoked::NotFound => Err(Error::not_found("device").into()),
        Revoked::Now { .. } | Revoked::Already => Ok(see_other(&format!(
            "{BASE}/people/{person_id}?done=signed-out"
        ))),
    }
}
