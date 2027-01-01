//! Writes conditions for the values that the user sees.

use super::partiql;
use crate::Data;

/// Writes the condition for the items with a value of an attribute, in PartiQL. `None` means
/// that an item does not have the attribute, which is different from the value `NULL`.
///
/// Returns nothing for a value with binary parts, because PartiQL has no form for them.
///
/// ```
/// use yorozu_core::{Data, store::dynamodb::write_condition};
///
/// let condition = write_condition("status", Some(&Data::text("paid")));
/// assert_eq!(condition.unwrap(), "\"status\" = 'paid'");
/// assert_eq!(write_condition("status", None).unwrap(), "\"status\" IS MISSING");
/// ```
#[must_use]
pub fn write_condition(attribute: &str, value: Option<&Data>) -> Option<String> {
    let condition = partiql::condition(attribute, value);
    (!partiql::has_parameter(&condition)).then_some(condition)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_has_the_form_of_its_value() {
        for (name, value, condition) in [
            ("status", "'it''s'", r#""status" = 'it''''s'"#),
            ("first name", "'a'", r#""first name" = 'a'"#),
            // The word has a meaning in the language.
            ("order", "1.50", r#""order" = 1.50"#),
            ("a\"b?", "true", r#""a""b?" = TRUE"#),
            ("note", "null", r#""note" IS NULL"#),
            ("text", "'why?'", r#""text" = 'why?'"#),
            ("tags", r#"StringSet(["a"])"#, r#""tags" = <<'a'>>"#),
            ("parts", "[1, {b: null}]", r#""parts" = [1, {'b': NULL}]"#),
        ] {
            let value = match value.strip_prefix('\'') {
                Some(text) => Data::text(text.strip_suffix('\'').unwrap()),
                None => Data::parse(value).unwrap(),
            };
            let written = write_condition(name, Some(&value)).unwrap();
            assert_eq!(written, condition);
            assert_eq!(partiql::check(&written), Ok(()), "{written}");
        }
        assert_eq!(write_condition("a b", None).unwrap(), r#""a b" IS MISSING"#);
    }

    #[test]
    fn a_binary_value_has_no_condition() {
        for text in [
            r#"Binary("AA==")"#,
            r#"BinarySet(["AA=="])"#,
            r#"[1, {a: Binary("AA==")}]"#,
        ] {
            let value = Data::parse(text).unwrap();
            assert_eq!(write_condition("a", Some(&value)), None, "{text}");
        }
    }
}
