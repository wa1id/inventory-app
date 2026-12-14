//! Presets: which permissions Partner, Kid and House-sitter grant.

use std::collections::BTreeMap;

use axum::extract::Path;
use axum::response::Response;
use maud::html;
use thuis_kernel::authz::presets::{self, PresetUpdate};
use thuis_kernel::authz::sync;

use super::layout::{self, Section};
use super::people::id;
use super::{BASE, Console, ConsoleResult, Fields};

/// `GET /admin/presets`.
pub async fn page(cx: Console) -> ConsoleResult<Response> {
    let t = cx.t();
    let (db, actor) = (cx.db(), cx.actor());
    let all = presets::list(db, actor).await?;
    let registered = sync::registered(db, actor).await?;
    let mut groups: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for perm in registered.iter().filter(|p| !p.agent_scope && !p.retired) {
        groups.entry(perm.module.as_str()).or_default().push(perm);
    }
    Ok(cx.page(Section::Presets, t.nav_presets, html! {
        (layout::page_head(t.nav_presets, Some(t.presets_lead), html! {}))
        @if all.is_empty() {
            div.card { (layout::empty(t.no_presets, "")) }
        }
        @for preset in &all {
            @let action = format!("{BASE}/presets/{}", preset.id);
            @let prefix = format!("p-{}", preset.id);
            @let heading = format!("{prefix}-h");
            section.card aria-labelledby=(heading) {
                h2 id=(heading) { (preset.name) }
                p.muted { ((t.preset_people)(preset.people)) }
                form.form method="post" action=(action) hx-post=(action) {
                    (cx.csrf_field())
                    input type="hidden" name="version" value=(preset.version);
                    div.columns {
                        div.field {
                            label for={ (prefix) "-name" } { (t.field_name) }
                            input id={ (prefix) "-name" } name="name" type="text" required maxlength="60" value=(preset.name);
                        }
                        div.field {
                            label for={ (prefix) "-desc" } { (t.field_description) }
                            input id={ (prefix) "-desc" } name="description" type="text" maxlength="200" value=(preset.description);
                        }
                    }
                    @if groups.is_empty() && preset.inactive_permissions.is_empty() {
                        p.muted { (t.no_permissions) }
                    }
                    @for (module, perms) in &groups {
                        fieldset.checks {
                            legend { (layout::humanize(module)) }
                            @for perm in perms {
                                @let box_id = format!("{prefix}-{}", perm.key.replace('.', "-"));
                                div.check {
                                    input id=(box_id) type="checkbox" name="permission" value=(perm.key)
                                        checked[preset.permissions.contains(&perm.key)];
                                    label for=(box_id) { (perm.description) }
                                }
                            }
                        }
                    }
                    @if !preset.inactive_permissions.is_empty() {
                        fieldset.checks {
                            legend { (t.not_installed) }
                            p.hint { (t.not_installed_hint) }
                            @for key in &preset.inactive_permissions {
                                @let box_id = format!("{prefix}-{}", key.replace('.', "-"));
                                div.check {
                                    input id=(box_id) type="checkbox" name="permission" value=(key) checked;
                                    label for=(box_id) { (layout::humanize(key)) }
                                }
                            }
                        }
                    }
                    div.form-actions {
                        button.button type="submit" { (layout::named(t.save_preset, &preset.name)) }
                    }
                }
            }
        }
    }))
}

/// `POST /admin/presets/{id}`.
pub async fn update(cx: Console, Path(raw): Path<String>, form: Fields) -> ConsoleResult<Response> {
    let preset_id = id(&raw)?;
    let change = PresetUpdate {
        name: form.text("name").to_owned(),
        description: form.text("description").to_owned(),
        permissions: form
            .all("permission")
            .into_iter()
            .map(str::to_owned)
            .collect(),
    };
    presets::update(cx.db(), cx.actor(), preset_id, form.version()?, &change).await?;
    Ok(cx.redirect(&format!("{BASE}/presets?done=preset-saved")))
}
