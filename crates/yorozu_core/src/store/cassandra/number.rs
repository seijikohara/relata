//! Writes the numbers of Cassandra with all digits.

/// The digits of a block. The largest block fits into 32 bits.
const BLOCK_DIGITS: usize = 9;
const BLOCK: u64 = 1_000_000_000;
/// The largest exponent that a decimal number writes with zeros after its point.
const MAX_ZEROS: i64 = 6;

/// Writes an integer that the server stores as a big-endian two's complement.
pub(super) fn integer(bytes: &[u8]) -> String {
    let (is_negative, digits) = digits(bytes);
    let sign = if is_negative { "-" } else { "" };
    format!("{sign}{digits}")
}

/// Writes the number `unscaled * 10^-scale`. The text keeps the scale, so `1.50` and `1.5` are
/// different. The form is the one that the server reads as the same number and scale.
pub(super) fn decimal(unscaled: &[u8], scale: i32) -> String {
    let (is_negative, digits) = digits(unscaled);
    let sign = if is_negative { "-" } else { "" };
    let scale = i64::from(scale);
    let length = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let exponent = length - 1 - scale;
    if scale == 0 {
        return format!("{sign}{digits}");
    }
    if scale > 0 && exponent >= -MAX_ZEROS {
        let zeros = usize::try_from(scale + 1 - length).unwrap_or(0);
        let digits = format!("{}{digits}", "0".repeat(zeros));
        let point = digits.len() - usize::try_from(scale).unwrap_or(0);
        let (whole, fraction) = digits.split_at(point);
        return format!("{sign}{whole}.{fraction}");
    }
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    format!("{sign}{first}{point}{rest}E{exponent:+}")
}

/// Writes a floating-point number with the fewest digits that give the same number.
pub(super) fn double(number: f64) -> String {
    special(number).unwrap_or_else(|| format!("{number:?}"))
}

/// Writes a floating-point number with the fewest digits that give the same number.
pub(super) fn float(number: f32) -> String {
    special(number.into()).unwrap_or_else(|| format!("{number:?}"))
}

fn special(number: f64) -> Option<String> {
    let name = match number {
        number if number.is_nan() => "NaN",
        f64::INFINITY => "Infinity",
        f64::NEG_INFINITY => "-Infinity",
        _ => return None,
    };
    Some(name.to_owned())
}

/// Returns whether the number is negative, and the digits without a sign.
fn digits(bytes: &[u8]) -> (bool, String) {
    let is_negative = bytes.first().is_some_and(|first| first & 0x80 != 0);
    // The absolute value in blocks of 32 bits, the most important one first.
    let mut blocks: Vec<u32> = bytes
        .rchunks(4)
        .rev()
        .map(|chunk| {
            let start = if is_negative { u32::MAX } else { 0 };
            chunk
                .iter()
                .fold(start, |block, byte| block << 8 | u32::from(*byte))
        })
        .collect();
    if is_negative {
        let mut carry = true;
        for block in blocks.iter_mut().rev() {
            (*block, carry) = (!*block).overflowing_add(carry.into());
        }
        if carry {
            blocks.insert(0, 1);
        }
    }
    let mut parts = Vec::new();
    let mut start = 0;
    while start < blocks.len() {
        let mut rest = 0;
        for block in &mut blocks[start..] {
            let value = rest << 32 | u64::from(*block);
            // The rest is smaller than the divisor, so the result fits into 32 bits.
            *block = u32::try_from(value / BLOCK).unwrap_or_default();
            rest = value % BLOCK;
        }
        parts.push(rest);
        start += blocks[start..]
            .iter()
            .take_while(|block| **block == 0)
            .count();
    }
    let mut text = parts.pop().unwrap_or_default().to_string();
    for part in parts.iter().rev() {
        text.push_str(&format!("{part:0BLOCK_DIGITS$}"));
    }
    (is_negative, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_keeps_all_digits() {
        for number in [
            0,
            1,
            -1,
            127,
            128,
            -128,
            -129,
            999_999_999,
            1_000_000_000,
            4_294_967_296,
            -4_294_967_296,
            i64::MAX.into(),
            i64::MIN.into(),
            1_000_000_000_000_000_000_000_000_001,
            i128::MAX,
            i128::MIN,
        ] {
            let number: i128 = number;
            assert_eq!(integer(&number.to_be_bytes()), number.to_string());
        }
        // The server sends the fewest bytes.
        assert_eq!(integer(&[0x80]), "-128");
        assert_eq!(integer(&[0, 0x80]), "128");
        assert_eq!(integer(&[0xff, 0, 0, 0, 0]), "-4294967296");
        assert_eq!(integer(&[]), "0");
        let large = [&[1][..], &[0; 32]].concat();
        assert_eq!(
            integer(&large),
            "115792089237316195423570985008687907853269984665640564039457584007913129639936"
        );
    }

    #[test]
    fn a_decimal_number_keeps_its_scale() {
        for (unscaled, scale, text) in [
            (150, 2, "1.50"),
            (-5, 1, "-0.5"),
            (0, 0, "0"),
            (0, 2, "0.00"),
            (1, 6, "0.000001"),
            (1, 7, "1E-7"),
            (-123, 10, "-1.23E-8"),
            (1, -3, "1E+3"),
            (1_234, -3, "1.234E+6"),
            (7, i32::MAX, "7E-2147483647"),
            (7, i32::MIN, "7E+2147483648"),
        ] {
            let unscaled: i64 = unscaled;
            assert_eq!(decimal(&unscaled.to_be_bytes(), scale), text);
        }
    }

    #[test]
    fn a_floating_point_number_returns_with_the_same_bits() {
        for number in [0.0, -0.0, 0.1, 1e300, 5e-324, f64::MAX, 1.0 / 3.0, 100.0] {
            let text = double(number);
            assert_eq!(text.parse::<f64>().unwrap().to_bits(), number.to_bits());
            assert!(text.contains(['.', 'e']), "{text}");
        }
        assert_eq!(float(0.1), "0.1");
        assert_eq!(float(f32::MAX), "3.4028235e38");
        assert_eq!(float(f32::NAN), "NaN");
        assert_eq!(double(f64::INFINITY), "Infinity");
        assert_eq!(float(f32::NEG_INFINITY), "-Infinity");
    }
}
