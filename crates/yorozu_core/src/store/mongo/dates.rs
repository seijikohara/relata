//! The text of a date of BSON, which counts milliseconds in 64 bits.
//!
//! The dates of jiff end in the year 9999. The calendar repeats after 400 years, so the
//! functions move a date into a year that jiff knows.

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

/// The years after which the calendar repeats.
const CYCLE_YEARS: i64 = 400;
/// The milliseconds of [`CYCLE_YEARS`].
const CYCLE: i128 = 146_097 * 24 * 60 * 60 * 1_000;
/// The first year of the cycle that jiff receives.
const BASE_YEAR: i64 = 2_000;
/// The largest year with four digits. Other years have a sign and at least six digits.
const LAST_SHORT_YEAR: i64 = 9_999;

/// Writes a date such as `2026-12-31T09:30:00.000Z`.
pub(super) fn write(milliseconds: i64) -> String {
    let milliseconds = i128::from(milliseconds);
    let cycles = milliseconds.div_euclid(CYCLE);
    // The rest is a date between the years 1970 and 2370, so the conversions succeed.
    let rest = i64::try_from(milliseconds.rem_euclid(CYCLE)).unwrap_or_default();
    let date = TimeZone::UTC.to_datetime(Timestamp::from_millisecond(rest).unwrap_or_default());
    let year = i64::from(date.year()) + i64::try_from(cycles).unwrap_or_default() * CYCLE_YEARS;
    let rest = date.strftime("-%m-%dT%H:%M:%S.%3f");
    if (0..=LAST_SHORT_YEAR).contains(&year) {
        format!("{year:04}{rest}Z")
    } else {
        format!("{year:+07}{rest}Z")
    }
}

/// Reads a date. A text without a zone is a date in UTC. Digits after the milliseconds
/// have no effect.
pub(super) fn read(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let count = digits.find('-')?;
    let (year, rest) = digits.split_at(count);
    let is_year = count >= 4 && year.bytes().all(|byte| byte.is_ascii_digit());
    if !is_year || (count > 4 && digits.len() == text.len()) {
        return None;
    }
    let year: i64 = year.parse().ok()?;
    let year = if text.starts_with('-') { -year } else { year };
    let known = BASE_YEAR + year.rem_euclid(CYCLE_YEARS);
    let cycles = i128::from((year - known) / CYCLE_YEARS);
    let text = format!("{known:04}{rest}");
    let date = match text.parse::<Timestamp>() {
        Ok(date) => date,
        Err(_) => {
            let date: DateTime = text.parse().ok()?;
            TimeZone::UTC.to_timestamp(date).ok()?
        }
    };
    let milliseconds = date.as_nanosecond().div_euclid(1_000_000);
    i64::try_from(milliseconds + cycles * CYCLE).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_date_returns() {
        for (milliseconds, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
            (1_798_709_400_123, "2026-12-31T09:30:00.123Z"),
            (253_402_300_799_999, "9999-12-31T23:59:59.999Z"),
            (253_402_300_800_000, "+010000-01-01T00:00:00.000Z"),
            (-62_167_219_200_000, "0000-01-01T00:00:00.000Z"),
            (-62_167_219_200_001, "-000001-12-31T23:59:59.999Z"),
            (i64::MAX, "+292278994-08-17T07:12:55.807Z"),
            (i64::MIN, "-292275055-05-16T16:47:04.192Z"),
        ] {
            assert_eq!(write(milliseconds), text);
            assert_eq!(read(text), Some(milliseconds), "{text}");
        }
    }

    #[test]
    fn a_user_can_shorten_a_date() {
        let day = read("2026-12-31T00:00:00.000Z");
        assert_eq!(day, Some(1_798_675_200_000));
        assert_eq!(read("2026-12-31"), day);
        assert_eq!(read("2026-12-31T00:00:00"), day);
        assert_eq!(read("2026-12-31T09:00:00+09:00"), day);
        assert_eq!(read("2026-12-31T00:00:00.0009Z"), day);
        assert_eq!(read("2024-02-29"), Some(1_709_164_800_000));
        for text in [
            "",
            "2026",
            "2026-02-29",
            "12-31",
            "12026-01-01",
            "today",
            "+292278995-01-01",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
