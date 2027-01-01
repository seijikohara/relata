//! Writes conditions for the values that the user sees.

use scylla::cluster::metadata::{ColumnType, NativeType};

use super::{
    cql::name,
    literal,
    value::{BLOB, DATE, DURATION, INET, TIME, TIMESTAMP, UUID},
};
use crate::Data;

/// Writes the condition for the rows with a value of a column, in CQL.
///
/// `is_partition_key` tells that the column is the complete partition key, so that the server
/// finds the rows with the condition alone. Otherwise, the server can need to compare all rows,
/// so the condition permits it with `ALLOW FILTERING`.
///
/// Returns nothing for null and for a missing value, because CQL has no condition for them.
/// Collections, tuples, and user-defined types have no condition either, because the value does
/// not tell its complete type.
///
/// ```
/// use yorozu_core::{Data, store::cassandra::write_condition};
///
/// let paid = Data::text("paid");
/// let condition = write_condition("status", Some(&paid), false);
/// assert_eq!(condition.unwrap(), "status = 'paid' ALLOW FILTERING");
/// assert_eq!(write_condition("status", None, false), None);
/// ```
#[must_use]
pub fn write_condition(
    column: &str,
    value: Option<&Data>,
    is_partition_key: bool,
) -> Option<String> {
    let value = value?;
    let literal = literal::write(value, &ColumnType::Native(native_type(value)?)).ok()?;
    let end = if is_partition_key {
        ""
    } else {
        " ALLOW FILTERING"
    };
    Some(format!("{} = {literal}{end}", name(column)))
}

/// Returns a type with the same literals as the type of the column.
fn native_type(value: &Data) -> Option<NativeType> {
    Some(match value {
        Data::Bool(_) => NativeType::Boolean,
        // Only a floating-point number has a name, such as `NaN`.
        Data::Number(number) if number.ends_with(|last: char| last.is_ascii_alphabetic()) => {
            NativeType::Double
        }
        Data::Number(_) => NativeType::Decimal,
        Data::Text(_) => NativeType::Text,
        Data::Typed(typed) => match typed.name.as_str() {
            UUID => NativeType::Uuid,
            TIMESTAMP => NativeType::Timestamp,
            DATE => NativeType::Date,
            TIME => NativeType::Time,
            DURATION => NativeType::Duration,
            INET => NativeType::Inet,
            BLOB => NativeType::Blob,
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{super::filter, *};

    #[test]
    fn a_condition_has_the_form_of_its_value() {
        for (column, value, condition) in [
            ("status", r#""it's; --""#, "status = 'it''s; --'"),
            ("first name", r#""a""#, "\"first name\" = 'a'"),
            ("Status", "true", "\"Status\" = true"),
            // The word has a meaning in the language.
            ("order", "-1.50", "\"order\" = -1.50"),
            ("score", "NaN", "score = NaN"),
            (
                "big",
                "123456789012345678901234567890",
                "big = 123456789012345678901234567890",
            ),
            (
                "id",
                r#"UUID("6774a1c0-0000-4000-8000-00000000000A")"#,
                "id = 6774a1c0-0000-4000-8000-00000000000a",
            ),
            ("day", r#"Date("2027-01-01")"#, "day = '2027-01-01'"),
            ("bytes", r#"Blob("0xCAFE")"#, "bytes = 0xcafe"),
        ] {
            let value = Data::parse(value).unwrap();
            let key = write_condition(column, Some(&value), true).unwrap();
            assert_eq!(key.to_lowercase(), condition.to_lowercase());
            assert!(!filter::read(&key).unwrap().allows_filtering());
            let other = write_condition(column, Some(&value), false).unwrap();
            assert_eq!(other, format!("{key} ALLOW FILTERING"));
            let read = filter::read(&other).unwrap();
            assert!(read.allows_filtering());
            assert_eq!(read.restriction(), key);
        }
    }

    #[test]
    fn a_value_without_a_form_has_no_condition() {
        assert_eq!(write_condition("a", None, true), None);
        for text in [
            "null",
            "[1]",
            "{a: 1}",
            "Set([1])",
            "Map([[1, 2]])",
            "Tuple([1])",
            "Empty()",
            r#"UUID("x")"#,
        ] {
            let value = Data::parse(text).unwrap();
            assert_eq!(write_condition("a", Some(&value), false), None, "{text}");
        }
    }
}
