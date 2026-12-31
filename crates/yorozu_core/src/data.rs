//! The values of databases without SQL.

mod parse;
mod write;

use crate::Value;

pub(crate) use parse::Reader;
pub use parse::SyntaxProblem;

/// The named values of a document, in the order of the database.
pub type Fields = Vec<(String, Data)>;

/// A value in a document: JSON with exact numbers, ordered fields, and the types that
/// JSON does not have.
///
/// [`Data::parse`] reads the text of a user, and [`Data::to_text`] writes it. The text
/// is JSON. A value of another type looks like the call of a function, for example
/// `ObjectId("6774a1c0e5b2f3a4d5c6b7a8")`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// The missing value.
    Null,
    /// A truth value.
    Bool(bool),
    /// A number with all digits. The text has a decimal point or an exponent if the
    /// database stores a floating-point number. The texts `NaN`, `Infinity`, and
    /// `-Infinity` are also possible.
    Number(String),
    /// A text.
    Text(String),
    /// The elements of a list.
    Array(Vec<Data>),
    /// The fields of a document.
    Object(Fields),
    /// A value of a type that JSON does not have.
    Typed(Typed),
    /// A node of a graph.
    Node(Box<Node>),
    /// A relationship of a graph.
    Relationship(Box<Relationship>),
    /// A path of a graph: a node, and then a relationship and a node for each step.
    Path(Vec<Data>),
}

/// A value of a type that JSON does not have, such as `Timestamp(1767139200, 1)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    /// The name of the type in the language of the database, such as `ObjectId`.
    pub name: String,
    /// The parts of the value.
    pub arguments: Vec<Data>,
}

/// A node of a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The identifier that the database assigned.
    pub id: String,
    /// The labels.
    pub labels: Vec<String>,
    /// The properties.
    pub properties: Fields,
}

/// A relationship between two nodes of a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relationship {
    /// The identifier that the database assigned.
    pub id: String,
    /// The name of the type, such as `BOUGHT`.
    pub kind: String,
    /// The identifier of the first node.
    pub start: String,
    /// The identifier of the second node.
    pub end: String,
    /// The properties.
    pub properties: Fields,
}

impl Data {
    /// Creates a text.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// Creates a number.
    pub fn integer(number: impl Into<i128>) -> Self {
        Self::Number(number.into().to_string())
    }

    /// Creates a value of a type that JSON does not have.
    pub fn typed(name: impl Into<String>, arguments: impl IntoIterator<Item = Self>) -> Self {
        Self::Typed(Typed {
            name: name.into(),
            arguments: arguments.into_iter().collect(),
        })
    }

    /// Returns the field of an object.
    pub fn get(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => field(fields, name),
            _ => None,
        }
    }

    /// Returns the named values of an object, of a node, or of a relationship.
    pub fn fields(&self) -> Option<&Fields> {
        match self {
            Self::Object(fields) => Some(fields),
            Self::Node(node) => Some(&node.properties),
            Self::Relationship(relationship) => Some(&relationship.properties),
            _ => None,
        }
    }

    /// Returns the text of a text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Returns the number if it is an integer.
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Number(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// Returns the name of the type for the screen, such as `Object` or `ObjectId`.
    pub fn type_name(&self) -> &str {
        match self {
            Self::Null => "Null",
            Self::Bool(_) => "Boolean",
            Self::Number(_) => "Number",
            Self::Text(_) => "Text",
            Self::Array(_) => "Array",
            Self::Object(_) => "Object",
            Self::Typed(typed) => &typed.name,
            Self::Node(_) => "Node",
            Self::Relationship(_) => "Relationship",
            Self::Path(_) => "Path",
        }
    }

    /// Returns the number of the parts, or `None` for a value without parts.
    pub fn count(&self) -> Option<usize> {
        match self {
            Self::Array(parts) | Self::Path(parts) => Some(parts.len()),
            Self::Object(fields) => Some(fields.len()),
            Self::Node(node) => Some(node.properties.len()),
            Self::Relationship(relationship) => Some(relationship.properties.len()),
            _ => None,
        }
    }

    /// Returns the value for a cell of a table.
    ///
    /// A value with parts becomes JSON. A type with one text, such as `ObjectId`, becomes
    /// this text. [`Self::type_name`] keeps the difference.
    pub fn cell(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(value) => Value::Bool(*value),
            Self::Number(text) => match text.parse() {
                Ok(number) => Value::Integer(number),
                Err(_) => Value::Decimal(text.clone()),
            },
            Self::Text(text) => Value::Text(text.clone()),
            Self::Typed(typed) => match typed.arguments.as_slice() {
                [Self::Text(text)] => Value::Text(text.clone()),
                _ => Value::Text(self.to_text()),
            },
            Self::Array(_) | Self::Object(_) => Value::Json(self.to_text()),
            Self::Node(_) | Self::Relationship(_) | Self::Path(_) => Value::Text(self.summary()),
        }
    }

    /// Describes a part of a graph in one line, such as `(:Customer {name: "Mina"})`.
    fn summary(&self) -> String {
        let properties = |fields: &Fields| match fields.is_empty() {
            true => String::new(),
            false => format!(" {}", Self::Object(fields.clone()).to_text()),
        };
        match self {
            Self::Node(node) => {
                let labels = node.labels.iter().map(|label| format!(":{label}"));
                let labels: String = labels.collect();
                format!("({labels}{})", properties(&node.properties))
            }
            Self::Relationship(relationship) => {
                let properties = properties(&relationship.properties);
                format!("[:{}{properties}]", relationship.kind)
            }
            Self::Path(parts) => {
                let parts: Vec<String> = parts.iter().map(Self::summary).collect();
                parts.join("–")
            }
            _ => self.to_text(),
        }
    }
}

/// Returns a value by its name. The first one counts if a document has the name twice.
pub fn field<'a>(fields: &'a Fields, name: &str) -> Option<&'a Data> {
    fields
        .iter()
        .find_map(|(field, value)| (field == name).then_some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_keeps_simple_values() {
        assert_eq!(Data::integer(7).cell(), Value::Integer(7));
        let decimal = Data::Number("1.10".to_owned());
        assert_eq!(decimal.cell(), Value::Decimal("1.10".to_owned()));
        let id = Data::typed("ObjectId", [Data::text("6774")]);
        assert_eq!(id.cell(), Value::Text("6774".to_owned()));
        assert_eq!(id.type_name(), "ObjectId");
        let list = Data::Array(vec![Data::integer(1), Data::Null]);
        assert_eq!(list.cell(), Value::Json("[1, null]".to_owned()));
    }

    #[test]
    fn a_part_of_a_graph_has_a_summary() {
        let node = |id: &str, name: &str| {
            Data::Node(Box::new(Node {
                id: id.to_owned(),
                labels: vec!["Customer".to_owned()],
                properties: vec![("name".to_owned(), Data::text(name))],
            }))
        };
        let step = Data::Relationship(Box::new(Relationship {
            id: "5".to_owned(),
            kind: "KNOWS".to_owned(),
            start: "1".to_owned(),
            end: "2".to_owned(),
            properties: Vec::new(),
        }));
        let path = Data::Path(vec![node("1", "Mina"), step, node("2", "Jun")]);
        assert_eq!(
            path.cell(),
            Value::Text(
                r#"(:Customer {"name": "Mina"})–[:KNOWS]–(:Customer {"name": "Jun"})"#.to_owned()
            )
        );
        assert_eq!(path.count(), Some(3));
    }
}
