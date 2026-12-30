//! Checks an expression that becomes a part of a longer statement.

use crate::{
    Dialect, LineState, TokenKind,
    code::{Code, for_each_statement},
    token::Open,
    tokenize_line,
};

/// Why a text is not one complete expression. The text of the error is ready for
/// the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExpressionError {
    /// The text contains only white space and comments.
    Empty,
    /// The text contains the end of a statement.
    Separator,
    /// A parenthesis has no partner.
    Parentheses,
    /// A string, a quoted name, or a comment has no end.
    Unfinished,
}

impl std::fmt::Display for ExpressionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "The condition contains no expression. Enter one, such as id = 1.",
            Self::Separator => {
                "The condition must be one expression. Remove the separator “;” and the text \
                 after it."
            }
            Self::Parentheses => {
                "The parentheses of the condition do not match. Add or remove a parenthesis."
            }
            Self::Unfinished => {
                "A string, a name, or a comment in the condition has no end. Add its closing mark."
            }
        })
    }
}

impl std::error::Error for ExpressionError {}

/// Checks that the text cannot leave the parentheses that the caller puts around
/// it. The server decides whether the expression has a meaning.
///
/// A comment at the end is valid, so the caller needs a line break before the
/// closing parenthesis.
///
/// # Errors
///
/// Returns why the text could change the statement around it.
pub fn check_expression(dialect: Dialect, text: &str) -> Result<(), ExpressionError> {
    let (tokens, end) = tokenize_line(dialect, text, &LineState::default());
    if end.open != Open::Nothing || end.in_conditional {
        return Err(ExpressionError::Unfinished);
    }
    if tokens
        .iter()
        .any(|token| matches!(token.kind, TokenKind::Separator | TokenKind::Command))
    {
        return Err(ExpressionError::Separator);
    }
    // The server decides whether it reads a conditional comment of MySQL. Both forms
    // of the text must be valid.
    let mut result = Err(ExpressionError::Empty);
    for_each_statement(dialect, text, |code| {
        if result != Err(ExpressionError::Parentheses) {
            result = check_parentheses(code);
        }
    });
    result
}

fn check_parentheses(code: &Code) -> Result<(), ExpressionError> {
    if code.len() == 0 {
        return Err(ExpressionError::Empty);
    }
    let mut depth = 0_usize;
    for index in 0..code.len() {
        if code.is_operator(index, "(") {
            depth += 1;
        } else if code.is_operator(index, ")") {
            depth = depth.checked_sub(1).ok_or(ExpressionError::Parentheses)?;
        }
    }
    if depth == 0 {
        Ok(())
    } else {
        Err(ExpressionError::Parentheses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{MySql, Postgres, SqlServer, Sqlite};
    use ExpressionError::{Empty, Parentheses, Separator, Unfinished};

    fn check(dialects: &[Dialect], expected: Result<(), ExpressionError>, texts: &[&str]) {
        for &dialect in dialects {
            for text in texts {
                let result = check_expression(dialect, text);
                assert_eq!(result, expected, "{dialect:?}: {text}");
            }
        }
    }

    #[test]
    fn one_expression_is_valid() {
        let common = [
            "id = 1",
            "a = ';' OR (b = 'it''s )' AND c IN (1, 2))",
            "id < 10 -- the first ; rows )",
            "/* ; ( */ a = 1",
            "a = 1\nOR b = 2",
            "EXISTS (SELECT 1 FROM u WHERE u.a = t.a)",
            "\"a;(\" = 1",
        ];
        check(&Dialect::ALL, Ok(()), &common);
        check(&[MySql, Sqlite], Ok(()), &["`a;)` = 1"]);
        check(&[SqlServer, Sqlite], Ok(()), &["[a;)] = 1"]);
        check(
            &[MySql],
            Ok(()),
            &["a = '\\';)'", "a = 1 # ;)", "a = 1 /*!50000 AND (b = 2) */"],
        );
        check(&[Postgres], Ok(()), &["a = $$;)$$", "a = E'\\';)'"]);
    }

    #[test]
    fn a_second_statement_is_not_an_expression() {
        let texts = [
            "1=1); DELETE FROM t; --",
            "1=1; DELETE FROM t",
            "a = 1;",
            ";",
            "a = ('a'); --",
        ];
        check(&Dialect::ALL, Err(Separator), &texts);
        check(&[SqlServer], Err(Separator), &["1=1\nGO\nDELETE FROM t"]);
        check(
            &[MySql],
            Err(Separator),
            &["1=1\nDELIMITER //\nDELETE FROM t"],
        );
        // A name without quotation marks cannot hide the separator.
        check(
            &[Postgres, SqlServer],
            Err(Separator),
            &["a = '\\'; DELETE FROM t --'"],
        );
    }

    #[test]
    fn the_parentheses_must_match() {
        let texts = [
            // SQL Server needs no separator before the next statement.
            "1=1) DELETE FROM t WHERE (1=1",
            "a = 1) OR (b = 2",
            "a = (1",
            "a = 1)",
            ")(",
            "a = 1 -- )\n)",
        ];
        check(&Dialect::ALL, Err(Parentheses), &texts);
        // The version of the server decides whether it reads the parenthesis.
        let conditional = ["a = 1 /*!99999 ) */", "(a = 1 /*!50000 ) */"];
        check(&[MySql], Err(Parentheses), &conditional);
    }

    #[test]
    fn an_open_string_or_comment_is_not_an_expression() {
        let texts = ["a = 'b", "a = 1 /* b", "\"a = 1", "a = 'b''"];
        check(&Dialect::ALL, Err(Unfinished), &texts);
        check(
            &[MySql],
            Err(Unfinished),
            &["a = '\\'", "a = 1 /*!50000 AND b"],
        );
        check(&[Postgres, SqlServer], Err(Unfinished), &["a = 1 /* /* */"]);
        check(&[Postgres], Err(Unfinished), &["a = $b$ c $$"]);
    }

    #[test]
    fn a_comment_alone_is_not_an_expression() {
        check(&Dialect::ALL, Err(Empty), &["", " \n", "-- a", "/* a */"]);
        check(&[MySql], Err(Empty), &["/*!50000 a = 1 */"]);
    }
}
