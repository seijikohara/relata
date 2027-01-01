//! Reads the statements of CQL that the sample server knows.

use yorozu_core::SyntaxProblem;

use super::{
    super::condition::Operator,
    cql::{Token, TokenKind, tokens},
};

/// A value before the type of its column is known.
#[derive(Clone, Debug)]
pub enum Literal {
    Null,
    Text(String),
    /// A number, a UUID, or a truth value.
    Word(String),
    Set(Vec<Literal>),
    Map(Vec<(String, Literal)>),
}

#[derive(Clone, Debug)]
pub struct Name {
    pub keyspace: Option<String>,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Is(Operator),
    In,
    Contains,
}

/// The condition for a column.
#[derive(Clone, Debug)]
pub struct Restriction {
    pub column: String,
    pub comparison: Comparison,
    pub values: Vec<Literal>,
}

/// The rows that a statement reads.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub restrictions: Vec<Restriction>,
    /// The columns, and whether their order is descending.
    pub order: Vec<(String, bool)>,
    pub allows_filtering: bool,
}

#[derive(Clone, Debug)]
pub enum Columns {
    All,
    Names(Vec<String>),
    Count,
}

/// The condition of a change for the present row.
#[derive(Clone, Debug)]
pub enum Check {
    Exists,
    Values(Vec<Restriction>),
}

#[derive(Clone, Debug)]
pub enum Statement {
    Select {
        columns: Columns,
        table: Name,
        selection: Selection,
        limit: Option<usize>,
    },
    Insert {
        table: Name,
        values: Vec<(String, Literal)>,
        is_new: bool,
    },
    Update {
        table: Name,
        values: Vec<(String, Literal)>,
        key: Vec<Restriction>,
        check: Option<Check>,
    },
    Delete {
        table: Name,
        key: Vec<Restriction>,
        check: Option<Check>,
    },
    Truncate(Name),
    DescribeKeyspaces,
    DescribeTables,
    DescribeTable(Name),
}

/// Reads a complete statement.
pub fn read(text: &str) -> Result<Statement, SyntaxProblem> {
    let mut parser = Parser::new(text);
    let statement = parser.statement()?;
    parser.takes_sign(';');
    parser.end()?;
    Ok(statement)
}

/// Reads the text after `WHERE`, without `ALLOW FILTERING`.
pub fn read_condition(text: &str) -> Result<Vec<Restriction>, SyntaxProblem> {
    let mut parser = Parser::new(text);
    if parser.tokens.is_empty() {
        return Ok(Vec::new());
    }
    let restrictions = parser.restrictions()?;
    parser.end()?;
    Ok(restrictions)
}

struct Parser<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    position: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let mut tokens = tokens(text);
        tokens.retain(|token| token.kind != TokenKind::Comment);
        Self {
            text,
            tokens,
            position: 0,
        }
    }

    fn peek(&self) -> Option<(TokenKind, &'a str)> {
        let token = self.tokens.get(self.position)?;
        Some((token.kind, &self.text[token.range.clone()]))
    }

    /// Explains the next part with the words of the server.
    fn unexpected(&self) -> SyntaxProblem {
        let end = self.text.len();
        let range = self
            .tokens
            .get(self.position)
            .map(|token| token.range.clone());
        let part = self.peek().map_or("<EOF>", |(_, part)| part);
        SyntaxProblem {
            message: format!("no viable alternative at input '{part}'"),
            range: range.unwrap_or(end..end),
        }
    }

    fn end(&self) -> Result<(), SyntaxProblem> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err(self.unexpected()),
        }
    }

    /// Continues after the words if all of them come next.
    fn takes(&mut self, words: &str) -> bool {
        let start = self.position;
        for word in words.split(' ') {
            match self.peek() {
                Some((TokenKind::Word, next)) if next.eq_ignore_ascii_case(word) => {
                    self.position += 1;
                }
                _ => {
                    self.position = start;
                    return false;
                }
            }
        }
        true
    }

    fn takes_sign(&mut self, sign: char) -> bool {
        let is_next =
            matches!(self.peek(), Some((TokenKind::Symbol, next)) if next.starts_with(sign));
        self.position += usize::from(is_next);
        is_next
    }

    fn expect(&mut self, words: &str) -> Result<(), SyntaxProblem> {
        let is_next = self.takes(words);
        is_next.then_some(()).ok_or_else(|| self.unexpected())
    }

    fn expect_sign(&mut self, sign: char) -> Result<(), SyntaxProblem> {
        let is_next = self.takes_sign(sign);
        is_next.then_some(()).ok_or_else(|| self.unexpected())
    }

    fn identifier(&mut self) -> Result<String, SyntaxProblem> {
        let name = match self.peek() {
            Some((TokenKind::Word, word)) => word.to_lowercase(),
            Some((TokenKind::Name, name)) => name[1..name.len() - 1].replace("\"\"", "\""),
            _ => return Err(self.unexpected()),
        };
        self.position += 1;
        Ok(name)
    }

    fn name(&mut self) -> Result<Name, SyntaxProblem> {
        let first = self.identifier()?;
        Ok(match self.takes_sign('.') {
            true => Name {
                keyspace: Some(first),
                name: self.identifier()?,
            },
            false => Name {
                keyspace: None,
                name: first,
            },
        })
    }

    /// Reads parts between commas.
    fn list<T>(
        &mut self,
        part: impl Fn(&mut Self) -> Result<T, SyntaxProblem>,
    ) -> Result<Vec<T>, SyntaxProblem> {
        let mut parts = vec![part(self)?];
        while self.takes_sign(',') {
            parts.push(part(self)?);
        }
        Ok(parts)
    }

    fn statement(&mut self) -> Result<Statement, SyntaxProblem> {
        if self.takes("select") {
            return self.select();
        }
        if self.takes("insert into") {
            return self.insert();
        }
        if self.takes("update") {
            let table = self.name()?;
            self.expect("set")?;
            let values = self.list(|parser| {
                let column = parser.identifier()?;
                parser.expect_sign('=')?;
                Ok((column, parser.literal()?))
            })?;
            self.expect("where")?;
            return Ok(Statement::Update {
                table,
                values,
                key: self.restrictions()?,
                check: self.check()?,
            });
        }
        if self.takes("delete from") {
            let table = self.name()?;
            self.expect("where")?;
            return Ok(Statement::Delete {
                table,
                key: self.restrictions()?,
                check: self.check()?,
            });
        }
        if self.takes("truncate") {
            self.takes("table");
            return Ok(Statement::Truncate(self.name()?));
        }
        if !self.takes("describe") {
            self.expect("desc")?;
        }
        if self.takes("keyspaces") {
            return Ok(Statement::DescribeKeyspaces);
        }
        if self.takes("tables") {
            return Ok(Statement::DescribeTables);
        }
        if !self.takes("materialized view") {
            self.expect("table")?;
        }
        Ok(Statement::DescribeTable(self.name()?))
    }

    fn select(&mut self) -> Result<Statement, SyntaxProblem> {
        let columns = if self.takes_sign('*') {
            Columns::All
        } else if self.takes("count") {
            self.expect_sign('(')?;
            self.expect_sign('*')?;
            self.expect_sign(')')?;
            Columns::Count
        } else {
            Columns::Names(self.list(Self::identifier)?)
        };
        self.expect("from")?;
        let table = self.name()?;
        let mut selection = Selection::default();
        if self.takes("where") {
            selection.restrictions = self.restrictions()?;
        }
        if self.takes("order by") {
            selection.order = self.list(|parser| {
                let column = parser.identifier()?;
                let is_descending = parser.takes("desc");
                if !is_descending {
                    parser.takes("asc");
                }
                Ok((column, is_descending))
            })?;
        }
        let mut limit = None;
        if self.takes("limit") {
            let number = match self.peek() {
                Some((TokenKind::Word, number)) => number.parse().ok(),
                _ => None,
            };
            limit = Some(number.ok_or_else(|| self.unexpected())?);
            self.position += 1;
        }
        selection.allows_filtering = self.takes("allow filtering");
        Ok(Statement::Select {
            columns,
            table,
            selection,
            limit,
        })
    }

    fn insert(&mut self) -> Result<Statement, SyntaxProblem> {
        let table = self.name()?;
        self.expect_sign('(')?;
        let columns = self.list(Self::identifier)?;
        self.expect_sign(')')?;
        self.expect("values")?;
        self.expect_sign('(')?;
        let values = self.list(Self::literal)?;
        if values.len() != columns.len() {
            return Err(self.unexpected());
        }
        self.expect_sign(')')?;
        Ok(Statement::Insert {
            table,
            values: columns.into_iter().zip(values).collect(),
            is_new: self.takes("if not exists"),
        })
    }

    fn check(&mut self) -> Result<Option<Check>, SyntaxProblem> {
        if self.takes("if exists") {
            return Ok(Some(Check::Exists));
        }
        let has_check = self.takes("if");
        let check = has_check.then(|| self.restrictions().map(Check::Values));
        check.transpose()
    }

    fn restrictions(&mut self) -> Result<Vec<Restriction>, SyntaxProblem> {
        let mut restrictions = vec![self.restriction()?];
        while self.takes("and") {
            restrictions.push(self.restriction()?);
        }
        Ok(restrictions)
    }

    fn restriction(&mut self) -> Result<Restriction, SyntaxProblem> {
        let column = self.identifier()?;
        let (comparison, values) = if self.takes("in") {
            self.expect_sign('(')?;
            let values = self.list(Self::literal)?;
            self.expect_sign(')')?;
            (Comparison::In, values)
        } else if self.takes("contains") {
            (Comparison::Contains, vec![self.literal()?])
        } else {
            (Comparison::Is(self.operator()?), vec![self.literal()?])
        };
        Ok(Restriction {
            column,
            comparison,
            values,
        })
    }

    fn operator(&mut self) -> Result<Operator, SyntaxProblem> {
        if self.takes_sign('!') {
            self.expect_sign('=')?;
            return Ok(Operator::NotEqual);
        }
        if self.takes_sign('<') {
            return Ok(match self.takes_sign('=') {
                true => Operator::LessOrEqual,
                false => Operator::Less,
            });
        }
        if self.takes_sign('>') {
            return Ok(match self.takes_sign('=') {
                true => Operator::GreaterOrEqual,
                false => Operator::Greater,
            });
        }
        self.expect_sign('=')?;
        Ok(Operator::Equal)
    }

    fn literal(&mut self) -> Result<Literal, SyntaxProblem> {
        if self.takes("null") {
            return Ok(Literal::Null);
        }
        if self.takes_sign('{') {
            return self.collection();
        }
        let literal = match self.peek() {
            Some((TokenKind::Text, text)) => Literal::Text(unquote(text)),
            Some((TokenKind::Word, word)) => Literal::Word(word.to_lowercase()),
            _ => return Err(self.unexpected()),
        };
        self.position += 1;
        Ok(literal)
    }

    /// Reads a set or a map after its first bracket.
    fn collection(&mut self) -> Result<Literal, SyntaxProblem> {
        if self.takes_sign('}') {
            return Ok(Literal::Set(Vec::new()));
        }
        let parts = self.list(|parser| {
            let part = parser.literal()?;
            let value = parser
                .takes_sign(':')
                .then(|| parser.literal())
                .transpose()?;
            Ok((part, value))
        })?;
        let pairs = parts.iter().map(|(key, value)| match (key, value) {
            (Literal::Text(key), Some(value)) => Some((key.clone(), value.clone())),
            _ => None,
        });
        let literal = match pairs.collect::<Option<Vec<_>>>() {
            Some(pairs) => Literal::Map(pairs),
            None if parts.iter().all(|(_, value)| value.is_none()) => {
                Literal::Set(parts.into_iter().map(|(part, _)| part).collect())
            }
            None => return Err(self.unexpected()),
        };
        self.expect_sign('}')?;
        Ok(literal)
    }
}

fn unquote(text: &str) -> String {
    text[1..text.len() - 1].replace("''", "'")
}
