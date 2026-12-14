//! Times as the household reads them: Europe/Brussels, relative where that
//! helps ("2 minutes ago", "today 03:15", "tomorrow 09:00").

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Europe::Brussels;
use chrono_tz::Tz;

use super::strings::Strings;

/// The console's time zone.
pub const ZONE: Tz = Brussels;

/// `at` on the household's clock.
pub fn local(at: DateTime<Utc>) -> DateTime<Tz> {
    at.with_timezone(&ZONE)
}

/// "14:32".
pub fn clock(at: DateTime<Utc>) -> String {
    local(at).format("%H:%M").to_string()
}

/// Up to this many seconds ago is "just now". The print computer counts as
/// connected for 30 seconds after it was last heard from
/// (`printing::ONLINE_WINDOW_SECONDS`), so "just now" never stands next to
/// "not connected".
const JUST_NOW_SECONDS: i64 = 20;

/// A moment in the past, as recently as it helps: "just now",
/// "40 seconds ago", "5 minutes ago", then like [`moment`] ("today 03:15").
pub fn ago(t: &Strings, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - at).num_seconds();
    if seconds < -60 {
        return moment(t, at, now);
    }
    if seconds <= JUST_NOW_SECONDS {
        return t.just_now.to_owned();
    }
    if seconds < 60 {
        return (t.seconds_ago)(seconds);
    }
    if seconds < 60 * 60 {
        return (t.minutes_ago)(seconds / 60);
    }
    moment(t, at, now)
}

/// A day and time: "today 14:32", "yesterday 21:40", "tomorrow 09:00",
/// "Monday 14:00" (within a week), "12 Dec 14:00" (this year),
/// "12 Dec 2025".
pub fn moment(t: &Strings, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let at_local = local(at);
    let days = (at_local.date_naive() - local(now).date_naive()).num_days();
    let time = at_local.format("%H:%M");
    match days {
        0 => format!("{} {time}", t.today),
        -1 => format!("{} {time}", t.yesterday),
        1 => format!("{} {time}", t.tomorrow),
        -6..=-2 => format!("{} {time}", weekday(t, at_local.date_naive())),
        _ if at_local.year() == local(now).year() => {
            format!("{} {time}", day_month(t, at_local.date_naive()))
        }
        _ => format!(
            "{} {}",
            day_month(t, at_local.date_naive()),
            at_local.year()
        ),
    }
}

/// When something stops working: "14:32" today, else like [`moment`].
pub fn until(t: &Strings, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if local(at).date_naive() == local(now).date_naive() {
        clock(at)
    } else {
        moment(t, at, now)
    }
}

/// A date without a time: "today", "12 Dec", "12 Dec 2027".
pub fn date(t: &Strings, at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let day = local(at).date_naive();
    let today = local(now).date_naive();
    match (day - today).num_days() {
        0 => t.today.to_owned(),
        1 => t.tomorrow.to_owned(),
        -1 => t.yesterday.to_owned(),
        _ if day.year() == today.year() => day_month(t, day),
        _ => format!("{} {}", day_month(t, day), day.year()),
    }
}

/// A calendar day (a `date` column, already a Brussels day): "today",
/// "tomorrow", "yesterday", "12 Dec", "12 Dec 2027".
pub fn day(t: &Strings, day: NaiveDate, today: NaiveDate) -> String {
    match (day - today).num_days() {
        0 => t.today.to_owned(),
        1 => t.tomorrow.to_owned(),
        -1 => t.yesterday.to_owned(),
        _ if day.year() == today.year() => day_month(t, day),
        _ => format!("{} {}", day_month(t, day), day.year()),
    }
}

/// A calendar day in full, for a tooltip: "Monday 28 December 2026".
pub fn full_day(t: &Strings, day: NaiveDate) -> String {
    format!(
        "{} {} {} {}",
        weekday(t, day),
        day.day(),
        t.months_long[month_index(day)],
        day.year()
    )
}

/// Today on the household's clock.
pub fn today(now: DateTime<Utc>) -> NaiveDate {
    local(now).date_naive()
}

/// The full moment, for a tooltip: "Tuesday 13 December 2026, 14:32".
pub fn full(t: &Strings, at: DateTime<Utc>) -> String {
    let at = local(at);
    let day = at.date_naive();
    format!(
        "{} {} {} {}, {}",
        weekday(t, day),
        day.day(),
        t.months_long[month_index(day)],
        day.year(),
        at.format("%H:%M")
    )
}

/// `YYYY-MM-DD` of `at` on the household's clock (a date input's value).
pub fn input_date(at: DateTime<Utc>) -> String {
    local(at).format("%Y-%m-%d").to_string()
}

/// The end of a day picked in a date input (23:59 Brussels), as UTC.
/// `None` for anything but `YYYY-MM-DD`.
pub fn end_of_day(raw: &str) -> Option<DateTime<Utc>> {
    let day = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    let at = day.and_time(NaiveTime::from_hms_opt(23, 59, 0)?);
    ZONE.from_local_datetime(&at)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

/// The start of the household's day `days` ago (0: today), as UTC.
pub fn start_of_day(now: DateTime<Utc>, days: i64) -> Option<DateTime<Utc>> {
    let day = local(now).date_naive() - chrono::Duration::days(days);
    ZONE.from_local_datetime(&day.and_time(NaiveTime::MIN))
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

fn weekday(t: &Strings, day: NaiveDate) -> &'static str {
    let index = usize::try_from(day.weekday().num_days_from_monday()).unwrap_or(0);
    t.weekdays.get(index).copied().unwrap_or_default()
}

fn month_index(day: NaiveDate) -> usize {
    usize::try_from(day.month0()).unwrap_or(0).min(11)
}

fn day_month(t: &Strings, day: NaiveDate) -> String {
    format!("{} {}", day.day(), t.months[month_index(day)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::strings::EN;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn relative_and_local() {
        let now = at("2026-12-13T13:00:00Z"); // 14:00 in Brussels
        assert_eq!(ago(&EN, at("2026-12-13T12:59:45Z"), now), "just now");
        assert_eq!(ago(&EN, at("2026-12-13T12:59:20Z"), now), "40 seconds ago");
        assert_eq!(ago(&EN, at("2026-12-13T12:58:00Z"), now), "2 minutes ago");
        assert_eq!(ago(&EN, at("2026-12-13T02:15:00Z"), now), "today 03:15");
        assert_eq!(ago(&EN, at("2026-12-12T20:40:00Z"), now), "yesterday 21:40");
        assert_eq!(ago(&EN, at("2026-12-09T13:00:00Z"), now), "Wednesday 14:00");
        assert_eq!(ago(&EN, at("2026-03-01T09:00:00Z"), now), "1 Mar 10:00");
        assert_eq!(ago(&EN, at("2025-03-01T09:00:00Z"), now), "1 Mar 2025");
        assert_eq!(until(&EN, at("2026-12-13T13:32:00Z"), now), "14:32");
        assert_eq!(
            until(&EN, at("2026-12-14T08:00:00Z"), now),
            "tomorrow 09:00"
        );
        assert_eq!(
            full(&EN, at("2026-12-13T13:32:00Z")),
            "Sunday 13 December 2026, 14:32"
        );
    }

    #[test]
    fn days_read_as_words() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(day(&EN, today, today), "today");
        assert_eq!(day(&EN, d(2026, 12, 15), today), "tomorrow");
        assert_eq!(day(&EN, d(2026, 12, 13), today), "yesterday");
        assert_eq!(day(&EN, d(2026, 12, 28), today), "28 Dec");
        assert_eq!(day(&EN, d(2027, 1, 2), today), "2 Jan 2027");
        assert_eq!(full_day(&EN, d(2026, 12, 28)), "Monday 28 December 2026");
        assert_eq!(super::today(at("2026-12-13T23:30:00Z")), today);
    }

    #[test]
    fn just_now_is_shorter_than_the_printer_window() {
        assert!(JUST_NOW_SECONDS < i64::from(thuis_kernel::printing::ONLINE_WINDOW_SECONDS));
    }

    #[test]
    fn summer_time_and_day_ends() {
        let summer = at("2026-07-01T10:00:00Z");
        assert_eq!(clock(summer), "12:00");
        assert_eq!(end_of_day("2026-07-01"), Some(at("2026-07-01T21:59:00Z")));
        assert_eq!(end_of_day("2026-12-31"), Some(at("2026-12-31T22:59:00Z")));
        assert_eq!(end_of_day("31/12/2026"), None);
        assert_eq!(input_date(at("2026-12-31T22:59:00Z")), "2026-12-31");
        assert_eq!(
            start_of_day(at("2026-12-13T13:00:00Z"), 0),
            Some(at("2026-12-12T23:00:00Z"))
        );
    }
}
