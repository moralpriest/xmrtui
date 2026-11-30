//! Wall-clock arithmetic, without a date crate.
//!
//! Block times are Unix seconds. Screens print them in the computer's
//! local timezone, because that is the clock the person reading them
//! keeps; exports stay in UTC so a spreadsheet and a block explorer
//! agree. The calendar itself is one implementation: [`local_parts`]
//! only asks the OS for the offset and hands the shifted seconds to
//! [`utc_parts`].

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

/// Unix seconds as `(year, month, day, hour, minute)` in the computer's
/// local timezone.
///
/// The OS supplies the offset in force at `secs`, so DST is whatever the
/// machine's timezone says rather than a guess. A platform without
/// `localtime_r` falls back to zero offset, i.e. UTC.
pub fn local_parts(secs: u64) -> (i64, u32, u32, u32, u32) {
    let local = (secs as i64).saturating_add(local_offset(secs)).max(0) as u64;
    utc_parts(local)
}

/// Seconds east of UTC in force at `secs`, as the OS reports them.
#[cfg(unix)]
fn local_offset(secs: u64) -> i64 {
    let t = secs.min(i64::MAX as u64) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `localtime_r` fills a caller-owned `tm`; nothing else reads
    // or writes it, and it is the reentrant form of `localtime`.
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if ok {
        tm.tm_gmtoff as i64
    } else {
        0
    }
}

#[cfg(not(unix))]
fn local_offset(_secs: u64) -> i64 {
    0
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
