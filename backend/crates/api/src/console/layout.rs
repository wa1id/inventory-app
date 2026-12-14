//! The page shell and the small pieces every console page is built from.
//! Module pages use these too, so the console looks like one thing.
//!
//! Rules (CSP `script-src 'self'; style-src 'self'`): no inline scripts,
//! no `style` attributes, no event-handler attributes. Behaviour comes from
//! htmx attributes and `assets/console.js`; looks from `console.css`.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use maud::{DOCTYPE, Html, ToHtml, html};
use thuis_kernel::Actor;

use super::strings::{self, Strings};
use super::{BASE, Console, ConsoleError, assets, time};

/// htmx settings (read from a meta tag; no inline script): no injected
/// `<style>`, no `eval`, no scripts from responses, same-origin requests
/// only, no copies of pages (they hold the CSRF token) in `localStorage`,
/// and error responses (4xx/5xx) are swapped too: they carry the message.
pub const HTMX_CONFIG: &str = r#"{"includeIndicatorStyles":false,"allowEval":false,"allowScriptTags":false,"selfRequestsOnly":true,"historyCacheSize":0,"refreshOnHistoryMiss":true,"getCacheBusterParam":false,"responseHandling":[{"code":"204","swap":false},{"code":"[23]..","swap":true},{"code":"[45]..","swap":true,"error":true},{"code":"...","swap":false}]}"#;

/// Which navigation entry a page belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// `/admin`.
    Overview,
    /// `/admin/people`.
    People,
    /// `/admin/spaces`.
    Spaces,
    /// `/admin/presets`.
    Presets,
    /// `/admin/system`.
    System,
    /// `/admin/printing`.
    Printing,
    /// `/admin/account`.
    Account,
    /// A module's pages, by key.
    Module(&'static str),
}

/// How a status reads at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Fine.
    Good,
    /// Needs a look soon.
    Warn,
    /// Broken.
    Bad,
    /// Neither.
    Neutral,
}

impl Tone {
    fn class(self) -> &'static str {
        match self {
            Self::Good => "pill good",
            Self::Warn => "pill warn",
            Self::Bad => "pill bad",
            Self::Neutral => "pill",
        }
    }
}

/// The tab icon: the accent dot, inline (so the browser asks for no
/// `/favicon.ico`; the CSP allows `data:` images).
const ICON: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'%3E%3Ccircle cx='8' cy='8' r='7' fill='%23e84700'/%3E%3C/svg%3E";

fn head(t: &Strings, title: &str) -> Html {
    html! {
        meta charset="utf-8";
        meta name="viewport" content="width=device-width, initial-scale=1";
        meta name="color-scheme" content="light dark";
        meta name="referrer" content="same-origin";
        meta name="htmx-config" content=(HTMX_CONFIG);
        title { (title) " · " (t.console_title) }
        link rel="icon" href=(ICON);
        link rel="stylesheet" href=(assets::css_url());
        script src=(assets::htmx_url()) defer {}
        script src=(assets::js_url()) defer {}
    }
}

/// A full console page: header, navigation, the message area (`#flash`)
/// and `content`.
pub fn document(cx: &Console, section: Section, title: &str, content: Html) -> Html {
    document_with(cx, section, title, None, content)
}

/// [`document`] with a message of the page's own in `#flash` (a module's
/// words for its `?done=` key); `None`: the console's words for the key.
pub fn document_with(
    cx: &Console,
    section: Section,
    title: &str,
    flash: Option<&str>,
    content: Html,
) -> Html {
    let t = cx.t();
    let flash = flash.or_else(|| done_message(t, cx.path()));
    let mut items: Vec<(Section, String, &str)> = vec![
        (Section::Overview, BASE.to_owned(), t.nav_overview),
        (Section::People, format!("{BASE}/people"), t.nav_people),
        (Section::Spaces, format!("{BASE}/spaces"), t.nav_spaces),
        (Section::Presets, format!("{BASE}/presets"), t.nav_presets),
        (Section::System, format!("{BASE}/system"), t.nav_system),
        (
            Section::Printing,
            format!("{BASE}/printing"),
            t.nav_printing,
        ),
    ];
    for entry in cx.nav() {
        items.push((
            Section::Module(entry.key),
            format!("{BASE}/{}", entry.key),
            entry.title,
        ));
    }
    items.push((Section::Account, format!("{BASE}/account"), t.nav_account));
    let headers = serde_json::json!({ "X-CSRF-Token": cx.csrf_token() }).to_string();
    html! {
        (DOCTYPE)
        html lang=(t.lang) {
            head { (head(t, title)) }
            body hx-headers=(headers) {
                a.skip href="#main" { (t.skip_to_content) }
                header.top {
                    div.bar {
                        a.brand href=(BASE) {
                            span.mark aria-hidden="true" {}
                            span { (t.brand) }
                            span.brand-sub { (t.console_title) }
                        }
                        span.who { (t.signed_in_as) " " strong { (cx.actor().display_name()) } }
                    }
                    nav.nav aria-label=(t.nav_label) {
                        ul {
                            @for (item, href, label) in &items {
                                li {
                                    a href=(href) aria-current=[(*item == section).then_some("page")] {
                                        (label)
                                    }
                                }
                            }
                        }
                    }
                }
                main #main tabindex="-1" {
                    div #flash role="status" aria-live="polite" {
                        @if let Some(message) = flash { p.notice { (message) } }
                    }
                    (content)
                }
            }
        }
    }
}

/// The confirmation named by `?done=` (a key of [`Strings::done`]).
fn done_message(t: &Strings, path: &str) -> Option<&'static str> {
    (t.done)(&done_key(path)?)
}

/// The value of `?done=` in `path`.
pub(crate) fn done_key(path: &str) -> Option<String> {
    let query = path.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or("");
    let pairs: Vec<(String, String)> = serde_urlencoded::from_str(query).ok()?;
    pairs.into_iter().find(|(k, _)| k == "done").map(|(_, v)| v)
}

/// A page outside the console's layout (sign-in, not the admin, errors
/// before the gate let the request through).
pub fn bare_page(t: &Strings, title: &str, message: &str) -> Html {
    bare_document(
        t,
        title,
        html! {
            h1 { (title) }
            p { (message) }
            p { a.button href=(BASE) { (t.go_to_console) } }
        },
    )
}

/// A minimal document around `content`.
pub fn bare_document(t: &Strings, title: &str, content: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang=(t.lang) {
            head { (head(t, title)) }
            body.bare {
                main #main.narrow {
                    p.brand-line { span.mark aria-hidden="true" {} (t.brand) }
                    (content)
                }
            }
        }
    }
}

/// Signed in, but not the admin: a plain 403 with a way to sign out.
pub fn not_admin(actor: &Actor, csrf: &str) -> Response {
    let t = strings::for_locale(actor.locale());
    let page = bare_document(
        t,
        t.not_admin_title,
        html! {
            h1 { (t.not_admin_title) }
            p { (t.not_admin_text) }
            p.muted { (t.signed_in_as) " " strong { (actor.display_name()) } "." }
            form method="post" action={ (BASE) "/sign-out" } {
                input type="hidden" name="_csrf" value=(csrf);
                button.button.secondary type="submit" { (t.sign_out) }
            }
        },
    );
    (StatusCode::FORBIDDEN, page).into_response()
}

/// A failed request as a page, with a way back. `gone`: a page that does
/// not exist was asked for (not a form that failed).
pub fn failure_page(cx: &Console, err: &ConsoleError, back: String, gone: bool) -> Html {
    let t = cx.t();
    let section = section_of(cx, &back);
    let title = if gone { t.gone_title } else { t.error_title };
    document(
        cx,
        section,
        title,
        html! {
            div.page-head { h1 { (title) } }
            div.card {
                (alert(err.message()))
                p { a.button.secondary href=(back) { (t.go_back) } }
            }
        },
    )
}

/// The first segment after `/admin`, and whether more follow.
fn first_segment(path: &str) -> (&str, bool) {
    let page = path.split(['?', '#']).next().unwrap_or("");
    let rest = page.strip_prefix(BASE).unwrap_or("");
    let mut segments = rest.split('/').skip(1);
    let first = segments.next().unwrap_or("");
    (first, segments.next().is_some())
}

fn section_of(cx: &Console, path: &str) -> Section {
    match first_segment(path).0 {
        "people" | "invites" => Section::People,
        "spaces" => Section::Spaces,
        "presets" => Section::Presets,
        "system" => Section::System,
        "printing" => Section::Printing,
        "account" => Section::Account,
        key => cx
            .nav()
            .iter()
            .find(|e| e.key == key)
            .map_or(Section::Overview, |e| Section::Module(e.key)),
    }
}

/// The start page of the section `path` is in (`/admin/spaces/<id>` →
/// `/admin/spaces`); the overview for anything else. Where "Go back" leads
/// from a page that is gone.
pub fn section_root(cx: &Console, path: &str) -> String {
    let (first, more) = first_segment(path);
    match first {
        "people" | "invites" => format!("{BASE}/people"),
        "spaces" | "presets" | "system" | "printing" | "account" => format!("{BASE}/{first}"),
        key if more && cx.nav().iter().any(|e| e.key == key) => format!("{BASE}/{key}"),
        _ => BASE.to_owned(),
    }
}

/// A page title with an optional line under it and actions on the right.
pub fn page_head(title: &str, lead: Option<&str>, actions: Html) -> Html {
    html! {
        div.page-head {
            div {
                h1 { (title) }
                @if let Some(lead) = lead { p.lead { (lead) } }
            }
            div.actions { (actions) }
        }
    }
}

/// An error message (read out at once).
pub fn alert(message: &str) -> Html {
    html! { p.alert role="alert" { (message) } }
}

/// A confirmation (read out politely).
pub fn notice(message: &str) -> Html {
    html! { p.notice role="status" { (message) } }
}

/// A confirmation for the page's message area (`#flash`, a live region
/// that is always there), sent next to an htmx fragment: htmx puts it in
/// `#flash` (`hx-swap-oob`). Use it for actions inside a region that
/// refreshes itself, where a notice would be gone at the next refresh.
pub fn flash(message: &str) -> Html {
    html! { div hx-swap-oob="innerHTML:#flash" { p.notice { (message) } } }
}

/// A control's visible word plus, for screen readers only, whose it is:
/// "Remove" + " Alice" reads "Remove Alice" where a list repeats "Remove".
pub fn named(label: &str, whose: &str) -> Html {
    html! { (label) span.visually-hidden { " " (whose) } }
}

/// What a list shows when it has nothing in it.
pub fn empty(title: &str, hint: &str) -> Html {
    html! {
        div.empty {
            p.empty-title { (title) }
            @if !hint.is_empty() { p.muted { (hint) } }
        }
    }
}

/// A small status label.
pub fn pill(tone: Tone, label: &str) -> Html {
    html! { span class=(tone.class()) { (label) } }
}

/// A past moment, relative, with the full moment on hover.
pub fn ago(cx: &Console, at: DateTime<Utc>) -> Html {
    let t = cx.t();
    html! {
        time datetime=(at.to_rfc3339()) title=(time::full(t, at)) { (time::ago(t, at, cx.now())) }
    }
}

/// A moment as a day and time, with the full moment on hover.
pub fn moment(cx: &Console, at: DateTime<Utc>) -> Html {
    let t = cx.t();
    html! {
        time datetime=(at.to_rfc3339()) title=(time::full(t, at)) { (time::moment(t, at, cx.now())) }
    }
}

/// A button that opens a confirmation dialog holding a real form: the
/// dialog's "Cancel" closes it, its main button posts the form (with the
/// CSRF field and `hidden` fields).
pub struct Confirm<'a> {
    /// Unique on the page.
    pub id: &'a str,
    /// The button that opens it.
    pub open_label: &'a str,
    /// Whose it is, read out after `open_label` where a list repeats the
    /// button ("Disconnect" + "Desk computer"); `None` when it is unique.
    pub whose: Option<&'a str>,
    /// The dialog's heading.
    pub title: &'a str,
    /// What will happen.
    pub text: &'a str,
    /// Where the form posts.
    pub action: &'a str,
    /// The confirming button.
    pub confirm_label: &'a str,
    /// Red buttons (something is taken away).
    pub danger: bool,
    /// Extra hidden fields.
    pub hidden: &'a [(&'a str, String)],
}

/// Renders a [`Confirm`].
pub fn confirm(cx: &Console, c: &Confirm<'_>) -> Html {
    let t = cx.t();
    let class = if c.danger {
        "button danger"
    } else {
        "button secondary"
    };
    let title_id = format!("{}-title", c.id);
    let text_id = format!("{}-text", c.id);
    html! {
        button class=(class) type="button" data-dialog=(c.id) aria-haspopup="dialog" {
            @match c.whose {
                Some(whose) => { (named(c.open_label, whose)) }
                None => { (c.open_label) }
            }
        }
        dialog id=(c.id) aria-labelledby=(title_id) aria-describedby=(text_id) {
            h2 id=(title_id) { (c.title) }
            p id=(text_id) { (c.text) }
            div.dialog-actions {
                form method="dialog" {
                    button.button.secondary type="submit" { (t.cancel) }
                }
                form method="post" action=(c.action) {
                    (cx.csrf_field())
                    @for (name, value) in c.hidden {
                        input type="hidden" name=(name) value=(value);
                    }
                    button class=(if c.danger { "button danger" } else { "button" }) type="submit" {
                        (c.confirm_label)
                    }
                }
            }
        }
    }
}

/// A form that posts to `action` with one button (and hidden fields).
/// With `target`, htmx posts it and swaps the response over that element.
/// `label` is text, or [`named`] where a list repeats the button.
pub fn action_button(
    cx: &Console,
    action: &str,
    label: impl ToHtml,
    class: &str,
    target: Option<&str>,
    hidden: &[(&str, String)],
) -> Html {
    html! {
        form.inline method="post" action=(action)
            hx-post=[target.map(|_| action)] hx-target=[target] hx-swap=[target.map(|_| "outerHTML")] {
            (cx.csrf_field())
            @for (name, value) in hidden {
                input type="hidden" name=(name) value=(value);
            }
            button class=(class) type="submit" { (label) }
        }
    }
}

/// A module key or job kind in words: `returns.print_label` →
/// "Returns print label".
pub fn humanize(key: &str) -> String {
    let words = key.replace(['.', '_', '-'], " ");
    let mut chars = words.trim().chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::strings::EN;

    #[test]
    fn done_keys_map_to_fixed_words() {
        assert_eq!(
            done_message(&EN, "/admin/people?done=saved"),
            Some(EN.saved)
        );
        assert_eq!(done_message(&EN, "/admin/people?done=%3Cscript%3E"), None);
        assert_eq!(done_message(&EN, "/admin/people"), None);
    }

    #[test]
    fn keys_read_as_words() {
        assert_eq!(humanize("returns.print_label"), "Returns print label");
        assert_eq!(humanize(""), "");
    }

    #[test]
    fn values_are_escaped() {
        let page = html! { p title=("\"onmouseover=alert(1)") { ("<script>alert(1)</script>") } };
        assert_eq!(
            page.into_string(),
            "<p title=\"&quot;onmouseover=alert(1)\">&lt;script&gt;alert(1)&lt;/script&gt;</p>"
        );
    }
}
