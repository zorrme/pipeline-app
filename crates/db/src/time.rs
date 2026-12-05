//! Dependency-free RFC3339 UTC timestamps.
//!
//! No `chrono`: this crate ships inside the Vercel beta Rust runtime where binary
//! size was a Phase 1 concern, and the persistence layer only needs text columns:
//! ISO-8601 UTC strings sort lexicographically (spec §4), which doubles as the
//! optimistic-lock version token (`updated_at` / If-Match) and the idempotency TTL.
//!
//! Calendar math is proleptic Gregorian, exact for every integer year via floor
//! division (`div_euclid`) — valid for negative years too. Unit tests pin absolute
//! values against Python's `datetime`, so a refactor can't silently drift.

use std::time::{SystemTime, UNIX_EPOCH};

/// RFC3339 for `now + offset_ms`; used for TTL columns (idempotency expiry, sweep windows).
#[must_use]
pub fn rfc3339_offset_ms(offset_ms: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format_rfc3339(now.as_millis() as i64 + offset_ms)
}

const MONTH_DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// Leap-year rule, valid for negative years (Rust `%` matches divisibility here).
#[must_use]
pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0) && ((year % 100 != 0) || year % 400 == 0)
}

/// Number of leap years in the half-open range [a, b).
fn leaps_in(a: i64, b: i64) -> i64 {
    let multiples = |d| (b - 1).div_euclid(d) - (a - 1).div_euclid(d);
    multiples(4) - multiples(100) + multiples(400)
}

/// Days from proleptic year-0 Jan 1 to year `y`'s Jan 1. Strictly increasing
/// (each step is 365 or 366 days), so it doubles as the inverse's binary-search key.
fn start_of_year(year: i64) -> i64 {
    365 * year + leaps_in(0, year)
}

/// Length of `month` in `year` — February must know whether it is a leap year,
/// otherwise every March-onward date in a leap year is off by one day.
fn month_len(year: i64, month: u32) -> u32 {
    if month == 2 && is_leap(year) {
        29
    } else {
        MONTH_DAYS[(month - 1) as usize]
    }
}

/// Days from 1970-01-01 (epoch) to a civil date. Negative for pre-epoch dates.
#[must_use]
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let month_offset = (1..month).map(|m| month_len(year, m)).sum::<u32>() + day - 1;
    start_of_year(year) + month_offset as i64 - start_of_year(1970)
}

/// Inverse of [`days_from_civil`]: epoch days → (year, month, day).
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let absolute = days + start_of_year(1970); // proleptic year-0 day index
    let mut lo: i64 = -(1_i64 << 40);
    let mut hi: i64 = 1_i64 << 40;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if start_of_year(mid) <= absolute {
            lo = mid + 1
        } else {
            hi = mid
        }
    }
    let year = lo - 1;
    let doy = (absolute - start_of_year(year)) as u32; // 0-based day-of-year, [0, 366)

    let mut month = 1u32;
    let mut consumed = 0u32;
    while month <= 12 && doy >= consumed + month_len(year, month) {
        consumed += month_len(year, month);
        month += 1;
    }
    (year, month, doy - consumed + 1)
}

/// `"2026-12-04T08:16:59.123Z"` — millisecond precision, always UTC, always `Z`.
#[must_use]
pub fn now_rfc3339() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    format_rfc3339(millis.min(u64::MAX as u128) as i64)
}

/// Format epoch milliseconds as RFC3339. Exposed so tests can pin exact output;
/// floor-divides into whole days, so pre-epoch values stay lexicographically
/// sortable next to post-epoch ones.
#[must_use]
pub fn format_rfc3339(epoch_ms: i64) -> String {
    let day = epoch_ms.div_euclid(86_400_000);
    let time_of_day = epoch_ms.rem_euclid(86_400_000);
    let (year, month, dom) = civil_from_days(day);
    format!(
        "{year:04}-{month:02}-{dom:02}T{:02}:{:02}:{:02}.{:03}Z",
        time_of_day / 3_600_000,
        (time_of_day % 3_600_000) / 60_000,
        (time_of_day % 60_000) / 1_000,
        time_of_day % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Absolute anchors computed against Python's `datetime` module.
    #[test]
    fn matches_python_datetime_vectors() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2000, 2, 29), 11_016); // leap day
        assert_eq!(days_from_civil(1900, 3, 1), -25_508); // century year, NOT leap
        assert_eq!(days_from_civil(1900, 2, 28), -25_509);
        assert_eq!(days_from_civil(1600, 2, 29), -135_081); // century year IS leap (÷400)
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        assert_eq!(days_from_civil(2024, 3, 1), 19_783); // day after leap day
        assert_eq!(days_from_civil(2026, 12, 4), 20_791);
        assert_eq!(days_from_civil(2100, 2, 28), 47_540); // next century non-leap
    }

    #[test]
    fn round_trips_days_to_civil() {
        for day in (-200_000..200_000).step_by(311) {
            let (year, month, dom) = civil_from_days(day);
            assert_eq!(
                days_from_civil(year, month, dom),
                day,
                "round-trip failed at epoch day {day}"
            );
        }
    }

    #[test]
    fn leap_rule_boundaries() {
        assert!(is_leap(1600) && is_leap(2000) && is_leap(2400));
        assert!(!is_leap(1700) && !is_leap(1800) && !is_leap(1900) && !is_leap(2100));
    }

    #[test]
    fn formats_rfc3339_exactly() {
        assert_eq!(format_rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_rfc3339(-1), "1969-12-31T23:59:59.999Z"); // pre-epoch floor
        assert_eq!(
            // Epoch day for 2026-12-04 is 20_791 (verified against Python's datetime).
            format_rfc3339(86_400_000 * 20_791 + 8 * 3_600_000 + 16 * 60_000 + 59_999),
            "2026-12-04T08:16:59.999Z"
        );
    }

    #[test]
    fn now_is_well_formed() {
        let stamp = now_rfc3339();
        assert_eq!(stamp.len(), 24);
        assert!(stamp.ends_with('Z'));
        let year: i64 = stamp[..4].parse().expect("year parses");
        assert!(year >= 2_000, "system clock sanity: {stamp}");
    }
}
