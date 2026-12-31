//! Finds the commands in the text of a console.

use std::ops::Range;

use super::words::{Word, split};
use crate::{Error, SyntaxProblem};

/// Starts a comment at the start of a line.
const COMMENT: char = '#';

/// A command of the user, or a transaction with several commands.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Script {
    /// The words of each line. A transaction contains the lines with `MULTI` and `EXEC`.
    pub lines: Vec<Vec<Word>>,
}

impl Script {
    /// Reads a command. The positions of the words and of a problem belong to the text.
    pub fn read(text: &str) -> Result<Self, Error> {
        let mut lines = Vec::new();
        for range in lines_of(text) {
            let words = split(&text[range.clone()]).map_err(|problem| {
                Error::Syntax(SyntaxProblem {
                    range: moved(&problem.range, range.start),
                    ..problem
                })
            })?;
            let words = words.into_iter().map(|word| Word {
                range: moved(&word.range, range.start),
                ..word
            });
            lines.push(words.collect::<Vec<Word>>());
        }
        let problem = |message: &str, line: &[Word]| {
            let start = line.first().map_or(0, |word| word.range.start);
            let end = line.last().map_or(text.len(), |word| word.range.end);
            Err(Error::Syntax(SyntaxProblem {
                message: message.to_owned(),
                range: start..end,
            }))
        };
        let Some(first) = lines.first() else {
            return problem("The text contains no command.", &[]);
        };
        if !is(first, &["multi"]) {
            return match lines.get(1) {
                Some(second) => problem("Run the commands of these lines separately.", second),
                None => Ok(Self { lines }),
            };
        }
        let end = lines.iter().position(|line| is(line, &["exec", "discard"]));
        match end {
            None => problem("Add a line with EXEC after the commands.", first),
            Some(end) => match lines.get(end + 1) {
                Some(next) => problem("Run the commands after EXEC separately.", next),
                None => Ok(Self { lines }),
            },
        }
    }

    pub fn is_transaction(&self) -> bool {
        self.lines.len() > 1
    }

    /// Returns the line in the text of the command, starting at 0. The text can also contain
    /// comments and empty lines. `index` is the position in [`Self::lines`].
    pub fn line_number(&self, text: &str, index: usize) -> Option<usize> {
        let start = self.lines.get(index)?.first()?.range.start;
        Some(text.get(..start)?.matches('\n').count())
    }

    /// Returns the lines without the start and the end of a transaction.
    pub fn commands(&self) -> &[Vec<Word>] {
        if self.is_transaction() {
            &self.lines[1..self.lines.len() - 1]
        } else {
            &self.lines
        }
    }
}

fn moved(range: &Range<usize>, start: usize) -> Range<usize> {
    range.start + start..range.end + start
}

/// Returns whether a line has only one of these keywords.
fn is(line: &[Word], keywords: &[&str]) -> bool {
    matches!(line, [word] if keywords.iter().any(|keyword| word.is(keyword)))
}

/// Returns the lines with commands, without the spaces around them.
fn lines_of(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut start = 0;
    text.split_inclusive('\n').filter_map(move |line| {
        let line_start = start;
        start += line.len();
        let content = line.trim();
        let position = line_start + (line.len() - line.trim_start().len());
        (!content.is_empty() && !content.starts_with(COMMENT))
            .then_some(position..position + content.len())
    })
}

/// Finds the ranges of all commands. The lines from `MULTI` to `EXEC` are one command.
fn commands(text: &str) -> Vec<Range<usize>> {
    let mut commands: Vec<Range<usize>> = Vec::new();
    let mut is_open = false;
    for range in lines_of(text) {
        // A line with a problem is a command of its own.
        let line = split(&text[range.clone()]).unwrap_or_default();
        match commands.last_mut().filter(|_| is_open) {
            Some(last) => last.end = range.end,
            None => commands.push(range),
        }
        is_open = if is_open {
            !is(&line, &["exec", "discard"])
        } else {
            is(&line, &["multi"])
        };
    }
    commands
}

/// Finds the commands for a selection. An empty selection gives the command in the line of
/// the cursor.
pub(super) fn selected(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let Some(selected) = text.get(selection.clone()) else {
            return Vec::new();
        };
        let commands = commands(selected).into_iter();
        return commands
            .map(|range| moved(&range, selection.start))
            .collect();
    }
    let cursor = text.floor_char_boundary(selection.start);
    let line_start = text[..cursor].rfind('\n').map_or(0, |end| end + 1);
    let line_end = text[cursor..]
        .find('\n')
        .map_or(text.len(), |end| cursor + end);
    let mut commands = commands(text);
    commands.retain(|range| range.start <= line_end && range.end >= line_start);
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# comment\n  GET a\r\n\nMULTI\nSET 日 1\n# more\nexec\nPING";

    fn texts(selection: Range<usize>) -> Vec<&'static str> {
        let ranges = selected(TEXT, selection).into_iter();
        ranges.map(|range| &TEXT[range]).collect()
    }

    #[test]
    fn the_cursor_selects_a_command() {
        let block = "MULTI\nSET 日 1\n# more\nexec";
        assert_eq!(texts(0..0), [""; 0]);
        assert_eq!(texts(10..10), ["GET a"]);
        assert_eq!(texts(17..17), ["GET a"]);
        assert_eq!(texts(19..19), [""; 0]);
        for position in ["MULTI", "日", "more", "exec"] {
            let position = TEXT.find(position).unwrap();
            assert_eq!(texts(position..position), [block]);
        }
        assert_eq!(texts(TEXT.len()..TEXT.len()), ["PING"]);
        assert_eq!(texts(0..TEXT.len()), ["GET a", block, "PING"]);
        let end = TEXT.find(" 1").unwrap();
        let start = TEXT.find("SET").unwrap();
        assert_eq!(texts(start..end), ["SET 日"]);
    }

    #[test]
    fn a_command_has_words() {
        let script = Script::read("GET a").unwrap();
        assert!(!script.is_transaction());
        assert_eq!(script.commands().len(), 1);
        let script = Script::read("MULTI\nGET a\n# x\nSET b 1\nEXEC").unwrap();
        assert!(script.is_transaction());
        assert_eq!(script.commands().len(), 2);
        assert_eq!(script.commands()[1][1].range, 20..21);
    }

    #[test]
    fn a_problem_has_a_position_in_the_text() {
        let problem = |text| match Script::read(text) {
            Err(Error::Syntax(problem)) => problem.range,
            other => panic!("{other:?}"),
        };
        assert_eq!(problem("MULTI\nGET 'a\nEXEC"), 10..12);
        assert_eq!(problem("GET a\nGET b"), 6..11);
        assert_eq!(problem("MULTI\nGET a"), 0..5);
        assert_eq!(problem("MULTI\nEXEC\nPING"), 11..15);
        assert_eq!(problem("# x"), 0..3);
    }
}
