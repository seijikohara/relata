//! The way from a value to one of its parts, such as `customer.address[0].city`.

use yorozu_core::Data;

/// A step from a value to one of its parts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The name of a field of a document, or of a property of a node.
    Field(String),
    /// The position in a list or in a path of a graph, starting at 0.
    Element(usize),
}

/// Returns the step to a part of a value by the position of the part.
pub fn step(data: &Data, index: usize) -> Option<Step> {
    match data {
        Data::Array(_) | Data::Path(_) => Some(Step::Element(index)),
        _ => data
            .fields()?
            .get(index)
            .map(|(name, _)| Step::Field(name.clone())),
    }
}

/// Returns a part of a value by its position.
pub fn part(data: &Data, index: usize) -> Option<&Data> {
    match data {
        Data::Array(parts) | Data::Path(parts) => parts.get(index),
        _ => data.fields()?.get(index).map(|(_, value)| value),
    }
}

/// Writes a path. A name that is not a word has quotation marks, as in `a["b c"]`.
pub fn text(path: &[Step]) -> String {
    let mut text = String::new();
    for step in path {
        match step {
            Step::Element(index) => text.push_str(&format!("[{index}]")),
            Step::Field(name) if is_word(name) => {
                if !text.is_empty() {
                    text.push('.');
                }
                text.push_str(name);
            }
            Step::Field(name) => {
                text.push_str(&format!("[{}]", Data::text(name).to_text()));
            }
        }
    }
    text
}

fn is_word(name: &str) -> bool {
    let is_part =
        |character: char| character.is_alphanumeric() || matches!(character, '_' | '$' | '-');
    !name.is_empty() && name.chars().all(is_part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str) -> Step {
        Step::Field(name.to_owned())
    }

    #[test]
    fn a_path_has_dots_and_positions() {
        let path = [
            field("customer"),
            field("address"),
            Step::Element(0),
            field("city"),
        ];
        assert_eq!(text(&path), "customer.address[0].city");
        assert_eq!(text(&[Step::Element(2), field("_id")]), "[2]._id");
        assert_eq!(text(&[]), "");
    }

    #[test]
    fn an_unusual_name_has_quotation_marks() {
        assert_eq!(text(&[field("a.b"), field("c")]), r#"["a.b"].c"#);
        assert_eq!(text(&[field("a"), field("")]), r#"a[""]"#);
        assert_eq!(text(&[field("say \"hi\"")]), r#"["say \"hi\""]"#);
        assert_eq!(
            text(&[field("都市"), field("first-name")]),
            "都市.first-name"
        );
    }

    #[test]
    fn a_part_has_a_position() {
        let data = Data::parse("{a: [1, 2]}").unwrap();
        assert_eq!(step(&data, 0), Some(field("a")));
        let list = part(&data, 0).unwrap();
        assert_eq!(step(list, 1), Some(Step::Element(1)));
        assert_eq!(part(list, 1), Some(&Data::integer(2)));
        assert_eq!(part(list, 2), None);
        assert_eq!(part(&Data::Null, 0), None);
    }
}
