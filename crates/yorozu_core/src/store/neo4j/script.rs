//! Finds the statements in a text, and what they change.

use std::{borrow::Cow, ops::Range};

use super::words::{Kind, Token, decode, split};
use crate::{Access, SyntaxProblem};

/// The clauses that change something, or read a file of the server.
const CHANGES: [&str; 11] = [
    "create",
    "insert",
    "merge",
    "set",
    "delete",
    "remove",
    "drop",
    "foreach",
    "load",
    "terminate",
    "detach",
];
/// The first words of commands that manage the server. A variable can have the same name.
const COMMANDS: [&str; 12] = [
    "alter",
    "grant",
    "deny",
    "revoke",
    "start",
    "stop",
    "enable",
    "rename",
    "reallocate",
    "deallocate",
    "dryrun",
    "assign",
];
/// The clauses that end a condition.
const CLAUSES: [&str; 17] = [
    "return", "with", "match", "optional", "unwind", "union", "call", "yield", "order", "skip",
    "offset", "limit", "use", "finish", "filter", "let", "next",
];
/// The procedures that only read. The server also counts procedures as reading that end
/// the connections of other users, so an unknown procedure is a change.
const READING: [&str; 22] = [
    "db.awaitindex",
    "db.awaitindexes",
    "db.index.fulltext.listavailableanalyzers",
    "db.index.fulltext.querynodes",
    "db.index.fulltext.queryrelationships",
    "db.index.vector.querynodes",
    "db.index.vector.queryrelationships",
    "db.info",
    "db.labels",
    "db.ping",
    "db.propertykeys",
    "db.relationshiptypes",
    "db.schema.nodetypeproperties",
    "db.schema.reltypeproperties",
    "db.schema.visualization",
    "dbms.clientconfig",
    "dbms.components",
    "dbms.info",
    "dbms.listcapabilities",
    "dbms.listconfig",
    "dbms.listconnections",
    "tx.getmetadata",
];

/// What a statement does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Rating {
    pub access: Access,
    pub danger: Option<String>,
    /// Whether the statement saves its changes in several transactions.
    pub has_parts: bool,
}

/// The words before the first clause that select how the server runs a statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Run,
    /// The server only describes the plan.
    Explain,
    /// The server runs the statement and describes the plan.
    Profile,
    /// The statement has both words, so only the server knows whether it runs.
    Both,
}

/// Finds the statements for a selection. An empty selection gives the statement at the
/// cursor. The end of the line after a semicolon belongs to the statement.
pub(super) fn selected(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let part = text.get(selection.clone()).unwrap_or_default();
        let ranges = statements(part).into_iter();
        return ranges
            .map(|range| range.start + selection.start..range.end + selection.start)
            .collect();
    }
    let cursor = text.floor_char_boundary(selection.start);
    let statements = statements(text);
    let has_line_break = |range: Range<usize>| text[range].contains('\n');
    let next = statements.partition_point(|range| range.start <= cursor);
    let before = next.checked_sub(1).map(|index| &statements[index]);
    let found = before
        .filter(|range| cursor <= range.end || !has_line_break(range.end..cursor))
        .or_else(|| {
            let after = statements.get(next);
            after.filter(|range| !has_line_break(cursor..range.start))
        });
    found.cloned().into_iter().collect()
}

/// Finds the ranges of all statements, without the semicolons.
fn statements(text: &str) -> Vec<Range<usize>> {
    let tokens = split(text).tokens;
    let parts = tokens.split(|token| token.is_sign(';'));
    parts
        .filter_map(|part| Some(part.first()?.range.start..part.last()?.range.end))
        .collect()
}

/// Returns the mode, and the number of tokens before the first clause. A statement can
/// start with options such as `CYPHER 25 runtime=slotted`.
fn prefix(text: &str, tokens: &[Token]) -> (Mode, usize) {
    let (mut mode, mut start) = (Mode::Run, 0);
    while let Some(token) = tokens.get(start) {
        start += 1;
        if token.is(text, "explain") {
            mode = match mode {
                Mode::Run | Mode::Explain => Mode::Explain,
                Mode::Profile | Mode::Both => Mode::Both,
            };
        } else if token.is(text, "profile") {
            mode = match mode {
                Mode::Run | Mode::Profile => Mode::Profile,
                Mode::Explain | Mode::Both => Mode::Both,
            };
        } else if token.is(text, "cypher") {
            let is_version = |token: &Token| {
                let first = text[token.range.clone()].chars().next();
                first.is_some_and(|character| character.is_ascii_digit())
            };
            start += usize::from(tokens.get(start).is_some_and(is_version));
            while tokens.get(start + 1).is_some_and(|next| next.is_sign('=')) {
                start += 3;
            }
        } else {
            return (mode, start - 1);
        }
    }
    (mode, tokens.len())
}

/// Returns the mode of a statement, and its text without `EXPLAIN` and `PROFILE`. The other
/// words keep their positions.
pub(super) fn without_mode(text: &str) -> (Mode, String) {
    let tokens = split(text).tokens;
    let (mode, count) = prefix(text, &tokens);
    let mut rest = text.to_owned();
    for token in tokens[..count].iter().rev() {
        if token.is(text, "explain") || token.is(text, "profile") {
            rest.replace_range(token.range.clone(), &" ".repeat(token.range.len()));
        }
    }
    (mode, rest)
}

/// Returns what a statement does. A statement that is not certain to read is a change.
///
/// The version of Cypher decides whether a code such as `\u0027` can end a text, so both
/// forms of the statement count.
pub(super) fn rate(text: &str) -> Rating {
    let rating = rate_form(text);
    let Cow::Owned(decoded) = decode(text) else {
        return rating;
    };
    let other = rate_form(&decoded);
    Rating {
        access: match (rating.access, other.access) {
            (Access::Read, Access::Read) => Access::Read,
            _ => Access::Write,
        },
        danger: other.danger.or(rating.danger),
        has_parts: rating.has_parts || other.has_parts,
    }
}

fn rate_form(text: &str) -> Rating {
    let split = split(text);
    let tokens = &split.tokens;
    let (mode, start) = prefix(text, tokens);
    if mode == Mode::Explain {
        return Rating {
            access: Access::Read,
            danger: None,
            has_parts: false,
        };
    }
    let changes = mode == Mode::Both
        || is_command(text, &tokens[start..])
        || split.problem.is_some()
        || (start..tokens.len()).any(|index| is_change(text, tokens, index));
    Rating {
        access: if changes { Access::Write } else { Access::Read },
        danger: danger(text, tokens),
        has_parts: (start..tokens.len()).any(|index| saves_parts(text, tokens, index)),
    }
}

/// Returns whether a statement without its options is a command that manages the server.
/// `USE` and a database can stand before the command.
fn is_command(text: &str, tokens: &[Token]) -> bool {
    let is_command = |token: &Token| COMMANDS.iter().any(|word| token.is(text, word));
    let Some(first) = tokens.first() else {
        return false;
    };
    if !first.is(text, "use") {
        return is_command(first);
    }
    // The database has several forms, for example `a`, `GRAPH a.b`, and `graph.byName('a')`.
    // So each word counts between the start of its name and the first clause.
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(1) {
        match token.kind {
            Kind::Sign('(') => depth += 1,
            Kind::Sign(')') => depth = depth.saturating_sub(1),
            Kind::Word if depth == 0 && index > 1 && is_keyword(tokens, index) => {
                if is_command(token) {
                    return true;
                }
                if token.is(text, "show") || CLAUSES.iter().any(|word| token.is(text, word)) {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

/// Returns whether the token is a keyword at this place, not the name of a property, of a
/// label, or of a field.
fn is_keyword(tokens: &[Token], index: usize) -> bool {
    let sign = |index: Option<usize>, signs: &[char]| {
        let token = index.and_then(|index| tokens.get(index));
        token.is_some_and(|token| signs.iter().any(|sign| token.is_sign(*sign)))
    };
    let before = index.checked_sub(1);
    let is_field = sign(before, &['{', ',']) && sign(Some(index + 1), &[':']);
    // A name can end with `$`, so only the next character starts a parameter.
    let is_parameter = sign(before, &['$'])
        && before.is_some_and(|before| tokens[before].range.end == tokens[index].range.start);
    !sign(before, &['.', ':']) && !is_parameter && !is_field
}

fn is_change(text: &str, tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    if token.kind != Kind::Word || !is_keyword(tokens, index) {
        return false;
    }
    if token.is(text, "call") {
        return !calls_reading(text, &tokens[index + 1..]);
    }
    // `NODETACH DELETE` contains `DELETE`.
    saves_parts(text, tokens, index) || CHANGES.iter().any(|word| token.is(text, word))
}

/// Returns whether the token is the start of `IN TRANSACTIONS` after a subquery. A number
/// or another expression and `CONCURRENT` can stand between the words.
fn saves_parts(text: &str, tokens: &[Token], index: usize) -> bool {
    let is_after_block = index > 0 && tokens[index - 1].is_sign('}');
    if !is_after_block || !tokens[index].is(text, "in") {
        return false;
    }
    let next = &tokens[index + 1..];
    let is_transactions = |token: &Token| token.is(text, "transactions");
    next.iter().take(3).any(is_transactions)
        || next
            .windows(2)
            .any(|pair| pair[0].is(text, "concurrent") && is_transactions(&pair[1]))
}

/// Returns whether the tokens after `CALL` start a subquery or a procedure that reads.
fn calls_reading(text: &str, tokens: &[Token]) -> bool {
    let mut name = String::new();
    for token in tokens {
        let is_end = !name.is_empty() && !name.ends_with('.') && !token.is_sign('.');
        if is_end {
            break;
        }
        match token.kind {
            // The other checks examine the clauses of the subquery.
            Kind::Sign('{' | '(') if name.is_empty() => return true,
            Kind::Sign('.') | Kind::Word => name.push_str(&text[token.range.clone()]),
            _ => return false,
        }
    }
    let name = name.to_ascii_lowercase();
    READING.binary_search(&name.as_str()).is_ok()
}

/// Returns the name at the start of the tokens. A name can have several parts with points
/// between them. A parameter is no name.
fn name_at<'a>(text: &'a str, tokens: &[Token]) -> Option<&'a str> {
    let is_part = |token: &Token| matches!(token.kind, Kind::Word | Kind::Name | Kind::Text);
    let first = tokens.first().filter(|token| is_part(token))?;
    let mut end = first.range.end;
    for [point, part] in tokens[1..].as_chunks::<2>().0 {
        if !point.is_sign('.') || !is_part(part) {
            break;
        }
        end = part.range.end;
    }
    text.get(first.range.start..end)
}

/// Returns what a statement can destroy.
fn danger(text: &str, tokens: &[Token]) -> Option<String> {
    let positions = |word: &'static str| {
        (0..tokens.len())
            .filter(move |index| tokens[*index].is(text, word) && is_keyword(tokens, *index))
    };
    // The kind of the object after a position, with its name and with what it contains.
    let object_after = |index: usize| {
        const KINDS: [(&str, &str); 7] = [
            ("database", " with all its data"),
            ("constraint", ""),
            ("index", ""),
            ("user", ""),
            ("role", ""),
            ("alias", ""),
            ("server", " from the cluster"),
        ];
        let next = (index + 1..tokens.len()).take(4);
        next.flat_map(|index| KINDS.map(|(word, content)| (index, word, content)))
            .find(|(index, word, _)| tokens[*index].is(text, word))
            .map(
                |(index, word, content)| match name_at(text, &tokens[index + 1..]) {
                    Some(name) => format!("{word} {name}{content}"),
                    None => format!("{word}{content}"),
                },
            )
    };
    if let Some(index) = positions("drop").next() {
        let object = object_after(index).unwrap_or_else(|| "object".to_owned());
        return Some(format!("The statement deletes the {object}."));
    }
    let replacement = positions("create").find(|index| {
        let next = |distance: usize, word| {
            let token = tokens.get(index + distance);
            token.is_some_and(|token| token.is(text, word))
        };
        next(1, "or") && next(2, "replace")
    });
    if let Some(index) = replacement {
        let object = object_after(index + 2).unwrap_or_else(|| "object with the name".to_owned());
        return Some(format!(
            "The statement deletes the {object}, if it exists, before it creates the new one."
        ));
    }
    let has_condition = positions("where").next().is_some();
    if positions("detach").next().is_some() {
        let start = "The statement deletes nodes together with all their relationships.";
        return Some(match has_condition {
            true => start.to_owned(),
            false => format!("{start} It has no WHERE."),
        });
    }
    let deletes = positions("delete").next().is_some();
    (deletes && !has_condition)
        .then(|| "The statement has no WHERE, so it deletes everything that it matches.".to_owned())
}

/// Checks that a text is one condition, so it cannot add a clause to a statement. Both
/// forms of a text with codes count, see [`rate`].
pub(super) fn check(filter: &str) -> Result<(), SyntaxProblem> {
    check_form(filter)?;
    match decode(filter) {
        Cow::Borrowed(_) => Ok(()),
        // A decoded text has other positions.
        Cow::Owned(decoded) => check_form(&decoded).map_err(|problem| SyntaxProblem {
            range: 0..filter.len(),
            ..problem
        }),
    }
}

fn check_form(text: &str) -> Result<(), SyntaxProblem> {
    let problem = |message: String, token: &Token| {
        Err(SyntaxProblem {
            message,
            range: token.range.clone(),
        })
    };
    let split = split(text);
    if let Some(problem) = split.problem {
        return Err(problem);
    }
    let tokens = &split.tokens;
    let mut open: Vec<(char, &Token)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Sign('(') => open.push((')', token)),
            Kind::Sign('[') => open.push((']', token)),
            Kind::Sign('{') => open.push(('}', token)),
            Kind::Sign(sign @ (')' | ']' | '}')) => {
                if open.pop().is_none_or(|(end, _)| end != sign) {
                    return problem(format!("The character {sign} has no start"), token);
                }
            }
            Kind::Sign(';') => {
                return problem("A condition has no semicolon".to_owned(), token);
            }
            Kind::Word if is_keyword(tokens, index) => {
                // `STARTS WITH` and `ENDS WITH` are operators. A subquery such as
                // `EXISTS { … }` contains clauses that read.
                let is_operator = index > 0
                    && token.is(text, "with")
                    && ["starts", "ends"]
                        .iter()
                        .any(|word| tokens[index - 1].is(text, word));
                let is_in_block = open.iter().any(|(end, _)| *end == '}');
                // A list or a function such as `any(…)` can contain `WHERE`.
                let ends = CLAUSES.iter().any(|word| token.is(text, word))
                    || (open.is_empty() && token.is(text, "where"));
                if is_change(text, tokens, index) || (ends && !is_operator && !is_in_block) {
                    let word = text[token.range.clone()].to_uppercase();
                    return problem(
                        format!("Write only a condition, without the clause {word}"),
                        token,
                    );
                }
            }
            _ => {}
        }
    }
    match open.pop() {
        Some((end, token)) => problem(format!("The character {end} is missing"), token),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
