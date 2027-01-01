//! Follows `ON UPDATE CASCADE` through several tables.

use std::collections::{BTreeMap, BTreeSet};

use super::{DistantReference, ForeignKey, REPLACEMENTS, TableName};

/// A column that gets a new value through `ON UPDATE CASCADE`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Follower {
    table: TableName,
    column: String,
    /// The column of the first table with the change.
    source: String,
}

impl Follower {
    /// Returns whether the reference points to the column. SQLite ignores the case
    /// of all names, and MySQL ignores the case of some names.
    fn is_target(&self, key: &ForeignKey) -> bool {
        let is_column = |column: &String| column.eq_ignore_ascii_case(&self.column);
        key.target.schema.eq_ignore_ascii_case(&self.table.schema)
            && key.target.name.eq_ignore_ascii_case(&self.table.name)
            && key.target_columns.iter().any(is_column)
    }
}

/// Returns the columns of a reference that follow a column of its target.
fn followers<'a>(
    key: &'a ForeignKey,
    target: &'a str,
    source: &'a str,
) -> impl Iterator<Item = Follower> + use<'a> {
    let pairs = key.columns.iter().zip(&key.target_columns);
    let pairs = pairs.filter(|_| key.on_update == "CASCADE");
    pairs
        .filter(move |(_, column)| column.eq_ignore_ascii_case(target))
        .map(move |(column, _)| Follower {
            table: key.table.clone(),
            column: column.clone(),
            source: source.to_owned(),
        })
}

/// Adds the items that the list does not contain.
fn add_new<T: PartialEq>(list: &mut Vec<T>, items: impl IntoIterator<Item = T>) {
    for item in items {
        if !list.contains(&item) {
            list.push(item);
        }
    }
}

/// Finds the references that lose their values after a new key of the first table,
/// although they point to another table. `referenced_by` contains the references to the
/// first table.
///
/// `read` returns the references to some tables of a schema. The function needs no answer
/// if no reference has the action `CASCADE`.
pub(super) fn find<E>(
    referenced_by: &[ForeignKey],
    mut read: impl FnMut(&str, &[&str]) -> Result<Vec<ForeignKey>, E>,
) -> Result<Vec<DistantReference>, E> {
    let mut found = Vec::new();
    let mut reached = Vec::new();
    for key in referenced_by {
        for column in &key.target_columns {
            add_new(&mut reached, followers(key, column, column));
        }
    }
    let mut start = 0;
    while start < reached.len() {
        let latest = reached[start..].to_vec();
        start = reached.len();
        let mut tables: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for Follower { table, .. } in &latest {
            tables.entry(&table.schema).or_default().insert(&table.name);
        }
        for (schema, names) in tables {
            let names: Vec<&str> = names.into_iter().collect();
            for key in read(schema, &names)? {
                for follower in latest.iter().filter(|follower| follower.is_target(&key)) {
                    if REPLACEMENTS.contains(&key.on_update.as_str()) {
                        let (column, key) = (follower.source.clone(), key.clone());
                        add_new(&mut found, [DistantReference { column, key }]);
                    }
                    let more = followers(&key, &follower.column, &follower.source);
                    add_new(&mut reached, more);
                }
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> TableName {
        let (schema, name) = text.split_once('.').unwrap();
        TableName {
            schema: schema.to_owned(),
            name: name.to_owned(),
        }
    }

    /// Reads a reference such as `s.pets(owner) s.owners(id) CASCADE`.
    fn key(text: &str) -> ForeignKey {
        let mut parts = text.splitn(3, ' ');
        let mut place = || {
            let (table, columns) = parts.next().unwrap().split_once('(').unwrap();
            let columns = columns.trim_end_matches(')').split(',').map(str::to_owned);
            (name(table), columns.collect())
        };
        let ((table, columns), (target, target_columns)) = (place(), place());
        ForeignKey {
            name: String::new(),
            table,
            columns,
            target,
            target_columns,
            on_update: parts.next().unwrap().to_owned(),
            on_delete: "NO ACTION".to_owned(),
        }
    }

    /// Returns the found references to the keys of the table `s.a`, and the tables of each
    /// question.
    fn search(keys: &[&str]) -> (Vec<String>, Vec<String>) {
        let keys: Vec<ForeignKey> = keys.iter().map(|text| key(text)).collect();
        let to = |schema: &str, tables: &[&str]| -> Vec<ForeignKey> {
            let keys = keys.iter().filter(|key| {
                key.target.schema == schema && tables.contains(&key.target.name.as_str())
            });
            keys.cloned().collect()
        };
        let mut questions = Vec::new();
        let found = find(&to("s", &["a"]), |schema, tables| {
            questions.push(format!("{schema}: {}", tables.join(" ")));
            Ok::<_, std::convert::Infallible>(to(schema, tables))
        });
        let found = found.unwrap().into_iter();
        let found = found.map(|found| format!("{} {}", found.column, found.key.table));
        (found.collect(), questions)
    }

    #[test]
    fn a_table_without_cascades_needs_no_question() {
        let keys = ["s.b(a) s.a(id) SET NULL", "s.c(b) s.b(a) SET NULL"];
        assert_eq!(search(&keys), (vec![], vec![]));
    }

    #[test]
    fn a_reference_behind_another_table_loses_its_value() {
        let keys = [
            "s.b(a) s.a(id) CASCADE",
            "s.c(b) s.b(a) SET NULL",
            "s.d(b) s.b(a) SET DEFAULT",
            // Neither another column nor another action changes a value.
            "s.e(b) s.b(id) SET NULL",
            "s.f(b) s.b(a) NO ACTION",
        ];
        let found = vec!["id s.c".to_owned(), "id s.d".to_owned()];
        assert_eq!(search(&keys), (found, vec!["s: b".to_owned()]));
    }

    #[test]
    fn several_tables_and_schemas_are_between_the_references() {
        let keys = [
            "s.b(x,y) s.a(id,code) CASCADE",
            "t.c(x) s.a(id) CASCADE",
            "t.d(p,q) s.b(y,z) CASCADE",
            "t.e(p) t.d(p) SET NULL",
            "t.f(x) t.c(x) SET NULL",
        ];
        let (found, questions) = search(&keys);
        // Only the column `code` of the first table reaches the table `e`.
        assert_eq!(found, ["id t.f", "code t.e"]);
        assert_eq!(questions, ["s: b", "t: c", "t: d"]);
    }

    #[test]
    fn a_circle_of_references_ends() {
        let keys = [
            "s.a(parent) s.a(id) CASCADE",
            "s.b(a) s.a(parent) CASCADE",
            "s.a(id) s.b(a) CASCADE",
            "s.c(a) s.a(parent) SET NULL",
        ];
        let (found, questions) = search(&keys);
        assert_eq!(found[0], "id s.c");
        assert!(questions.len() < 8, "{questions:?}");
    }
}
