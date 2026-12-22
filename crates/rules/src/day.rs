//! Days and months as plain numbers.
//!
//! A day is counted from 1 January 1970 and belongs to no time zone. A month is `year * 12 +
//! month - 1`, so the next month is always one more.

use jiff::{Timestamp, civil::Date, tz::TimeZone};

const EPOCH: Date = Date::constant(1970, 1, 1);

pub fn from_date(d: Date) -> i64 {
    d.since(EPOCH).map(|s| i64::from(s.get_days())).unwrap_or_default()
}

pub fn date(day: i64) -> Date {
    let span = jiff::Span::new().try_days(day).unwrap_or_default();
    EPOCH.checked_add(span).unwrap_or(EPOCH)
}

/// Reads the date at the start of `2026-10-02` or `2026-10-02T04:00:00Z`.
pub fn parse(s: &str) -> Option<i64> {
    s.get(..10)?.parse::<Date>().ok().map(from_date)
}

/// The day a moment falls on for someone in `zone`.
pub fn of_moment(at: i64, zone: &TimeZone) -> i64 {
    Timestamp::from_second(at).map(|t| from_date(zone.to_datetime(t).date())).unwrap_or_default()
}

pub fn month_of(day: i64) -> i64 {
    let d = date(day);
    i64::from(d.year()) * 12 + i64::from(d.month()) - 1
}

pub fn month_start(month: i64) -> i64 {
    let (y, m) = (month.div_euclid(12), month.rem_euclid(12) + 1);
    i16::try_from(y).ok().and_then(|y| Date::new(y, m as i8, 1).ok()).map(from_date).unwrap_or_default()
}

/// `2026-10`.
pub fn month_name(month: i64) -> String {
    format!("{:04}-{:02}", month.div_euclid(12), month.rem_euclid(12) + 1)
}

/// `October 2026`.
pub fn month_label(month: i64) -> String {
    format!("{} {}", MONTHS[month.rem_euclid(12) as usize], month.div_euclid(12))
}

/// The first moment of a day in `zone`.
pub fn begins(day: i64, zone: &TimeZone) -> i64 {
    date(day).to_zoned_datetime(zone.clone()).map_or(day * 86_400, |z| z.timestamp().as_second())
}

pub fn parse_month(s: &str) -> Option<i64> {
    let (y, m) = s.split_once('-')?;
    let (y, m): (i64, i64) = (y.parse().ok()?, m.parse().ok()?);
    ((1900..2200).contains(&y) && (1..=12).contains(&m)).then_some(y * 12 + m - 1)
}

/// 0 is Sunday.
pub fn weekday(day: i64) -> usize {
    (day + 4).rem_euclid(7) as usize
}

pub const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// `10/2`, as the posts write dates.
pub fn short(day: i64) -> String {
    let d = date(day);
    format!("{}/{}", d.month(), d.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_months_round_trip() {
        let day = parse("2026-10-02T04:00:00Z").unwrap();
        assert_eq!(date(day).to_string(), "2026-10-02");
        assert_eq!((WEEKDAYS[weekday(day)], short(day).as_str()), ("Fri", "10/2"));
        assert_eq!(month_name(month_of(day)), "2026-10");
        assert_eq!(month_start(parse_month("2026-10").unwrap()), day - 1);
        assert_eq!(month_start(parse_month("2026-12").unwrap() + 1), parse("2027-01-01").unwrap());
        assert_eq!(parse("1969-12-31"), Some(-1));
        assert_eq!((parse("tomorrow"), parse(""), parse_month("2026-13")), (None, None, None));
    }

    #[test]
    fn a_moment_falls_on_the_viewers_day() {
        // 9 PM on Friday in New York is already Saturday in London.
        let at: i64 = "2026-10-03T01:00:00Z".parse::<Timestamp>().unwrap().as_second();
        let on = |z: &str| date(of_moment(at, &TimeZone::get(z).unwrap())).to_string();
        assert_eq!(on("America/New_York"), "2026-10-02");
        assert_eq!(on("Europe/London"), "2026-10-03");
    }
}
