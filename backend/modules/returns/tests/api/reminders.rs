//! The 09:00 reminders: the right day for each kind, weekly overdue,
//! across the March DST change, once per case and day, to the right people.

use std::collections::BTreeMap;

use axum::http::{Method, StatusCode};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::jobs::BRUSSELS;
use thuis_returns::reminders::{self, Report};
use thuis_returns::rules;
use uuid::Uuid;

use crate::common::*;

/// 09:00 in Brussels on that day.
fn nine(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    BRUSSELS
        .with_ymd_and_hms(y, m, d, 9, 0, 0)
        .single()
        .unwrap()
        .with_timezone(&Utc)
}

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

async fn run_at(h: &Household, now: DateTime<Utc>) -> Report {
    reminders::run(&h.system_db(), rules::today(now), now)
        .await
        .unwrap()
}

/// Cases with fixed dates in late March 2027 (the clocks go forward on
/// Sunday 28 March).
struct Cases {
    drop_off: Uuid,
    refund_due: Uuid,
    overdue: Uuid,
    personal: Uuid,
}

async fn dropped(h: &Household, space: Uuid, requested: &str, dropped: &str, title: &str) -> Uuid {
    let made = created(
        &h.app,
        &h.editor_token,
        space,
        json!({ "requested_on": requested, "title": title, "shop_name": "Zalando" }),
    )
    .await;
    let id = case_id(&made);
    let response = act(
        &h.app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": dropped })),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    id
}

async fn cases(h: &Household) -> Cases {
    h.app.clock.set(nine(2027, 3, 20));
    let drop_off = created(
        &h.app,
        &h.editor_token,
        h.home,
        json!({ "title": "Boots", "shop_name": "Zalando", "drop_off_by": "2027-03-29" }),
    )
    .await;
    let personal = created(
        &h.app,
        &h.editor_token,
        h.editor.personal_space,
        json!({ "title": "Mine", "drop_off_by": "2027-03-29" }),
    )
    .await;
    Cases {
        drop_off: case_id(&drop_off),
        refund_due: dropped(h, h.home, "2027-03-15", "2027-03-16", "Coat").await,
        overdue: dropped(h, h.home, "2027-03-12", "2027-03-13", "Lamp").await,
        personal: case_id(&personal),
    }
}

/// `(kind, case_id)` of every notification of `user`.
async fn received(h: &Household, user: Uuid) -> Vec<(String, String)> {
    h.app
        .db
        .notifications_of(user)
        .await
        .into_iter()
        .filter(|(kind, ..)| kind.starts_with("returns."))
        .map(|(kind, _, _, data)| (kind, data["case_id"].as_str().unwrap().to_owned()))
        .collect()
}

#[tokio::test]
async fn each_kind_comes_on_its_day_and_overdue_weekly() {
    let h = household().await;
    let c = cases(&h).await;
    let mut sent: BTreeMap<NaiveDate, Vec<(String, Uuid)>> = BTreeMap::new();
    let before = received(&h, h.owner.id).await.len();
    for d in 20..=31 {
        run_at(&h, nine(2027, 3, d)).await;
    }
    for d in 1..=18 {
        run_at(&h, nine(2027, 4, d)).await;
    }
    // Read back with the day each reminder was recorded for.
    let rows: Vec<(NaiveDate, String, Uuid)> = sqlx::query_as(
        "SELECT sent_on, kind, case_id FROM returns.reminders_sent ORDER BY sent_on, kind",
    )
    .fetch_all(h.app.db.superuser())
    .await
    .unwrap();
    for (on, kind, case) in rows {
        sent.entry(on).or_default().push((kind, case));
    }
    let expected: BTreeMap<NaiveDate, Vec<(String, Uuid)>> = [
        (day(2027, 3, 25), vec![("refund_due".to_owned(), c.overdue)]),
        (
            day(2027, 3, 27),
            vec![("refund_overdue".to_owned(), c.overdue)],
        ),
        (
            day(2027, 3, 28),
            vec![
                ("drop_off_due".to_owned(), c.drop_off),
                ("drop_off_due".to_owned(), c.personal),
                ("refund_due".to_owned(), c.refund_due),
            ],
        ),
        (
            day(2027, 3, 30),
            vec![("refund_overdue".to_owned(), c.refund_due)],
        ),
        (
            day(2027, 4, 3),
            vec![("refund_overdue".to_owned(), c.overdue)],
        ),
        (
            day(2027, 4, 6),
            vec![("refund_overdue".to_owned(), c.refund_due)],
        ),
        (
            day(2027, 4, 10),
            vec![("refund_overdue".to_owned(), c.overdue)],
        ),
        (
            day(2027, 4, 13),
            vec![("refund_overdue".to_owned(), c.refund_due)],
        ),
        (
            day(2027, 4, 17),
            vec![("refund_overdue".to_owned(), c.overdue)],
        ),
    ]
    .into_iter()
    .map(|(d, mut v)| {
        v.sort();
        (d, v)
    })
    .collect();
    let sent: BTreeMap<_, _> = sent
        .into_iter()
        .map(|(d, mut v)| {
            v.sort();
            (d, v)
        })
        .collect();
    assert_eq!(sent, expected);
    // Every case here was added and is handled by the editor: only the
    // editor hears about them, the other members of Home don't.
    assert_eq!(received(&h, h.owner.id).await.len(), before);
    let editor = received(&h, h.editor.id).await;
    assert_eq!(editor.len(), 11);
    // The first overdue reminder says "due yesterday", later ones count.
    let kinds: Vec<&str> = editor
        .iter()
        .filter(|(_, case)| *case == c.overdue.to_string())
        .map(|(kind, _)| kind.as_str())
        .collect();
    assert_eq!(
        kinds
            .iter()
            .filter(|k| **k == "returns.refund_due_yesterday")
            .count(),
        1
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|k| **k == "returns.refund_overdue")
            .count(),
        3
    );
}

#[tokio::test]
async fn nine_o_clock_is_the_brussels_day_on_both_sides_of_the_dst_change() {
    // 09:00 is 08:00 UTC on Saturday and 07:00 UTC on Sunday.
    assert_eq!(nine(2027, 3, 27).to_rfc3339(), "2027-03-27T08:00:00+00:00");
    assert_eq!(nine(2027, 3, 28).to_rfc3339(), "2027-03-28T07:00:00+00:00");
    assert_eq!(rules::today(nine(2027, 3, 28)), day(2027, 3, 28));
    // Late on Saturday evening UTC is already Sunday in Brussels.
    let late = Utc.with_ymd_and_hms(2027, 3, 27, 23, 30, 0).unwrap();
    assert_eq!(rules::today(late), day(2027, 3, 28));
    // And back in October.
    let autumn = Utc.with_ymd_and_hms(2027, 10, 30, 22, 30, 0).unwrap();
    assert_eq!(rules::today(autumn), day(2027, 10, 31));

    let h = household().await;
    let c = cases(&h).await;
    let report = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(report.due, 3);
    assert_eq!(report.sent, 3);
    let mine = received(&h, h.editor.id).await;
    assert!(mine.contains(&("returns.drop_off_due".to_owned(), c.drop_off.to_string())));
    assert!(mine.contains(&("returns.drop_off_due".to_owned(), c.personal.to_string())));
}

#[tokio::test]
async fn running_twice_sends_once() {
    let h = household().await;
    let c = cases(&h).await;
    let first = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(first.sent, 3);
    // The editor added and handles all three.
    assert_eq!(first.notifications, 3);
    let again = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(again.due, 3);
    assert_eq!(again.sent, 0);
    assert_eq!(again.notifications, 0);
    // A catch-up later that day is the same day.
    let later = reminders::run(
        &h.system_db(),
        day(2027, 3, 28),
        nine(2027, 3, 28) + chrono::Duration::hours(5),
    )
    .await
    .unwrap();
    assert_eq!(later.sent, 0);
    let timeline = h
        .app
        .get_as(
            &api(&format!("/cases/{}/timeline", c.drop_off)),
            &h.viewer_token,
        )
        .await
        .value();
    let reminders: Vec<&Value> = timeline["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "reminder_sent")
        .collect();
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0]["reminder_kind"], "drop_off_due");
    assert_eq!(reminders[0]["actor_id"], SYSTEM_USER_ID.to_string());
}

/// A Home return reminds the person handling it and whoever added it, if
/// they can still see returns there; not every member of Home.
#[tokio::test]
async fn reminders_go_to_the_person_handling_it_and_who_added_it() {
    let h = household().await;
    let c = cases(&h).await;
    // Coat is handed to the owner (the admin may); the editor added it.
    let detail = h
        .app
        .get_as(&api(&format!("/cases/{}", c.refund_due)), &h.admin_token)
        .await
        .value();
    let handed = act(
        &h.app,
        &h.admin_token,
        Method::PATCH,
        &format!("/cases/{}", c.refund_due),
        version(&detail),
        Some(json!({ "owner_id": h.owner.id })),
    )
    .await;
    assert_eq!(handed.status, StatusCode::OK, "{}", handed.text());
    // Boots is handled by someone whose membership ran out: only the
    // editor, who added it, hears about it.
    let gone = h.app.db.user("Gone").await;
    h.app
        .db
        .add_member(
            h.home,
            gone.id,
            SpaceRole::Editor,
            Some(Utc::now() - chrono::Duration::days(1)),
        )
        .await;
    h.app.db.grant_permission(gone.id, "returns.read").await;
    sqlx::query("UPDATE returns.cases SET owner_id = $2 WHERE id = $1")
        .bind(c.drop_off)
        .bind(gone.id)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    run_at(&h, nine(2027, 3, 28)).await;
    for (person, wanted) in [
        (h.admin.id, 0),
        (h.owner.id, 1),
        (h.editor.id, 3),
        (h.viewer.id, 0),
        (h.plain.id, 0),
        (h.outsider.id, 0),
        (gone.id, 0),
    ] {
        assert_eq!(received(&h, person).await.len(), wanted, "{person}");
    }
    let notes = h.app.db.notifications_of(h.owner.id).await;
    let (kind, title, body, data) = notes
        .iter()
        .find(|(kind, ..)| kind == "returns.refund_due")
        .unwrap()
        .clone();
    assert_eq!(kind, "returns.refund_due");
    assert_eq!(title, "Refund due tomorrow");
    assert_eq!(body, "Coat · Zalando");
    assert_eq!(data, json!({ "case_id": c.refund_due, "space_id": h.home }));

    run_at(&h, nine(2027, 3, 30)).await;
    let (args, body): (Vec<String>, String) = sqlx::query_as(
        "SELECT loc_args, body FROM core.notifications \
         WHERE user_id = $1 AND kind = 'returns.refund_due_yesterday' \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(h.owner.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    // Coat was due on the 29th: the first overdue reminder has no number.
    assert_eq!(args, ["Coat · Zalando"]);
    assert_eq!(body, "Coat · Zalando · due yesterday");
    let drop: (Vec<String>,) = sqlx::query_as(
        "SELECT loc_args FROM core.notifications \
         WHERE user_id = $1 AND kind = 'returns.drop_off_due' AND data->>'case_id' = $2",
    )
    .bind(h.editor.id)
    .bind(c.drop_off.to_string())
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(drop.0, ["Boots · Zalando"]);
}

/// A Home return whose handler and adder can no longer be told (here: the
/// editor's membership ran out) still reminds someone: every member who can
/// see returns in Home.
#[tokio::test]
async fn a_return_whose_people_are_gone_reminds_the_space() {
    let h = household().await;
    let c = cases(&h).await;
    sqlx::query(
        "UPDATE core.space_members SET expires_at = now() - interval '1 day' \
         WHERE space_id = $1 AND user_id = $2",
    )
    .bind(h.home)
    .bind(h.editor.id)
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    let report = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(report.sent, 3);
    // Boots (drop off) and Coat (refund due) are Home returns: the members
    // who may read returns there hear about them, not the editor, nor the
    // member without returns permissions.
    for person in [h.admin.id, h.owner.id, h.viewer.id] {
        let got = received(&h, person).await;
        assert!(
            got.contains(&("returns.drop_off_due".to_owned(), c.drop_off.to_string())),
            "{person}: {got:?}"
        );
        assert!(
            got.contains(&("returns.refund_due".to_owned(), c.refund_due.to_string())),
            "{person}: {got:?}"
        );
    }
    for person in [h.plain.id, h.outsider.id] {
        assert!(received(&h, person).await.is_empty(), "{person}");
    }
    // The editor still gets the one in their own space.
    assert_eq!(
        received(&h, h.editor.id).await,
        [("returns.drop_off_due".to_owned(), c.personal.to_string())]
    );
}

/// A reminder nobody can get is not recorded: no "Reminder sent" on the
/// timeline, and a later run that day sends it once someone can.
#[tokio::test]
async fn a_reminder_nobody_can_get_is_not_recorded() {
    let h = household().await;
    let c = cases(&h).await;
    // The editor's own space: its owner is disabled.
    sqlx::query("UPDATE core.users SET status = 'disabled' WHERE id = $1")
        .bind(h.editor.id)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let report = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(report.due, 3);
    // The two Home returns went to Home's members; the personal one to nobody.
    assert_eq!(report.sent, 2);
    let db = &h.app.db;
    let recorded = |id: Uuid| async move {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM returns.reminders_sent WHERE case_id = $1) \
                  + (SELECT count(*) FROM returns.timeline \
                      WHERE case_id = $1 AND kind = 'reminder_sent')",
        )
        .bind(id)
        .fetch_one(db.superuser())
        .await
        .unwrap()
    };
    assert_eq!(recorded(c.personal).await, 0);
    assert_eq!(recorded(c.drop_off).await, 2);
    // Back, and the job runs again that day (a catch-up): now it goes.
    sqlx::query("UPDATE core.users SET status = 'active' WHERE id = $1")
        .bind(h.editor.id)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let again = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(again.sent, 1);
    assert_eq!(recorded(c.personal).await, 2);
    assert_eq!(
        received(&h, h.editor.id).await,
        [("returns.drop_off_due".to_owned(), c.personal.to_string())]
    );
}

/// Money that came before the parcel was handed in: the drop-off reminder
/// still comes.
#[tokio::test]
async fn a_refund_before_the_drop_off_still_gets_the_drop_off_reminder() {
    let h = household().await;
    h.app.clock.set(nine(2027, 3, 20));
    let made = created(
        &h.app,
        &h.editor_token,
        h.home,
        json!({
            "title": "Boots", "shop_name": "Zalando", "drop_off_by": "2027-03-29",
            "expected_amount_cents": 5000
        }),
    )
    .await;
    let id = case_id(&made);
    let refunded = act(
        &h.app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/refund"),
        version(&made),
        Some(json!({ "amount_cents": 2000 })),
    )
    .await;
    assert_eq!(refunded.status, StatusCode::OK, "{}", refunded.text());
    assert_eq!(refunded.value()["case"]["status"], "partly_refunded");
    assert_eq!(refunded.value()["case"]["needs_drop_off"], true);
    let report = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(report.sent, 1);
    let mine = received(&h, h.editor.id).await;
    assert!(mine.contains(&("returns.drop_off_due".to_owned(), id.to_string())));
}

#[tokio::test]
async fn closed_and_deleted_cases_get_no_reminders() {
    let h = household().await;
    let c = cases(&h).await;
    let detail = h
        .app
        .get_as(&api(&format!("/cases/{}", c.drop_off)), &h.editor_token)
        .await
        .value();
    let cancel = act(
        &h.app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{}/cancel", c.drop_off),
        version(&detail),
        Some(json!({})),
    )
    .await;
    assert_eq!(cancel.status, StatusCode::OK);
    let detail = h
        .app
        .get_as(&api(&format!("/cases/{}", c.refund_due)), &h.editor_token)
        .await
        .value();
    let deleted = act(
        &h.app,
        &h.editor_token,
        Method::DELETE,
        &format!("/cases/{}", c.refund_due),
        version(&detail),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let report = run_at(&h, nine(2027, 3, 28)).await;
    assert_eq!(report.sent, 1, "only the personal case");
}
