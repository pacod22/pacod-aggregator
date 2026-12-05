//! Schedules: five-field cron expressions read as standard cron reads them, in a time zone.
//!
//! Copied from pacod-gw (commit 50fe4b7, `crates/pacod-gw-core/src/model/pricejob.rs`), which read
//! them with the `cron` crate on chrono. jiff-cron is that crate's parser on jiff; the starts are
//! found here, by the clock on the wall as `cron` found them, so that the changes of daylight saving
//! time are treated as before (`daylight_saving` below).

use jiff::civil::{Date, DateTime};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp};
use jiff_cron::TimeUnitSpec;

/// The last year the `cron` crate looked in, and jiff-cron does.
const LAST_YEAR: i16 = 2100;

/// The days of the week as the `cron` crate names them, Sunday first.
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// A five-field cron expression (minute, hour, day of month, month, day of week) as standard
/// cron reads it, turned into what the `cron` crate reads. That crate wants a seconds field
/// first, numbers the days of the week from 1 (Sunday) to 7, and runs only on days that match
/// both day fields. Standard cron numbers them from 0 (Sunday) to 7 (Sunday again) and runs on
/// days that match either field. The day of the week is therefore passed on as names, and an
/// expression that restricts both day fields is refused rather than read differently.
pub fn parse_cron(expr: &str) -> Result<jiff_cron::Schedule, String> {
    use std::str::FromStr;
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let [minute, hour, day_of_month, month, day_of_week] = fields[..] else {
        return Err("schedule must have five fields: minute, hour, day of month, month, day of week".into());
    };
    let day_of_week = match weekdays(day_of_week).map_err(|e| format!("schedule: {e}"))? {
        None => "*".to_owned(),
        Some(_) if day_of_month != "*" => {
            return Err("schedule restricts both the day of the month and the day of the week, which standard cron \
                        reads as either of them: set one of the two to *"
                .into());
        }
        Some(days) => WEEKDAYS.iter().zip(days).filter(|(_, on)| *on).map(|(d, _)| *d).collect::<Vec<_>>().join(","),
    };
    jiff_cron::Schedule::from_str(&format!("0 {minute} {hour} {day_of_month} {month} {day_of_week}"))
        .map_err(|e| format!("schedule is not a cron expression: {e}"))
}

/// The days a standard cron day-of-week field names, Sunday first. `None` where it names every
/// day: such a field restricts nothing.
fn weekdays(field: &str) -> Result<Option<[bool; 7]>, String> {
    let number = |s: &str| -> Result<usize, String> {
        match s.parse::<usize>() {
            Ok(n) if n <= 7 => Ok(n),
            Ok(_) => Err(format!("{s} is not a day of the week (0 to 7, Sunday is 0 and 7)")),
            Err(_) => WEEKDAYS
                .iter()
                .position(|d| d.eq_ignore_ascii_case(s))
                .ok_or_else(|| format!("\"{s}\" is not a day of the week (0 to 7, or sun, mon, … sat)")),
        }
    };
    let mut days = [false; 7];
    for item in field.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step = step.parse::<usize>().ok().filter(|s| *s > 0);
                (range, step.ok_or_else(|| format!("\"{item}\" has no valid step"))?)
            }
            None => (item, 1),
        };
        let (from, to) = match range.split_once('-') {
            _ if range == "*" => (0, 6),
            Some((from, to)) => (number(from)?, number(to)?),
            // A single day with a step runs from that day to the end of the week.
            None if step > 1 => (number(range)?, 7),
            None => (number(range)?, number(range)?),
        };
        if from > to {
            return Err(format!("the range \"{range}\" goes backwards; write it as two ranges"));
        }
        for day in (from..=to).step_by(step) {
            days[day % 7] = true;
        }
    }
    Ok(days.iter().any(|on| !on).then_some(days))
}

/// Whether a run on `schedule`, read in `time_zone`, is due at `now`, given when the job last
/// started. A job that never ran is due; a schedule or time zone that cannot be read never is.
pub fn due_by(schedule: &str, time_zone: &str, last_started: Option<Timestamp>, now: Timestamp) -> bool {
    let Some(last) = last_started else { return true };
    next_after(schedule, time_zone, last).is_some_and(|next| next <= now)
}

/// The time zone an IANA name names, spelt as the database spells it. jiff's lookup ignores case,
/// chrono-tz's did not, and a name the settings accepted is one every reader of them knows.
pub fn time_zone(name: &str) -> Option<TimeZone> {
    TimeZone::get(name).ok().filter(|tz| tz.iana_name() == Some(name))
}

/// The first start of `schedule`, read in `time_zone`, after `from`.
///
/// As the `cron` crate did: the starts are the times on the wall clock from the whole second after
/// `from` on. A time the clock skips when daylight saving time begins is no start; a time it shows
/// twice when it ends starts once, at its first pass. From inside the second pass, the first is
/// what is found, which is earlier than `from`.
pub fn next_after(schedule: &str, time_zone: &str, from: Timestamp) -> Option<Timestamp> {
    let tz = self::time_zone(time_zone)?;
    let schedule = parse_cron(schedule).ok()?;
    let start = tz.to_datetime(from.checked_add(SignedDuration::from_secs(1)).ok()?);
    let start = start.with().subsec_nanosecond(0).build().ok()?;
    let mut day = start.date();
    while day.year() <= LAST_YEAR {
        if runs_on(&schedule, day) {
            for hour in schedule.hours().iter() {
                for minute in schedule.minutes().iter() {
                    for second in schedule.seconds().iter() {
                        let wall: DateTime = day.at(hour as i8, minute as i8, second as i8, 0);
                        if wall < start {
                            continue;
                        }
                        let at = tz.to_ambiguous_timestamp(wall);
                        match at.offset() {
                            AmbiguousOffset::Unambiguous { .. } => return at.unambiguous().ok(),
                            AmbiguousOffset::Gap { .. } => continue,
                            AmbiguousOffset::Fold { .. } => return at.earlier().ok(),
                        }
                    }
                }
            }
        }
        day = day.tomorrow().ok()?;
    }
    None
}

/// Whether `schedule` has starts on `day`: its year, month, day of the month and day of the week.
fn runs_on(schedule: &jiff_cron::Schedule, day: Date) -> bool {
    schedule.years().includes(day.year() as u32)
        && schedule.months().includes(day.month() as u32)
        && schedule.days_of_month().includes(day.day() as u32)
        && schedule.days_of_week().includes(day.weekday().to_sunday_one_offset() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn days_of(schedule: &str) -> Vec<String> {
        let mut from = at("2026-11-07T12:00:00Z");
        let mut days = Vec::new();
        while let Some(next) = next_after(schedule, "UTC", from).filter(|t| t.to_zoned(TimeZone::UTC).day() <= 14) {
            days.push(next.strftime("%a").to_string());
            from = next;
        }
        days
    }

    #[test]
    fn days_of_the_week_are_numbered_as_standard_cron_numbers_them() {
        assert_eq!(days_of("0 3 * * 1-5"), ["Mon", "Tue", "Wed", "Thu", "Fri"]);
        assert_eq!(days_of("0 3 * * mon-fri"), ["Mon", "Tue", "Wed", "Thu", "Fri"]);
        for sunday in ["0", "7", "sun", "SUN"] {
            assert_eq!(days_of(&format!("0 3 * * {sunday}")), ["Sun"], "{sunday}");
        }
        assert_eq!(days_of("0 3 * * 5-7"), ["Sun", "Fri", "Sat"]);
        assert_eq!(days_of("0 3 * * */2"), ["Sun", "Tue", "Thu", "Sat"]);
        assert_eq!(days_of("0 3 * * 1,3"), ["Mon", "Wed"]);
        assert_eq!(days_of("0 3 * * 1/2"), ["Sun", "Mon", "Wed", "Fri"]);
        assert_eq!(days_of("0 3 * * *").len(), 7);
        // A week from Monday 9 November: the weekly default runs on that Monday.
        let saturday = at("2026-11-07T12:00:00Z");
        assert_eq!(next_after("41 4 * * 1", "UTC", saturday), Some(at("2026-11-09T04:41:00Z")));
    }

    #[test]
    fn a_schedule_restricts_one_of_the_day_fields() {
        assert!(parse_cron("0 3 1 * 1").is_err(), "standard cron reads this as the 1st or a Monday");
        assert!(parse_cron("0 3 1 * *").is_ok());
        // Every day of the week restricts nothing.
        assert!(parse_cron("0 3 1 * 0-6").is_ok());
        for bad in ["0 3 * * 8", "0 3 * * fri-mon", "0 3 * * 1/0", "0 3 * * someday", "0 3 * * 1,,2"] {
            assert!(parse_cron(bad).is_err(), "{bad}");
        }
    }
}

/// What the schedules did when they were read with chrono and the `cron` crate, pinned before the
/// move to jiff: around the changes of daylight saving time in Europe/Berlin (29 March and 25 October
/// 2026) and at the ends of months. A start in the hour that is skipped is left out; in the hour
/// that repeats, only its first pass counts.
#[cfg(test)]
mod daylight_saving {
    use super::*;

    const BERLIN: &str = "Europe/Berlin";

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    /// The next `n` starts after `from`, each found from the one before.
    fn starts(schedule: &str, from: &str, n: usize) -> Vec<Timestamp> {
        let mut from = at(from);
        let mut out = Vec::new();
        while out.len() < n {
            let Some(next) = next_after(schedule, BERLIN, from) else { break };
            out.push(next);
            from = next;
        }
        out
    }

    fn all(list: &[&str]) -> Vec<Timestamp> {
        list.iter().map(|s| at(s)).collect()
    }

    #[test]
    fn a_start_in_the_skipped_hour_is_left_out() {
        // 02:30 does not exist on 29 March: the next start is on the 30th.
        assert_eq!(
            starts("30 2 * * *", "2026-03-28T12:00:00Z", 3),
            all(&["2026-03-30T00:30:00Z", "2026-03-31T00:30:00Z", "2026-04-01T00:30:00Z"])
        );
        assert_eq!(
            starts("0 2 * * *", "2026-03-28T12:00:00Z", 2),
            all(&["2026-03-30T00:00:00Z", "2026-03-31T00:00:00Z"])
        );
        // Every quarter of an hour runs on from 01:45 CET to 03:00 CEST.
        assert_eq!(
            starts("*/15 * * * *", "2026-03-29T00:30:00Z", 6),
            all(&[
                "2026-03-29T00:45:00Z",
                "2026-03-29T01:00:00Z",
                "2026-03-29T01:15:00Z",
                "2026-03-29T01:30:00Z",
                "2026-03-29T01:45:00Z",
                "2026-03-29T02:00:00Z",
            ])
        );
        // The minute before the change, from just under a minute before it.
        assert_eq!(
            starts("59 1 * * *", "2026-03-29T00:58:59.999Z", 2),
            all(&["2026-03-29T00:59:00Z", "2026-03-29T23:59:00Z"])
        );
    }

    #[test]
    fn the_repeated_hour_runs_once() {
        // 02:30 happens twice on 25 October; the first (CEST) is the start, and there is no second.
        assert_eq!(
            starts("30 2 * * *", "2026-10-24T12:00:00Z", 3),
            all(&["2026-10-25T00:30:00Z", "2026-10-26T01:30:00Z", "2026-10-27T01:30:00Z"])
        );
        assert_eq!(
            starts("30 2 * * *", "2026-10-25T00:30:05Z", 2),
            all(&["2026-10-26T01:30:00Z", "2026-10-27T01:30:00Z"])
        );
        // Every quarter of an hour skips the second pass of 02:00 to 03:00.
        assert_eq!(
            starts("*/15 * * * *", "2026-10-24T23:45:00Z", 8),
            all(&[
                "2026-10-25T00:00:00Z",
                "2026-10-25T00:15:00Z",
                "2026-10-25T00:30:00Z",
                "2026-10-25T00:45:00Z",
                "2026-10-25T02:00:00Z",
                "2026-10-25T02:15:00Z",
                "2026-10-25T02:30:00Z",
                "2026-10-25T02:45:00Z",
            ])
        );
        // From inside the second pass (02:10 CET) the next start is the first pass's 02:30 CEST,
        // which is earlier than `from`: a start is looked for by the clock on the wall.
        assert_eq!(
            starts("30 2 * * *", "2026-10-25T01:10:00Z", 2),
            all(&["2026-10-25T00:30:00Z", "2026-10-26T01:30:00Z"])
        );
    }

    #[test]
    fn months_end_on_their_own_days() {
        assert_eq!(
            starts("0 3 31 * *", "2026-04-01T00:00:00Z", 3),
            all(&["2026-05-31T01:00:00Z", "2026-07-31T01:00:00Z", "2026-08-31T01:00:00Z"])
        );
        assert_eq!(
            starts("0 0 1 * *", "2026-03-31T12:00:00Z", 2),
            all(&["2026-03-31T22:00:00Z", "2026-04-30T22:00:00Z"])
        );
        assert_eq!(
            starts("0 0 1 * *", "2026-03-31T22:00:00Z", 2),
            all(&["2026-04-30T22:00:00Z", "2026-05-31T22:00:00Z"])
        );
        assert_eq!(
            starts("0 0 29 2 *", "2026-01-01T00:00:00Z", 2),
            all(&["2028-02-28T23:00:00Z", "2032-02-28T23:00:00Z"])
        );
        assert_eq!(starts("0 0 30 2 *", "2026-01-01T00:00:00Z", 1), all(&[]));
    }

    #[test]
    fn a_run_is_due_at_its_start_after_a_change() {
        let after_fall = Some(at("2026-10-25T00:30:00Z"));
        for (now, due) in [
            ("2026-10-25T01:29:00Z", false),
            ("2026-10-25T01:30:00Z", false),
            ("2026-10-26T01:29:59Z", false),
            ("2026-10-26T01:30:00Z", true),
        ] {
            assert_eq!(due_by("30 2 * * *", BERLIN, after_fall, at(now)), due, "{now}");
        }
        let before_spring = Some(at("2026-03-28T01:30:00Z"));
        for (now, due) in [
            ("2026-03-29T00:30:00Z", false),
            ("2026-03-29T01:30:00Z", false),
            ("2026-03-30T00:29:59Z", false),
            ("2026-03-30T00:30:00Z", true),
        ] {
            assert_eq!(due_by("30 2 * * *", BERLIN, before_spring, at(now)), due, "{now}");
        }
        assert!(!due_by("30 2 * * *", "europe/berlin", after_fall, at("2026-12-01T00:00:00Z")));
    }
}
