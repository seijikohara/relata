//! Texts for numbers, times, and paths.

use std::{
    path::{MAIN_SEPARATOR, Path},
    time::Duration,
};

use jiff::{Timestamp, tz::TimeZone};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Older events show their date instead of their age.
const DATE_AFTER: i64 = 7 * DAY;

/// Returns the current time in seconds since 1970.
pub fn now() -> i64 {
    Timestamp::now().as_second()
}

/// Describes a time by its distance from now, such as "5 min" or "12 Mar 2025".
pub fn age(time: i64, now: i64) -> String {
    age_in(time, now, &TimeZone::system())
}

fn age_in(time: i64, now: i64, zone: &TimeZone) -> String {
    let distance = now - time;
    match distance {
        // The clocks of two computers can differ.
        i64::MIN..MINUTE if distance > -DAY => "now".to_owned(),
        MINUTE..HOUR => format!("{} min", distance / MINUTE),
        HOUR..DAY => format!("{} h", distance / HOUR),
        DAY..DATE_AFTER => count((distance / DAY) as usize, "day"),
        _ => {
            let year = |time| date_with("%Y", time, zone);
            let format = if year(time) == year(now) {
                "%-d %b"
            } else {
                "%-d %b %Y"
            };
            date_with(format, time, zone)
        }
    }
}

fn date_with(format: &str, time: i64, zone: &TimeZone) -> String {
    Timestamp::from_second(time)
        .map(|time| {
            time.to_zoned_datetime(zone.clone())
                .strftime(format)
                .to_string()
        })
        .unwrap_or_default()
}

/// Returns a number with its noun, such as "1 file" or "2 files".
pub fn count(number: usize, noun: &str) -> String {
    let digits = digits(number);
    match (number, noun.strip_suffix('y')) {
        (1, _) => format!("{digits} {noun}"),
        // A vowel before the last letter keeps the letter, as in "days".
        (_, Some(stem)) if !stem.ends_with(['a', 'e', 'o', 'u']) => format!("{digits} {stem}ies"),
        _ if noun.ends_with(['h', 's', 'x']) => format!("{digits} {noun}es"),
        _ => format!("{digits} {noun}s"),
    }
}

/// Returns a number with a separator between the thousands.
pub fn digits(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Returns whether JSON has a form for a number. `NaN` and an infinite number have none.
pub fn is_json_number(number: &str) -> bool {
    serde_json::from_str::<serde_json::Number>(number).is_ok()
}

/// Returns a path with `~` instead of the home folder.
pub fn path(path: &Path) -> String {
    std::env::home_dir()
        .and_then(|home| {
            let rest = path.strip_prefix(home).ok()?;
            Some(if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~{MAIN_SEPARATOR}{}", rest.display())
            })
        })
        .unwrap_or_else(|| path.display().to_string())
}

/// Returns the text of a duration, such as "840 ms" or "2.4 s".
pub fn duration(duration: Duration) -> String {
    match duration.as_millis() {
        0 => "<1 ms".to_owned(),
        millis @ 1..1_000 => format!("{millis} ms"),
        1_000..60_000 => format!("{:.1} s", duration.as_secs_f64()),
        _ => {
            let seconds = duration.as_secs();
            format!("{} min {} s", seconds / 60, seconds % 60)
        }
    }
}

/// Returns a rounded number for a narrow column, such as "950" or "12.4K".
pub fn rough(number: u64) -> String {
    let scaled = |divisor: f64, unit: &str| {
        let value = number as f64 / divisor;
        let text = if value < 99.95 {
            format!("{value:.1}")
        } else {
            format!("{value:.0}")
        };
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    match number {
        0..1_000 => number.to_string(),
        1_000..999_500 => scaled(1e3, "K"),
        999_500..999_500_000 => scaled(1e6, "M"),
        _ => scaled(1e9, "B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 31 December 2026, 12:00 UTC.
    const NOW: i64 = 1_798_718_400;

    fn age_utc(distance: i64) -> String {
        age_in(NOW - distance, NOW, &TimeZone::UTC)
    }

    #[test]
    fn recent_times_are_distances() {
        assert_eq!(age_utc(0), "now");
        assert_eq!(age_utc(59), "now");
        assert_eq!(age_utc(-30), "now");
        assert_eq!(age_utc(MINUTE), "1 min");
        assert_eq!(age_utc(HOUR - 1), "59 min");
        assert_eq!(age_utc(DAY - 1), "23 h");
        assert_eq!(age_utc(DAY), "1 day");
        assert_eq!(age_utc(6 * DAY), "6 days");
    }

    #[test]
    fn earlier_times_are_dates() {
        assert_eq!(age_utc(DATE_AFTER), "24 Dec");
        assert_eq!(age_utc(400 * DAY), "26 Nov 2025");
        assert_eq!(age_utc(-2 * DAY), "2 Jan 2027");
    }

    #[test]
    fn numbers_have_a_noun() {
        assert_eq!(count(0, "file"), "0 files");
        assert_eq!(count(1, "file"), "1 file");
        assert_eq!(count(12_345, "commit"), "12,345 commits");
        assert_eq!(count(2, "branch"), "2 branches");
        assert_eq!(count(3, "repository"), "3 repositories");
        assert_eq!(count(3, "day"), "3 days");
        assert_eq!(count(2, "stash"), "2 stashes");
    }

    #[test]
    fn digits_have_separators() {
        assert_eq!(digits(999), "999");
        assert_eq!(digits(1_000), "1,000");
        assert_eq!(digits(1_234_567), "1,234,567");
    }

    #[test]
    fn durations_have_a_unit() {
        let text = |millis| duration(Duration::from_millis(millis));
        assert_eq!(text(0), "<1 ms");
        assert_eq!(text(999), "999 ms");
        assert_eq!(text(2_449), "2.4 s");
        assert_eq!(text(61_000), "1 min 1 s");
    }

    #[test]
    fn rough_numbers_are_short() {
        assert_eq!(rough(999), "999");
        assert_eq!(rough(1_000), "1K");
        assert_eq!(rough(12_449), "12.4K");
        assert_eq!(rough(999_499), "999K");
        assert_eq!(rough(999_500), "1M");
        assert_eq!(rough(4_200_000_000), "4.2B");
    }

    #[test]
    fn the_home_folder_is_short() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(path(&home), "~");
        assert_eq!(path(&home.join("work/app")), "~/work/app");
        assert_eq!(path(Path::new("/tmp")), "/tmp");
    }

    #[test]
    fn some_numbers_have_no_form_in_json() {
        for number in ["0", "-1.50", "1e400", "123456789012345678901234567890"] {
            assert!(is_json_number(number), "{number}");
        }
        for number in ["NaN", "inf", "-Infinity", ""] {
            assert!(!is_json_number(number), "{number}");
        }
    }
}
