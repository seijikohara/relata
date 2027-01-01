//! Applies the changes of a transaction.
//!
//! The reader knows the conditions and the updates that Yorozu writes: equal values, existing
//! and missing attributes, `SET`, and `REMOVE`.

use serde_json::{Value, json};

use super::{
    Account, condition,
    failure::{self, Failure},
    table::{Item, Table},
};

/// The kinds of a change in a transaction.
const KINDS: [&str; 3] = ["Put", "Update", "Delete"];

/// Applies all changes, or none of them.
pub fn run(account: &mut Account, request: &Value) -> Result<Value, Failure> {
    let changes = request["TransactItems"].as_array();
    let changes: Vec<Change<'_>> = changes
        .into_iter()
        .flatten()
        .map(|change| Change::read(change).ok_or_else(unknown))
        .collect::<Result<_, _>>()?;
    let mut failed = Vec::new();
    for change in &changes {
        let table = account.table(change.table())?;
        failed.push(!change.accepts(table)?);
    }
    if failed.contains(&true) {
        return Err(failure::canceled(&failed));
    }
    for change in &changes {
        change.apply(account.table_mut(change.table())?)?;
    }
    Ok(json!({}))
}

fn unknown() -> Failure {
    failure::invalid("The sample server does not know the expression")
}

struct Change<'a> {
    kind: &'a str,
    request: &'a Value,
}

impl<'a> Change<'a> {
    fn read(change: &'a Value) -> Option<Self> {
        let mut kinds = KINDS.iter();
        kinds.find_map(|kind| {
            let request = change.get(*kind)?;
            Some(Self { kind, request })
        })
    }

    fn table(&self) -> &str {
        self.request["TableName"].as_str().unwrap_or_default()
    }

    /// Returns the new item, or the key of the present one.
    fn item(&self) -> Item {
        let name = if self.kind == "Put" { "Item" } else { "Key" };
        serde_json::from_value(self.request[name].clone()).unwrap_or_default()
    }

    /// Returns the name of an attribute.
    fn name(&self, placeholder: &str) -> Result<&str, Failure> {
        let name = self.request["ExpressionAttributeNames"][placeholder].as_str();
        name.ok_or_else(unknown)
    }

    fn value(&self, placeholder: &str) -> Result<&Value, Failure> {
        let value = self.request["ExpressionAttributeValues"].get(placeholder);
        value.ok_or_else(unknown)
    }

    /// Checks the condition with the present item.
    fn accepts(&self, table: &Table) -> Result<bool, Failure> {
        let key = self.item();
        if !table.is_complete(&key) {
            let message = "The provided key element does not match the schema";
            return Err(failure::invalid(message));
        }
        let missing = Item::new();
        let position = table.position(&key);
        let item = position.map_or(&missing, |position| &table.items[position]);
        let expression = self.request["ConditionExpression"].as_str();
        let Some(expression) = expression else {
            return Ok(true);
        };
        for part in expression.split(" AND ") {
            let argument = |function: &str| part.strip_prefix(function)?.strip_suffix(')');
            let is_met = if let Some(name) = argument("attribute_exists(") {
                item.contains_key(self.name(name)?)
            } else if let Some(name) = argument("attribute_not_exists(") {
                !item.contains_key(self.name(name)?)
            } else {
                let (name, value) = part.split_once(" = ").ok_or_else(unknown)?;
                let (stored, value) = (item.get(self.name(name)?), self.value(value)?);
                stored.is_some_and(|stored| condition::is_equal(stored, value))
            };
            if !is_met {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn apply(&self, table: &mut Table) -> Result<(), Failure> {
        let item = self.item();
        let position = table.position(&item);
        match (self.kind, position) {
            ("Put", Some(position)) => table.items[position] = item,
            ("Put", None) => table.items.push(item),
            ("Delete", position) => {
                position.map(|position| table.items.remove(position));
            }
            (_, position) => {
                let position = position.unwrap_or_else(|| {
                    table.items.push(item);
                    table.items.len() - 1
                });
                self.update(&mut table.items[position])?;
            }
        }
        Ok(())
    }

    fn update(&self, item: &mut Item) -> Result<(), Failure> {
        let text = self.request["UpdateExpression"].as_str();
        let text = text.unwrap_or_default();
        let (settings, removals) = match text.strip_prefix("REMOVE ") {
            Some(removals) => ("", removals),
            None => text.split_once(" REMOVE ").unwrap_or((text, "")),
        };
        let settings = settings.trim_start_matches("SET ").split(", ");
        for setting in settings.filter(|setting| !setting.is_empty()) {
            let (name, value) = setting.split_once(" = ").ok_or_else(unknown)?;
            item.insert(self.name(name)?.to_owned(), self.value(value)?.clone());
        }
        for name in removals.split(", ").filter(|name| !name.is_empty()) {
            item.remove(self.name(name)?);
        }
        Ok(())
    }
}
