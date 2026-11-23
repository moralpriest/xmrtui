//! UTC wall-clock arithmetic, without a date crate.
//!
//! Block times are Unix seconds and the chain agreed on them, so every
//! screen and every export reads them in UTC. A timezone database would
//! be the wrong tool: it would make the same transaction print two
//! different times depending on where the terminal runs.

/// Unix seconds as `(year, month, day, hour, minute)` in UTC.
///
/// Howard Hinnant's civil-from-days algorithm: exact for every day from
/// 1970 to 9999, and a handful of integer operations, which is all this
/// program needs a calendar for.
pub fn utc_parts(secs: u64) -> (i64, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11], March-based
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe as i64 + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
    )
}

/// RFC 3339 in UTC: `2023-11-14T22:13:20Z`.
///
/// Exports use this form because every spreadsheet and accounting tool
/// parses it, and the trailing `Z` says the timezone instead of leaving
/// the reader to assume one.
pub fn rfc3339(secs: u64) -> String {
    let (year, month, day, hour, minute) = utc_parts(secs);
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{:02}Z",
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_and_a_leap_day() {
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0));
        assert_eq!(utc_parts(1_700_000_000), (2023, 11, 14, 22, 13));
        assert_eq!(utc_parts(1_709_164_800), (2024, 2, 29, 0, 0));
    }

    #[test]
    fn rfc3339_keeps_the_seconds() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
    }
}
