//! Time helpers. All timestamps in the database are UTC unix seconds; the UI
//! shows and accepts Dutch local time (Europe/Amsterdam).

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset, Weekday};

pub const DAY: i64 = 24 * 60 * 60;
const HOUR: i64 = 60 * 60;

pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// Unix timestamp of the last Sunday of `month` at 01:00 UTC, the EU moment
/// summer time starts (March) or ends (October).
fn eu_switch(year: i32, month: Month) -> i64 {
    let Ok(mut day) = Date::from_calendar_date(year, month, 31) else {
        return 0;
    };
    while day.weekday() != Weekday::Sunday {
        day = day.previous_day().unwrap_or(day);
    }
    PrimitiveDateTime::new(day, Time::MIDNIGHT)
        .assume_utc()
        .unix_timestamp()
        + HOUR
}

/// UTC offset of Europe/Amsterdam at the given instant (CET or CEST).
fn amsterdam_offset_seconds(ts: i64) -> i64 {
    let year = OffsetDateTime::from_unix_timestamp(ts)
        .map(|dt| dt.year())
        .unwrap_or(2026);
    let summer = ts >= eu_switch(year, Month::March) && ts < eu_switch(year, Month::October);
    if summer { 2 * HOUR } else { HOUR }
}

/// The instant as Dutch local time.
pub fn to_local(ts: i64) -> Option<OffsetDateTime> {
    let offset =
        UtcOffset::from_whole_seconds(i32::try_from(amsterdam_offset_seconds(ts)).ok()?).ok()?;
    Some(
        OffsetDateTime::from_unix_timestamp(ts)
            .ok()?
            .to_offset(offset),
    )
}

/// Format a timestamp for display in Dutch local time, e.g. `11-12-2026 13:30`.
pub fn format_dutch(ts: i64) -> String {
    let format = time::macros::format_description!("[day]-[month]-[year] [hour]:[minute]");
    to_local(ts)
        .and_then(|dt| dt.format(&format).ok())
        .unwrap_or_else(|| "?".to_owned())
}

/// Short form with the weekday, e.g. `vr 11 dec 13:30`.
pub fn format_dutch_short(ts: i64) -> String {
    const DAYS: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
    ];
    let Some(dt) = to_local(ts) else {
        return "?".to_owned();
    };
    format!(
        "{} {} {} {:02}:{:02}",
        DAYS[usize::from(dt.weekday().number_days_from_monday())],
        dt.day(),
        MONTHS[usize::from(u8::from(dt.month())) - 1],
        dt.hour(),
        dt.minute()
    )
}

/// Value for an `<input type="datetime-local">` in Dutch local time.
pub fn to_datetime_local_input(ts: i64) -> String {
    let format = time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]");
    to_local(ts)
        .and_then(|dt| dt.format(&format).ok())
        .unwrap_or_default()
}

fn parse_naive(input: &str) -> Option<PrimitiveDateTime> {
    let input = input.trim();
    let with_t = time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]");
    let with_space = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
    PrimitiveDateTime::parse(input, with_t)
        .or_else(|_| PrimitiveDateTime::parse(input, with_space))
        .ok()
}

/// Parse `YYYY-MM-DDTHH:MM` (or with a space) as Dutch local time.
pub fn parse_dutch_local(input: &str) -> Option<i64> {
    let naive = parse_naive(input)?.assume_utc().unix_timestamp();
    // Use the offset that applies around that moment; ambiguity only exists
    // in the hour around the October switch, which is fine for this app.
    let guess = naive - HOUR;
    Some(naive - amsterdam_offset_seconds(guess))
}

/// Parse `YYYY-MM-DD HH:MM` as UTC (the draw CSV uses GMT, which is UTC in
/// December).
pub fn parse_utc(input: &str) -> Option<i64> {
    Some(parse_naive(input)?.assume_utc().unix_timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-11 12:30 UTC
    const FIRST_DART: i64 = 1_796_992_200;

    #[test]
    fn winter_time_is_utc_plus_one() {
        assert_eq!(format_dutch(FIRST_DART), "11-12-2026 13:30");
        assert_eq!(format_dutch_short(FIRST_DART), "vr 11 dec 13:30");
    }

    #[test]
    fn summer_time_is_utc_plus_two() {
        // 2026-07-01 12:00 UTC
        assert_eq!(format_dutch(1_782_907_200), "01-07-2026 14:00");
        // Switch moments 2026: 29 March and 25 October, 01:00 UTC.
        assert_eq!(format_dutch(1_774_746_000 - 1), "29-03-2026 01:59");
        assert_eq!(format_dutch(1_774_746_000), "29-03-2026 03:00");
        assert_eq!(format_dutch(1_792_890_000 - 1), "25-10-2026 02:59");
        assert_eq!(format_dutch(1_792_890_000), "25-10-2026 02:00");
    }

    #[test]
    fn parse_roundtrip() {
        assert_eq!(parse_dutch_local("2026-12-11T13:30"), Some(FIRST_DART));
        assert_eq!(parse_dutch_local("2026-12-11 13:30"), Some(FIRST_DART));
        assert_eq!(to_datetime_local_input(FIRST_DART), "2026-12-11T13:30");
        assert_eq!(parse_utc("2026-12-11 12:30"), Some(FIRST_DART));
        assert_eq!(parse_dutch_local("11-12-2026"), None);
    }
}
