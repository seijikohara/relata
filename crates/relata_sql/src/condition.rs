//! Decides whether a condition is true for every row.

use std::{cmp::Ordering, ops::Range};

use crate::{TokenKind, code::Code};

/// The function stops at this depth of parentheses, so that generated text cannot
/// use the whole stack.
const MAXIMUM_DEPTH: usize = 64;

/// Reports whether the condition in the range matches every row. The function
/// knows constants and comparisons of a value with itself. The result is `false`
/// for other conditions.
pub(crate) fn is_always_true(code: &Code, range: Range<usize>) -> bool {
    evaluate(code, range, MAXIMUM_DEPTH) == Some(true)
}

/// Returns the value of a condition, or `None` if the value depends on the row.
fn evaluate(code: &Code, mut range: Range<usize>, levels: usize) -> Option<bool> {
    let levels = levels.checked_sub(1)?;
    while code.is_operator(range.start, "(") && code.after_parentheses(range.start) == range.end {
        range = range.start + 1..range.end - 1;
    }
    if range.is_empty() {
        return None;
    }
    let or = |index| code.is(index, "OR") || code.word(index) == "||";
    if let Some(parts) = split(code, &range, or) {
        let mut values = parts.into_iter().map(|part| evaluate(code, part, levels));
        return any(&mut values, true);
    }
    // The "AND" of "BETWEEN" belongs to one comparison.
    let and = |index| code.is(index, "AND") || code.word(index) == "&&";
    if !range.clone().any(|index| code.is(index, "BETWEEN"))
        && let Some(parts) = split(code, &range, and)
    {
        let mut values = parts.into_iter().map(|part| evaluate(code, part, levels));
        return any(&mut values, false);
    }
    if code.is(range.start, "NOT") {
        return evaluate(code, range.start + 1..range.end, levels).map(|value| !value);
    }
    compare(code, range)
}

/// Combines the values: `decisive` if one value is decisive, or the opposite if
/// all values are known.
fn any(values: &mut dyn Iterator<Item = Option<bool>>, decisive: bool) -> Option<bool> {
    let mut result = Some(!decisive);
    for value in values {
        if value == Some(decisive) {
            return value;
        }
        result = result.and(value);
    }
    result
}

/// Divides the range at the operators outside parentheses.
fn split(
    code: &Code,
    range: &Range<usize>,
    is_operator: impl Fn(usize) -> bool,
) -> Option<Vec<Range<usize>>> {
    let depth = code.depths[range.start];
    let mut parts = Vec::new();
    let mut start = range.start;
    for index in range.clone() {
        if code.depths[index] == depth && is_operator(index) {
            parts.push(start..index);
            start = index + 1;
        }
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(start..range.end);
    Some(parts)
}

/// Returns the value of a constant, or of a comparison between two constants or
/// between a column and itself.
fn compare(code: &Code, range: Range<usize>) -> Option<bool> {
    if range.len() == 1 {
        return match code.kind(range.start)? {
            TokenKind::Number => number(code, range.start).map(|number| number != 0.0),
            _ if code.is(range.start, "TRUE") => Some(true),
            _ if code.is(range.start, "FALSE") => Some(false),
            _ => None,
        };
    }
    let depth = code.depths[range.start];
    let operators = ["=", "==", "<=>", "<>", "!=", "<=", ">=", "<", ">"];
    let is_comparison = |index: &usize| {
        code.depths[*index] == depth
            && (operators.contains(&code.word(*index)) || code.is_any(*index, &["LIKE", "ILIKE"]))
    };
    let operator = range.clone().find(is_comparison)?;
    let (left, right) = (range.start..operator, operator + 1..range.end);
    if code.is_any(operator, &["LIKE", "ILIKE"]) {
        let matches_all = right.len() == 1 && code.word(right.start) == "'%'";
        return (matches_all && !code.is(operator - 1, "NOT")).then_some(true);
    }
    let order = order(code, &left, &right)?;
    Some(match code.word(operator) {
        "=" | "==" | "<=>" => order == Ordering::Equal,
        "<>" | "!=" => order != Ordering::Equal,
        "<" => order == Ordering::Less,
        "<=" => order != Ordering::Greater,
        ">" => order == Ordering::Greater,
        _ => order != Ordering::Less,
    })
}

/// Compares the two sides of a comparison, if the text shows the result.
fn order(code: &Code, left: &Range<usize>, right: &Range<usize>) -> Option<Ordering> {
    if left.is_empty() || left.len() != right.len() {
        return None;
    }
    // A function can return another value for the second call.
    let has_call = left.clone().any(|index| code.is_operator(index, "("));
    let is_same = left
        .clone()
        .zip(right.clone())
        .all(|(left, right)| code.word(left).eq_ignore_ascii_case(code.word(right)));
    if is_same && !has_call {
        return Some(Ordering::Equal);
    }
    if left.len() > 1 {
        return None;
    }
    match (code.kind(left.start)?, code.kind(right.start)?) {
        (TokenKind::Number, TokenKind::Number) => {
            number(code, left.start)?.partial_cmp(&number(code, right.start)?)
        }
        // The order of two strings depends on the collation.
        _ => None,
    }
}

fn number(code: &Code, index: usize) -> Option<f64> {
    code.word(index).parse().ok()
}
