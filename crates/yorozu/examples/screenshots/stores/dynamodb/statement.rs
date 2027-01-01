//! Runs the statements of PartiQL.

use std::cmp::Ordering;

use serde_json::{Value, json};

use super::{
    Account,
    condition::{self, Condition},
    failure::{self, Failure},
    parser::{self, Source, Statement},
    table::{self, Item, Table},
};

/// The bytes that one read unit pays for. A read without the latest changes needs half a unit.
const UNIT: usize = 4_096;

/// Returns whether a statement can change something.
pub fn is_change(statement: &str) -> bool {
    !matches!(
        parser::read(statement),
        Ok(Statement::Select { .. }) | Err(_)
    )
}

pub fn run(account: &mut Account, request: &Value) -> Result<Value, Failure> {
    let text = request["Statement"].as_str().unwrap_or_default();
    match parser::read(text)? {
        Statement::Select {
            attributes,
            source,
            condition,
            order,
        } => {
            let table = account.table(&source.table)?;
            let reading = Reading {
                table,
                attributes,
                source: &source,
                condition,
                order,
            };
            reading.run(request)
        }
        Statement::Insert { table, item } => insert(account.table_mut(&table)?, &item),
        Statement::Update {
            table,
            changes,
            condition,
        } => {
            let table = account.table_mut(&table)?;
            let position = position(table, &condition)?.ok_or_else(failure::failed_condition)?;
            for (name, value) in changes {
                match value {
                    Some(value) => table.items[position].insert(name, value),
                    None => table.items[position].remove(&name),
                };
            }
            Ok(json!({ "Items": [] }))
        }
        Statement::Delete { table, condition } => {
            let table = account.table_mut(&table)?;
            match position(table, &condition) {
                Ok(Some(position)) => drop(table.items.remove(position)),
                // The statement needs no item.
                Ok(None) => {}
                Err(failure) => return Err(failure),
            }
            Ok(json!({ "Items": [] }))
        }
    }
}

fn insert(table: &mut Table, item: &Value) -> Result<Value, Failure> {
    let item: Item = serde_json::from_value(item["M"].clone()).unwrap_or_default();
    if !table.is_complete(&item) {
        return Err(failure::invalid(
            "One or more parameter values were invalid: Missing or invalid key in the item",
        ));
    }
    if table.position(&item).is_some() {
        return Err(failure::duplicate_item());
    }
    table.items.push(item);
    Ok(json!({ "Items": [] }))
}

/// Returns the position of the item that a change concerns. The condition must contain the
/// complete key.
fn position(table: &Table, condition: &Condition) -> Result<Option<usize>, Failure> {
    let keys = table.keys.iter();
    let key: Option<Item> = keys
        .map(|key| Some((key.name.to_owned(), condition.equality(key.name)?.clone())))
        .collect();
    let key = key.ok_or_else(|| {
        failure::invalid("Where clause does not contain a mandatory equality on all key attributes")
    })?;
    let Some(position) = table.position(&key) else {
        return Ok(None);
    };
    match condition.accepts(&table.items[position]) {
        true => Ok(Some(position)),
        false => Err(failure::failed_condition()),
    }
}

/// A `SELECT`.
struct Reading<'a> {
    table: &'a Table,
    attributes: Vec<String>,
    source: &'a Source,
    condition: Option<Condition>,
    order: Vec<(String, bool)>,
}

impl Reading<'_> {
    fn run(&self, request: &Value) -> Result<Value, Failure> {
        let index = self.source.index.as_deref();
        let is_consistent = request["ConsistentRead"] == true;
        if index.is_some() && is_consistent {
            return Err(table::inconsistent_index());
        }
        let mut items = self.table.sorted(index)?;
        let key = self.table.keys_of(index)?[0].name;
        let condition = self.condition.as_ref();
        let partition = condition.and_then(|condition| condition.equality(key));
        self.check_order(key, partition.is_some())?;
        if let Some(partition) = partition {
            items.retain(|item| condition::is_equal(&item[key], partition));
        }
        self.sort(&mut items);
        // The limit counts the items that the server examines.
        let start = request["NextToken"].as_str();
        let start = start.and_then(|start| start.parse().ok()).unwrap_or(0);
        let limit = request["Limit"]
            .as_u64()
            .map_or(usize::MAX, |limit| limit as usize);
        let end = items.len().min(limit.saturating_add(start));
        let examined = items.get(start..end).unwrap_or_default();
        let found = examined
            .iter()
            .filter(|item| condition.is_none_or(|condition| condition.accepts(item)));
        let found: Vec<Item> = found.map(|item| self.project(item)).collect();
        let mut answer = json!({ "Items": found });
        if end < items.len() {
            answer["NextToken"] = end.to_string().into();
        }
        if request["ReturnConsumedCapacity"] == "TOTAL" {
            let size: usize = examined.iter().map(|item| table::size(item)).sum();
            let units = size.div_ceil(UNIT).max(1) as f64;
            let units = if is_consistent { units } else { units / 2.0 };
            answer["ConsumedCapacity"] = json!({
                "TableName": self.table.name, "CapacityUnits": units,
            });
        }
        Ok(answer)
    }

    /// Only the items of one partition have an order.
    fn check_order(&self, key: &str, has_partition: bool) -> Result<(), Failure> {
        if self.order.is_empty() {
            return Ok(());
        }
        if self.condition.is_none() {
            return Err(failure::invalid(
                "Must have WHERE clause in the statement when using ORDER BY clause.",
            ));
        }
        if !has_partition {
            return Err(failure::invalid(
                "Must have at least one non-optional hash key condition in WHERE clause when \
                 using ORDER BY clause.",
            ));
        }
        let keys = self.table.keys_of(self.source.index.as_deref())?;
        let is_key = |name: &str| name == key || keys.iter().any(|part| part.name == name);
        match self.order.iter().find(|(name, _)| !is_key(name)) {
            Some((name, _)) => Err(failure::invalid(&format!(
                "Variable reference {name} in ORDER BY clause must be part of the primary key"
            ))),
            None => Ok(()),
        }
    }

    fn sort(&self, items: &mut [&Item]) {
        items.sort_by(|left, right| {
            let orders = self.order.iter().map(|(name, is_descending)| {
                let order = condition::compare(&left[name], &right[name]);
                let order = order.unwrap_or(Ordering::Equal);
                if *is_descending {
                    order.reverse()
                } else {
                    order
                }
            });
            orders.fold(Ordering::Equal, Ordering::then)
        });
    }

    fn project(&self, item: &Item) -> Item {
        let fields = item
            .iter()
            .filter(|(name, _)| self.attributes.is_empty() || self.attributes.contains(name));
        fields
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }
}
