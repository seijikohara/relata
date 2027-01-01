//! Reads the answers of the server, and translates them for the user.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    super::{
        documents::{MAX_PAGE, some},
        request::{EXECUTE_STATEMENT, Read, Write},
        table::{list_at, text_at},
        value,
        work::Work,
    },
    Known,
    parse::Parsed,
};
use crate::{Access, Data, Error, Reply};

const CAPACITY: &str = "ReturnConsumedCapacity";

/// How an operation that returns items continues after an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Paging {
    /// The field of the answer with the mark for the next request.
    mark: &'static str,
    /// The field of the request for the mark.
    start: &'static str,
}

/// Returns how an operation continues, or `None` for an operation that returns no items.
fn paging(operation: &str) -> Option<Paging> {
    let (mark, start) = match operation {
        EXECUTE_STATEMENT => ("NextToken", "NextToken"),
        "Query" | "Scan" => ("LastEvaluatedKey", "ExclusiveStartKey"),
        "BatchGetItem" => ("UnprocessedKeys", "RequestItems"),
        // The answer has one item, so it has no mark.
        "GetItem" => ("LastEvaluatedKey", "ExclusiveStartKey"),
        _ => return None,
    };
    Some(Paging { mark, start })
}

/// Returns the items of an answer with the names of their tables. Only `BatchGetItem` names the
/// tables.
fn items(answer: &Value) -> Vec<(Option<&str>, &[Value])> {
    if let Some(item) = some(&answer["Item"]) {
        return vec![(None, std::slice::from_ref(item))];
    }
    match answer["Responses"].as_object() {
        Some(tables) => {
            let tables = tables.iter();
            let tables = tables.map(|(table, items)| {
                let items = items.as_array().map_or(&[][..], Vec::as_slice);
                (Some(table.as_str()), items)
            });
            tables.collect()
        }
        None => vec![(None, list_at(answer, "Items"))],
    }
}

/// Counts the items, and keeps only the first ones.
struct Results<'a> {
    limit: usize,
    /// The number of the items that the user sees.
    shown: usize,
    /// The number of the items of a request that only counts them.
    counted: Option<u64>,
    /// The size of the items that the user sees, in bytes.
    size: usize,
    is_empty: bool,
    /// The items of each table, if the answers name the tables.
    tables: BTreeMap<String, u64>,
    capacity: Option<f64>,
    on_reply: &'a mut dyn FnMut(Reply),
}

impl Results<'_> {
    /// Adds the items of an answer. Returns whether the user sees all of them.
    fn add(&mut self, items: Vec<Data>, table: Option<&str>) -> bool {
        let count = items.len();
        let rest = self.limit.saturating_sub(self.shown);
        let items: Vec<Data> = items.into_iter().take(rest).collect();
        self.shown += items.len();
        self.size += items.iter().map(value::size).sum::<usize>();
        if let Some(table) = table {
            *self.tables.entry(table.to_owned()).or_default() += items.len() as u64;
        }
        if !items.is_empty() {
            self.is_empty = false;
            (self.on_reply)(Reply::Documents(items));
        }
        count <= rest
    }

    fn is_full(&self) -> bool {
        self.counted.is_none() && (self.shown >= self.limit || self.size >= MAX_PAGE)
    }

    fn add_capacity(&mut self, answer: &Value) {
        if let Some(units) = capacity(answer) {
            self.capacity = Some(self.capacity.unwrap_or(0.0) + units);
        }
    }

    /// Describes the number of the items and the work of the server.
    fn message(&self, subject: &str) -> String {
        let count = self.counted.unwrap_or(self.shown as u64);
        let mut text = counted(count, "item", "items");
        if self.tables.len() > 1 {
            let tables = self.tables.iter();
            let tables = tables.map(|(table, count)| format!("{} from {table}", grouped(*count)));
            text.push_str(&format!(": {}", tables.collect::<Vec<_>>().join(", ")));
        }
        text.push('.');
        if let Some(units) = self.capacity {
            let noun = if units == 1.0 { "unit" } else { "units" };
            let units = decimal(units);
            text.push_str(&format!(" The {subject} used {units} read {noun}."));
        }
        text
    }
}

/// Returns the units that an answer reports. A request with several tables has a list of them.
fn capacity(answer: &Value) -> Option<f64> {
    let units = |part: &Value| part["CapacityUnits"].as_f64();
    match &answer["ConsumedCapacity"] {
        Value::Array(parts) if !parts.is_empty() => Some(parts.iter().filter_map(units).sum()),
        part => units(part),
    }
}

/// Writes a number with a comma after each group of three digits.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Writes a number of units. The server counts in halves, so the other digits are errors of a
/// sum.
fn decimal(number: f64) -> String {
    let text = format!("{number:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let whole = whole.parse().map_or_else(|_| whole.to_owned(), grouped);
    match fraction {
        "" => whole,
        fraction => format!("{whole}.{fraction}"),
    }
}

pub(super) fn counted(number: u64, singular: &str, plural: &str) -> String {
    let noun = if number == 1 { singular } else { plural };
    format!("{} {noun}", grouped(number))
}

/// Translates JSON of the API without a change of its form.
fn raw(value: &Value) -> Data {
    let text = value.to_string();
    Data::parse(&text).unwrap_or(Data::Text(text))
}

/// Shows an answer that has no items.
fn show(answer: &Value, on_reply: &mut dyn FnMut(Reply)) {
    let is_empty = answer.as_object().is_none_or(serde_json::Map::is_empty);
    on_reply(match is_empty {
        true => Reply::Message("Done.".to_owned()),
        false => Reply::Value(raw(answer)),
    });
}

impl Work<'_> {
    /// Runs an operation that only reads. An operation that returns items continues until the
    /// limit.
    pub(super) async fn ask(
        &self,
        parsed: &Parsed,
        known: &Known,
        limit: usize,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<(), Error> {
        let operation = parsed.operation.as_str();
        let mut body = parsed.body.clone();
        let Some(paging) = paging(operation) else {
            let answer = self.read(&Read::operation(operation, &body)?).await?;
            show(&answer, on_reply);
            return Ok(());
        };
        if body.get(CAPACITY).is_none() {
            body[CAPACITY] = "TOTAL".into();
        }
        // The user wants one answer of the server.
        let is_single = body.get("Limit").is_some();
        let mut results = Results {
            limit,
            shown: 0,
            counted: None,
            size: 0,
            is_empty: true,
            tables: BTreeMap::new(),
            capacity: None,
            on_reply,
        };
        let only_table = table(parsed);
        let mut is_truncated = false;
        let mut mark = None;
        let mut repetitions = 0;
        loop {
            let answer = self.read(&Read::operation(operation, &body)?).await?;
            results.add_capacity(&answer);
            if answer.get("Items").is_none()
                && let Some(count) = answer["Count"].as_u64()
            {
                results.counted = Some(results.counted.unwrap_or(0) + count);
            }
            for (table, items) in items(&answer) {
                let name = table.or(only_table.as_deref());
                let items = self.read_items(name, items).await?;
                known.learn_items(name.unwrap_or_default(), &items);
                is_truncated |= !results.add(items, table);
            }
            let next = some(&answer[paging.mark]);
            let next = next.filter(|next| next.as_object().is_none_or(|next| !next.is_empty()));
            let Some(next) = next else {
                break;
            };
            // The server can have a mark without more items. Only another request would show it,
            // and the request could examine the complete table.
            is_truncated |= !is_single && results.is_full();
            if is_truncated {
                break;
            }
            if is_single {
                mark = Some(raw(&json!({ paging.mark: next })));
                break;
            }
            body[paging.start] = next.clone();
            if operation == "BatchGetItem" {
                // The server asks for a pause, because it can have too much work.
                self.pause(repetitions).await?;
                repetitions += 1;
            }
        }
        if results.is_empty && results.counted.is_none() {
            // The empty list shows that the operation ran.
            (results.on_reply)(Reply::Documents(Vec::new()));
        }
        if is_truncated {
            (results.on_reply)(Reply::Truncated);
        }
        if let Some(mark) = mark {
            // The user needs the mark for the next request.
            (results.on_reply)(Reply::Value(mark));
        }
        let subject = match parsed.is_statement() {
            true => "statement",
            false => "request",
        };
        let message = results.message(subject);
        (results.on_reply)(Reply::Message(message));
        Ok(())
    }

    /// Translates items. The attributes of the key are the first ones.
    async fn read_items(&self, table: Option<&str>, items: &[Value]) -> Result<Vec<Data>, Error> {
        let keys = match table {
            Some(table) if !items.is_empty() => self.key_names(table).await?,
            _ => Vec::new(),
        };
        let items = items.iter();
        items.map(|item| value::read_item(item, &keys)).collect()
    }

    /// Returns the attributes of the key, or nothing if the user cannot read the description.
    async fn key_names(&self, table: &str) -> Result<Vec<String>, Error> {
        if let Some(table) = self.api.known(table) {
            return Ok(table.key_names());
        }
        match self.describe(table).await {
            Ok((table, _)) => Ok(table.key_names()),
            Err(Error::Server(error)) => {
                log::debug!("The keys of {table} are unknown: {error}");
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    /// Runs an operation that can change something.
    pub(super) async fn change(
        &self,
        parsed: &Parsed,
        request: &Write,
        known: &Known,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<(), Error> {
        let answer = self.write(request).await?;
        let answer = answer.map_err(|rejection| rejection.report(Access::Write))?;
        let Some((text, statement)) = parsed.statement() else {
            show(&answer, on_reply);
            return Ok(());
        };
        let first = &statement.tokens[0];
        let is_returning = statement.words().any(|word| word.is(text, "RETURNING"));
        let items = list_at(&answer, "Items");
        // The server has no count. Each statement changes exactly one item or fails, except that
        // `DELETE` also succeeds without an item.
        let message = if first.is(text, "INSERT") {
            "Inserted 1 item.".to_owned()
        } else if first.is(text, "UPDATE") {
            "Updated 1 item.".to_owned()
        } else if first.is(text, "DELETE") && is_returning {
            format!("Deleted {}.", counted(items.len() as u64, "item", "items"))
        } else if first.is(text, "DELETE") {
            "Deleted the item, if the table contained it.".to_owned()
        } else {
            show(&answer, on_reply);
            return Ok(());
        };
        if !items.is_empty() {
            let table = statement.table(text);
            let items = self.read_items(table.as_deref(), items).await;
            // The change is complete, so a problem with its result is no failure.
            let items = items.unwrap_or_else(|error| {
                log::debug!("The items of a change are not readable: {error}");
                list_at(&answer, "Items").iter().map(raw).collect()
            });
            known.learn_items(table.as_deref().unwrap_or_default(), &items);
            on_reply(Reply::Documents(items));
        }
        on_reply(Reply::Message(message));
        Ok(())
    }
}

/// Returns the table of an operation that names only one.
fn table(parsed: &Parsed) -> Option<String> {
    if let Some((text, statement)) = parsed.statement() {
        return statement.table(text);
    }
    let name = text_at(&parsed.body, "TableName");
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_units_of_all_tables_count() {
        for (answer, expected) in [
            (json!({}), None),
            (json!({"ConsumedCapacity": []}), None),
            (
                json!({"ConsumedCapacity": {"CapacityUnits": 0.5}}),
                Some(0.5),
            ),
            (
                json!({"ConsumedCapacity": [{"CapacityUnits": 0.5}, {"CapacityUnits": 2.0}]}),
                Some(2.5),
            ),
        ] {
            assert_eq!(capacity(&answer), expected, "{answer}");
        }
    }

    #[test]
    fn a_number_is_easy_to_read() {
        for (number, expected) in [
            (0.0, "0"),
            (0.5, "0.5"),
            (1.0, "1"),
            (128.5, "128.5"),
            (1234.0, "1,234"),
            (1_234_567.5, "1,234,567.5"),
        ] {
            assert_eq!(decimal(number), expected);
        }
        assert_eq!(counted(1, "item", "items"), "1 item");
        assert_eq!(counted(0, "item", "items"), "0 items");
        assert_eq!(counted(1000, "item", "items"), "1,000 items");
    }
}
