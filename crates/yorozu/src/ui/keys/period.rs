//! Reads the time until the server deletes a key.

use std::time::Duration;

use crate::format;

/// The longest time. The server rejects a time that its clock cannot count.
const MAX_DAYS: u64 = 36_500;

const EXAMPLE: &str = "Write a time such as 30 min or 1 h 30 min.";

/// Reads a time such as `30 min` or `1 h 30 min`.
///
/// # Errors
///
/// Returns an explanation if the text is not a time that the server accepts.
pub fn parse(text: &str) -> Result<Duration, String> {
    let longest = Duration::from_secs(MAX_DAYS * 86_400);
    let too_long = || {
        format!(
            "A key can stay for {} at most.",
            format::count(MAX_DAYS as usize, "day")
        )
    };
    let mut total = Duration::ZERO;
    let mut rest = text.trim();
    if rest.is_empty() {
        return Err(EXAMPLE.to_owned());
    }
    while !rest.is_empty() {
        let end = rest.find(|character: char| !character.is_ascii_digit());
        let (number, after) = rest.split_at(end.unwrap_or(rest.len()));
        if number.is_empty() {
            return Err(EXAMPLE.to_owned());
        }
        let after = after.trim_start();
        let end = after.find(|character: char| !character.is_alphabetic());
        let (unit, after) = after.split_at(end.unwrap_or(after.len()));
        let unit = match unit.to_lowercase().as_str() {
            "ms" => Duration::from_millis(1),
            "s" | "sec" | "second" | "seconds" => Duration::from_secs(1),
            "m" | "min" | "minute" | "minutes" => Duration::from_secs(60),
            "h" | "hour" | "hours" => Duration::from_secs(3_600),
            "d" | "day" | "days" => Duration::from_secs(86_400),
            "" if after.is_empty() => {
                return Err(format!("Write a unit after {number}, such as min or h."));
            }
            "" => return Err(EXAMPLE.to_owned()),
            _ => return Err(format!("{unit} is not a unit. Use ms, s, min, h, or d.")),
        };
        // A number with too many digits is too long with every unit.
        let number: u32 = number.parse().map_err(|_| too_long())?;
        total = unit
            .checked_mul(number)
            .and_then(|time| total.checked_add(time))
            .filter(|total| *total <= longest)
            .ok_or_else(too_long)?;
        rest = after.trim_start();
    }
    if total.is_zero() {
        return Err("The time must be longer than 0.".to_owned());
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::changes::period;

    #[test]
    fn a_period_has_numbers_with_units() {
        for (text, seconds) in [
            ("30 min", 1_800),
            ("30min", 1_800),
            (" 1 h 30 min ", 5_400),
            ("1h30m", 5_400),
            ("2 days", 172_800),
            ("1 Day 1 hour 1 minute 1 second", 90_061),
            ("90 s", 90),
        ] {
            assert_eq!(parse(text), Ok(Duration::from_secs(seconds)), "{text}");
        }
        assert_eq!(parse("250 ms"), Ok(Duration::from_millis(250)));
    }

    #[test]
    fn the_text_of_a_period_returns() {
        for seconds in [5, 60, 90, 3_600, 5_400, 86_400 * 30] {
            let time = Duration::from_secs(seconds);
            assert_eq!(parse(&period(time)), Ok(time));
        }
    }

    #[test]
    fn a_wrong_period_has_an_explanation() {
        for (text, expected) in [
            ("", "30 min"),
            ("30", "unit"),
            ("min", "30 min"),
            ("5 weeks", "weeks"),
            ("-5 min", "30 min"),
            ("1.5 h", "30 min"),
            ("0 s", "longer"),
            ("99999999999999999999 d", "36,500"),
            ("18446744073709551615 d", "36,500"),
            ("40000 d", "36,500"),
        ] {
            let problem = parse(text).unwrap_err();
            assert!(problem.contains(expected), "{text}: {problem}");
        }
    }
}
