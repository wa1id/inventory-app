//! The `returns.reminders` job (09:00 Brussels): "drop off by tomorrow",
//! "refund due tomorrow", and "refund overdue" the day after and weekly.
//!
//! Idempotent per case, kind and day: a `returns.reminders_sent` row is
//! inserted first, and only the transaction that inserted it notifies.
//! When nobody could be told, that transaction is rolled back: no row, no
//! "Reminder sent" on the timeline, and a later run that day may still
//! send it.
//!
//! Who gets it: the owner of a personal space; in a shared space the
//! person handling the return (`owner_id`) and whoever added it, when
//! that is someone else, as long as they can still see returns there.
//! The others see the case in the list and the summary, without a push,
//! unless neither of those two can be told any more (gone, expired,
//! disabled, no `returns.read`): then every member who can see returns
//! there is, so a shared return is never left without anyone chasing it.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::json;
use thuis_kernel::db::ScopedDb;
use thuis_kernel::jobs::JobContext;
use thuis_kernel::notifications::{self, NewNotification};
use thuis_kernel::{Error, Result};
use uuid::Uuid;

use crate::model::{ReturnsReminderKind, ReturnsStatus, ReturnsTimelineKind, TimelineDetails};
use crate::{rules, store};

/// The job kind.
pub const JOB: &str = "returns.reminders";
/// When it runs (Europe/Brussels).
pub const SCHEDULE: &str = "0 9 * * *";

/// What one run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// Cases due a reminder today.
    pub due: usize,
    /// Reminders sent now (not sent before today) to at least one person.
    pub sent: usize,
    /// Notifications written (one per recipient).
    pub notifications: usize,
}

/// The notification kind of a reminder: the first overdue one (the day
/// after the due day) has its own words, "due yesterday", so no "1 days".
pub fn notification_kind(kind: ReturnsReminderKind, days_late: i64) -> &'static str {
    if kind == ReturnsReminderKind::RefundOverdue && days_late <= 1 {
        DUE_YESTERDAY
    } else {
        kind.notification_kind()
    }
}

/// The first overdue reminder's notification kind.
pub const DUE_YESTERDAY: &str = "returns.refund_due_yesterday";

/// The English fallback of a reminder: title and body.
pub fn texts(kind: ReturnsReminderKind, display: &str, days_late: i64) -> (&'static str, String) {
    match kind {
        ReturnsReminderKind::DropOffDue => ("Drop off by tomorrow", display.to_owned()),
        ReturnsReminderKind::RefundDue => ("Refund due tomorrow", display.to_owned()),
        ReturnsReminderKind::RefundOverdue if days_late <= 1 => {
            ("Refund overdue", format!("{display} · due yesterday"))
        }
        ReturnsReminderKind::RefundOverdue => (
            "Refund overdue",
            format!("{display} · {days_late} days late"),
        ),
    }
}

/// `"<title> · <shop>"`, or the title alone when there is no shop or the
/// title is the shop's name; then the order number joins it, when there
/// is one (`"Zalando · 10203040"`).
pub fn display(title: &str, shop: Option<&str>, order_ref: Option<&str>) -> String {
    let shop = shop.map(str::trim).filter(|s| !s.is_empty());
    let order_ref = order_ref.map(str::trim).filter(|o| !o.is_empty());
    match shop {
        Some(shop) if rules::normalize_shop_name(shop) == rules::normalize_shop_name(title) => {
            match order_ref {
                Some(order) => format!("{title} · {order}"),
                None => title.to_owned(),
            }
        }
        Some(shop) => format!("{title} · {shop}"),
        None => title.to_owned(),
    }
}

/// The scheduled job: today is the Brussels day of the occurrence.
pub async fn job(cx: JobContext) -> Result<()> {
    let at = cx.scheduled_for().unwrap_or_else(|| cx.now());
    let report = run(cx.db(), rules::today(at), cx.now()).await?;
    tracing::info!(
        due = report.due,
        sent = report.sent,
        notifications = report.notifications,
        "return reminders"
    );
    Ok(())
}

/// Sends the reminders of Brussels day `today`, as the identity of `db`
/// (the system for the job). Safe to run again: nothing is sent twice.
pub async fn run(db: &ScopedDb, today: NaiveDate, now: DateTime<Utc>) -> Result<Report> {
    let tomorrow =
        rules::add_days(today, 1).ok_or_else(|| Error::internal("no day after today"))?;
    let mut tx = db.begin().await?;
    let candidates = sqlx::query!(
        r#"
        SELECT c.id, c.space_id, c.title, c.order_ref, c.status, c.drop_off_by,
               c.refund_due_on, c.owner_id, c.created_by,
               sh.name AS "shop_name?", sp.kind AS space_kind, sp.owner_id AS space_owner
        FROM returns.cases c
        JOIN core.spaces sp ON sp.id = c.space_id AND sp.deleted_at IS NULL
        LEFT JOIN returns.shops sh ON sh.space_id = c.space_id AND sh.id = c.shop_id
        WHERE c.deleted_at IS NULL
          AND (((c.status IN ('imported', 'printed')
                 OR (c.status IN ('partly_refunded', 'disputed') AND c.dropped_off_on IS NULL))
                AND c.drop_off_by = $2)
            OR (c.status IN ('dropped_off', 'partly_refunded')
                AND (c.refund_due_on = $2
                     OR (c.refund_due_on < $1 AND ($1 - c.refund_due_on - 1) % 7 = 0))))
        ORDER BY c.id
        "#,
        today,
        tomorrow,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut report = Report::default();
    for case in candidates {
        let status = ReturnsStatus::parse(&case.status)?;
        let Some(kind) = rules::reminder_for(status, case.drop_off_by, case.refund_due_on, today)
        else {
            continue;
        };
        report.due += 1;
        let days_late = case
            .refund_due_on
            .map_or(0, |due| today.signed_duration_since(due).num_days());
        let display = display(
            &case.title,
            case.shop_name.as_deref(),
            case.order_ref.as_deref(),
        );
        let recipients = if case.space_kind == "personal" {
            case.space_owner.into_iter().collect()
        } else {
            Vec::new()
        };

        let mut tx = db.begin().await?;
        let inserted = sqlx::query_scalar!(
            "INSERT INTO returns.reminders_sent (space_id, case_id, kind, sent_on) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT ON CONSTRAINT reminders_sent_once DO NOTHING RETURNING id",
            case.space_id,
            case.id,
            kind.as_str(),
            today,
        )
        .fetch_optional(&mut *tx)
        .await?;
        if inserted.is_none() {
            tx.commit().await?;
            continue;
        }
        let recipients: Vec<Uuid> = if case.space_kind == "personal" {
            recipients
        } else {
            // The person handling it and whoever added it (a member, or the
            // admin); when neither can be told, every member who can see
            // returns in the space.
            let people = [case.owner_id, case.created_by];
            sqlx::query_scalar!(
                r#"
                WITH eligible AS (
                    SELECT u.id, u.id = ANY ($3) AS named
                    FROM core.users u
                    WHERE u.status = 'active' AND u.kind = 'person'
                      AND (u.is_admin OR 'returns.read' = ANY (core.effective_permissions(u.id)))
                      AND ((u.is_admin AND u.id = ANY ($3)) OR EXISTS (
                            SELECT 1 FROM core.space_members m
                            WHERE m.space_id = $1 AND m.user_id = u.id
                              AND (m.expires_at IS NULL OR m.expires_at > $2)))
                )
                SELECT e.id AS "id!"
                FROM eligible e
                WHERE e.named OR NOT EXISTS (SELECT 1 FROM eligible n WHERE n.named)
                ORDER BY e.id
                "#,
                case.space_id,
                now,
                &people[..],
            )
            .fetch_all(&mut *tx)
            .await?
        };
        let (title, body) = texts(kind, &display, days_late);
        let mut args = vec![display.clone()];
        if kind == ReturnsReminderKind::RefundOverdue {
            args.push(days_late.to_string());
        }
        if kind == ReturnsReminderKind::RefundOverdue && days_late <= 1 {
            // "due yesterday": no number.
            args.truncate(1);
        }
        let notification = NewNotification::new(notification_kind(kind, days_late), title)
            .body(&body)
            .loc_args(args)
            .data(json!({ "case_id": case.id, "space_id": case.space_id }))
            .in_space(case.space_id);
        let mut told = 0;
        for person in recipients {
            if notifications::notify(&mut tx, person, &notification)
                .await?
                .is_some()
            {
                told += 1;
            }
        }
        if told == 0 {
            // Nobody to tell: record nothing, so the timeline never says a
            // reminder went out that nobody got.
            tx.rollback().await?;
            tracing::warn!(case_id = %case.id, kind = kind.as_str(), "a return reminder had nobody to go to");
            continue;
        }
        report.notifications += told;
        store::timeline(
            &mut tx,
            case.space_id,
            case.id,
            ReturnsTimelineKind::ReminderSent,
            &TimelineDetails {
                reminder_kind: Some(kind),
                ..TimelineDetails::default()
            },
            now,
        )
        .await?;
        tx.commit().await?;
        report.sent += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_follow_the_readme() {
        let d = display("Blue lamp", Some("Zalando"), Some("123"));
        assert_eq!(d, "Blue lamp · Zalando");
        assert_eq!(display("Blue lamp", None, None), "Blue lamp");
        // An imported return is titled after its shop: no "Zalando · Zalando".
        assert_eq!(display("Zalando", Some("zalando "), None), "Zalando");
        assert_eq!(
            display("Zalando", Some("Zalando"), Some("10203040")),
            "Zalando · 10203040"
        );
        assert_eq!(
            texts(ReturnsReminderKind::RefundOverdue, &d, 1),
            (
                "Refund overdue",
                "Blue lamp · Zalando · due yesterday".to_owned()
            )
        );
        assert_eq!(
            notification_kind(ReturnsReminderKind::RefundOverdue, 1),
            "returns.refund_due_yesterday"
        );
        assert_eq!(
            notification_kind(ReturnsReminderKind::RefundOverdue, 8),
            "returns.refund_overdue"
        );
        assert_eq!(
            texts(ReturnsReminderKind::DropOffDue, &d, 0),
            ("Drop off by tomorrow", d.clone())
        );
        assert_eq!(
            texts(ReturnsReminderKind::RefundDue, &d, 0),
            ("Refund due tomorrow", d.clone())
        );
        assert_eq!(
            texts(ReturnsReminderKind::RefundOverdue, &d, 8).1,
            "Blue lamp · Zalando · 8 days late"
        );
    }
}
