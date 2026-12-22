//! The few HTML pages a browser sees outside the console: "Open in Thuis"
//! (invites, the console's QR code), the login link, and errors. Plain
//! words, Dutch or English from `Accept-Language`, no scripts, no outside
//! resources.

use std::time::Duration;

use axum::http::header::{
    ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION,
    REFERRER_POLICY, RETRY_AFTER, SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use thuis_kernel::identity::flow::Failure;

/// The page language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// English (the default).
    En,
    /// Dutch.
    Nl,
}

impl Lang {
    /// The first of `nl` / `en` in `Accept-Language` (quality order as sent).
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let header = headers
            .get(ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let mut ranked: Vec<(u16, Self)> = header
            .split(',')
            .filter_map(|part| {
                let mut pieces = part.split(';');
                let tag = pieces.next()?.trim().to_ascii_lowercase();
                let lang = if tag == "nl" || tag.starts_with("nl-") {
                    Self::Nl
                } else if tag == "en" || tag.starts_with("en-") {
                    Self::En
                } else {
                    return None;
                };
                let quality = pieces
                    .find_map(|p| p.trim().strip_prefix("q="))
                    .map_or(1000, quality);
                (quality > 0).then_some((quality, lang))
            })
            .collect();
        // Stable: equal qualities keep the order they were sent in.
        ranked.sort_by_key(|r| std::cmp::Reverse(r.0));
        ranked.first().map_or(Self::En, |(_, lang)| *lang)
    }

    fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Nl => "nl",
        }
    }

    fn pick(self, en: &'static str, nl: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::Nl => nl,
        }
    }
}

/// An HTTP quality value (`1`, `0.8`, `0.125`) in thousandths; garbage
/// counts as 0.
fn quality(raw: &str) -> u16 {
    let raw = raw.trim();
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    let thousandths = format!("{fraction:0<3}").parse::<u16>().unwrap_or(0);
    match whole {
        "1" => 1000,
        "0" => thousandths,
        _ => 0,
    }
}

/// Headers every identity page and redirect carries: never cached, never
/// framed, never sending our URL (which may hold a code) to another site.
///
/// `same-origin`, not `no-referrer`: with `no-referrer` a browser posts a
/// form with `Origin: null`, and the origin check on our own form fails.
pub fn harden(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
             frame-ancestors 'none'; base-uri 'none'",
        ),
    );
}

/// A 303 redirect to `location` (an absolute URL or a local path), setting
/// `cookies`.
pub fn redirect(location: &str, cookies: &[HeaderValue]) -> Response {
    let Ok(value) = HeaderValue::from_str(location) else {
        tracing::error!("redirect location is not a valid header value");
        return error_page(Lang::En, StatusCode::INTERNAL_SERVER_ERROR, &FAILED);
    };
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    headers.insert(LOCATION, value);
    for cookie in cookies {
        headers.append(SET_COOKIE, cookie.clone());
    }
    harden(headers);
    response
}

struct Text {
    title: (&'static str, &'static str),
    body: (&'static str, &'static str),
    retry: bool,
}

const NOT_SET_UP: Text = Text {
    title: (
        "Sign-in is not set up yet",
        "Aanmelden is nog niet ingesteld",
    ),
    body: (
        "Ask the person who runs Thuis to finish setting it up.",
        "Vraag wie Thuis beheert om het verder in te stellen.",
    ),
    retry: false,
};
const UNAVAILABLE: Text = Text {
    title: (
        "Sign-in is not available right now",
        "Aanmelden lukt nu even niet",
    ),
    body: ("Try again in a moment.", "Probeer het zo meteen opnieuw."),
    retry: true,
};
const INVITE_INVALID: Text = Text {
    title: (
        "This invite no longer works",
        "Deze uitnodiging werkt niet meer",
    ),
    body: (
        "An invite works once, for 15 minutes. Ask for a new one.",
        "Een uitnodiging werkt één keer, 15 minuten lang. Vraag een nieuwe.",
    ),
    retry: false,
};
const NOT_INVITED: Text = Text {
    title: (
        "This account is not part of this home",
        "Dit account hoort niet bij dit huis",
    ),
    body: (
        "Ask for an invite and scan its QR code.",
        "Vraag een uitnodiging en scan de QR-code.",
    ),
    retry: false,
};
const DISABLED: Text = Text {
    title: ("Your account is switched off", "Je account staat uit"),
    body: (
        "Ask the person who runs Thuis to switch it back on.",
        "Vraag wie Thuis beheert om het weer aan te zetten.",
    ),
    retry: false,
};
const CANCELLED: Text = Text {
    title: ("Sign-in was cancelled", "Aanmelden is geannuleerd"),
    body: ("You can try again.", "Je kunt het opnieuw proberen."),
    retry: true,
};
const EXPIRED: Text = Text {
    title: ("This sign-in has expired", "Deze aanmelding is verlopen"),
    body: (
        "It took too long, or it was opened in another browser. Start again.",
        "Het duurde te lang, of het werd in een andere browser geopend. Begin opnieuw.",
    ),
    retry: true,
};
const FAILED: Text = Text {
    title: ("Sign-in did not work", "Aanmelden is niet gelukt"),
    body: ("Try again.", "Probeer het opnieuw."),
    retry: true,
};
const BAD_REQUEST: Text = Text {
    title: (
        "This sign-in link is not right",
        "Deze aanmeldlink klopt niet",
    ),
    body: (
        "Start again from the app or the Thuis website.",
        "Begin opnieuw vanuit de app of de Thuis-website.",
    ),
    retry: false,
};
const TOO_MANY: Text = Text {
    title: ("Too many attempts", "Te veel pogingen"),
    body: (
        "Wait a minute, then try again.",
        "Wacht een minuutje en probeer het dan opnieuw.",
    ),
    retry: false,
};
const BROWSER_SIGN_IN_INVALID: Text = Text {
    title: ("This QR code does not work", "Deze QR-code werkt niet"),
    body: (
        "Scan the code on the sign-in page of the Thuis website again.",
        "Scan de code op de aanmeldpagina van de Thuis-website opnieuw.",
    ),
    retry: false,
};
const LINK_INVALID: Text = Text {
    title: ("This link no longer works", "Deze link werkt niet meer"),
    body: (
        "A sign-in link works once, for 15 minutes. Make a new one on the server.",
        "Een aanmeldlink werkt één keer, 15 minuten lang. Maak een nieuwe op de server.",
    ),
    retry: false,
};
const BLOCKED: Text = Text {
    title: ("Sign-in was blocked", "Aanmelden is tegengehouden"),
    body: (
        "Open the link again and press the button on that page.",
        "Open de link opnieuw en druk op de knop op die pagina.",
    ),
    retry: false,
};

/// The page for a Pocket ID sign-in that did not work: "Try again" starts
/// a new one.
pub fn failure(lang: Lang, failure: Failure) -> Response {
    failure_page(lang, failure, "/auth/login")
}

/// The page for a link that did not work: "Try again" opens the same link
/// again (an empty address is the page's own), so an invite is not lost.
pub fn failure_here(lang: Lang, failure: Failure) -> Response {
    failure_page(lang, failure, "")
}

fn failure_page(lang: Lang, failure: Failure, again: &str) -> Response {
    let (status, text) = match failure {
        Failure::NotSetUp => (StatusCode::SERVICE_UNAVAILABLE, &NOT_SET_UP),
        Failure::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, &UNAVAILABLE),
        Failure::InviteInvalid => (StatusCode::GONE, &INVITE_INVALID),
        Failure::NotInvited => (StatusCode::FORBIDDEN, &NOT_INVITED),
        Failure::AccountDisabled => (StatusCode::FORBIDDEN, &DISABLED),
        Failure::Cancelled => (StatusCode::BAD_REQUEST, &CANCELLED),
        Failure::Expired => (StatusCode::BAD_REQUEST, &EXPIRED),
        Failure::Failed => (StatusCode::BAD_REQUEST, &FAILED),
        Failure::BadRequest => (StatusCode::BAD_REQUEST, &BAD_REQUEST),
    };
    error_page_again(lang, status, text, again)
}

/// 429 with `Retry-After`.
pub fn too_many(lang: Lang, wait: Duration) -> Response {
    let mut response = error_page(lang, StatusCode::TOO_MANY_REQUESTS, &TOO_MANY);
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from(wait.as_secs().max(1)));
    response
}

/// The login link is unknown, used or expired.
pub fn link_invalid(lang: Lang) -> Response {
    error_page(lang, StatusCode::GONE, &LINK_INVALID)
}

/// The console QR code in the address is not one of ours.
pub fn browser_sign_in_invalid(lang: Lang) -> Response {
    error_page(lang, StatusCode::GONE, &BROWSER_SIGN_IN_INVALID)
}

/// A form post that did not come from our own page.
pub fn blocked(lang: Lang) -> Response {
    error_page(lang, StatusCode::FORBIDDEN, &BLOCKED)
}

/// Something broke on the server.
pub fn server_error(lang: Lang) -> Response {
    error_page(lang, StatusCode::INTERNAL_SERVER_ERROR, &UNAVAILABLE)
}

/// "Sign in to Thuis": one button that posts back to the same URL, so a
/// link preview (which only GETs) does not use the link up.
pub fn link_confirm(lang: Lang) -> Response {
    let title = lang.pick("Sign in to Thuis", "Aanmelden bij Thuis");
    let body = lang.pick(
        "This one-time link signs you in to Thuis in this browser.",
        "Met deze eenmalige link meld je je in deze browser aan bij Thuis.",
    );
    let button = lang.pick("Sign in", "Aanmelden");
    let content = format!(
        "<p>{}</p><form method=\"post\"><button type=\"submit\">{}</button></form>",
        escape(body),
        escape(button)
    );
    page(lang, StatusCode::OK, title, &content)
}

/// After the login link was used: goes on to `to` (a local path) by itself.
pub fn link_used(lang: Lang, to: &str) -> Response {
    let title = lang.pick("You are signed in", "Je bent aangemeld");
    let content = format!(
        "<meta http-equiv=\"refresh\" content=\"0;url={to}\">\
         <p><a class=\"button\" href=\"{to}\">{}</a></p>",
        escape(lang.pick("Open Thuis", "Thuis openen")),
        to = escape(to),
    );
    page(lang, StatusCode::OK, title, &content)
}

/// "You are invited": opens the invite in the app. `code` has been checked
/// to be letters, digits, `-` and `_`.
pub fn open_invite(lang: Lang, code: &str) -> Response {
    open_in_app(
        lang,
        lang.pick("You are invited to Thuis", "Je bent uitgenodigd voor Thuis"),
        lang.pick(
            "Open the invite in the Thuis app and you are in.",
            "Open de uitnodiging in de Thuis-app en je bent binnen.",
        ),
        &format!("thuis://invite/{code}"),
        lang.pick(
            "Is Thuis not on this iPhone yet? Ask the person who invited you how to install it, then scan the QR code again.",
            "Staat Thuis nog niet op deze iPhone? Vraag wie je uitnodigde hoe je de app installeert en scan de QR-code daarna opnieuw.",
        ),
    )
}

/// The console's QR code, opened with the camera: approve it in the app.
pub fn open_browser_sign_in(lang: Lang, code: &str) -> Response {
    open_in_app(
        lang,
        lang.pick("Sign in on your computer", "Aanmelden op je computer"),
        lang.pick(
            "Open the Thuis app to sign in the browser that shows this QR code.",
            "Open de Thuis-app om de browser met deze QR-code aan te melden.",
        ),
        &format!("thuis://sign-in/{code}"),
        lang.pick(
            "Only do this for a computer in front of you.",
            "Doe dit alleen voor een computer waar je zelf voor zit.",
        ),
    )
}

fn open_in_app(lang: Lang, title: &str, body: &str, link: &str, note: &str) -> Response {
    let content = format!(
        "<p>{}</p><p><a class=\"button\" href=\"{}\">{}</a></p><p class=\"note\">{}</p>",
        escape(body),
        escape(link),
        escape(lang.pick("Open in Thuis", "Openen in Thuis")),
        escape(note),
    );
    page(lang, StatusCode::OK, title, &content)
}

fn error_page(lang: Lang, status: StatusCode, text: &Text) -> Response {
    error_page_again(lang, status, text, "/auth/login")
}

fn error_page_again(lang: Lang, status: StatusCode, text: &Text, again: &str) -> Response {
    let title = lang.pick(text.title.0, text.title.1);
    let mut content = format!("<p>{}</p>", escape(lang.pick(text.body.0, text.body.1)));
    if text.retry {
        content.push_str(&format!(
            "<p><a href=\"{}\">{}</a></p>",
            escape(again),
            escape(lang.pick("Try again", "Opnieuw proberen"))
        ));
    }
    page(lang, status, title, &content)
}

fn page(lang: Lang, status: StatusCode, title: &str, content: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title} · Thuis</title><style>{STYLE}</style></head>\
         <body><main><h1>{title}</h1>{content}</main></body></html>",
        lang = lang.code(),
        title = escape(title),
    );
    let mut response = (status, html).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    harden(headers);
    response
}

const STYLE: &str = "body{font-family:-apple-system,system-ui,sans-serif;margin:0;\
display:flex;min-height:100vh;align-items:center;justify-content:center;\
background:#f6f5f2;color:#1d1d1f}main{max-width:26rem;padding:2rem}\
h1{font-size:1.5rem}button,a{font-size:1.05rem}button,.button{display:inline-block;\
padding:.8rem 1.4rem;border:0;border-radius:.6rem;background:#1d1d1f;color:#fff;\
text-decoration:none}.note{font-size:.9rem;opacity:.75}\
@media (prefers-color-scheme:dark){body{background:#1d1d1f;color:#f6f5f2}\
a{color:#9cf}button,.button{background:#f6f5f2;color:#1d1d1f}}";

/// HTML-escapes text.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(value: &'static str) -> Lang {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static(value));
        Lang::from_headers(&headers)
    }

    #[test]
    fn picks_the_preferred_language() {
        assert_eq!(Lang::from_headers(&HeaderMap::new()), Lang::En);
        assert_eq!(lang("nl-BE,nl;q=0.9,en;q=0.8"), Lang::Nl);
        assert_eq!(lang("en-GB,en;q=0.9,nl;q=0.8"), Lang::En);
        assert_eq!(lang("fr-BE,nl;q=0.5"), Lang::Nl);
        assert_eq!(lang("en;q=0.2, nl;q=0.7"), Lang::Nl);
        assert_eq!(lang("de"), Lang::En);
        assert_eq!(lang("nl;q=0"), Lang::En);
    }

    #[test]
    fn escapes_html() {
        assert_eq!(
            escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
