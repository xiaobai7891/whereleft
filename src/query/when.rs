//! What `today`, `last2weeks` or `2024-05` mean.

use super::parse::Span;
use crate::listing::{LocalTime, day_number};

const DAY: i64 = 86_400;

/// What the time is, and what times look like here. All numbers are seconds since 2000.
#[derive(Clone, Copy)]
pub struct Clock {
    /// Local time.
    pub now: i64,
    /// `28/12/2026` rather than `12/28/2026`.
    pub is_day_first: bool,
    /// The moment at which it is this local time; 0 for those before 2000.
    pub utc: fn(i64) -> u64,
}

/// From the first to the last second of it. The text is in lower case.
pub fn when(text: &str, clock: Clock) -> Option<Span> {
    let (from, to) = named(text, clock.now).or_else(|| written(text, clock.is_day_first))?;
    Some(Span { from: (clock.utc)(from), to: (clock.utc)(to).saturating_sub(1) })
}

/// Since 2000.
fn day(year: i64, month: i64, day: i64) -> i64 {
    let number = |year, month, day| {
        day_number(LocalTime { year: year as u16, month: month as u16, day: day as u16, hour: 0, minute: 0 })
    };
    i64::from(number(year, month, day) - number(2000, 1, 1))
}

/// The first second of a month. Months go on after the last one of a year.
fn month(year: i64, month: i64) -> Option<i64> {
    let (year, month) = (year + (month - 1).div_euclid(12), (month - 1).rem_euclid(12) + 1);
    (1601..=9999).contains(&year).then(|| day(year, month, 1) * DAY)
}

/// Year, month and day of this day since 2000.
fn date(days: i64) -> (i64, i64, i64) {
    // 400 years always have the same length. They begin with March, so that a leap day is the last one
    const ERA: i64 = 146_097;
    let days = days + 730_425;
    let (era, rest) = (days.div_euclid(ERA), days.rem_euclid(ERA));
    let year = (rest - rest / 1_460 + rest / 36_524 - rest / 146_096) / 365;
    let rest = rest - (365 * year + year / 4 - year / 100);
    let month = (5 * rest + 2) / 153;
    let day = rest - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (era * 400 + year + i64::from(month <= 2), month, day)
}

/// `count` months later, at the same time. A shorter month may end before that.
fn months_later(now: i64, count: i64) -> Option<i64> {
    let (year, this, day) = date(now.div_euclid(DAY));
    let (first, next) = (month(year, this + count)?, month(year, this + count + 1)?);
    Some((first + (day - 1) * DAY).min(next - DAY) + now.rem_euclid(DAY))
}

fn named(text: &str, now: i64) -> Option<(i64, i64)> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    const WEEK: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    let is_name = |name: &&str| *name == text || name[..3] == *text;
    let today = now.div_euclid(DAY);
    let (year, this_month, _) = date(today);
    // 2000 began with a Saturday
    let monday = today - (today + 5).rem_euclid(7);
    let days = |first: i64, count: i64| Some((first * DAY, (first + count) * DAY));
    match text {
        "today" => return days(today, 1),
        "yesterday" => return days(today - 1, 1),
        "tomorrow" => return days(today + 1, 1),
        _ => {}
    }
    if let Some(name) = (1..).zip(MONTHS).find(|(_, name)| is_name(name)).map(|(name, _)| name) {
        // the last one that has begun
        let year = if name > this_month { year - 1 } else { year };
        return Some((month(year, name)?, month(year, name + 1)?));
    }
    if let Some(name) = (0..).zip(WEEK).find(|(_, name)| is_name(name)).map(|(name, _)| name) {
        let first = monday + name;
        return days(if first > today { first - 7 } else { first }, 1);
    }
    let words =
        [("last", -1), ("past", -1), ("prev", -1), ("this", 0), ("current", 0), ("next", 1), ("coming", 1)];
    let (which, rest) = words
        .iter()
        .find_map(|(word, which)| Some((Some(*which), text.strip_prefix(word)?)))
        .unwrap_or((None, text));
    match (rest, which) {
        ("year", Some(which)) => return Some((month(year + which, 1)?, month(year + which + 1, 1)?)),
        ("month", Some(which)) => {
            return Some((month(year, this_month + which)?, month(year, this_month + which + 1)?));
        }
        ("week", Some(which)) => return days(monday + which * 7, 7),
        _ => {}
    }
    let (digits, unit) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit())?);
    let count = digits.parse().ok().filter(|count: &i64| *count < 1_000_000_000)?;
    let count = if which == Some(1) { count } else { -count };
    let then = match unit.strip_suffix('s').unwrap_or(unit) {
        "year" => months_later(now, count * 12)?,
        "month" => months_later(now, count)?,
        "week" => now + count * 7 * DAY,
        "day" => now + count * DAY,
        "hour" => now + count * 3_600,
        "minute" | "min" => now + count * 60,
        "second" | "sec" => now + count,
        _ => return None,
    };
    // `this3days` means nothing
    (which != Some(0)).then_some((then.min(now), then.max(now) + 1))
}

/// A number with so many digits, or up to two if there is no `length`.
fn number(text: &str, length: Option<usize>) -> Option<i64> {
    let has_length = length.map_or((1..=2).contains(&text.len()), |length| text.len() == length);
    (has_length && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok())?
}

/// A date, maybe with a time, or the beginning of one.
fn written(text: &str, is_day_first: bool) -> Option<(i64, i64)> {
    let (text, time) = match text.split_once('t') {
        Some((text, time)) => (text, Some(time)),
        None => (text, None),
    };
    let parts: Vec<&str> = text.split(['-', '/']).collect();
    let year = |text| number(text, Some(4)).filter(|year| *year >= 1601);
    let (year, name, day_) = match parts[..] {
        [all] => match all.len() {
            4 => (year(all)?, None, None),
            6 | 8 if all.is_ascii() => (
                year(&all[..4])?,
                Some(number(&all[4..6], None)?),
                all.get(6..8).map(|day| number(day, None)),
            ),
            _ => return None,
        },
        [first, second] => match year(first) {
            Some(year) => (year, Some(number(second, None)?), None),
            None => (year(second)?, Some(number(first, None)?), None),
        },
        [first, second, third] => match year(first) {
            Some(year) => (year, Some(number(second, None)?), Some(number(third, None))),
            None => {
                let (day, month) = if is_day_first { (first, second) } else { (second, first) };
                (year(third)?, Some(number(month, None)?), Some(number(day, None)))
            }
        },
        _ => return None,
    };
    let Some(name) = name else {
        return if time.is_none() { Some((month(year, 1)?, month(year + 1, 1)?)) } else { None };
    };
    if !(1..=12).contains(&name) {
        return None;
    }
    let (first, next) = (month(year, name)?, month(year, name + 1)?);
    let Some(day) = day_ else { return time.is_none().then_some((first, next)) };
    let start = first + (day? - 1) * DAY;
    if start < first || start >= next {
        return None;
    }
    let Some(time) = time else { return Some((start, start + DAY)) };
    let (seconds, length) = time_of_day(time)?;
    Some((start + seconds, start + seconds + length))
}

/// `14`, `14:30`, `14:30:15.5` or the same without colons, and how long that is.
fn time_of_day(text: &str) -> Option<(i64, i64)> {
    let text = text.split_once('.').map_or(text, |(whole, _)| whole);
    let mut parts: Vec<&str> = text.split(':').collect();
    if let [all] = parts[..]
        && all.is_ascii()
        && matches!(all.len(), 4 | 6)
    {
        parts = (0..all.len()).step_by(2).map(|at| &all[at..at + 2]).collect();
    }
    let (mut seconds, mut unit) = (0, DAY);
    for (part, count) in parts.iter().zip([24, 60, 60]) {
        unit /= count;
        seconds += number(part, None).filter(|value| *value < count)? * unit;
    }
    (parts.len() <= 3).then_some((seconds, unit))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The 28th of December 2026, a Monday, at noon.
    pub const CLOCK: Clock =
        Clock { now: 9_858 * DAY + DAY / 2, is_day_first: false, utc: |at| at.max(0) as u64 };

    fn shown(text: &str, clock: Clock) -> String {
        let Some(span) = when(text, clock) else { return "?".into() };
        let time = |at: u64| {
            let ((year, month, day), seconds) = (date(at as i64 / DAY), at as i64 % DAY);
            let time = format!("{:02}:{:02}:{:02}", seconds / 3_600, seconds / 60 % 60, seconds % 60);
            format!(
                "{year}-{month:02}-{day:02}{}",
                if seconds == 0 { String::new() } else { format!("T{time}") }
            )
        };
        format!("{} {}", time(span.from), time(span.to + 1))
    }

    fn check(list: &[(&str, &str)]) {
        for (text, expected) in list {
            assert_eq!(shown(text, CLOCK), *expected, "{text}");
        }
    }

    #[test]
    fn days_and_dates_belong_together() {
        assert_eq!(date(0), (2000, 1, 1));
        assert_eq!(date(9_858), (2026, 12, 28));
        for days in -100_000..200_000 {
            let (year, month, day_) = date(days);
            assert_eq!(day(year, month, day_), days);
        }
    }

    #[test]
    fn some_times_have_names() {
        check(&[
            ("today", "2026-12-28 2026-12-29"),
            ("yesterday", "2026-12-27 2026-12-28"),
            ("tomorrow", "2026-12-29 2026-12-30"),
            ("thisweek", "2026-12-28 2027-01-04"),
            ("lastweek", "2026-12-21 2026-12-28"),
            ("nextweek", "2027-01-04 2027-01-11"),
            ("currentmonth", "2026-12-01 2027-01-01"),
            ("prevmonth", "2026-11-01 2026-12-01"),
            ("comingmonth", "2027-01-01 2027-02-01"),
            ("thisyear", "2026-01-01 2027-01-01"),
            ("pastyear", "2025-01-01 2026-01-01"),
            ("jan", "2026-01-01 2026-02-01"),
            ("december", "2026-12-01 2027-01-01"),
            ("mon", "2026-12-28 2026-12-29"),
            ("tuesday", "2026-12-22 2026-12-23"),
            ("sun", "2026-12-27 2026-12-28"),
        ]);
        let march = Clock { now: day(2024, 3, 31) * DAY, ..CLOCK };
        assert_eq!(shown("nov", march), "2023-11-01 2023-12-01");
        assert_eq!(shown("thisweek", march), "2024-03-25 2024-04-01");
        assert_eq!(shown("last1month", march), "2024-02-29 2024-03-31T00:00:01");
    }

    #[test]
    fn some_time_ago_is_counted_from_now() {
        check(&[
            ("last2weeks", "2026-12-14T12:00:00 2026-12-28T12:00:01"),
            ("3days", "2026-12-25T12:00:00 2026-12-28T12:00:01"),
            ("past1hour", "2026-12-28T11:00:00 2026-12-28T12:00:01"),
            ("10mins", "2026-12-28T11:50:00 2026-12-28T12:00:01"),
            ("prev30secs", "2026-12-28T11:59:30 2026-12-28T12:00:01"),
            ("last2years", "2024-12-28T12:00:00 2026-12-28T12:00:01"),
            ("next3months", "2026-12-28T12:00:00 2027-03-28T12:00:01"),
        ]);
    }

    #[test]
    fn dates_can_be_written_in_several_ways() {
        check(&[
            ("2024", "2024-01-01 2025-01-01"),
            ("2024-02", "2024-02-01 2024-03-01"),
            ("2024/12", "2024-12-01 2025-01-01"),
            ("5/2024", "2024-05-01 2024-06-01"),
            ("2024-02-29", "2024-02-29 2024-03-01"),
            ("2024/5/6", "2024-05-06 2024-05-07"),
            ("5/6/2024", "2024-05-06 2024-05-07"),
            ("202405", "2024-05-01 2024-06-01"),
            ("20240506", "2024-05-06 2024-05-07"),
            ("2024-05-06t14", "2024-05-06T14:00:00 2024-05-06T15:00:00"),
            ("2024-05-06t14:30", "2024-05-06T14:30:00 2024-05-06T14:31:00"),
            ("2024-05-06t14:30:15.5", "2024-05-06T14:30:15 2024-05-06T14:30:16"),
            ("20240506t1430", "2024-05-06T14:30:00 2024-05-06T14:31:00"),
        ]);
        assert_eq!(shown("5/6/2024", Clock { is_day_first: true, ..CLOCK }), "2024-06-05 2024-06-06");
    }

    #[test]
    fn nonsense_is_no_time() {
        for text in [
            "",
            "0",
            "20",
            "202",
            "20245",
            "2024-13",
            "2024-0",
            "2023-02-29",
            "2024-05-32",
            "2024-05-0",
            "2024-1-1-1",
            "2024t12",
            "2024-05t12",
            "2024-05-06t",
            "2024-05-06t24",
            "2024-05-06t1:2:3:4",
            "2024-05-06t123",
            "1-2",
            "soon",
            "this3days",
            "last",
            "days",
            "last99999999999days",
            "3",
            "-",
            "/",
            "last999999years",
            "中",
            "2024年",
            "中中",
            "2024-中",
        ] {
            assert_eq!(shown(text, CLOCK), "?", "{text}");
        }
        // there is nothing to tell them apart
        assert_eq!(when("1995", CLOCK), Some(Span { from: 0, to: 0 }));
    }
}
