//! US equity session times: Eastern time, NYSE holidays and early closes.

use std::sync::LazyLock;

use chrono::{
    DateTime, Datelike, Days, FixedOffset, NaiveDate, NaiveTime, Offset, TimeZone, Utc, Weekday,
};
use jiff::{tz, Timestamp};

static NEW_YORK: LazyLock<tz::TimeZone> = LazyLock::new(|| {
    tz::TimeZone::get("America/New_York").expect("the time zone database is built in")
});

/// `t` in US Eastern time, the time the market keeps.
pub fn eastern<Z: TimeZone>(t: DateTime<Z>) -> DateTime<FixedOffset> {
    // A time too far off for jiff is left in UTC.
    let offset = Timestamp::from_second(t.timestamp())
        .ok()
        .and_then(|at| FixedOffset::east_opt(NEW_YORK.to_offset(at).seconds()))
        .unwrap_or_else(|| Utc.fix());
    t.with_timezone(&offset)
}

/// When pre-market trading starts.
pub(crate) fn pre_market_start() -> NaiveTime {
    at(4)
}

/// When the overnight session starts, on the eve of its trading day.
pub(crate) fn overnight_start() -> NaiveTime {
    at(20)
}

/// The after-hours window on `date` as `[close, end)`, or `None` if the market
/// does not trade that day.
///
/// Unscheduled closures (such as a day of mourning) are not known here.
pub(crate) fn after_hours(date: NaiveDate) -> Option<(NaiveTime, NaiveTime)> {
    if matches!(date.weekday(), Weekday::Sat | Weekday::Sun) || is_holiday(date) {
        None
    } else if is_early_close(date) {
        Some((at(13), at(17)))
    } else {
        Some((at(16), at(20)))
    }
}

fn at(hour: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, 0, 0).expect("a whole hour of the day")
}

fn nth(year: i32, month: u32, weekday: Weekday, n: u8) -> Option<NaiveDate> {
    NaiveDate::from_weekday_of_month_opt(year, month, weekday, n)
}

/// Whether the NYSE is closed for a scheduled holiday on the weekday `date`.
fn is_holiday(date: NaiveDate) -> bool {
    use Weekday::{Fri, Mon, Thu};
    let (year, month, day) = (date.year(), date.month(), date.day());
    // A fixed-date holiday is taken on Friday when it falls on a Saturday and
    // on Monday when it falls on a Sunday.
    let observed = |m: u32, d: u32| {
        (month == m)
            && (day == d
                || (date.weekday() == Fri && day + 1 == d)
                || (date.weekday() == Mon && day == d + 1))
    };
    // New Year's Day has no Friday holiday: December 31 trades.
    (month == 1 && (day == 1 || (day == 2 && date.weekday() == Mon)))
        || Some(date) == nth(year, 1, Mon, 3) // Martin Luther King Jr. Day
        || Some(date) == nth(year, 2, Mon, 3) // Washington's Birthday
        || easter(year).and_then(|e| e.checked_sub_days(Days::new(2))) == Some(date) // Good Friday
        || (month == 5 && date.weekday() == Mon && day >= 25) // Memorial Day
        || (year >= 2022 && observed(6, 19)) // Juneteenth
        || observed(7, 4)
        || Some(date) == nth(year, 9, Mon, 1) // Labor Day
        || Some(date) == nth(year, 11, Thu, 4) // Thanksgiving
        || observed(12, 25)
}

/// Whether `date`, a trading day, closes at 1 PM: the eve of Independence Day
/// or Christmas when it is Monday to Thursday, and the day after Thanksgiving.
fn is_early_close(date: NaiveDate) -> bool {
    let eve =
        matches!((date.month(), date.day()), (7, 3) | (12, 24)) && date.weekday() != Weekday::Fri;
    let day_after_thanksgiving =
        nth(date.year(), 11, Weekday::Thu, 4).and_then(|t| t.succ_opt()) == Some(date);
    eve || day_after_thanksgiving
}

/// Easter Sunday (anonymous Gregorian algorithm).
fn easter(year: i32) -> Option<NaiveDate> {
    let a = year % 19;
    let (b, c) = (year / 100, year % 100);
    let h = (19 * a + b - b / 4 - (b - (b + 8) / 25 + 1) / 3 + 15) % 30;
    let l = (32 + 2 * (b % 4) + 2 * (c / 4) - h - c % 4) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let n = h + l - 7 * m + 114;
    NaiveDate::from_ymd_opt(year, (n / 31) as u32, (n % 31 + 1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// Weekdays of `year` matching `pred`, as (month, day).
    fn weekdays(year: i32, pred: impl Fn(NaiveDate) -> bool) -> Vec<(u32, u32)> {
        date(year, 1, 1)
            .iter_days()
            .take_while(|d| d.year() == year)
            .filter(|d| !matches!(d.weekday(), Weekday::Sat | Weekday::Sun) && pred(*d))
            .map(|d| (d.month(), d.day()))
            .collect()
    }

    #[test]
    fn holidays_match_the_nyse_calendar() {
        assert_eq!(
            weekdays(2026, is_holiday),
            [
                (1, 1),
                (1, 19),
                (2, 16),
                (4, 3),
                (5, 25),
                (6, 19),
                (7, 3),
                (9, 7),
                (11, 26),
                (12, 25)
            ]
        );
        assert_eq!(
            weekdays(2027, is_holiday),
            [
                (1, 1),
                (1, 18),
                (2, 15),
                (3, 26),
                (5, 31),
                (6, 18),
                (7, 5),
                (9, 6),
                (11, 25),
                (12, 24)
            ]
        );
        assert_eq!(
            weekdays(2028, is_holiday),
            [
                (1, 17),
                (2, 21),
                (4, 14),
                (5, 29),
                (6, 19),
                (7, 4),
                (9, 4),
                (11, 23),
                (12, 25)
            ]
        );
    }

    #[test]
    fn early_closes_match_the_nyse_calendar() {
        let early = |d| !is_holiday(d) && is_early_close(d);
        assert_eq!(weekdays(2026, early), [(11, 27), (12, 24)]);
        assert_eq!(weekdays(2027, early), [(11, 26)]);
        assert_eq!(weekdays(2028, early), [(7, 3), (11, 24)]);
    }

    #[test]
    fn new_year_on_a_sunday_is_taken_on_monday() {
        assert!(is_holiday(date(2023, 1, 2)));
    }
}
