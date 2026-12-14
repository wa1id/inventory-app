//! `/admin/returns/shops`: how many days each shop takes to pay back (and
//! to drop off), and the label positions remembered per shop, with delete.

use axum::extract::Path;
use axum::response::Response;
use maud::{Html, html};
use thuis_api::console::layout::{self, Confirm};
use thuis_api::console::{Console, ConsoleResult, Fields, all_pages};
use thuis_kernel::SpaceScope;

use super::strings::Strings;
use super::{BASE, Household, id, parse_days, plain, refused, show, tabs, words};
use crate::model::{
    ReturnsShop, ReturnsShopField, ReturnsShopUpdate, ReturnsTemplate, SpaceListQuery,
};
use crate::rules::DEFAULT_REFUND_DAYS;
use crate::shops::{list_shops, update_shop};
use crate::templates::{delete_template, list_templates};

/// `GET /admin/returns/shops`.
pub async fn page(cx: Console) -> ConsoleResult<Response> {
    let t = words(&cx);
    let (db, actor) = (cx.db(), cx.actor());
    let query = |q: thuis_kernel::PageQuery| SpaceListQuery {
        scope: Some(SpaceScope::All),
        space_id: None,
        limit: q.limit,
        after: q.after,
    };
    let mut shops = all_pages(|q| async move { list_shops(db, actor, &query(q)).await })
        .await
        .map_err(plain)?;
    shops.sort_by_key(|s| s.name.to_lowercase());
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
        let mut ids: Vec<_> = shops.iter().map(|s| s.space_id).collect();
        ids.extend(positions.iter().map(|p| p.space_id));
        ids.sort();
        ids.dedup();
        ids.len() > 1
    };
    Ok(show(
        &cx,
        t.shops_title,
        html! {
            (layout::page_head(t.shops_title, Some(t.shops_lead), html! {}))
            (tabs(t, true))
            section.card aria-labelledby="shops-h" {
                h2 #shops-h { (t.shops_heading) }
                p.hint { (t.shops_hint) }
                @if shops.is_empty() {
                    (layout::empty(t.no_shops, t.no_shops_hint))
                } @else {
                    table.list.shops {
                        thead { tr {
                            th scope="col" { (t.col_shop) }
                            th scope="col" { (t.col_refund_within) }
                            th scope="col" { (t.col_drop_off_within) }
                            th scope="col" { (t.col_open) }
                            th scope="col" { span.visually-hidden { (t.col_actions) } }
                        } }
                        tbody {
                            @for shop in &shops {
                                (shop_row(&cx, t, &house, shop, several_spaces))
                            }
                        }
                    }
                }
            }
            section.card aria-labelledby="positions-h" {
                h2 #positions-h { (t.positions_heading) }
                p.hint { (t.positions_hint) }
                @if positions.is_empty() {
                    (layout::empty(t.no_positions, t.no_positions_hint))
                } @else {
                    table.list.positions {
                        thead { tr {
                            th scope="col" { (t.col_name) }
                            th scope="col" { (t.col_shop) }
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

fn shop_row(
    cx: &Console,
    t: &Strings,
    house: &Household,
    shop: &ReturnsShop,
    spaces: bool,
) -> Html {
    let form_id = format!("shop-{}", shop.id);
    let refund_id = format!("refund-{}", shop.id);
    let drop_id = format!("drop-{}", shop.id);
    html! {
        tr {
            td data-label=(t.col_shop) {
                strong { (shop.name) }
                @if spaces { br; span.muted { (house.space_label(shop.space_id)) } }
            }
            td data-label=(t.col_refund_within) {
                label.visually-hidden for=(refund_id) { (t.col_refund_within) ", " (shop.name) }
                span.days {
                    input id=(refund_id) form=(form_id) type="number" name="refund_days" min="1" max="365"
                        inputmode="numeric" value=[shop.refund_days];
                    " " (t.days_suffix)
                }
                @if shop.refund_days.is_none() { p.hint { ((t.usual_days)(DEFAULT_REFUND_DAYS)) } }
            }
            td data-label=(t.col_drop_off_within) {
                label.visually-hidden for=(drop_id) { (t.col_drop_off_within) ", " (shop.name) }
                span.days {
                    input id=(drop_id) form=(form_id) type="number" name="drop_off_days" min="1" max="365"
                        inputmode="numeric" value=[shop.drop_off_days];
                    " " (t.days_suffix)
                }
                @if shop.drop_off_days.is_none() { p.hint { (t.no_drop_off_limit) } }
            }
            td data-label=(t.col_open) { (shop.open_cases) }
            td data-label=(t.col_actions) {
                form.inline-form id=(form_id) method="post" action={ (BASE) "/shops/" (shop.id) } {
                    (cx.csrf_field())
                    input type="hidden" name="version" value=(shop.version);
                    button.button.secondary type="submit" { (t.save) }
                }
            }
        }
    }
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
            td data-label=(t.col_shop) {
                @match &p.shop { Some(shop) => { (shop.name) } None => { span.muted { "—" } } }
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

/// `POST /admin/returns/shops/{id}` (`version`, `refund_days`,
/// `drop_off_days`; empty means the usual).
pub async fn update(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let t = words(&cx);
    let shop_id = id(&raw)?;
    let version = form.version()?;
    let refund = parse_days(form.text("refund_days")).map_err(|()| refused(t.err_days))?;
    let drop_off = parse_days(form.text("drop_off_days")).map_err(|()| refused(t.err_days))?;
    let mut clear = Vec::new();
    if refund.is_none() {
        clear.push(ReturnsShopField::RefundDays);
    }
    if drop_off.is_none() {
        clear.push(ReturnsShopField::DropOffDays);
    }
    update_shop(
        cx.db(),
        cx.actor(),
        shop_id,
        version,
        ReturnsShopUpdate {
            name: None,
            refund_days: refund,
            drop_off_days: drop_off,
            clear,
        },
    )
    .await
    .map_err(plain)?;
    Ok(cx.redirect(&format!("{BASE}/shops?done=shop-saved")))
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
    Ok(cx.redirect(&format!("{BASE}/shops?done=position-deleted")))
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
