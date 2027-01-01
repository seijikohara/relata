//! Compares the values of items, and checks the conditions of a statement.

use std::cmp::Ordering;

use serde_json::Value;

use super::table::Item;

/// The fields of the JSON that contain a set. The parts of a set have no order.
const SETS: [&str; 3] = ["SS", "NS", "BS"];

/// The names from an attribute to a value inside of maps.
pub type Path = Vec<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

#[derive(Clone, Debug)]
pub enum Condition {
    All(Vec<Condition>),
    Any(Vec<Condition>),
    Not(Box<Condition>),
    Compare(Path, Operator, Value),
    Between(Path, Value, Value),
    In(Path, Vec<Value>),
    IsNull(Path),
    IsMissing(Path),
    BeginsWith(Path, Value),
    Contains(Path, Value),
}

impl Condition {
    pub fn accepts(&self, item: &Item) -> bool {
        let compare = |path: &Path, operator: Operator, limit: &Value| {
            find(item, path).is_some_and(|value| operator.accepts(value, limit))
        };
        match self {
            Self::All(parts) => parts.iter().all(|part| part.accepts(item)),
            Self::Any(parts) => parts.iter().any(|part| part.accepts(item)),
            Self::Not(part) => !part.accepts(item),
            Self::Compare(path, operator, limit) => compare(path, *operator, limit),
            Self::Between(path, first, last) => {
                compare(path, Operator::GreaterOrEqual, first)
                    && compare(path, Operator::LessOrEqual, last)
            }
            Self::In(path, values) => values
                .iter()
                .any(|value| compare(path, Operator::Equal, value)),
            Self::IsNull(path) => find(item, path).is_some_and(|value| value.get("NULL").is_some()),
            Self::IsMissing(path) => find(item, path).is_none(),
            Self::BeginsWith(path, start) => {
                let text = find(item, path).and_then(|value| value["S"].as_str());
                let start = start["S"].as_str();
                text.zip(start)
                    .is_some_and(|(text, start)| text.starts_with(start))
            }
            Self::Contains(path, part) => {
                find(item, path).is_some_and(|value| contains(value, part))
            }
        }
    }

    /// Returns the only value that an attribute can have.
    pub fn equality(&self, name: &str) -> Option<&Value> {
        match self {
            Self::All(parts) => parts.iter().find_map(|part| part.equality(name)),
            Self::Compare(path, Operator::Equal, value) => (path == &[name]).then_some(value),
            _ => None,
        }
    }
}

impl Operator {
    fn accepts(self, value: &Value, limit: &Value) -> bool {
        let order = compare(value, limit);
        match self {
            Self::Equal => is_equal(value, limit),
            Self::NotEqual => !is_equal(value, limit),
            Self::Less => order.is_some_and(Ordering::is_lt),
            Self::LessOrEqual => order.is_some_and(Ordering::is_le),
            Self::Greater => order.is_some_and(Ordering::is_gt),
            Self::GreaterOrEqual => order.is_some_and(Ordering::is_ge),
        }
    }
}

fn find<'a>(item: &'a Item, path: &Path) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let value = item.get(first)?;
    rest.iter()
        .try_fold(value, |value, name| value["M"].get(name))
}

fn contains(value: &Value, part: &Value) -> bool {
    if let (Some(text), Some(part)) = (value["S"].as_str(), part["S"].as_str()) {
        return text.contains(part);
    }
    if let Some(parts) = value["L"].as_array() {
        return parts.iter().any(|value| is_equal(value, part));
    }
    let sets = [("SS", "S"), ("NS", "N")];
    sets.iter().any(|(set, kind)| {
        let parts = value[*set].as_array();
        parts.is_some_and(|parts| parts.iter().any(|value| *value == part[*kind]))
    })
}

/// Returns the number of a value. The numbers of the shop have few digits, so a
/// floating-point number is exact enough.
fn number(value: &Value) -> Option<f64> {
    value["N"].as_str()?.parse().ok()
}

/// Compares two values. Only texts and numbers have an order.
pub fn compare(left: &Value, right: &Value) -> Option<Ordering> {
    match (left["S"].as_str(), right["S"].as_str()) {
        (Some(left), Some(right)) => Some(left.cmp(right)),
        _ => number(left)?.partial_cmp(&number(right)?),
    }
}

pub fn is_equal(left: &Value, right: &Value) -> bool {
    if let (Some(left), Some(right)) = (number(left), number(right)) {
        return left == right;
    }
    if let (Some(left), Some(right)) = (left["L"].as_array(), right["L"].as_array()) {
        let mut parts = left.iter().zip(right);
        return left.len() == right.len() && parts.all(|(left, right)| is_equal(left, right));
    }
    if let (Some(left), Some(right)) = (left["M"].as_object(), right["M"].as_object()) {
        let mut fields = left.iter();
        return left.len() == right.len()
            && fields.all(|(name, left)| {
                let right = right.get(name);
                right.is_some_and(|right| is_equal(left, right))
            });
    }
    for name in SETS {
        if let (Some(left), Some(right)) = (left[name].as_array(), right[name].as_array()) {
            return left.len() == right.len() && left.iter().all(|part| right.contains(part));
        }
    }
    left == right
}
