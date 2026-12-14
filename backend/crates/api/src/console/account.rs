//! My account: my devices, and signing out.

use axum::extract::Path;
use axum::response::Response;
use maud::html;
use thuis_kernel::Error;
use thuis_kernel::identity::session::{self, Revoked};

use super::layout::{self, Section};
use super::people::{devices_list, id};
use super::{BASE, Console, ConsoleResult, see_other};

/// `GET /admin/account`.
pub async fn page(cx: Console) -> ConsoleResult<Response> {
    let t = cx.t();
    let actor = cx.actor();
    let mut tx = cx.db().begin().await?;
    let devices = session::list(&mut tx, actor.user_id(), actor.session_id(), None, 100).await?;
    tx.commit().await?;
    Ok(cx.page(Section::Account, t.nav_account, html! {
        (layout::page_head(t.nav_account, Some(&(t.account_lead)(actor.display_name())), html! {}))
        (devices_list(&cx, &devices, t.my_devices, |d| format!("{BASE}/account/devices/{}/sign-out", d.id)))
        section.card aria-labelledby="signout-h" {
            h2 #signout-h { (t.sign_out) }
            p { (t.sign_out_text) }
            form method="post" action={ (BASE) "/sign-out" } {
                (cx.csrf_field())
                button.button type="submit" { (t.sign_out) }
            }
        }
    }))
}

/// `POST /admin/account/devices/{session}/sign-out`.
pub async fn sign_out_device(cx: Console, Path(raw): Path<String>) -> ConsoleResult<Response> {
    let session_id = id(&raw)?;
    let mut tx = cx.db().begin().await?;
    let outcome = session::revoke(&mut tx, cx.actor().user_id(), session_id).await?;
    tx.commit().await?;
    match outcome {
        Revoked::NotFound => Err(Error::not_found("device").into()),
        Revoked::Now { .. } | Revoked::Already => {
            if session_id == cx.actor().session_id() {
                return Ok(see_other(BASE));
            }
            Ok(see_other(&format!("{BASE}/account?done=signed-out")))
        }
    }
}
