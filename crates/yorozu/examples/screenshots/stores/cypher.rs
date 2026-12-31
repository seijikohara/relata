//! Reads a small part of Cypher: one path, its conditions, and what to return.

use std::ops::Range;

use yorozu_core::{Data, Fields, SyntaxProblem};

use super::condition::Operator;

/// The comparisons of the language. A longer text comes before its first part.
const OPERATORS: [(&str, Operator); 6] = [
    ("<>", Operator::NotEqual),
    ("<=", Operator::LessOrEqual),
    (">=", Operator::GreaterOrEqual),
    ("=", Operator::Equal),
    ("<", Operator::Less),
    (">", Operator::Greater),
];

/// A statement that the server understands.
#[derive(Clone, Debug)]
pub enum Statement {
    Match {
        pattern: Pattern,
        conditions: Vec<Comparison>,
        action: Action,
    },
    Create(NodePattern),
}

/// What happens to the paths that fit.
#[derive(Clone, Debug)]
pub enum Action {
    Return {
        items: Vec<Item>,
        limit: Option<usize>,
    },
    Delete {
        variable: String,
        is_detached: bool,
    },
}

/// A path such as `p = (a:Customer)-[:BOUGHT]->(b)`.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub variable: Option<String>,
    pub start: NodePattern,
    pub steps: Vec<(StepPattern, NodePattern)>,
}

#[derive(Clone, Debug, Default)]
pub struct NodePattern {
    pub variable: Option<String>,
    pub label: Option<String>,
    pub properties: Fields,
}

#[derive(Clone, Debug, Default)]
pub struct StepPattern {
    pub variable: Option<String>,
    pub kind: Option<String>,
    /// Whether the relationship starts at the left node. `None` permits both directions.
    pub is_forward: Option<bool>,
}

/// A condition such as `n.city = "Kyoto"`.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub variable: String,
    /// The name of the property, or `None` for the identifier.
    pub property: Option<String>,
    pub operator: Operator,
    pub value: Data,
}

/// A column of the result.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub value: ItemValue,
}

#[derive(Clone, Debug)]
pub enum ItemValue {
    Variable(String),
    Property(String, String),
    /// The number of paths, or the number of values of a variable.
    Count(Option<String>),
}

/// Reads one comparison of a property. An empty text gives no comparison.
pub fn comparison(text: &str) -> Result<Option<Comparison>, SyntaxProblem> {
    let mut reader = Reader { text, position: 0 };
    if reader.rest().is_empty() {
        return Ok(None);
    }
    let comparison = reader.comparison()?;
    reader.finish()?;
    Ok(Some(comparison))
}

/// Reads a statement.
pub fn statement(text: &str) -> Result<Statement, SyntaxProblem> {
    let mut reader = Reader { text, position: 0 };
    let statement = if reader.keyword("CREATE") {
        Statement::Create(reader.node()?)
    } else if reader.keyword("MATCH") {
        reader.find()?
    } else {
        return Err(reader.problem("The sample server knows only MATCH and CREATE"));
    };
    reader.finish()?;
    Ok(statement)
}

struct Reader<'a> {
    text: &'a str,
    position: usize,
}

impl<'a> Reader<'a> {
    /// Returns the text after the spaces.
    fn rest(&mut self) -> &'a str {
        let rest = &self.text[self.position..];
        let rest = rest.trim_start();
        self.position = self.text.len() - rest.len();
        rest
    }

    fn problem(&mut self, message: impl Into<String>) -> SyntaxProblem {
        let length = self.rest().chars().next().map_or(0, char::len_utf8);
        SyntaxProblem {
            message: message.into(),
            range: self.position..self.position + length,
        }
    }

    fn finish(&mut self) -> Result<(), SyntaxProblem> {
        if self.rest().is_empty() {
            Ok(())
        } else {
            Err(self.problem("The text must end here"))
        }
    }

    fn take(&mut self, symbol: &str) -> bool {
        let follows = self.rest().starts_with(symbol);
        self.position += if follows { symbol.len() } else { 0 };
        follows
    }

    fn expect(&mut self, symbol: &str) -> Result<(), SyntaxProblem> {
        if self.take(symbol) {
            Ok(())
        } else {
            Err(self.problem(format!("The text needs {symbol} here")))
        }
    }

    /// Returns the range of the word that follows.
    fn word(&mut self) -> Range<usize> {
        let rest = self.rest();
        let end = rest.find(|part: char| !part.is_alphanumeric() && part != '_');
        self.position..self.position + end.unwrap_or(rest.len())
    }

    fn keyword(&mut self, keyword: &str) -> bool {
        let word = self.word();
        let follows = self.text[word.clone()].eq_ignore_ascii_case(keyword);
        self.position = if follows { word.end } else { word.start };
        follows
    }

    /// Reads a name. Backticks permit every character.
    fn name(&mut self) -> Option<String> {
        if self.rest().starts_with('`') {
            let start = self.position + 1;
            let end = start + self.text[start..].find('`')?;
            self.position = end + 1;
            return Some(self.text[start..end].to_owned());
        }
        let word = self.word();
        let name = &self.text[word.clone()];
        if name.is_empty() || name.starts_with(|first: char| first.is_ascii_digit()) {
            return None;
        }
        self.position = word.end;
        Some(name.to_owned())
    }

    fn need_name(&mut self) -> Result<String, SyntaxProblem> {
        match self.name() {
            Some(name) => Ok(name),
            None => Err(self.problem("A name is missing")),
        }
    }

    /// Reads a value. The syntax of the values is the one of [`Data::parse`].
    fn value(&mut self) -> Result<Data, SyntaxProblem> {
        let start = {
            self.rest();
            self.position
        };
        let end = start + end_of_value(&self.text[start..]);
        let value = Data::parse(&self.text[start..end]).map_err(|problem| SyntaxProblem {
            range: start + problem.range.start..start + problem.range.end,
            ..problem
        })?;
        self.position = end;
        Ok(value)
    }

    /// Reads the part of a statement after `MATCH`.
    fn find(&mut self) -> Result<Statement, SyntaxProblem> {
        let variable = self.name();
        if variable.is_some() {
            self.expect("=")?;
        }
        let start = self.node()?;
        let mut steps = Vec::new();
        while let Some(step) = self.step()? {
            steps.push((step, self.node()?));
        }
        let mut conditions = Vec::new();
        if self.keyword("WHERE") {
            conditions.push(self.comparison()?);
            while self.keyword("AND") {
                conditions.push(self.comparison()?);
            }
        }
        let action = if self.keyword("RETURN") {
            let mut items = vec![self.item()?];
            while self.take(",") {
                items.push(self.item()?);
            }
            Action::Return {
                items,
                limit: self.limit()?,
            }
        } else {
            let is_detached = self.keyword("DETACH");
            if !self.keyword("DELETE") {
                return Err(self.problem("Invalid input: expected WHERE, RETURN, or DELETE"));
            }
            Action::Delete {
                variable: self.need_name()?,
                is_detached,
            }
        };
        Ok(Statement::Match {
            pattern: Pattern {
                variable,
                start,
                steps,
            },
            conditions,
            action,
        })
    }

    fn limit(&mut self) -> Result<Option<usize>, SyntaxProblem> {
        if !self.keyword("LIMIT") {
            return Ok(None);
        }
        let word = self.word();
        match self.text[word.clone()].parse() {
            Ok(limit) => {
                self.position = word.end;
                Ok(Some(limit))
            }
            Err(_) => Err(self.problem("The limit must be a number")),
        }
    }

    /// Reads a node such as `(n:Customer {name: "Mina Sato"})`.
    fn node(&mut self) -> Result<NodePattern, SyntaxProblem> {
        self.expect("(")?;
        let mut node = NodePattern {
            variable: self.name(),
            ..NodePattern::default()
        };
        if self.take(":") {
            node.label = Some(self.need_name()?);
        }
        if self.rest().starts_with('{')
            && let Data::Object(properties) = self.value()?
        {
            node.properties = properties;
        }
        self.expect(")")?;
        Ok(node)
    }

    /// Reads a relationship such as `-[r:BOUGHT]->`.
    fn step(&mut self) -> Result<Option<StepPattern>, SyntaxProblem> {
        let is_backward = self.take("<-");
        if !is_backward && !self.take("-") {
            return Ok(None);
        }
        let mut step = StepPattern::default();
        if self.take("[") {
            step.variable = self.name();
            if self.take(":") {
                step.kind = Some(self.need_name()?);
            }
            self.expect("]")?;
        }
        self.expect("-")?;
        step.is_forward = match (is_backward, !is_backward && self.take(">")) {
            (true, _) => Some(false),
            (false, true) => Some(true),
            (false, false) => None,
        };
        Ok(Some(step))
    }

    /// Reads `n.name = value` or `elementId(n) = value`.
    fn comparison(&mut self) -> Result<Comparison, SyntaxProblem> {
        let (variable, property) = if self.keyword("elementId") {
            self.expect("(")?;
            let variable = self.need_name()?;
            self.expect(")")?;
            (variable, None)
        } else {
            let variable = self.need_name()?;
            self.expect(".")?;
            (variable, Some(self.need_name()?))
        };
        let operator = OPERATORS.iter().find(|(symbol, _)| self.take(symbol));
        let Some((_, operator)) = operator else {
            return Err(self.problem("Use one of the comparisons =, <>, <, >, <=, and >="));
        };
        Ok(Comparison {
            variable,
            property,
            operator: *operator,
            value: self.value()?,
        })
    }

    /// Reads a column such as `n`, `n.name`, or `count(*)`.
    fn item(&mut self) -> Result<Item, SyntaxProblem> {
        self.rest();
        let start = self.position;
        let value = if self.keyword("count") {
            self.expect("(")?;
            let variable = if self.take("*") {
                None
            } else {
                Some(self.need_name()?)
            };
            self.expect(")")?;
            ItemValue::Count(variable)
        } else {
            let variable = self.need_name()?;
            if self.take(".") {
                ItemValue::Property(variable, self.need_name()?)
            } else {
                ItemValue::Variable(variable)
            }
        };
        let mut name = self.text[start..self.position].trim_end().to_owned();
        if self.keyword("AS") {
            name = self.need_name()?;
        }
        Ok(Item { name, value })
    }
}

/// Returns the length of the value at the start of a text. A value ends at a space, a
/// comma, or a closing bracket that does not belong to it.
fn end_of_value(text: &str) -> usize {
    let (mut depth, mut quote, mut is_escaped) = (0_usize, None, false);
    for (position, character) in text.char_indices() {
        if let Some(mark) = quote {
            if character == mark && !is_escaped {
                quote = None;
            }
            is_escaped = character == '\\' && !is_escaped;
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return position,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return position,
            space if depth == 0 && space.is_whitespace() => return position,
            _ => {}
        }
    }
    text.len()
}
