//! Reads the items in pages.

use std::{sync::Arc, time::Instant};

use serde_json::{Value, json};

use super::{
    ChangePlan, ChangeReport, DocumentChange, DocumentPage, DocumentQuery, Documents, DynamoStore,
    Mark, Permit, Place, PlaceKind, changes, failure, partiql,
    request::{Part, Read},
    table::{Key, Table, list_at},
    value,
    work::Work,
};
use crate::{Access, Control, Data, Error, SyntaxProblem};

/// The largest number that the API accepts for `Limit`.
const MAX_LIMIT: usize = i32::MAX as usize;
/// The largest size of a page, in bytes. A page with larger items has fewer of them.
pub(super) const MAX_PAGE: usize = 32 * 1024 * 1024;
/// The value in an example.
const SAMPLE: &str = "42";

/// Where a page starts.
#[derive(Clone, Debug, PartialEq)]
enum Position {
    /// After an item, for a list without a condition.
    Key(Value),
    /// The mark of the server, for a list with a condition.
    Token(Value),
}

impl Position {
    fn read(Mark(text): &Mark) -> Result<Self, Error> {
        let mark: Option<Value> = serde_json::from_str(text).ok();
        let part = |name: &str| mark.as_ref()?.get(name).cloned();
        let position = part("key")
            .map(Self::Key)
            .or_else(|| part("token").map(Self::Token));
        position.ok_or_else(wrong_mark)
    }

    fn write(self) -> Mark {
        let mark = match self {
            Self::Key(key) => json!({ "key": key }),
            Self::Token(token) => json!({ "token": token }),
        };
        Mark(mark.to_string())
    }
}

fn wrong_mark() -> Error {
    Error::NotPossible("The mark belongs to another list.".to_owned())
}

/// Returns the value of a field. The server omits the field or writes `null` at the end of a
/// list.
pub(super) fn some(value: &Value) -> Option<&Value> {
    Some(value).filter(|value| !value.is_null())
}

impl Work<'_> {
    /// Returns the description of a table. The user can have the permission to read the items
    /// but not the description, so the keys can be unknown.
    async fn keys(&self, place: &Place, is_first: bool) -> Result<Arc<Table>, Error> {
        if let Some(table) = self.api.known(place.root()).filter(|_| !is_first) {
            return Ok(table);
        }
        match self.describe(place.root()).await {
            Ok((table, _)) => Ok(table),
            Err(error) if failure::is_denied(&error) => {
                log::debug!("The keys of {} are unknown: {error}", place.root());
                Ok(Arc::default())
            }
            Err(error) => Err(error),
        }
    }

    /// Reads items until the page is full or the list ends. The limit of a request counts the
    /// items that the server examines, so an answer can have fewer items or none.
    async fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        mut position: Option<Position>,
    ) -> Result<(Vec<Data>, Option<Position>, Arc<Table>), Error> {
        let table = self.keys(place, position.is_none()).await?;
        let keys = table.key_names();
        let page_size = query.page_size.clamp(1, MAX_LIMIT);
        let statement = (!query.filter.trim().is_empty() || !query.sort.is_empty())
            .then(|| partiql::select(place, None, &query.filter, &query.sort));
        let mut items = Vec::new();
        let mut size = 0;
        loop {
            let after = match (&statement, &position) {
                (_, None) => None,
                (None, Some(Position::Key(key))) => Some(key),
                (Some(_), Some(Position::Token(token))) => Some(token),
                _ => return Err(wrong_mark()),
            };
            let part = |limit| Part {
                limit: Some(limit),
                after,
                is_consistent: is_consistent(place, &table),
            };
            let request = match &statement {
                // The mark of the server belongs to one limit, so each request has the same one.
                // The page can thus become longer.
                Some(statement) => Read::statement(&statement.text, part(page_size))?,
                None => Read::scan(place.root(), index(place), part(page_size - items.len())),
            };
            let answer = self.read(&request).await;
            let answer = answer.map_err(|error| match &statement {
                Some(statement) => statement.explain(error, &query.filter),
                None => error,
            })?;
            for item in list_at(&answer, "Items") {
                let item = value::read_item(item, &keys)?;
                size += value::size(&item);
                items.push(item);
            }
            position = match &statement {
                Some(_) => some(&answer["NextToken"]).cloned().map(Position::Token),
                None => some(&answer["LastEvaluatedKey"])
                    .cloned()
                    .map(Position::Key),
            };
            if position.is_none() || items.len() >= page_size || size >= MAX_PAGE {
                return Ok((items, position, table));
            }
        }
    }

    /// Counts the items. The server examines all of them.
    async fn count(&self, place: &Place, filter: &str) -> Result<u64, Error> {
        let table = self.keys(place, false).await?;
        let statement = (!filter.trim().is_empty()).then(|| {
            let key = table.keys.first().map(|key| key.name.as_str());
            partiql::select(place, key, filter, &[])
        });
        let mut after: Option<Value> = None;
        let mut count = 0;
        loop {
            let part = Part {
                limit: None,
                after: after.as_ref(),
                is_consistent: is_consistent(place, &table),
            };
            let (mark, number) = match &statement {
                Some(statement) => {
                    let answer = self.read(&Read::statement(&statement.text, part)?).await;
                    let mut answer = answer.map_err(|error| statement.explain(error, filter))?;
                    let number = list_at(&answer, "Items").len() as u64;
                    (answer["NextToken"].take(), number)
                }
                None => {
                    let request = Read::count(place.root(), index(place), part);
                    let mut answer = self.read(&request).await?;
                    let number = answer["Count"].as_u64().ok_or_else(|| {
                        let text = "The server did not return the number of items.";
                        Error::NotPossible(text.to_owned())
                    })?;
                    (answer["LastEvaluatedKey"].take(), number)
                }
            };
            count += number;
            after = some(&mark).cloned();
            if after.is_none() {
                return Ok(count);
            }
        }
    }
}

/// Returns the name of the index.
fn index(place: &Place) -> Option<&str> {
    (place.kind == PlaceKind::SecondaryIndex).then(|| place.name())
}

/// Returns whether a read can contain all earlier changes. The server refuses such a read for a
/// global index.
fn is_consistent(place: &Place, table: &Table) -> bool {
    index(place).is_none_or(|name| table.index(name).is_some_and(|index| !index.is_global))
}

/// Writes a condition for the partition key.
fn example(key: Option<&Key>) -> String {
    let Some(key) = key else {
        return partiql::condition("id", Some(&Data::text(SAMPLE)));
    };
    match key.kind.as_str() {
        "N" => partiql::condition(&key.name, Some(&Data::Number(SAMPLE.to_owned()))),
        // A condition cannot contain a binary value.
        "B" => format!("size({}) > {SAMPLE}", partiql::name(&key.name)),
        _ => partiql::condition(&key.name, Some(&Data::text(SAMPLE))),
    }
}

impl Documents for DynamoStore {
    fn example(&self, place: &Place) -> String {
        let table = self.api.known(place.root()).unwrap_or_default();
        let keys = match index(place).and_then(|name| table.index(name)) {
            Some(index) => &index.keys,
            None => &table.keys,
        };
        example(keys.first())
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        partiql::check(filter)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        partiql::check(&query.filter).map_err(Error::Syntax)?;
        let position = after.map(Position::read).transpose()?;
        let start = Instant::now();
        let (items, next, table) = self.api.run(control, Access::Read, async |work| {
            work.page(place, query, position).await
        })?;
        let elapsed = start.elapsed();
        self.known.learn_items(place.root(), &items);
        let keys = table.key_names();
        Ok(DocumentPage {
            elapsed,
            documents: items
                .into_iter()
                .map(|item| changes::document(item, &keys))
                .collect(),
            next: next.map(Position::write),
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        partiql::check(filter).map_err(Error::Syntax)?;
        self.api.run(control, Access::Read, async |work| {
            work.count(place, filter).await
        })
    }

    fn settle(&self, content: Data, _: bool) -> Result<Data, Error> {
        value::check(&content)?;
        Ok(content)
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        let table = self.api.known(place.root()).unwrap_or_default();
        let drafts = changes::drafts(place, &table.key_names(), changes)?;
        Ok(changes::plan(&drafts))
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.perform(place, changes, permit, control)
    }
}
