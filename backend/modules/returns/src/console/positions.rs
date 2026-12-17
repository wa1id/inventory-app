//! `/admin/returns/positions`: the label positions Thuis remembers, with
//! delete. A label whose page matches one opens with it.

use axum::extract::Path;
use axum::response::Response;
use maud::{Html, html};
use thuis_api::console::layout::{self, Confirm};
use thuis_api::console::{Console, ConsoleResult, Fields, all_pages};
use thuis_kernel::SpaceScope;

use super::strings::Strings;
use super::{BASE, Household, id, plain, show, tabs, words};
use crate::model::{ReturnsTemplate, SpaceListQuery};
use crate::templates::{delete_template, list_templates};

/// `GET /admin/returns/positions`.
pub async fn page(cx: Console) -> ConsoleResult<Response> {
    let t = words(&cx);
    let (db, actor) = (cx.db(), cx.actor());
    let query = |q: thuis_kernel::PageQuery| SpaceListQuery {
        scope: Some(SpaceScope::All),
        space_id: None,
        limit: q.limit,
        after: q.after,
    };
    let mut positions = all_pages(|q| async move { list_templates(db, actor, &query(q)).await })
        .await
        .map_err(plain)?;
    positions.sort_by(|a, b| {
        b.use_count
            .cmp(&a.use_count)
            .then_with(|| a.name.cmp(&b.name))
    });
    let house = Household::load(&cx).await?;
    let several_spaces = {
        let mut ids: Vec<_> = positions.iter().map(|p| p.space_id).collect();
        ids.sort();
        ids.dedup();
        ids.len() > 1
    };
    Ok(show(
        &cx,
        t.positions_title,
        html! {
            (layout::page_head(t.positions_title, Some(t.positions_lead), html! {}))
            (tabs(t, true))
            section.card aria-label=(t.positions_title) {
                @if positions.is_empty() {
                    (layout::empty(t.no_positions, t.no_positions_hint))
                } @else {
                    table.list.positions {
                        thead { tr {
                            th scope="col" { (t.col_name) }
                            th scope="col" { (t.col_page) }
                            th scope="col" { (t.col_size) }
                            th scope="col" { (t.col_used) }
                            th scope="col" { span.visually-hidden { (t.col_actions) } }
                        } }
                        tbody {
                            @for p in &positions {
                                (position_row(&cx, t, &house, p, several_spaces))
                            }
                        }
                    }
                }
            }
        },
    ))
}

/// A page size in words: "A4", "Letter", "4 × 6 in", else centimetres.
fn page_words(t: &Strings, width: f64, height: f64) -> String {
    let (short, long) = if width <= height {
        (width, height)
    } else {
        (height, width)
    };
    let near = |a: f64, b: f64| (a - b).abs() <= 3.0;
    let name = [
        ((595.0, 842.0), t.page_a4),
        ((612.0, 792.0), t.page_letter),
        ((420.0, 595.0), t.page_a5),
        ((298.0, 420.0), t.page_a6),
        ((288.0, 432.0), t.page_label_size),
    ]
    .into_iter()
    .find(|((w, h), _)| near(short, *w) && near(long, *h))
    .map(|(_, name)| name.to_owned());
    let name = name.unwrap_or_else(|| (t.page_cm)(short / 72.0 * 2.54, long / 72.0 * 2.54));
    if width > height {
        format!("{name}, {}", t.sideways)
    } else {
        name
    }
}

fn position_row(
    cx: &Console,
    t: &Strings,
    house: &Household,
    p: &ReturnsTemplate,
    spaces: bool,
) -> Html {
    let dialog = format!("delete-position-{}", p.id);
    let title = (t.delete_position_title)(&p.name);
    html! {
        tr {
            td data-label=(t.col_name) {
                strong { (p.name) }
                @if spaces { br; span.muted { (house.space_label(p.space_id)) } }
            }
            td data-label=(t.col_page) { (page_words(t, p.page_width, p.page_height)) }
            td data-label=(t.col_size) { (p.scale_percent.round()) " %" }
            td data-label=(t.col_used) {
                @if p.use_count > 0 {
                    ((t.used_times)(p.use_count))
                    @if let Some(at) = p.last_used_at { br; span.muted { (layout::ago(cx, at)) } }
                } @else {
                    span.muted { (t.never_used) }
                }
            }
            td data-label=(t.col_actions) {
                (layout::confirm(cx, &Confirm {
                    id: &dialog,
                    open_label: t.delete,
                    whose: Some(&p.name),
                    title: &title,
                    text: t.delete_position_text,
                    action: &format!("{BASE}/templates/{}/delete", p.id),
                    confirm_label: t.delete,
                    danger: true,
                    hidden: &[("version", p.version.to_string())],
                }))
            }
        }
    }
}

/// `POST /admin/returns/templates/{id}/delete` (`version`).
pub async fn delete_template_post(
    cx: Console,
    Path(raw): Path<String>,
    form: Fields,
) -> ConsoleResult<Response> {
    let template_id = id(&raw)?;
    let version = form.version()?;
    delete_template(cx.db(), cx.actor(), template_id, version)
        .await
        .map_err(plain)?;
    Ok(cx.redirect(&format!("{BASE}/positions?done=position-deleted")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::strings::EN;

    #[test]
    fn page_sizes_in_words() {
        assert_eq!(page_words(&EN, 595.0, 842.0), "A4");
        assert_eq!(page_words(&EN, 842.0, 595.0), "A4, sideways");
        assert_eq!(page_words(&EN, 288.0, 432.0), "4 × 6 in");
        assert_eq!(page_words(&EN, 400.0, 600.0), "14.1 × 21.2 cm");
    }
}
