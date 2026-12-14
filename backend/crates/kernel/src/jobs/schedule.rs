//! Cron schedules in Europe/Brussels.
//!
//! Five fields, `minute hour day-of-month month day-of-week`, with `*`,
//! numbers, ranges (`1-5`), steps (`*/15`, `10-50/10`), lists (`1,15`),
//! month names (`jan`) and day names (`mon`; 0 and 7 are Sunday), plus
//! `@hourly`, `@daily`/`@midnight`, `@weekly`, `@monthly`,
//! `@yearly`/`@annually`. As in classic cron, when both day fields are
//! restricted a day matches if either does.
//!
//! Times are wall-clock times in Brussels, and each runs once per day:
//!
//! * `0 9 * * *` runs at 09:00 local time every day, which is 08:00 UTC in
//!   winter and 07:00 UTC in summer, including on the days the clocks change.
//! * A time that does not exist (02:30 on the last Sunday of March, when
//!   clocks jump from 02:00 to 03:00) runs at the moment the gap ends
//!   (03:00 local), once.
//! * A time that exists twice (02:30 on the last Sunday of October, when
//!   clocks go back from 03:00 to 02:00) runs at its first occurrence only.

use std::str::FromStr;

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

/// The household's time zone.
pub const BRUSSELS: Tz = chrono_tz::Europe::Brussels;

/// A schedule that does not parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CronError(String);

/// A parsed cron schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl FromStr for Cron {
    type Err = CronError;

    fn from_str(text: &str) -> Result<Self, CronError> {
        let expanded = match text.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(CronError(format!(
                "expected 5 fields (minute hour day month weekday), got {}",
                fields.len()
            )));
        };
        let weekdays = field(weekday, 0, 7, &WEEKDAYS, 0)?;
        // 7 is Sunday too.
        let weekdays = (weekdays | (weekdays >> 7)) & 0x7f;
        Ok(Self {
            minutes: field(minute, 0, 59, &[], 0)?,
            hours: u32::try_from(field(hour, 0, 23, &[], 0)?).map_err(|_| bug())?,
            days: u32::try_from(field(day, 1, 31, &[], 0)?).map_err(|_| bug())?,
            months: u16::try_from(field(month, 1, 12, &MONTHS, 1)?).map_err(|_| bug())?,
            weekdays: u8::try_from(weekdays).map_err(|_| bug())?,
            any_day: day.starts_with('*'),
            any_weekday: weekday.starts_with('*'),
        })
    }
}

fn bug() -> CronError {
    CronError("value out of range".into())
}

/// Parses one field into a bit set (bit n = value n).
fn field(
    text: &str,
    min: u32,
    max: u32,
    names: &[&str],
    first_name: u32,
) -> Result<u64, CronError> {
    let value = |s: &str| -> Result<u32, CronError> {
        let lower = s.to_ascii_lowercase();
        if let Some(i) = names.iter().position(|n| *n == lower) {
            return Ok(u32::try_from(i).map_err(|_| bug())? + first_name);
        }
        let n: u32 = s
            .parse()
            .map_err(|_| CronError(format!("{s:?} is not a number or a name")))?;
        if n < min || n > max {
            return Err(CronError(format!("{n} is outside {min}-{max}")));
        }
        Ok(n)
    };
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| CronError(format!("step {step:?} is not a number")))?;
                if step == 0 {
                    return Err(CronError("a step of 0".into()));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (value(a)?, value(b)?);
            if a > b {
                return Err(CronError(format!("range {range:?} runs backwards")));
            }
            (a, b)
        } else {
            let a = value(range)?;
            // `5/15` means from 5 to the end, every 15.
            (a, if part.contains('/') { max } else { a })
        };
        let mut n = from;
        while n <= to {
            bits |= 1 << n;
            n += step;
        }
    }
    if bits == 0 {
        return Err(CronError(format!("{text:?} matches nothing")));
    }
    Ok(bits)
}

impl Cron {
    fn day_matches(&self, date: NaiveDate) -> bool {
        if self.months & (1 << date.month()) == 0 {
            return false;
        }
        let day = self.days & (1 << date.day()) != 0;
        let weekday = self.weekdays & (1 << date.weekday().num_days_from_sunday()) != 0;
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => weekday,
            (false, true) => day,
            (false, false) => day || weekday,
        }
    }

    /// The first occurrence strictly after `after`, in `tz` wall-clock time
    /// (see the module docs for days when clocks change). `None` when it never
    /// occurs (`0 0 30 2 *`).
    pub fn next_after(&self, after: DateTime<Utc>, tz: Tz) -> Option<DateTime<Utc>> {
        let start = after.with_timezone(&tz).date_naive();
        // Eight years covers every day-of-month/weekday/leap-day combination.
        for offset in 0..(366 * 8) {
            let date = start + Duration::days(offset);
            if !self.day_matches(date) {
                continue;
            }
            for hour in 0..24u32 {
                if self.hours & (1 << hour) == 0 {
                    continue;
                }
                for minute in 0..60u32 {
                    if self.minutes & (1 << minute) == 0 {
                        continue;
                    }
                    let Some(local) = date.and_hms_opt(hour, minute, 0) else {
                        continue;
                    };
                    if let Some(at) = resolve(local, tz)
                        && at > after
                    {
                        return Some(at);
                    }
                }
            }
        }
        None
    }

    /// Whether `at` is an occurrence.
    pub fn is_occurrence(&self, at: DateTime<Utc>, tz: Tz) -> bool {
        self.next_after(at - Duration::seconds(1), tz) == Some(at)
    }
}

/// A wall-clock time as an instant: the earlier one when it exists twice,
/// the end of the gap when it does not exist.
fn resolve(local: NaiveDateTime, tz: Tz) -> Option<DateTime<Utc>> {
    match tz.from_local_datetime(&local) {
        LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
        LocalResult::Ambiguous(earlier, _) => Some(earlier.with_timezone(&Utc)),
        LocalResult::None => {
            // Inside a gap: the first valid minute after it is where it ends.
            (1..=180).find_map(
                |m| match tz.from_local_datetime(&(local + Duration::minutes(m))) {
                    LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
                    LocalResult::Ambiguous(earlier, _) => Some(earlier.with_timezone(&Utc)),
                    LocalResult::None => None,
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap()
    }

    fn cron(text: &str) -> Cron {
        text.parse().unwrap()
    }

    /// Every occurrence in [from, to).
    fn between(c: &Cron, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<DateTime<Utc>> {
        let mut out = Vec::new();
        let mut at = from - Duration::seconds(1);
        while let Some(next) = c.next_after(at, BRUSSELS) {
            if next >= to {
                break;
            }
            out.push(next);
            at = next;
        }
        out
    }

    #[test]
    fn nine_am_brussels_runs_once_on_each_day_including_dst_days() {
        let nine = cron("0 9 * * *");
        // Last Sunday of March 2026 (29th): clocks go 02:00 -> 03:00.
        assert_eq!(
            between(&nine, utc(2026, 3, 28, 0, 0), utc(2026, 3, 31, 0, 0)),
            vec![
                utc(2026, 3, 28, 8, 0), // CET, UTC+1
                utc(2026, 3, 29, 7, 0), // CEST, UTC+2
                utc(2026, 3, 30, 7, 0),
            ]
        );
        // Last Sunday of October 2026 (25th): clocks go 03:00 -> 02:00.
        assert_eq!(
            between(&nine, utc(2026, 10, 24, 0, 0), utc(2026, 10, 27, 0, 0)),
            vec![
                utc(2026, 10, 24, 7, 0), // CEST
                utc(2026, 10, 25, 8, 0), // CET
                utc(2026, 10, 26, 8, 0),
            ]
        );
    }

    #[test]
    fn a_time_in_the_spring_gap_runs_once_when_the_gap_ends() {
        let half_two = cron("30 2 * * *");
        assert_eq!(
            between(&half_two, utc(2026, 3, 28, 0, 0), utc(2026, 3, 31, 0, 0)),
            vec![
                utc(2026, 3, 28, 1, 30), // 02:30 CET
                utc(2026, 3, 29, 1, 0),  // 02:30 does not exist: 03:00 CEST
                utc(2026, 3, 30, 0, 30), // 02:30 CEST
            ]
        );
        // Several times inside the gap still give one run.
        let quarterly = cron("*/15 2 29 3 *");
        assert_eq!(
            between(&quarterly, utc(2026, 3, 29, 0, 0), utc(2026, 3, 30, 0, 0)),
            vec![utc(2026, 3, 29, 1, 0)]
        );
    }

    #[test]
    fn a_time_that_exists_twice_in_autumn_runs_at_the_first() {
        let half_two = cron("30 2 * * *");
        assert_eq!(
            between(&half_two, utc(2026, 10, 24, 0, 0), utc(2026, 10, 27, 0, 0)),
            vec![
                utc(2026, 10, 24, 0, 30), // 02:30 CEST
                utc(2026, 10, 25, 0, 30), // the first 02:30 (CEST), not the second (01:30 UTC)
                utc(2026, 10, 26, 1, 30), // 02:30 CET
            ]
        );
        // Hourly: 24 runs on the 25-hour day, one per wall-clock hour.
        let hourly = cron("@hourly");
        let day = between(&hourly, utc(2026, 10, 24, 22, 0), utc(2026, 10, 25, 23, 0));
        assert_eq!(day.len(), 24);
        // And 23 on the 23-hour day in March.
        let day = between(&hourly, utc(2026, 3, 28, 23, 0), utc(2026, 3, 29, 22, 0));
        assert_eq!(day.len(), 23);
    }

    #[test]
    fn fields_parse_like_cron() {
        let c = cron("*/15 9-17 * * mon-fri");
        // Saturday 2026-12-12 10:00 Brussels -> Monday 09:00 (08:00 UTC).
        assert_eq!(
            c.next_after(utc(2026, 12, 12, 9, 0), BRUSSELS),
            Some(utc(2026, 12, 14, 8, 0))
        );
        assert_eq!(
            c.next_after(utc(2026, 12, 14, 8, 0), BRUSSELS),
            Some(utc(2026, 12, 14, 8, 15))
        );
        // Sunday as 0 and as 7.
        assert_eq!(cron("0 0 * * 0"), cron("0 0 * * 7"));
        assert_eq!(cron("0 0 * * sun"), cron("@weekly"));
        // Either day field matches when both are restricted.
        let both = cron("0 12 1 * mon");
        assert_eq!(
            both.next_after(utc(2026, 12, 13, 12, 0), BRUSSELS),
            Some(utc(2026, 12, 14, 11, 0)) // Monday the 14th
        );
        assert_eq!(
            both.next_after(utc(2026, 12, 28, 12, 0), BRUSSELS),
            Some(utc(2027, 1, 1, 11, 0)) // the 1st, a Friday
        );
        // Leap days.
        assert_eq!(
            cron("0 0 29 feb *").next_after(utc(2026, 12, 13, 0, 0), BRUSSELS),
            Some(utc(2028, 2, 28, 23, 0))
        );
        assert_eq!(
            cron("0 0 30 2 *").next_after(utc(2026, 1, 1, 0, 0), BRUSSELS),
            None
        );
        assert_eq!(
            cron("5/20 * * * *").minutes,
            (1 << 5) | (1 << 25) | (1 << 45)
        );
        assert!(cron("0 9 * * *").is_occurrence(utc(2026, 12, 13, 8, 0), BRUSSELS));
        assert!(!cron("0 9 * * *").is_occurrence(utc(2026, 12, 13, 9, 0), BRUSSELS));

        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5-1 * * * *",
            "x * * * *",
            "@sometimes",
        ] {
            assert!(bad.parse::<Cron>().is_err(), "{bad:?} should not parse");
        }
    }
}
