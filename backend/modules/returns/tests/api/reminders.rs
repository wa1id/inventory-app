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
    // Home cases reach the owner; the personal one does not.
    let owner = received(&h, h.owner.id).await;
    assert_eq!(owner.len() - before, 10);
    assert!(
        owner
            .iter()
            .all(|(_, case)| *case != c.personal.to_string())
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
    // Admin, owner, editor and viewer of Home; the editor for the personal case.
    assert_eq!(first.notifications, 4 * 2 + 1);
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

#[tokio::test]
async fn reminders_go_to_people_who_can_read_returns() {
    let h = household().await;
    let c = cases(&h).await;
    // An expired membership with the permission: nothing.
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
    // A deactivated member: nothing.
    h.app.db.deactivate(h.viewer.id).await;
    run_at(&h, nine(2027, 3, 28)).await;
    for (person, wanted) in [
        (h.admin.id, 2),
        (h.owner.id, 2),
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
         WHERE user_id = $1 AND kind = 'returns.refund_overdue' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(h.owner.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    // Lamp was due on the 26th: four days late on the 30th, but its
    // weekly reminder is on the 27th and 3 April; Coat is one day late.
    assert_eq!(args, ["Coat · Zalando", "1"]);
    assert_eq!(body, "Coat · Zalando · 1 days late");
    let drop: (Vec<String>,) = sqlx::query_as(
        "SELECT loc_args FROM core.notifications WHERE user_id = $1 AND kind = 'returns.drop_off_due'",
    )
    .bind(h.owner.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(drop.0, ["Boots · Zalando"]);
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
