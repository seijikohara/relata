//! Reads the statements of PartiQL that the sample server knows.

use serde_json::{Map, Value, json};

use super::{
    condition::{Condition, Operator, Path},
    failure::{Failure, malformed},
};

/// The signs of the language. A longer sign comes before its start.
const SIGNS: [&str; 19] = [
    "<<", ">>", "<>", "<=", ">=", "!=", "<", ">", "=", "(", ")", "[", "]", "{", "}", ",", ":", ".",
    "*",
];

#[derive(Clone, Debug, PartialEq)]
enum Token<'a> {
    /// A keyword, or a name without quotation marks.
    Word(&'a str),
    Name(String),
    Text(String),
    Number(&'a str),
    Sign(&'static str),
    End,
}

/// A table, and an index of the table.
#[derive(Clone, Debug)]
pub struct Source {
    pub table: String,
    pub index: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Statement {
    Select {
        /// The list is empty for `*`.
        attributes: Vec<String>,
        source: Source,
        condition: Option<Condition>,
        /// The attributes, and whether their order is descending.
        order: Vec<(String, bool)>,
    },
    Insert {
        table: String,
        item: Value,
    },
    Update {
        table: String,
        /// An attribute without a value disappears.
        changes: Vec<(String, Option<Value>)>,
        condition: Condition,
    },
    Delete {
        table: String,
        condition: Condition,
    },
}

/// Creates the condition for a function with an attribute and a value.
type Function = fn(Path, Value) -> Condition;

/// Reads a complete statement.
pub fn read(text: &str) -> Result<Statement, Failure> {
    let mut parser = Parser {
        text,
        tokens: tokens(text)?,
        position: 0,
    };
    let statement = parser.statement()?;
    match parser.peek() {
        Token::End => Ok(statement),
        _ => Err(parser.unexpected()),
    }
}

fn tokens(text: &str) -> Result<Vec<(Token<'_>, usize)>, Failure> {
    let mut tokens = Vec::new();
    let mut position = 0;
    while let Some(first) = text[position..].chars().next() {
        let rest = &text[position..];
        let is_part = |part: char| part.is_alphanumeric() || part == '_';
        let after = rest[first.len_utf8()..].chars().next();
        let is_negative = first == '-' && after.is_some_and(|next| next.is_ascii_digit());
        let (token, length) = if first.is_whitespace() {
            position += first.len_utf8();
            continue;
        } else if matches!(first, '\'' | '"') {
            let Some(length) = quoted(rest, first) else {
                return Err(malformed("Unexpected word", text, position));
            };
            let content =
                rest[1..length - 1].replace(&format!("{first}{first}"), &first.to_string());
            let token = match first {
                '"' => Token::Name(content),
                _ => Token::Text(content),
            };
            (token, length)
        } else if first.is_ascii_digit() || is_negative {
            let end = rest[1..].find(|part: char| !part.is_ascii_digit() && part != '.');
            let length = end.map_or(rest.len(), |end| end + 1);
            (Token::Number(&rest[..length]), length)
        } else if is_part(first) {
            let length = rest.find(|part| !is_part(part)).unwrap_or(rest.len());
            (Token::Word(&rest[..length]), length)
        } else if let Some(sign) = SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
            (Token::Sign(sign), sign.len())
        } else {
            return Err(malformed("Unexpected word", text, position));
        };
        tokens.push((token, position));
        position += length;
    }
    tokens.push((Token::End, text.len()));
    Ok(tokens)
}

/// Returns the length of a text with its quotation marks. Two marks inside stand for one.
fn quoted(text: &str, mark: char) -> Option<usize> {
    let mut position = 1;
    loop {
        position += text[position..].find(mark)? + 1;
        if !text[position..].starts_with(mark) {
            return Some(position);
        }
        position += 1;
    }
}

struct Parser<'a> {
    text: &'a str,
    tokens: Vec<(Token<'a>, usize)>,
    position: usize,
}

impl Parser<'_> {
    fn peek(&self) -> &Token<'_> {
        &self.tokens[self.position].0
    }

    fn unexpected(&self) -> Failure {
        malformed("Unexpected word", self.text, self.tokens[self.position].1)
    }

    /// Continues after a keyword if it comes next.
    fn takes(&mut self, word: &str) -> bool {
        let is_next = matches!(self.peek(), Token::Word(next) if next.eq_ignore_ascii_case(word));
        self.position += usize::from(is_next);
        is_next
    }

    fn takes_sign(&mut self, sign: &str) -> bool {
        let is_next = matches!(self.peek(), Token::Sign(next) if *next == sign);
        self.position += usize::from(is_next);
        is_next
    }

    fn expect(&mut self, word: &str) -> Result<(), Failure> {
        let is_next = self.takes(word);
        is_next.then_some(()).ok_or_else(|| self.unexpected())
    }

    fn expect_sign(&mut self, sign: &str) -> Result<(), Failure> {
        let is_next = self.takes_sign(sign);
        is_next.then_some(()).ok_or_else(|| self.unexpected())
    }

    fn name(&mut self) -> Result<String, Failure> {
        let name = match self.peek() {
            Token::Name(name) => name.clone(),
            Token::Word(word) => (*word).to_owned(),
            _ => return Err(self.unexpected()),
        };
        self.position += 1;
        Ok(name)
    }

    fn names(&mut self) -> Result<Vec<String>, Failure> {
        let mut names = vec![self.name()?];
        while self.takes_sign(",") {
            names.push(self.name()?);
        }
        Ok(names)
    }

    fn statement(&mut self) -> Result<Statement, Failure> {
        if self.takes("select") {
            return self.select();
        }
        if self.takes("insert") {
            self.expect("into")?;
            let table = self.name()?;
            self.expect("value")?;
            let item = self.value()?;
            return Ok(Statement::Insert { table, item });
        }
        if self.takes("update") {
            let table = self.name()?;
            let changes = self.changes()?;
            self.expect("where")?;
            let condition = self.condition()?;
            return Ok(Statement::Update {
                table,
                changes,
                condition,
            });
        }
        self.expect("delete")?;
        self.expect("from")?;
        let table = self.name()?;
        self.expect("where")?;
        let condition = self.condition()?;
        Ok(Statement::Delete { table, condition })
    }

    fn select(&mut self) -> Result<Statement, Failure> {
        let attributes = match self.takes_sign("*") {
            true => Vec::new(),
            false => self.names()?,
        };
        self.expect("from")?;
        let table = self.name()?;
        let index = self.takes_sign(".").then(|| self.name()).transpose()?;
        let condition = self.takes("where").then(|| self.condition()).transpose()?;
        let mut order = Vec::new();
        if self.takes("order") {
            self.expect("by")?;
            loop {
                let name = self.name()?;
                let is_descending = self.takes("desc");
                if !is_descending {
                    self.takes("asc");
                }
                order.push((name, is_descending));
                if !self.takes_sign(",") {
                    break;
                }
            }
        }
        Ok(Statement::Select {
            attributes,
            source: Source { table, index },
            condition,
            order,
        })
    }

    fn changes(&mut self) -> Result<Vec<(String, Option<Value>)>, Failure> {
        let mut changes = Vec::new();
        loop {
            if self.takes("set") {
                let name = self.name()?;
                self.expect_sign("=")?;
                changes.push((name, Some(self.value()?)));
            } else if self.takes("remove") {
                changes.push((self.name()?, None));
            } else if changes.is_empty() {
                return Err(self.unexpected());
            } else {
                return Ok(changes);
            }
        }
    }

    fn condition(&mut self) -> Result<Condition, Failure> {
        let mut parts = vec![self.all()?];
        while self.takes("or") {
            parts.push(self.all()?);
        }
        Ok(match parts.len() {
            1 => parts.remove(0),
            _ => Condition::Any(parts),
        })
    }

    fn all(&mut self) -> Result<Condition, Failure> {
        let mut parts = vec![self.part()?];
        while self.takes("and") {
            parts.push(self.part()?);
        }
        Ok(Condition::All(parts))
    }

    fn part(&mut self) -> Result<Condition, Failure> {
        if self.takes("not") {
            return Ok(Condition::Not(Box::new(self.part()?)));
        }
        if self.takes_sign("(") {
            let condition = self.condition()?;
            self.expect_sign(")")?;
            return Ok(condition);
        }
        let functions: [(&str, Function); 2] = [
            ("begins_with", Condition::BeginsWith),
            ("contains", Condition::Contains),
        ];
        for (name, create) in functions {
            if self.takes(name) {
                self.expect_sign("(")?;
                let path = self.path()?;
                self.expect_sign(",")?;
                let value = self.value()?;
                self.expect_sign(")")?;
                return Ok(create(path, value));
            }
        }
        let path = self.path()?;
        if self.takes("is") {
            let is_negative = self.takes("not");
            let condition = match self.takes("missing") {
                true => Condition::IsMissing(path),
                false => {
                    self.expect("null")?;
                    Condition::IsNull(path)
                }
            };
            return Ok(match is_negative {
                true => Condition::Not(Box::new(condition)),
                false => condition,
            });
        }
        if self.takes("between") {
            let first = self.value()?;
            self.expect("and")?;
            return Ok(Condition::Between(path, first, self.value()?));
        }
        if self.takes("in") {
            let end = match self.takes_sign("[") {
                true => "]",
                false => {
                    self.expect_sign("(")?;
                    ")"
                }
            };
            return Ok(Condition::In(path, self.values(end)?));
        }
        let operators = [
            ("=", Operator::Equal),
            ("<>", Operator::NotEqual),
            ("!=", Operator::NotEqual),
            ("<", Operator::Less),
            ("<=", Operator::LessOrEqual),
            (">", Operator::Greater),
            (">=", Operator::GreaterOrEqual),
        ];
        let operator = operators.iter().find(|(sign, _)| self.takes_sign(sign));
        let (_, operator) = operator.ok_or_else(|| self.unexpected())?;
        Ok(Condition::Compare(path, *operator, self.value()?))
    }

    fn path(&mut self) -> Result<Path, Failure> {
        let mut path = vec![self.name()?];
        while self.takes_sign(".") {
            path.push(self.name()?);
        }
        Ok(path)
    }

    /// Reads values until a closing bracket.
    fn values(&mut self, end: &str) -> Result<Vec<Value>, Failure> {
        let mut values = Vec::new();
        while !self.takes_sign(end) {
            if !values.is_empty() {
                self.expect_sign(",")?;
            }
            values.push(self.value()?);
        }
        Ok(values)
    }

    /// Reads a value, and returns it in the JSON of the server.
    fn value(&mut self) -> Result<Value, Failure> {
        for (word, value) in [
            ("null", json!({ "NULL": true })),
            ("true", json!({ "BOOL": true })),
            ("false", json!({ "BOOL": false })),
        ] {
            if self.takes(word) {
                return Ok(value);
            }
        }
        if self.takes_sign("[") {
            return Ok(json!({ "L": self.values("]")? }));
        }
        if self.takes_sign("<<") {
            let start = self.position;
            let values = self.values(">>")?;
            for (set, kind) in [("SS", "S"), ("NS", "N")] {
                let parts = values.iter().map(|value| value.get(kind).cloned());
                if let Some(parts) = parts.collect::<Option<Vec<Value>>>() {
                    return Ok(json!({ set: parts }));
                }
            }
            self.position = start;
            return Err(self.unexpected());
        }
        if self.takes_sign("{") {
            let mut fields = Map::new();
            while !self.takes_sign("}") {
                if !fields.is_empty() {
                    self.expect_sign(",")?;
                }
                let Token::Text(name) = self.peek().clone() else {
                    return Err(self.unexpected());
                };
                self.position += 1;
                self.expect_sign(":")?;
                fields.insert(name, self.value()?);
            }
            return Ok(json!({ "M": fields }));
        }
        let value = match self.peek() {
            Token::Text(text) => json!({ "S": text }),
            Token::Number(number) => json!({ "N": number }),
            _ => return Err(self.unexpected()),
        };
        self.position += 1;
        Ok(value)
    }
}
