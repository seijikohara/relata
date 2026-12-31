//! The text for the order of the documents, such as `placed_at desc, customer.name`.

use yorozu_core::Direction;

/// The fields for the order, the most important one first.
pub type Order = Vec<(String, Direction)>;

/// The characters that end a name without quotation marks.
const SEPARATORS: [char; 2] = [',', '"'];

/// Reads the text of a user. An empty text gives the order of the database.
///
/// # Errors
///
/// Returns a sentence that explains the problem.
pub fn read(text: &str) -> Result<Order, String> {
    let mut order: Order = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (name, after) = name(rest)?;
        if order.iter().any(|(other, _)| *other == name) {
            return Err(format!("The field {name} is in the order twice."));
        }
        let end = after.find(',').unwrap_or(after.len());
        let direction = match after[..end].trim().to_ascii_lowercase().as_str() {
            "" | "asc" => Direction::Ascending,
            "desc" => Direction::Descending,
            other => {
                return Err(format!(
                    "Write asc or desc after {name}, and not {other}. A comma separates two \
                     fields."
                ));
            }
        };
        order.push((name, direction));
        rest = match after.get(end + 1..) {
            Some(next) if next.trim().is_empty() => {
                return Err("A field is missing after the comma.".to_owned());
            }
            Some(next) => next.trim_start(),
            None => "",
        };
    }
    Ok(order)
}

/// Returns the name at the start of a text, and the text after it.
fn name(text: &str) -> Result<(String, &str), String> {
    let Some(quoted) = text.strip_prefix('"') else {
        let is_end = |part: char| part.is_whitespace() || SEPARATORS.contains(&part);
        let end = text.find(is_end).unwrap_or(text.len());
        if end == 0 {
            return Err("The name of a field is missing.".to_owned());
        }
        return Ok((text[..end].to_owned(), &text[end..]));
    };
    let mut name = String::new();
    let mut characters = quoted.char_indices();
    while let Some((position, character)) = characters.next() {
        match character {
            '"' if name.is_empty() => break,
            '"' => return Ok((name, &quoted[position + 1..])),
            '\\' => name.extend(characters.next().map(|(_, character)| character)),
            other => name.push(other),
        }
    }
    Err("The name of a field needs a second quotation mark.".to_owned())
}

/// Writes the text that [`read`] understands.
pub fn write(order: &[(String, Direction)]) -> String {
    let parts = order.iter().map(|(name, direction)| {
        let is_special =
            |part: char| part.is_whitespace() || part == '\\' || SEPARATORS.contains(&part);
        let name = if name.contains(is_special) {
            format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            name.clone()
        };
        match direction {
            Direction::Ascending => name,
            Direction::Descending => format!("{name} desc"),
        }
    });
    parts.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_and_the_order_are_equal() {
        let order = vec![
            ("placed_at".to_owned(), Direction::Descending),
            ("customer.name".to_owned(), Direction::Ascending),
            ("a, \"b\" \\".to_owned(), Direction::Descending),
        ];
        let text = write(&order);
        assert!(
            text.starts_with("placed_at desc, customer.name, \""),
            "{text}"
        );
        assert_eq!(read(&text), Ok(order));
        assert_eq!(read("  "), Ok(Vec::new()));
        let mixed = read("a ASC,b  DESC").unwrap();
        assert_eq!(write(&mixed), "a, b desc");
    }

    #[test]
    fn a_wrong_text_has_an_explanation() {
        let problem = |text: &str| read(text).unwrap_err();
        assert!(problem("a down").contains("asc or desc"));
        assert!(problem("a b, c").contains("asc or desc"));
        assert!(problem("a,").contains("after the comma"));
        assert!(problem(", a").contains("is missing"));
        assert!(problem("a, a desc").contains("twice"));
        assert!(problem("\"a").contains("quotation mark"));
        assert!(problem("\"\"").contains("quotation mark"));
    }
}
