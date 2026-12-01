//! Time helpers. All timestamps in the database are UTC unix seconds.

use time::OffsetDateTime;

pub const DAY: i64 = 24 * 60 * 60;

pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// Format a timestamp for display, e.g. `11-12-2026 13:30` (UTC for now).
pub fn format_dutch(ts: i64) -> String {
    let format = time::macros::format_description!("[day]-[month]-[year] [hour]:[minute]");
    OffsetDateTime::from_unix_timestamp(ts)
        .ok()
        .and_then(|dt| dt.format(&format).ok())
        .unwrap_or_else(|| "?".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_first_dart() {
        // 2026-12-11 12:30 UTC
        assert_eq!(format_dutch(1_796_992_200), "11-12-2026 12:30");
    }
}
