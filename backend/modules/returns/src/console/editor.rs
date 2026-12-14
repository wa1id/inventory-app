//! `/admin/returns/{id}/label`: "Position the label". The same fixed 4 x 6
//! frame as the app over the page, everything outside it darkened; the
//! page moves and zooms under the frame (`label-editor.js`, served from
//! the console's assets: the CSP forbids inline code). The frame is posted
//! as numbers in the label's own space (points on the unturned page, and
//! the turn), checked by the module like the app's.

use axum::extract::{Extension, Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::html;
use serde_json::json;
use thuis_api::AppState;
use thuis_api::console::{Console, ConsoleError, ConsoleResult, Fields, assets};
use thuis_kernel::Error;
use thuis_kernel::files::FileStore;

use super::{BASE, id, plain, required, show, words};
use crate::cases::get_case;
use crate::labels::{self, SharedRenderer, get_label, set_crop};
use crate::model::{ReturnsCropInput, ReturnsLabel, ReturnsRect, ReturnsTemplateCreate};
use crate::rules;
use crate::templates::create_template;

/// The page pictures the editor loads: sharp enough to place a barcode,
/// small enough to load quickly.
const PAGE_PX: u32 = 1600;

/// Below this a PDF label prints smaller than the shop made it.
const WARN_BELOW_PERCENT: f64 = 90.0;

/// Above this a photo's pixels are bigger than the printer's dots.
const BLUR_ABOVE_PERCENT: f64 = 100.0;

/// The pages for the editor (`w`, `h` in points), with where the label was
/// found on each at import (`fit`: what Fit snaps to) and where to ask
/// for it when the import did not look (`fit_src`, a JSON frame).
fn pages_json(label: &ReturnsLabel) -> String {
    let pages: Vec<_> = label
        .pages
        .iter()
        .map(|p| {
            let fit = p.suggested.as_ref().map(|s| {
                json!({
                    "x": s.rect.x,
                    "y": s.rect.y,
                    "width": s.rect.width,
                    "height": s.rect.height,
                    "rotation": s.rotation,
                })
            });
            json!({
                "w": p.width,
                "h": p.height,
                "src": format!("{BASE}/labels/{}/pages/{}?v={}", label.id, p.index, label.version),
                "fit": fit,
                "fit_src": format!("{BASE}/labels/{}/pages/{}/fit", label.id, p.index),
            })
        })
        .collect();
    serde_json::Value::Array(pages).to_string()
}

fn crop_json(label: &ReturnsLabel) -> String {
    let c = &label.crop;
    json!({
        "page_index": c.page_index,
        "x": c.rect.x,
        "y": c.rect.y,
        "width": c.rect.width,
        "height": c.rect.height,
        "rotation": c.rotation,
    })
    .to_string()
}

fn number(n: f64) -> String {
    let rounded = (n * 1000.0).round() / 1000.0;
    format!("{rounded}")
}

/// `GET /admin/returns/{id}/label`.
pub async fn page(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let detail = get_case(cx.db(), cx.actor(), cx.now(), case_id)
        .await
        .map_err(plain)?;
    let c = &detail.case;
    let back = format!("{BASE}/{case_id}");
    let Some(label) = &detail.label else {
        return Ok(cx.redirect(&format!("{back}#label")));
    };
    if !rules::is_open(c.status) {
        return Ok(cx.redirect(&format!("{back}#label")));
    }
    let is_pdf = label.media_type == "application/pdf";
    let pages = label.pages.len();
    let shop = c.shop.as_ref().map(|s| s.name.as_str());
    let editor_words = json!({
        "smaller": t.scale_smaller,
        "blurry": t.scale_blurry,
        "failed": t.page_failed,
    })
    .to_string();
    let percent = label.crop.scale_percent;
    let warn = (is_pdf && percent < WARN_BELOW_PERCENT - 0.05)
        || (!is_pdf && percent > BLUR_ABOVE_PERCENT + 0.05);
    let note = if !warn {
        ""
    } else if is_pdf {
        t.scale_smaller
    } else {
        t.scale_blurry
    };
    let crop = &label.crop;
    // On for a shop's first position, and for a label that opened at the
    // shop's own position (it only saves when the frame moves); a one-off
    // label of a shop that has a position (placed by hand, found on the
    // page, or by another shop's position) leaves it alone unless asked.
    let has_position = label.shop_has_position;
    let remember_on = !has_position || label.at_shop_position;
    Ok(show(
        &cx,
        t.editor_title,
        html! {
            p.crumbs { a href=(back) { (c.title) } }
            (thuis_api::console::layout::page_head(t.editor_title, Some(t.editor_lead), html! {}))
            div.editor data-label-editor
                data-pages=(pages_json(label))
                data-crop=(crop_json(label))
                data-words=(editor_words)
                data-warn-below=(if is_pdf { WARN_BELOW_PERCENT } else { 0.0 })
                data-blur-above=(if is_pdf { 0.0 } else { BLUR_ABOVE_PERCENT })
                data-form="frame-form" {
                div.editor-tools role="toolbar" aria-label=(t.editor_title) aria-controls="stage" {
                    @if pages > 1 {
                        label.page-pick {
                            span { (t.page_label) }
                            select data-page {
                                @for p in &label.pages {
                                    option value=(p.index) selected[p.index == crop.page_index] {
                                        ((t.page_of)(p.index as usize + 1, pages))
                                    }
                                }
                            }
                        }
                    }
                    button.button.secondary type="button" data-action="rotate" { (t.rotate) }
                    button.button.secondary type="button" data-action="fit" { (t.fit) }
                    button.button.secondary type="button" data-action="actual" { (t.actual_size) }
                    span.zoom {
                        button.button.secondary.icon type="button" data-action="zoom-out" aria-label=(t.zoom_out) title=(t.zoom_out) { "−" }
                        button.button.secondary.icon type="button" data-action="zoom-in" aria-label=(t.zoom_in) title=(t.zoom_in) { "+" }
                    }
                    span.scale {
                        span.muted { (t.print_size) " " }
                        output data-scale class=[warn.then_some("warn")] aria-live="polite" {
                            (percent.round()) " %"
                        }
                    }
                }
                div #stage.stage data-stage tabindex="0" role="application"
                    aria-label=(t.stage_label) aria-describedby="editor-help" {
                    canvas {}
                    p.stage-hint data-stage-hint { (t.loading_page) }
                }
                p.scale-note data-scale-note aria-live="polite" { (note) }
                p.hint #editor-help { (t.editor_help) }
            }
            form #frame-form.form.frame-form method="post" action={ (back) "/label" } {
                (cx.csrf_field())
                input type="hidden" name="version" value=(label.version);
                input type="hidden" name="page_index" value=(crop.page_index);
                input type="hidden" name="x" value=(number(crop.rect.x));
                input type="hidden" name="y" value=(number(crop.rect.y));
                input type="hidden" name="width" value=(number(crop.rect.width));
                input type="hidden" name="height" value=(number(crop.rect.height));
                input type="hidden" name="rotation" value=(crop.rotation);
                @match shop {
                    Some(shop) => {
                        div.field.switch {
                            input #remember type="checkbox" role="switch" name="remember" value="1"
                                checked[remember_on] aria-describedby="remember-hint";
                            label for="remember" {
                                @if has_position { ((t.replace_for)(shop)) } @else { ((t.remember_for)(shop)) }
                            }
                            p.hint #remember-hint {
                                @if has_position { ((t.remembered_for)(shop)) " " }
                                ((t.remember_hint)(shop))
                            }
                        }
                    }
                    None => { p.hint { (t.remember_needs_shop) } }
                }
                div.form-actions {
                    button.button type="submit" { (t.next) }
                    a.button.secondary href=(back) { (t.cancel) }
                }
            }
            script src=(assets::label_editor_url()) defer {}
        },
    ))
}

/// The posted frame: numbers only; anything else is a page out of date.
fn frame(form: &Fields) -> Result<ReturnsCropInput, ConsoleError> {
    let real = |name: &str| -> Result<f64, ConsoleError> {
        let n: f64 = required(form.text(name))?;
        if n.is_finite() {
            Ok(n)
        } else {
            Err(ConsoleError::stale_form())
        }
    };
    Ok(ReturnsCropInput {
        page_index: required(form.text("page_index"))?,
        rect: ReturnsRect {
            x: real("x")?,
            y: real("y")?,
            width: real("width")?,
            height: real("height")?,
        },
        rotation: required(form.text("rotation"))?,
    })
}

/// `POST /admin/returns/{id}/label`: saves the frame (and remembers it for
/// the shop when asked), then the case with the exact preview and Print.
pub async fn save(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let t = words(&cx);
    let case_id = id(&raw)?;
    let version = form.version()?;
    let input = frame(&form)?;
    let detail = get_case(cx.db(), cx.actor(), cx.now(), case_id)
        .await
        .map_err(plain)?;
    let label = detail
        .label
        .as_ref()
        .ok_or_else(|| ConsoleError::from(Error::not_found("label")))?;
    let saved = set_crop(
        cx.db(),
        cx.actor(),
        &*state.services().require::<FileStore>()?,
        renderer.as_ref(),
        state.clock().now(),
        label.id,
        version,
        input,
    )
    .await
    .map_err(|e| match e {
        Error::Invalid(_) => ConsoleError::new(StatusCode::UNPROCESSABLE_ENTITY, t.err_frame),
        other => plain(other),
    })?;
    // The same frame again changes nothing (`set_crop` keeps the label as
    // it is); a frame the case's own shop's position placed is then
    // already the saved one. Any other frame is saved as the switch says,
    // even unmoved (a position of another shop, or of none, placed it).
    let moved = saved.version != label.version;
    let mut done = "frame-saved";
    if form.has("remember")
        && let Some(shop) = &detail.case.shop
        && (moved || !label.at_shop_position)
    {
        remember(&cx, &saved, &shop.name).await?;
        done = "frame-remembered";
    }
    Ok(cx.redirect(&format!("{BASE}/{case_id}?done={done}#label")))
}

/// Saves the label's frame as the shop's position, in place of the shop's
/// earlier ones for the same page size (one step in the module, as the
/// app's switch).
async fn remember(cx: &Console, label: &ReturnsLabel, shop: &str) -> Result<(), ConsoleError> {
    create_template(
        cx.db(),
        cx.actor(),
        ReturnsTemplateCreate {
            label_id: label.id,
            name: None,
            shop_name: Some(shop.to_owned()),
            replace_shop_positions: true,
        },
    )
    .await
    .map_err(plain)?;
    Ok(())
}

/// `GET /admin/returns/labels/{id}/pages/{page}`: a page of the label file
/// as a picture, for the editor (cached by the browser; the address
/// carries the label version).
pub async fn page_picture(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path((raw, page)): Path<(String, String)>,
    headers: HeaderMap,
) -> ConsoleResult<Response> {
    let label_id = id(&raw)?;
    let page: u32 = page
        .parse()
        .map_err(|_| ConsoleError::from(Error::not_found("page")))?;
    let label = get_label(cx.db(), cx.actor(), label_id)
        .await
        .map_err(plain)?;
    if !label.pages.iter().any(|p| p.index == page) {
        return Err(Error::not_found("page").into());
    }
    let store = state.services().require::<FileStore>()?;
    let if_none_match = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    let picture = labels::page_preview(
        cx.db(),
        cx.actor(),
        &store,
        renderer.as_ref(),
        label_id,
        page,
        Some(PAGE_PX),
        if_none_match,
    )
    .await
    .map_err(plain)?;
    let cache = HeaderValue::from_static("private, max-age=86400");
    let Some(picture) = picture else {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(CACHE_CONTROL, cache);
        if let Some(tag) = headers.get(IF_NONE_MATCH) {
            response.headers_mut().insert(ETAG, tag.clone());
        }
        return Ok(response);
    };
    let mut response = (StatusCode::OK, picture.png).into_response();
    let h = response.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert(CACHE_CONTROL, cache);
    if let Ok(tag) = HeaderValue::from_str(&picture.etag) {
        h.insert(ETAG, tag);
    }
    Ok(response)
}

/// `GET /admin/returns/labels/{id}/pages/{page}/fit`: where Fit puts the
/// frame on a page the import did not look at (`fit` in the editor's page
/// list, as JSON). `label-editor.js` asks for it on the first Fit there.
pub async fn page_fit(
    State(state): State<AppState>,
    Extension(renderer): Extension<SharedRenderer>,
    cx: Console,
    Path((raw, page)): Path<(String, String)>,
) -> ConsoleResult<Response> {
    let label_id = id(&raw)?;
    let page: u32 = page
        .parse()
        .map_err(|_| ConsoleError::from(Error::not_found("page")))?;
    let store = state.services().require::<FileStore>()?;
    let found = labels::page_suggestion(
        cx.db(),
        cx.actor(),
        &store,
        renderer.as_ref(),
        label_id,
        page,
    )
    .await
    .map_err(plain)?;
    let mut response = axum::Json(json!({
        "x": found.rect.x,
        "y": found.rect.y,
        "width": found.rect.width,
        "height": found.rect.height,
        "rotation": found.rotation,
    }))
    .into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(response)
}
