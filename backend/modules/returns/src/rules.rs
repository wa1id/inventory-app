//! The rules of a return case without the database: states and their
//! transitions, due dates, reminders, "today" in Brussels, and how shop
//! names and tracking numbers are normalised. Pure functions; the handlers
//! and the reminders job use them, and the tests below pin them down.

use chrono::{DateTime, Days, NaiveDate, Utc};
use thuis_kernel::Error;
use thuis_kernel::jobs::BRUSSELS;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::model::{ReturnsAction, ReturnsReminderKind, ReturnsStatus};

/// Refund days when neither the case nor its shop says otherwise (the EU's
/// 14 days from the withdrawal notice).
pub const DEFAULT_REFUND_DAYS: i32 = 14;
/// A print within this many minutes asks before printing again.
pub const REPRINT_CONFIRM_MINUTES: i64 = 10;
/// Longest dispute or cancel note, in characters.
pub const NOTE_MAX_CHARS: usize = 500;

/// The statuses in which money is still waiting.
pub const OPEN: [ReturnsStatus; 5] = [
    ReturnsStatus::Imported,
    ReturnsStatus::Printed,
    ReturnsStatus::DroppedOff,
    ReturnsStatus::PartlyRefunded,
    ReturnsStatus::Disputed,
];

/// The Europe/Brussels calendar day of `now`: what "today" means for every
/// date of a case and for the reminders.
pub fn today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&BRUSSELS).date_naive()
}

/// `day + days` (`None` past the calendar's end).
pub fn add_days(day: NaiveDate, days: i32) -> Option<NaiveDate> {
    if days >= 0 {
        day.checked_add_days(Days::new(u64::from(days.unsigned_abs())))
    } else {
        day.checked_sub_days(Days::new(u64::from(days.unsigned_abs())))
    }
}

/// The refund days that apply: the case's own, else its shop's, else 14.
pub fn effective_refund_days(case: Option<i32>, shop: Option<i32>) -> i32 {
    case.or(shop).unwrap_or(DEFAULT_REFUND_DAYS)
}

/// When the refund is due: nothing until the parcel was dropped off, then
/// the later of `requested_on + refund_days` and the drop-off day (the shop
/// may wait for proof that the parcel was sent).
pub fn refund_due_on(
    requested_on: NaiveDate,
    refund_days: i32,
    dropped_off_on: Option<NaiveDate>,
) -> Option<NaiveDate> {
    let dropped = dropped_off_on?;
    let due = add_days(requested_on, refund_days).unwrap_or(NaiveDate::MAX);
    Some(due.max(dropped))
}

/// Whether a case waits for money.
pub fn is_open(status: ReturnsStatus) -> bool {
    OPEN.contains(&status)
}

/// Days a refund is overdue on `today`, or `None` when it is not: only
/// dropped-off and partly refunded cases whose due day has passed.
pub fn days_overdue(
    status: ReturnsStatus,
    refund_due_on: Option<NaiveDate>,
    today: NaiveDate,
) -> Option<i32> {
    let due = refund_due_on?;
    let waiting = matches!(
        status,
        ReturnsStatus::DroppedOff | ReturnsStatus::PartlyRefunded
    );
    let days = today.signed_duration_since(due).num_days();
    (waiting && days > 0).then(|| i32::try_from(days).unwrap_or(i32::MAX))
}

/// Money still expected: `expected - refunded`, at least 0; `None` when the
/// amount is unknown, 0 once the case is closed.
pub fn waiting_cents(status: ReturnsStatus, expected: Option<i64>, refunded: i64) -> Option<i64> {
    let expected = expected?;
    Some(if is_open(status) {
        expected.saturating_sub(refunded).max(0)
    } else {
        0
    })
}

/// The status after money came back: refunded when the amount was never
/// known or the total reaches it, else partly refunded.
pub fn refund_status(expected: Option<i64>, refunded_total: i64) -> ReturnsStatus {
    match expected {
        Some(expected) if refunded_total < expected => ReturnsStatus::PartlyRefunded,
        _ => ReturnsStatus::Refunded,
    }
}

/// A person's action on a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The parcel was handed in.
    DropOff,
    /// Money came back.
    Refund,
    /// The person argues with the shop.
    Dispute,
    /// Not returning after all.
    Cancel,
    /// Undo a cancel, or a refund that was not complete.
    Reopen,
}

impl Action {
    /// Every action, in the order the apps show them.
    pub const ALL: [Self; 5] = [
        Self::DropOff,
        Self::Refund,
        Self::Dispute,
        Self::Cancel,
        Self::Reopen,
    ];

    /// For messages: "dropped off", "refunded", ...
    pub fn words(self) -> &'static str {
        match self {
            Self::DropOff => "dropped off",
            Self::Refund => "refunded",
            Self::Dispute => "disputed",
            Self::Cancel => "cancelled",
            Self::Reopen => "reopened",
        }
    }

    /// The API's name for it.
    pub fn api(self) -> ReturnsAction {
        match self {
            Self::DropOff => ReturnsAction::DropOff,
            Self::Refund => ReturnsAction::Refund,
            Self::Dispute => ReturnsAction::Dispute,
            Self::Cancel => ReturnsAction::Cancel,
            Self::Reopen => ReturnsAction::Reopen,
        }
    }
}

/// Why an action is refused: a stable key the apps translate (the
/// problem's `reason`) and the English words (its `detail`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `returns.already_refunded`, ...
    pub reason: &'static str,
    /// "This return is already refunded."
    pub detail: String,
}

impl Refusal {
    fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

impl From<Refusal> for Error {
    /// A 409 with the refusal's reason.
    fn from(refusal: Refusal) -> Self {
        Error::conflict(refusal.detail).reason(refusal.reason)
    }
}

/// Whether a case still has to be handed in: imported or printed, or money
/// came back (partly) before the parcel was dropped off.
pub fn needs_drop_off(status: ReturnsStatus, dropped_off: bool) -> bool {
    use ReturnsStatus as S;
    match status {
        S::Imported | S::Printed => true,
        S::PartlyRefunded | S::Disputed => !dropped_off,
        S::DroppedOff | S::Refunded | S::Cancelled => false,
    }
}

/// Whether `action` may happen to a case in `from` (all but reopen; see
/// [`reopen_to`]); `dropped_off` says whether the parcel was handed in
/// (a shop may refund before that). The error is the plain 409.
pub fn check(action: Action, from: ReturnsStatus, dropped_off: bool) -> Result<(), Refusal> {
    use ReturnsStatus as S;
    let allowed = match action {
        Action::DropOff => needs_drop_off(from, dropped_off),
        Action::Refund => matches!(
            from,
            S::Imported | S::Printed | S::DroppedOff | S::PartlyRefunded | S::Disputed
        ),
        Action::Dispute => matches!(from, S::DroppedOff | S::PartlyRefunded) && dropped_off,
        Action::Cancel => is_open(from),
        Action::Reopen => matches!(from, S::Cancelled | S::Refunded),
    };
    if allowed {
        return Ok(());
    }
    Err(match (action, from) {
        (_, S::Cancelled) => Refusal::new(
            "returns.cancelled",
            "This return is cancelled. Reopen it first.",
        ),
        (Action::Reopen, _) => Refusal::new("returns.still_open", "This return is still open."),
        (_, S::Refunded) => Refusal::new(
            "returns.already_refunded",
            "This return is already refunded.",
        ),
        (Action::DropOff, S::DroppedOff) => Refusal::new(
            "returns.already_dropped_off",
            "This return is already dropped off.",
        ),
        (Action::DropOff, _) => Refusal::new(
            "returns.already_dropped_off",
            "This parcel was already dropped off.",
        ),
        (Action::Dispute, S::Disputed) => Refusal::new(
            "returns.already_disputed",
            "This return is already disputed.",
        ),
        (Action::Dispute, _) => Refusal::new(
            "returns.drop_off_first",
            "Drop the parcel off before disputing the refund.",
        ),
        (action, from) => Refusal::new(
            "returns.not_allowed",
            format!(
                "A return that is {} can't be {}.",
                from.words(),
                action.words()
            ),
        ),
    })
}

/// What the person asking may change in a case's space, as the server
/// checks it (`authz::require`): the permission, and an editor or owner
/// role there (the admin always).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rights {
    /// `returns.write` and the role: drop off, refund, dispute, cancel,
    /// reopen.
    pub write: bool,
    /// `returns.print` and `printing.print` and the role: print.
    pub print: bool,
}

impl Rights {
    /// Everything (the household admin).
    pub const ALL: Self = Self {
        write: true,
        print: true,
    };
}

/// What the person asking may do with a case now (`ReturnsCase.actions`):
/// with `rights.write`, the actions [`check`] and [`reopen_to`] allow; with
/// `rights.print`, `print` while the case is open and has a label. A viewer,
/// or someone without the permissions, gets an empty list.
pub fn actions(
    status: ReturnsStatus,
    dropped_off: bool,
    has_label: bool,
    rights: Rights,
) -> Vec<ReturnsAction> {
    let mut actions: Vec<ReturnsAction> = if rights.write {
        Action::ALL
            .into_iter()
            .filter(|a| check(*a, status, dropped_off).is_ok())
            .map(Action::api)
            .collect()
    } else {
        Vec::new()
    };
    if rights.print && is_open(status) && has_label {
        actions.push(ReturnsAction::Print);
    }
    actions
}

/// Where reopening a case leads: from `cancelled` back to where it was
/// (partly refunded when money came back, else dropped off, printed or
/// imported); from `refunded` to partly refunded ("the refund wasn't
/// complete"). Other statuses are still open: 409.
pub fn reopen_to(
    from: ReturnsStatus,
    refunded_cents: i64,
    dropped_off: bool,
    printed: bool,
) -> Result<ReturnsStatus, Refusal> {
    check(Action::Reopen, from, dropped_off)?;
    Ok(match from {
        ReturnsStatus::Refunded => ReturnsStatus::PartlyRefunded,
        _ if refunded_cents > 0 => ReturnsStatus::PartlyRefunded,
        _ if dropped_off => ReturnsStatus::DroppedOff,
        _ if printed => ReturnsStatus::Printed,
        _ => ReturnsStatus::Imported,
    })
}

/// Which reminder a case gets on Brussels day `today`, if any:
///
/// * `drop_off_due`: not handed in yet ([`needs_drop_off`]: imported,
///   printed, or partly refunded before the drop-off), and the drop-off
///   deadline is tomorrow;
/// * `refund_due`: dropped off or partly refunded, and the refund is due
///   tomorrow;
/// * `refund_overdue`: dropped off or partly refunded, the due day has
///   passed, on the day after it and every 7 days after that.
pub fn reminder_for(
    status: ReturnsStatus,
    drop_off_by: Option<NaiveDate>,
    refund_due_on: Option<NaiveDate>,
    today: NaiveDate,
) -> Option<ReturnsReminderKind> {
    let tomorrow = add_days(today, 1)?;
    // The refund is due only once the parcel was dropped off
    // (`cases_due_after_drop_off`), so no due day means not handed in yet.
    let dropped_off = refund_due_on.is_some();
    if needs_drop_off(status, dropped_off) {
        return (drop_off_by == Some(tomorrow)).then_some(ReturnsReminderKind::DropOffDue);
    }
    match status {
        ReturnsStatus::DroppedOff | ReturnsStatus::PartlyRefunded => {
            let due = refund_due_on?;
            if due == tomorrow {
                return Some(ReturnsReminderKind::RefundDue);
            }
            let late = today.signed_duration_since(due).num_days();
            (late >= 1 && (late - 1) % 7 == 0).then_some(ReturnsReminderKind::RefundOverdue)
        }
        _ => None,
    }
}

/// How shops are compared: lower case, accents folded (`é` is `e`), runs of
/// white space as one space, trimmed. "Décathlon " and "decathlon" are one
/// shop.
pub fn normalize_shop_name(name: &str) -> String {
    let folded: String = name
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A tracking number as stored: upper case, without spaces, 6-40 letters
/// and digits. The error names the rule.
pub fn normalize_tracking(raw: &str) -> Result<String, String> {
    let number: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    let ok = (6..=40).contains(&number.len())
        && number
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if ok {
        Ok(number)
    } else {
        Err("tracking_number must be 6 to 40 letters and digits".to_owned())
    }
}

/// An ISO 4217 code in upper case.
pub fn normalize_currency(raw: &str) -> Result<String, String> {
    let code = raw.trim().to_ascii_uppercase();
    if code.len() == 3 && code.chars().all(|c| c.is_ascii_uppercase()) {
        Ok(code)
    } else {
        Err("currency must be a three-letter code, like EUR".to_owned())
    }
}

/// An `Idempotency-Key` returns accepts: 1-100 visible ASCII characters.
pub fn valid_print_key(key: &str) -> bool {
    (1..=100).contains(&key.len()) && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::model::ReturnsStatus as S;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    const ALL: [S; 7] = [
        S::Imported,
        S::Printed,
        S::DroppedOff,
        S::Refunded,
        S::PartlyRefunded,
        S::Disputed,
        S::Cancelled,
    ];

    #[test]
    fn today_is_the_brussels_day() {
        // 23:30 UTC in winter is already tomorrow in Brussels (UTC+1).
        let late = Utc.with_ymd_and_hms(2026, 12, 13, 23, 30, 0).unwrap();
        assert_eq!(today(late), day(2026, 12, 14));
        // 22:30 UTC in summer too (UTC+2).
        let summer = Utc.with_ymd_and_hms(2027, 7, 1, 22, 30, 0).unwrap();
        assert_eq!(today(summer), day(2027, 7, 2));
        let morning = Utc.with_ymd_and_hms(2027, 7, 1, 7, 0, 0).unwrap();
        assert_eq!(today(morning), day(2027, 7, 1));
    }

    #[test]
    fn refund_days_fall_back_from_case_to_shop_to_fourteen() {
        assert_eq!(effective_refund_days(Some(30), Some(21)), 30);
        assert_eq!(effective_refund_days(None, Some(21)), 21);
        assert_eq!(effective_refund_days(None, None), 14);
    }

    #[test]
    fn refund_is_due_at_the_later_of_request_plus_days_and_drop_off() {
        let requested = day(2026, 12, 1);
        assert_eq!(refund_due_on(requested, 14, None), None);
        // Dropped off early: 14 days after the request.
        assert_eq!(
            refund_due_on(requested, 14, Some(day(2026, 12, 3))),
            Some(day(2026, 12, 15))
        );
        // Dropped off late: the drop-off day itself.
        assert_eq!(
            refund_due_on(requested, 14, Some(day(2026, 12, 20))),
            Some(day(2026, 12, 20))
        );
        // Month and year ends.
        assert_eq!(
            refund_due_on(day(2027, 1, 31), 30, Some(day(2027, 2, 1))),
            Some(day(2027, 3, 2))
        );
        assert_eq!(
            refund_due_on(day(2026, 12, 25), 14, Some(day(2026, 12, 26))),
            Some(day(2027, 1, 8))
        );
        // Leap day.
        assert_eq!(
            refund_due_on(day(2028, 2, 15), 14, Some(day(2028, 2, 16))),
            Some(day(2028, 2, 29))
        );
    }

    #[test]
    fn overdue_is_derived_from_the_due_day() {
        let due = Some(day(2026, 12, 15));
        assert_eq!(days_overdue(S::DroppedOff, due, day(2026, 12, 15)), None);
        assert_eq!(days_overdue(S::DroppedOff, due, day(2026, 12, 16)), Some(1));
        assert_eq!(
            days_overdue(S::PartlyRefunded, due, day(2026, 12, 25)),
            Some(10)
        );
        for status in [
            S::Imported,
            S::Printed,
            S::Refunded,
            S::Disputed,
            S::Cancelled,
        ] {
            assert_eq!(
                days_overdue(status, due, day(2027, 1, 1)),
                None,
                "{status:?}"
            );
        }
        assert_eq!(days_overdue(S::DroppedOff, None, day(2027, 1, 1)), None);
    }

    #[test]
    fn waiting_money_is_never_negative() {
        assert_eq!(waiting_cents(S::DroppedOff, Some(5000), 2000), Some(3000));
        assert_eq!(waiting_cents(S::PartlyRefunded, Some(5000), 7000), Some(0));
        assert_eq!(waiting_cents(S::DroppedOff, None, 0), None);
        assert_eq!(waiting_cents(S::Refunded, Some(5000), 5000), Some(0));
        assert_eq!(waiting_cents(S::Cancelled, Some(5000), 0), Some(0));
    }

    #[test]
    fn refunds_complete_when_the_expected_amount_is_reached_or_unknown() {
        assert_eq!(refund_status(None, 100), S::Refunded);
        assert_eq!(refund_status(Some(5000), 4999), S::PartlyRefunded);
        assert_eq!(refund_status(Some(5000), 5000), S::Refunded);
        assert_eq!(refund_status(Some(5000), 6000), S::Refunded);
    }

    /// The transition table of returns.md, both ways.
    #[test]
    fn the_transition_table_holds_both_ways() {
        let table: [(Action, &[S]); 4] = [
            (Action::DropOff, &[S::Imported, S::Printed]),
            (
                Action::Refund,
                &[
                    S::Imported,
                    S::Printed,
                    S::DroppedOff,
                    S::PartlyRefunded,
                    S::Disputed,
                ],
            ),
            (Action::Dispute, &[S::DroppedOff, S::PartlyRefunded]),
            (
                Action::Cancel,
                &[
                    S::Imported,
                    S::Printed,
                    S::DroppedOff,
                    S::PartlyRefunded,
                    S::Disputed,
                ],
            ),
        ];
        for (action, allowed) in table {
            for from in ALL {
                // Dropped off exactly when the status says so.
                let dropped_off = matches!(from, S::DroppedOff | S::PartlyRefunded | S::Disputed);
                let result = check(action, from, dropped_off);
                if allowed.contains(&from) {
                    assert!(result.is_ok(), "{action:?} from {from:?}");
                } else {
                    let refusal = result.expect_err("refused");
                    assert!(refusal.detail.ends_with('.'), "{refusal:?}");
                    assert!(!refusal.detail.contains('_'), "plain words: {refusal:?}");
                    assert!(refusal.reason.starts_with("returns."), "{refusal:?}");
                }
            }
        }
        assert_eq!(
            check(Action::Refund, S::Refunded, true).unwrap_err(),
            Refusal::new(
                "returns.already_refunded",
                "This return is already refunded."
            )
        );
        for from in ALL {
            let result = reopen_to(from, 0, false, false);
            assert_eq!(
                result.is_ok(),
                matches!(from, S::Cancelled | S::Refunded),
                "{from:?}"
            );
        }
    }

    /// A shop that refunds before the parcel is handed in: the case is
    /// partly refunded, and can still (and should still) be dropped off.
    #[test]
    fn money_before_the_drop_off_still_needs_the_drop_off() {
        assert!(check(Action::DropOff, S::PartlyRefunded, false).is_ok());
        assert!(check(Action::DropOff, S::Disputed, false).is_ok());
        assert_eq!(
            check(Action::DropOff, S::PartlyRefunded, true)
                .unwrap_err()
                .reason,
            "returns.already_dropped_off"
        );
        // Nothing to dispute before the parcel is with the shop.
        assert_eq!(
            check(Action::Dispute, S::PartlyRefunded, false)
                .unwrap_err()
                .reason,
            "returns.drop_off_first"
        );
        // A full refund closes the case: nothing left to hand in.
        assert!(check(Action::DropOff, S::Refunded, false).is_err());
        assert!(needs_drop_off(S::PartlyRefunded, false));
        assert!(!needs_drop_off(S::PartlyRefunded, true));
        // The drop-off reminder still comes.
        let d = day(2027, 3, 31);
        assert_eq!(
            reminder_for(S::PartlyRefunded, Some(day(2027, 4, 1)), None, d),
            Some(ReturnsReminderKind::DropOffDue)
        );
        assert_eq!(
            actions(S::PartlyRefunded, false, true, Rights::ALL),
            vec![
                ReturnsAction::DropOff,
                ReturnsAction::Refund,
                ReturnsAction::Cancel,
                ReturnsAction::Print
            ]
        );
    }

    #[test]
    fn actions_follow_the_table() {
        assert_eq!(
            actions(S::Imported, false, false, Rights::ALL),
            vec![
                ReturnsAction::DropOff,
                ReturnsAction::Refund,
                ReturnsAction::Cancel
            ]
        );
        assert_eq!(
            actions(S::DroppedOff, true, true, Rights::ALL),
            vec![
                ReturnsAction::Refund,
                ReturnsAction::Dispute,
                ReturnsAction::Cancel,
                ReturnsAction::Print
            ]
        );
        assert_eq!(
            actions(S::Refunded, true, true, Rights::ALL),
            vec![ReturnsAction::Reopen]
        );
        assert_eq!(
            actions(S::Cancelled, false, true, Rights::ALL),
            vec![ReturnsAction::Reopen]
        );
    }

    #[test]
    fn actions_follow_what_the_person_may_do() {
        // A viewer, or someone without the permissions: nothing to offer.
        for status in [S::Imported, S::DroppedOff, S::Refunded, S::Cancelled] {
            assert!(actions(status, false, true, Rights::default()).is_empty());
        }
        // Allowed to print, not to change the case.
        let print = Rights {
            write: false,
            print: true,
        };
        assert_eq!(
            actions(S::Printed, false, true, print),
            vec![ReturnsAction::Print]
        );
        assert!(actions(S::Printed, false, false, print).is_empty());
        assert!(actions(S::Refunded, true, true, print).is_empty());
        // Allowed to change it, not to print.
        let write = Rights {
            write: true,
            print: false,
        };
        assert_eq!(
            actions(S::Printed, false, true, write),
            vec![
                ReturnsAction::DropOff,
                ReturnsAction::Refund,
                ReturnsAction::Cancel
            ]
        );
    }

    #[test]
    fn reopening_goes_back_to_where_the_case_was() {
        assert_eq!(reopen_to(S::Cancelled, 0, false, false), Ok(S::Imported));
        assert_eq!(reopen_to(S::Cancelled, 0, false, true), Ok(S::Printed));
        assert_eq!(reopen_to(S::Cancelled, 0, true, true), Ok(S::DroppedOff));
        assert_eq!(
            reopen_to(S::Cancelled, 10, true, true),
            Ok(S::PartlyRefunded)
        );
        assert_eq!(
            reopen_to(S::Refunded, 5000, true, true),
            Ok(S::PartlyRefunded)
        );
        assert_eq!(
            reopen_to(S::Refunded, 0, false, false),
            Ok(S::PartlyRefunded)
        );
        assert!(reopen_to(S::DroppedOff, 0, true, false).is_err());
    }

    #[test]
    fn reminders_come_the_day_before_and_weekly_when_overdue() {
        use ReturnsReminderKind as R;
        let d = day(2027, 3, 31);
        assert_eq!(
            reminder_for(S::Imported, Some(day(2027, 4, 1)), None, d),
            Some(R::DropOffDue)
        );
        assert_eq!(
            reminder_for(S::Printed, Some(day(2027, 4, 1)), None, d),
            Some(R::DropOffDue)
        );
        assert_eq!(
            reminder_for(S::Printed, Some(day(2027, 4, 2)), None, d),
            None
        );
        assert_eq!(reminder_for(S::Printed, Some(d), None, d), None);
        // Dropped off: no drop-off reminder any more.
        assert_eq!(
            reminder_for(S::DroppedOff, Some(day(2027, 4, 1)), None, d),
            None
        );
        assert_eq!(
            reminder_for(S::DroppedOff, None, Some(day(2027, 4, 1)), d),
            Some(R::RefundDue)
        );
        assert_eq!(
            reminder_for(S::PartlyRefunded, None, Some(day(2027, 4, 1)), d),
            Some(R::RefundDue)
        );
        // Due today: nothing yet.
        assert_eq!(reminder_for(S::DroppedOff, None, Some(d), d), None);
        // Overdue: the day after, then every 7 days, across the month end.
        let due = day(2027, 3, 27);
        let sent: Vec<NaiveDate> = (0..30)
            .filter_map(|i| {
                let today = add_days(due, i).unwrap();
                reminder_for(S::DroppedOff, None, Some(due), today).map(|_| today)
            })
            .collect();
        assert_eq!(
            sent,
            vec![
                day(2027, 3, 28),
                day(2027, 4, 4),
                day(2027, 4, 11),
                day(2027, 4, 18),
                day(2027, 4, 25)
            ]
        );
        // Closed and disputed cases get nothing.
        for status in [S::Refunded, S::Cancelled, S::Disputed] {
            assert_eq!(
                reminder_for(status, Some(day(2027, 4, 1)), Some(day(2027, 3, 30)), d),
                None
            );
        }
    }

    #[test]
    fn names_and_numbers_are_normalised() {
        assert_eq!(
            normalize_shop_name("  Décathlon   België "),
            "decathlon belgie"
        );
        assert_eq!(normalize_shop_name("ZALANDO"), "zalando");
        assert_eq!(normalize_shop_name("H&M"), "h&m");
        assert_eq!(
            normalize_tracking("3s abcd 1234 567").unwrap(),
            "3SABCD1234567"
        );
        assert!(normalize_tracking("12345").is_err());
        assert!(normalize_tracking("ABC-123456").is_err());
        assert_eq!(normalize_currency(" eur").unwrap(), "EUR");
        assert!(normalize_currency("EURO").is_err());
        assert!(valid_print_key("tap-1"));
        assert!(!valid_print_key(""));
        assert!(!valid_print_key("with space"));
        assert!(!valid_print_key(&"k".repeat(101)));
    }
}
