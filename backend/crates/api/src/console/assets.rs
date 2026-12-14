//! The console's static files, compiled into the binary and served from
//! `/admin/assets/<name>.<hash>.<ext>` with a year-long immutable cache:
//! a changed file gets a new name, so browsers never keep a stale copy.
//!
//! htmx is vendored, never fetched: version [`HTMX_VERSION`], the npm
//! package's `dist/htmx.min.js`, checked against [`HTMX_SHA256`] by a
//! test. To upgrade it, see CONVENTIONS.md §13.

use std::sync::LazyLock;

use axum::extract::Path;
use axum::http::HeaderValue;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use super::ConsoleError;

/// The vendored htmx release.
pub const HTMX_VERSION: &str = "2.0.11";

/// SHA-256 of `assets/htmx-2.0.11.min.js` (npm `htmx.org@2.0.11`,
/// `dist/htmx.min.js`; the tarball's integrity is
/// `sha512-Thx/WtpeOQqSrqBCw/A1cwGJGg4UrVa3+sW0GmrM3p4gJgO89ecH4qtbnyzDDWFvBTqjnIMCgELTNt636dtamA==`).
pub const HTMX_SHA256: &str = "d6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717";

const HTMX: &[u8] = include_bytes!("assets/htmx-2.0.11.min.js");
const CSS: &[u8] = include_bytes!("assets/console.css");
const JS: &[u8] = include_bytes!("assets/console.js");
const LABEL_EDITOR: &[u8] = include_bytes!("assets/label-editor.js");

/// One served file.
struct Asset {
    /// `console.3f2a9c01d4e5.css`.
    name: String,
    content_type: &'static str,
    body: &'static [u8],
}

/// The files with their hashed names, computed once.
struct Assets {
    css: Asset,
    js: Asset,
    label_editor: Asset,
    htmx: Asset,
}

static ASSETS: LazyLock<Assets> = LazyLock::new(|| Assets {
    css: asset("console", "css", "text/css; charset=utf-8", CSS),
    js: asset("console", "js", "text/javascript; charset=utf-8", JS),
    label_editor: asset(
        "label-editor",
        "js",
        "text/javascript; charset=utf-8",
        LABEL_EDITOR,
    ),
    htmx: asset(
        &format!("htmx-{HTMX_VERSION}"),
        "js",
        "text/javascript; charset=utf-8",
        HTMX,
    ),
});

fn asset(stem: &str, ext: &str, content_type: &'static str, body: &'static [u8]) -> Asset {
    let hash = hex(&Sha256::digest(body));
    Asset {
        name: format!("{stem}.{}.{ext}", &hash[..12]),
        content_type,
        body,
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// URL of the stylesheet.
pub fn css_url() -> String {
    format!("{}/assets/{}", super::BASE, ASSETS.css.name)
}

/// URL of the console's own script (dialogs, copy link).
pub fn js_url() -> String {
    format!("{}/assets/{}", super::BASE, ASSETS.js.name)
}

/// URL of the label frame editor: the 4 x 6 frame over a page of a label
/// file (the returns module's "Position the label" page loads it).
pub fn label_editor_url() -> String {
    format!("{}/assets/{}", super::BASE, ASSETS.label_editor.name)
}

/// URL of htmx.
pub fn htmx_url() -> String {
    format!("{}/assets/{}", super::BASE, ASSETS.htmx.name)
}

/// `GET /admin/assets/{file}`: only the current hashed names exist.
pub async fn serve(Path(file): Path<String>) -> Response {
    let assets = &*ASSETS;
    let Some(asset) = [&assets.css, &assets.js, &assets.label_editor, &assets.htmx]
        .into_iter()
        .find(|a| a.name == file)
    else {
        return ConsoleError::from(thuis_kernel::Error::not_found("file")).into_bare();
    };
    let mut response = asset.body.into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_htmx_is_the_pinned_release() {
        assert_eq!(hex(&Sha256::digest(HTMX)), HTMX_SHA256);
        let head = std::str::from_utf8(&HTMX[..200]).unwrap();
        assert!(head.starts_with("var htmx=function()"));
        let text = std::str::from_utf8(HTMX).unwrap();
        assert!(text.contains(&format!("version:\"{HTMX_VERSION}\"")));
    }

    #[test]
    fn names_carry_the_content_hash() {
        let css = css_url();
        assert!(css.starts_with("/admin/assets/console."));
        assert!(css.ends_with(".css"));
        assert_eq!(
            css.len(),
            "/admin/assets/console.".len() + 12 + ".css".len()
        );
        assert!(htmx_url().starts_with("/admin/assets/htmx-2.0.11."));
        assert_ne!(js_url(), css_url());
        assert!(label_editor_url().starts_with("/admin/assets/label-editor."));
        assert!(label_editor_url().ends_with(".js"));
    }
}
