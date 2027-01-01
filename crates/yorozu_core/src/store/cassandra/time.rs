//! The texts of dates, times, and durations.
//!
//! A date has a text only if its year has four digits. Another date keeps its number.

use jiff::{
    SignedDuration, Timestamp,
    civil::{Date, DateTime, Time},
};

const EPOCH: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);
const MILLISECONDS: i128 = 1_000_000;
const NANOSECONDS: i64 = 1_000_000_000;
const SECONDS_OF_DAY: i64 = 24 * 60 * 60;
/// Older versions of Java, and of Cassandra, use another calendar before the year 1583.
const FIRST_SHARED_YEAR: i16 = 1583;
/// The number that the server stores for the first day of 1970.
const DAY_OFFSET: i64 = 1 << 31;
/// The units of a duration, in the order that the server requires.
const UNITS: [&str; 10] = ["y", "mo", "w", "d", "h", "m", "s", "ms", "us", "ns"];

/// Writes the milliseconds since 1970, such as `2027-01-01T09:00:00.000Z`.
pub(super) fn timestamp(milliseconds: i64) -> Option<String> {
    let date = EPOCH
        .checked_add(SignedDuration::from_millis(milliseconds))
        .ok()?;
    (date.year() >= 0).then(|| date.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string())
}

/// Reads the milliseconds since 1970. A text without a zone is a time in UTC.
pub(super) fn read_timestamp(text: &str) -> Option<i64> {
    let nanoseconds = match text.parse::<Timestamp>() {
        Ok(time) => time.as_nanosecond(),
        // The last hours of the year 9999 are not possible in every zone.
        Err(_) => {
            let text = text.strip_suffix('Z').unwrap_or(text);
            let has_zone = text.contains('+') || text.matches('-').count() != 2;
            let time: DateTime = (!has_zone).then(|| text.parse().ok())??;
            time.duration_since(EPOCH).as_nanos()
        }
    };
    // The server stores no smaller part of a second.
    let is_exact = nanoseconds % MILLISECONDS == 0;
    is_exact.then(|| i64::try_from(nanoseconds / MILLISECONDS).ok())?
}

/// Writes milliseconds for a statement: a text, or a number that no version misunderstands.
pub(super) fn timestamp_literal(milliseconds: i64) -> String {
    let text = timestamp(milliseconds).filter(|text| is_shared(text));
    text.map_or_else(|| milliseconds.to_string(), |text| format!("'{text}'"))
}

/// Writes the days since 1970, such as `2027-01-01`.
pub(super) fn date(days: i64) -> Option<String> {
    let seconds = days.checked_mul(SECONDS_OF_DAY)?;
    let date = EPOCH
        .checked_add(SignedDuration::from_secs(seconds))
        .ok()?
        .date();
    (date.year() >= 0).then(|| date.to_string())
}

/// Reads the days since 1970.
pub(super) fn read_date(text: &str) -> Option<i64> {
    let is_date = text.len() == "2027-01-01".len();
    let date: Date = is_date.then(|| text.parse().ok())??;
    let time = date.to_datetime(Time::midnight()).duration_since(EPOCH);
    Some(time.as_secs() / SECONDS_OF_DAY)
}

/// Writes days for a statement: a text, or the number that the server stores.
pub(super) fn date_literal(days: i64) -> String {
    let text = date(days).filter(|text| is_shared(text));
    text.map_or_else(
        || (days + DAY_OFFSET).to_string(),
        |text| format!("'{text}'"),
    )
}

/// Returns the days since 1970 for the number that the server stores.
pub(super) fn days(stored: u32) -> i64 {
    i64::from(stored) - DAY_OFFSET
}

/// Returns whether the server can store the days.
pub(super) fn is_storable(days: i64) -> bool {
    u32::try_from(days.saturating_add(DAY_OFFSET)).is_ok()
}

fn is_shared(text: &str) -> bool {
    let year: Option<i16> = text.get(..4).and_then(|year| year.parse().ok());
    year.is_some_and(|year| year >= FIRST_SHARED_YEAR)
}

/// Writes the nanoseconds of a day, such as `09:00:00.123456789`.
pub(super) fn time(nanoseconds: i64) -> String {
    let (seconds, rest) = (nanoseconds / NANOSECONDS, nanoseconds % NANOSECONDS);
    let (hours, minutes) = (seconds / 3_600, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}.{rest:09}", seconds % 60)
}

/// Reads the time of a day, and writes it in the same form as [`time`].
pub(super) fn read_time(text: &str) -> Option<String> {
    // The library also reads the time of a date.
    let is_time = text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b':' | b'.'));
    let time: Time = is_time.then(|| text.parse().ok())??;
    Some(time.strftime("%H:%M:%S.%9f").to_string())
}

/// Writes a duration, such as `1y2mo3d4h5m6s`.
pub(super) fn duration(months: i32, days: i32, nanoseconds: i64) -> String {
    let is_negative = months < 0 || days < 0 || nanoseconds < 0;
    let (months, days) = (months.unsigned_abs(), days.unsigned_abs());
    let nanoseconds = nanoseconds.unsigned_abs();
    let seconds = nanoseconds / 1_000_000_000;
    let parts = [
        (u64::from(months / 12), "y"),
        (u64::from(months % 12), "mo"),
        (u64::from(days), "d"),
        (seconds / 3_600, "h"),
        (seconds / 60 % 60, "m"),
        (seconds % 60, "s"),
        (nanoseconds / 1_000_000 % 1_000, "ms"),
        (nanoseconds / 1_000 % 1_000, "us"),
        (nanoseconds % 1_000, "ns"),
    ];
    let parts = parts.iter().filter(|(count, _)| *count > 0);
    let text: String = parts
        .map(|(count, unit)| format!("{count}{unit}"))
        .collect();
    match (text.is_empty(), is_negative) {
        (true, _) => "0s".to_owned(),
        (false, true) => format!("-{text}"),
        (false, false) => text,
    }
}

/// Reads a duration, and returns the text for a statement.
pub(super) fn read_duration(text: &str) -> Option<String> {
    let text = text.to_ascii_lowercase().replace("µs", "us");
    let mut rest = text.strip_prefix('-').unwrap_or(&text);
    let mut units = UNITS.iter();
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.find(|digit: char| !digit.is_ascii_digit())?;
        let unit = rest[digits..]
            .find(|digit: char| digit.is_ascii_digit())
            .map_or(rest.len(), |length| digits + length);
        let _: u64 = rest[..digits].parse().ok()?;
        units.find(|known| **known == &rest[digits..unit])?;
        rest = &rest[unit..];
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timestamp_returns() {
        for (milliseconds, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
            (1_798_761_600_123, "2027-01-01T00:00:00.123Z"),
            (253_402_300_799_999, "9999-12-31T23:59:59.999Z"),
            (-62_167_219_200_000, "0000-01-01T00:00:00.000Z"),
        ] {
            assert_eq!(timestamp(milliseconds).as_deref(), Some(text));
            assert_eq!(read_timestamp(text), Some(milliseconds), "{text}");
        }
        for milliseconds in [253_402_300_800_000, -62_167_219_200_001, i64::MIN, i64::MAX] {
            assert_eq!(timestamp(milliseconds), None);
            assert_eq!(timestamp_literal(milliseconds), milliseconds.to_string());
        }
        assert_eq!(timestamp_literal(0), "'1970-01-01T00:00:00.000Z'");
        assert_eq!(timestamp_literal(-62_167_219_200_000), "-62167219200000");
    }

    #[test]
    fn a_user_can_write_a_zone() {
        let midnight = Some(1_798_761_600_000);
        for text in [
            "2027-01-01T09:00:00+09:00",
            "2027-01-01T00:00:00",
            "2027-01-01 00:00:00Z",
            "2027-01-01",
        ] {
            assert_eq!(read_timestamp(text), midnight, "{text}");
        }
        for text in [
            "",
            "now",
            "2027-02-29",
            "2027-01-01T00:00:00.0001Z",
            "9999-12-31T23:59:59+00:30",
            "9999-12-31T23:59:59-09:00",
        ] {
            assert_eq!(read_timestamp(text), None, "{text}");
        }
    }

    #[test]
    fn a_date_returns() {
        for (days_since, text) in [
            (0, "1970-01-01"),
            (20_819, "2027-01-01"),
            (-1, "1969-12-31"),
            (2_932_896, "9999-12-31"),
        ] {
            assert_eq!(date(days_since).as_deref(), Some(text));
            assert_eq!(read_date(text), Some(days_since));
            assert_eq!(date_literal(days_since), format!("'{text}'"));
        }
        assert_eq!(date(2_932_897), None);
        assert_eq!(date(days(0)), None);
        assert_eq!(date_literal(days(0)), "0");
        assert_eq!(date_literal(days(u32::MAX)), "4294967295");
        assert!(is_storable(days(0)) && !is_storable(days(0) - 1) && !is_storable(1 << 31));
        for text in ["", "2027-1-1", "2027-02-29", "2027-01-01T00:00:00"] {
            assert_eq!(read_date(text), None, "{text}");
        }
    }

    #[test]
    fn a_time_returns() {
        assert_eq!(time(0), "00:00:00.000000000");
        let text = time(SECONDS_OF_DAY * NANOSECONDS - 1);
        assert_eq!(text, "23:59:59.999999999");
        assert_eq!(read_time(&text), Some(text));
        assert_eq!(read_time("09:30").as_deref(), Some("09:30:00.000000000"));
        for text in ["", "24:00:00", "9", "09:30:00'", "2027-01-01T09:30:00"] {
            assert_eq!(read_time(text), None, "{text}");
        }
    }

    #[test]
    fn a_duration_returns() {
        for (months, days, nanoseconds, text) in [
            (14, 3, 14_706_000_000_000, "1y2mo3d4h5m6s"),
            (0, 0, 0, "0s"),
            (-1, 0, -1_001_001, "-1mo1ms1us1ns"),
            (
                i32::MAX,
                i32::MAX,
                i64::MAX,
                "178956970y7mo2147483647d2562047h47m16s854ms775us807ns",
            ),
        ] {
            assert_eq!(duration(months, days, nanoseconds), text);
            assert_eq!(read_duration(text).as_deref(), Some(text));
        }
        assert_eq!(read_duration("2W3µs").as_deref(), Some("2w3us"));
        for text in [
            "", "-", "1", "h", "1h1y", "1h1h", "1 h", "1h; DROP", "P1Y", "１h",
        ] {
            assert_eq!(read_duration(text), None, "{text}");
        }
    }
}
