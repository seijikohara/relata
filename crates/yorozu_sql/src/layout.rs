//! Divides a statement into lines.

use std::ops::Range;

use crate::{Token, TokenKind, format::Printer};

/// The words that start a statement that the formatter divides into lines.
const LAID_OUT: [&str; 9] = [
    "SELECT", "WITH", "INSERT", "REPLACE", "UPDATE", "DELETE", "VALUES", "EXPLAIN", "CREATE",
];
/// The objects whose `CREATE` statement keeps its lines.
const WITH_BODY: [&str; 6] = ["FUNCTION", "PROCEDURE", "PROC", "TRIGGER", "EVENT", "RULE"];
/// The words that can stand before `JOIN` or `APPLY`.
const JOIN_WORDS: [&str; 10] = [
    "NATURAL", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "OUTER", "HASH", "LOOP", "MERGE",
];
/// The words after `SELECT` that belong to its line.
const SELECT_OPTIONS: [&str; 5] = [
    "ALL",
    "DISTINCT",
    "DISTINCTROW",
    "PERCENT",
    "SQL_CALC_FOUND_ROWS",
];
/// The words before `UPDATE` or `DELETE` that make it a part of a clause.
const BEFORE_CHANGE: [&str; 5] = ["FOR", "KEY", "DO", "ON", "OF"];
/// The widest subquery that stays in the line of its parentheses, in characters.
const SUBQUERY_WIDTH: usize = 60;

/// Reports whether the formatter divides the statement into lines.
pub(crate) fn has_layout(text: &str, tokens: &[Token]) -> bool {
    let mut code = tokens
        .iter()
        .filter(|token| token.kind != TokenKind::Comment);
    let Some(first) = code.next() else {
        return false;
    };
    let starts = first.is_any(text, &LAID_OUT) || first.is_operator(text, "(");
    let has_body =
        first.is_word(text, "CREATE") && code.clone().any(|token| token.is_any(text, &WITH_BODY));
    let is_block =
        code.any(|token| token.kind == TokenKind::Separator || token.is_operator(text, ";"));
    starts && !has_body && !is_block
}

/// The clause around a position.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Start,
    With,
    Select,
    Change,
    Set,
    Values,
    /// `ON CONFLICT` or `ON DUPLICATE KEY`.
    Conflict,
    /// `WHERE`, `HAVING`, or `ON`, in which `AND` starts a line.
    Condition,
    Limit,
    Other,
}

/// What opened a level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    /// A statement, or a query in parentheses.
    Query,
    /// Parentheses with one item in each line.
    List,
    /// `CASE` with one branch in each line.
    Case,
    /// `CASE` in one line.
    InlineCase,
    /// Parentheses in one line.
    Inline,
}

struct Frame {
    level: Level,
    indent: usize,
    clause: Clause,
    /// Each item of the clause has its own line.
    splits_items: bool,
    /// The last token before the items that have their own lines.
    header_end: Option<usize>,
    /// The next `AND` belongs to `BETWEEN`.
    is_between: bool,
}

impl Frame {
    fn new(level: Level, indent: usize) -> Self {
        Self {
            level,
            indent,
            clause: Clause::Start,
            splits_items: level == Level::List,
            header_end: None,
            is_between: false,
        }
    }
}

/// Writes one statement.
pub(crate) struct Layout<'p, 'a> {
    printer: &'p mut Printer<'a>,
    range: Range<usize>,
    frames: Vec<Frame>,
    /// The level of the current line.
    line: usize,
    /// The next token starts a line at the level.
    pending: Option<usize>,
}

impl<'p, 'a> Layout<'p, 'a> {
    pub fn new(printer: &'p mut Printer<'a>, range: Range<usize>) -> Self {
        Self {
            printer,
            range,
            frames: vec![Frame::new(Level::Query, 0)],
            line: 0,
            pending: None,
        }
    }

    pub fn print(mut self) {
        for index in self.range.clone() {
            if self.token(index).kind == TokenKind::Comment {
                self.print_comment(index);
            } else {
                self.print_code(index);
            }
        }
    }

    fn token(&self, index: usize) -> &'a Token {
        &self.printer.tokens[index]
    }

    fn is(&self, index: usize, words: &[&str]) -> bool {
        self.range.contains(&index) && self.token(index).is_any(self.printer.text, words)
    }

    fn is_operator(&self, index: usize, operator: &str) -> bool {
        self.range.contains(&index) && self.token(index).is_operator(self.printer.text, operator)
    }

    fn frame(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn start_line(&mut self, level: usize) {
        self.printer.start_line(level);
        self.line = level;
    }

    /// Writes a comment in the line of the previous token, or in its own line, as
    /// in the text.
    fn print_comment(&mut self, index: usize) {
        let has_line_break =
            |index: usize| index < self.range.end && self.printer.gap(index).contains('\n');
        let (starts_line, ends_line) = (has_line_break(index), has_line_break(index + 1));
        let frame = self.frame();
        let inner = frame.indent + usize::from(frame.clause != Clause::Start);
        if index > self.range.start {
            if starts_line || self.printer.is_after_line_comment(index) {
                let level = self.pending.unwrap_or(inner);
                self.start_line(level);
            } else {
                self.printer.separate(index);
            }
        }
        self.printer.write(index);
        if ends_line || self.printer.is_after_line_comment(index + 1) {
            self.pending = self.pending.or(Some(inner));
        }
    }

    fn print_code(&mut self, index: usize) {
        let mut line = self.pending.take();
        let closes = self.is_operator(index, ")")
            || self.is(index, &["END"])
                && matches!(self.frame().level, Level::Case | Level::InlineCase);
        if closes {
            // Unfinished text can close more than it opens. The first level stays.
            let frame = self.frames.pop_if(|frame| frame.indent > 0);
            line = frame
                .filter(|frame| !matches!(frame.level, Level::Inline | Level::InlineCase))
                .map(|frame| frame.indent - 1)
                .or(line);
        } else {
            line = self.line_before(index).or(line);
            // PostgreSQL joins two strings only if a line break is between them.
            let is_joined = self.token(index).kind == TokenKind::String
                && index > self.range.start
                && self.token(index - 1).kind == TokenKind::String
                && self.printer.gap(index).contains('\n');
            line = line.or(is_joined.then_some(self.line));
        }
        match line {
            Some(level) if index > self.range.start => self.start_line(level),
            _ if index > self.range.start => self.printer.separate(index),
            _ => {}
        }
        self.printer.write(index);
        self.open(index);
        if self.frame().header_end == Some(index) {
            self.pending = Some(self.frame().indent + 1);
        }
        if self.is_operator(index, ",") && self.frame().splits_items {
            let frame = self.frame();
            let is_list = frame.level == Level::List || frame.clause == Clause::With;
            self.pending = Some(frame.indent + usize::from(!is_list));
        }
    }

    /// Returns the level of the line that the token starts.
    fn line_before(&mut self, index: usize) -> Option<usize> {
        let indent = self.frame().indent;
        match self.frame().level {
            Level::Query => {}
            Level::Case => return self.is(index, &["WHEN", "ELSE"]).then_some(indent),
            _ => return None,
        }
        if let Some(clause) = self.clause_at(index) {
            let splits_items = self.splits_items(index, clause);
            let has_header = splits_items && clause != Clause::With;
            let header_end = has_header.then(|| self.header_end(index));
            *self.frame() = Frame {
                clause,
                splits_items,
                header_end,
                ..Frame::new(Level::Query, indent)
            };
            return Some(indent);
        }
        if self.is_join(index) {
            self.frame().clause = Clause::Other;
            return Some(indent);
        }
        if self.is(index, &["ON"]) && !self.is(index.wrapping_sub(1), &["DISTINCT"]) {
            self.frame().clause = Clause::Condition;
        } else if self.is(index, &["BETWEEN"]) {
            self.frame().is_between = true;
        } else if self.is(index, &["AND"]) && std::mem::take(&mut self.frame().is_between) {
            return None;
        } else if self.is(index, &["AND", "OR"]) && self.frame().clause == Clause::Condition {
            return Some(indent + 1);
        }
        None
    }

    /// Returns the clause that starts at the token.
    fn clause_at(&mut self, index: usize) -> Option<Clause> {
        let current = self.frame().clause;
        let is_first = index == self.range.start;
        let before = index.wrapping_sub(1);
        let next = index + 1;
        let is_number = self.range.contains(&next)
            && matches!(
                self.token(next).kind,
                TokenKind::Number | TokenKind::Parameter
            );
        if self.is(index, &["SELECT"]) {
            Some(Clause::Select)
        } else if self.is(index, &["WITH"]) && current == Clause::Start {
            Some(Clause::With)
        } else if self.is(index, &["INSERT", "UPDATE", "DELETE"])
            && !self.is(before, &BEFORE_CHANGE)
            || self.is(index, &["REPLACE"]) && is_first
        {
            Some(Clause::Change)
        } else if self.is(index, &["SET"]) && matches!(current, Clause::Change | Clause::Conflict) {
            Some(Clause::Set)
        } else if self.is(index, &["VALUES"])
            && matches!(current, Clause::Change | Clause::Start)
            && !self.is(before, &["FOR"])
        {
            Some(Clause::Values)
        } else if self.is(index, &["ON"]) && self.is(next, &["CONFLICT", "DUPLICATE"]) {
            Some(Clause::Conflict)
        } else if self.is(index, &["WHERE", "HAVING"]) {
            Some(Clause::Condition)
        } else if self.is(index, &["LIMIT"])
            || self.is(index, &["OFFSET"]) && is_number && current != Clause::Limit
        {
            Some(Clause::Limit)
        } else if self.is(index, &["FROM"]) && !self.is(before, &["DELETE", "DISTINCT"])
            || self.is(index, &["GROUP", "ORDER"]) && self.is(next, &["BY"])
            || self.is(index, &["INTO"]) && current == Clause::Select
            || self.is(index, &["FOR"])
                && self.is(next, &["UPDATE", "SHARE", "NO", "KEY", "JSON", "XML"])
            || self.is(index, &["RETURNING", "WINDOW"])
            || self.is(index, &["OPTION"]) && self.is_operator(next, "(")
        {
            Some(Clause::Other)
        } else if self.is(index, &["UNION", "INTERSECT", "EXCEPT"]) {
            Some(Clause::Start)
        } else {
            None
        }
    }

    /// Reports whether each item of the clause gets its own line.
    fn splits_items(&self, start: usize, clause: Clause) -> bool {
        if !matches!(
            clause,
            Clause::With | Clause::Select | Clause::Set | Clause::Values
        ) {
            return false;
        }
        let (end, has_items) = self.items(self.header_end(start) + 1);
        let is_multiple = matches!(clause, Clause::With | Clause::Values);
        has_items && (is_multiple || !self.fits(start..end, self.printer.options.line_width))
    }

    /// Returns the end of the list from the index, and whether it has a comma.
    fn items(&self, start: usize) -> (usize, bool) {
        const ENDS: [&str; 14] = [
            "FROM",
            "WHERE",
            "GROUP",
            "ORDER",
            "HAVING",
            "LIMIT",
            "UNION",
            "INTERSECT",
            "EXCEPT",
            "INTO",
            "RETURNING",
            "SELECT",
            "ON",
            "WINDOW",
        ];
        let mut depth = 0_usize;
        let mut has_comma = false;
        for index in start..self.range.end {
            if self.is_operator(index, "(") {
                depth += 1;
            } else if self.is_operator(index, ")") {
                let Some(outer) = depth.checked_sub(1) else {
                    return (index, has_comma);
                };
                depth = outer;
            } else if depth == 0 {
                if self.is(index, &ENDS) {
                    return (index, has_comma);
                }
                has_comma |= self.is_operator(index, ",");
            }
        }
        (self.range.end, has_comma)
    }

    /// Reports whether the tokens fit in one line of the width.
    fn fits(&self, range: Range<usize>, width: usize) -> bool {
        let mut length = 0;
        for index in range {
            let text = self.token(index).text(self.printer.text);
            length += text.chars().count() + 1;
            if length > width
                || self.printer.is_after_line_comment(index + 1)
                || text.contains('\n')
            {
                return false;
            }
        }
        true
    }

    fn is_join(&self, index: usize) -> bool {
        if self.is(index, &["STRAIGHT_JOIN"]) {
            return !self.is(index.wrapping_sub(1), &["SELECT"]);
        }
        let start = (index..self.range.end).find(|&index| !self.is(index, &JOIN_WORDS));
        start.is_some_and(|join| self.is(join, &["JOIN", "APPLY"]))
            && !self.is(index.wrapping_sub(1), &JOIN_WORDS)
    }

    /// Opens the level that starts at the token, or ends the first line of a list.
    fn open(&mut self, index: usize) {
        if self.is(index, &["CASE"]) {
            let end = self.end_of(
                index,
                |layout, index| layout.is(index, &["CASE"]),
                |layout, index| layout.is(index, &["END"]),
            );
            let fits = self.fits(index..end, self.printer.options.line_width);
            let level = if fits { Level::InlineCase } else { Level::Case };
            // The items of a clause are one level below the line of the clause.
            let item = self.line.max(self.frame().indent + 1);
            self.frames.push(Frame::new(level, item + 1));
        } else if self.is_operator(index, "(") {
            let level = self.parentheses(index);
            self.frames.push(Frame::new(level, self.line + 1));
            if matches!(level, Level::Query | Level::List) {
                self.pending = Some(self.line + 1);
            }
        }
    }

    /// Returns the last token of `SELECT DISTINCT`, `SELECT TOP (1)`, `SET`, or
    /// `VALUES`.
    fn header_end(&self, start: usize) -> usize {
        let mut last = start;
        loop {
            let next = last + 1;
            let has_value = self.is(next, &["TOP", "ON"]);
            if has_value && self.is_operator(next + 1, "(") {
                last = self.end_of_parentheses(next + 1) - 1;
            } else if has_value {
                last = next + 1;
            } else if self.is(next, &SELECT_OPTIONS) {
                last = next;
            } else {
                return last;
            }
        }
    }

    fn end_of_parentheses(&self, open: usize) -> usize {
        self.end_of(
            open,
            |layout, index| layout.is_operator(index, "("),
            |layout, index| layout.is_operator(index, ")"),
        )
    }

    fn parentheses(&mut self, index: usize) -> Level {
        if self.is(index + 1, &["SELECT", "WITH"]) {
            let end = self.end_of_parentheses(index);
            let is_inline = self.frame().level == Level::Inline
                || !self.is(index.wrapping_sub(1), &["AS", "MATERIALIZED"])
                    && self.fits(index..end, SUBQUERY_WIDTH);
            return if is_inline {
                Level::Inline
            } else {
                Level::Query
            };
        }
        // The columns of a new table.
        let before = self.range.start..index;
        let is_definition = self.frames.len() == 1
            && self.is(before.start, &["CREATE"])
            && before.clone().any(|index| self.is(index, &["TABLE"]))
            && !before
                .clone()
                .any(|index| self.is_operator(index, "(") || self.is(index, &["OF"]));
        if is_definition {
            Level::List
        } else {
            Level::Inline
        }
    }

    /// Returns the index after the token that closes the one at the index.
    fn end_of(
        &self,
        start: usize,
        opens: impl Fn(&Self, usize) -> bool,
        closes: impl Fn(&Self, usize) -> bool,
    ) -> usize {
        let mut depth = 0_usize;
        for index in start..self.range.end {
            if opens(self, index) {
                depth += 1;
            } else if closes(self, index) {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
        }
        self.range.end
    }
}
