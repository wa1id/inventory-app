//! The rules of a return without the database: "today" in Brussels, the
//! name a return goes by, what the person asking may do with it, and which
//! `Idempotency-Key`s a print accepts. Pure functions; the handlers and the
//! console use them, and the tests below pin them down.

use chrono::{DateTime, NaiveDate, Utc};
use thuis_kernel::jobs::BRUSSELS;

use crate::model::ReturnsAction;

/// A print within this many minutes asks before printing again.
pub const REPRINT_CONFIRM_MINUTES: i64 = 10;

/// The Europe/Brussels calendar day of `now`: the day a refund is marked as
/// received.
pub fn today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&BRUSSELS).date_naive()
}

/// The name of a return in the lists, on its page and as the default name
/// of a saved position: the first line of the note that is not blank,
/// trimmed, else the name the import gave (`title`).
pub fn display_name<'a>(title: &'a str, notes: Option<&'a str>) -> &'a str {
    notes
        .and_then(|notes| notes.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or(title)
}

/// What the person asking may change in a case's space, as the server
/// checks it (`authz::require`): the permission, and an editor or owner
/// role there (the admin always).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rights {
    /// `returns.write` and the role: the note, the refund amount and mark,
    /// labels, frames, saved positions, delete and restore.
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
/// `edit` with `rights.write`; `print` with `rights.print` when the case has
/// a label. A viewer, or someone without the permissions, gets an empty
/// list.
pub fn actions(rights: Rights, has_label: bool) -> Vec<ReturnsAction> {
    let mut actions = Vec::new();
    if rights.write {
        actions.push(ReturnsAction::Edit);
    }
    if rights.print && has_label {
        actions.push(ReturnsAction::Print);
    }
    actions
}

/// An `Idempotency-Key` returns accepts: 1-100 visible ASCII characters.
pub fn valid_print_key(key: &str) -> bool {
    (1..=100).contains(&key.len()) && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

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
    fn a_return_is_named_by_the_first_line_of_its_note() {
        assert_eq!(display_name("Zalando", None), "Zalando");
        assert_eq!(display_name("Zalando", Some("")), "Zalando");
        assert_eq!(display_name("Zalando", Some(" \n\t\n ")), "Zalando");
        assert_eq!(
            display_name("Zalando", Some("Winter coat, size M\nThe blue one")),
            "Winter coat, size M"
        );
        assert_eq!(
            display_name("Zalando", Some("\n   \n  Blue lamp  \nkept box")),
            "Blue lamp"
        );
        assert_eq!(display_name("Zalando", Some("Lamp\r\nbox")), "Lamp");
    }

    #[test]
    fn actions_follow_what_the_person_may_do() {
        assert_eq!(
            actions(Rights::ALL, true),
            vec![ReturnsAction::Edit, ReturnsAction::Print]
        );
        // Nothing to print without a label.
        assert_eq!(actions(Rights::ALL, false), vec![ReturnsAction::Edit]);
        // A viewer, or someone without the permissions: nothing to offer.
        assert!(actions(Rights::default(), true).is_empty());
        // Allowed to print, not to change the case.
        let print = Rights {
            write: false,
            print: true,
        };
        assert_eq!(actions(print, true), vec![ReturnsAction::Print]);
        assert!(actions(print, false).is_empty());
        // Allowed to change it, not to print.
        let write = Rights {
            write: true,
            print: false,
        };
        assert_eq!(actions(write, true), vec![ReturnsAction::Edit]);
    }

    #[test]
    fn print_keys_are_short_visible_ascii() {
        assert!(valid_print_key("tap-1"));
        assert!(!valid_print_key(""));
        assert!(!valid_print_key("with space"));
        assert!(!valid_print_key(&"k".repeat(101)));
    }
}
