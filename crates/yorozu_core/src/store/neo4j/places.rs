//! Lists the databases, the labels, and the types of the relationships.

use super::{
    Neo4jStore, Place, PlaceEntry, PlaceKind, api::SYSTEM, message::Statement, words::quote,
    work::Work,
};
use crate::{Access, Control, Data, Error};

/// The number of counts in one statement. The planner needs more time for a longer one.
const COUNTS_PER_STATEMENT: usize = 50;

impl Neo4jStore {
    /// Lists the databases that the user can see.
    pub fn databases(&self, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        let statement = Statement::read("SHOW DATABASES YIELD name");
        let result = self.api.run(control, Access::Read, async |work| {
            work.rows(SYSTEM, &statement).await
        });
        let rows = match result {
            Ok(rows) => rows,
            // The user does not have the privilege.
            Err(Error::Server(_)) => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut names: Vec<String> = texts(&rows).collect();
        names.push(self.home.clone());
        // Every server of a cluster has a row.
        names.sort_unstable();
        names.dedup();
        Ok(names
            .into_iter()
            .map(|name| PlaceEntry {
                is_system: name == SYSTEM,
                place: Place::new(PlaceKind::Database, [name]),
                count: None,
            })
            .collect())
    }

    /// Lists the labels and the types of a database.
    pub fn names_of(&self, database: &str, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        if database == SYSTEM {
            // The server does not show the graph with its settings.
            return Ok(Vec::new());
        }
        let (labels, types, properties, counts) =
            self.api.run(control, Access::Read, async |work| {
                let list = async |text: &str| {
                    let rows = work.rows(database, &Statement::read(text)).await?;
                    let mut names: Vec<String> = texts(&rows).collect();
                    names.sort_unstable();
                    Ok::<_, Error>(names)
                };
                let labels = list("CALL db.labels() YIELD label").await?;
                let types = list("CALL db.relationshipTypes() YIELD relationshipType").await?;
                let properties = list("CALL db.propertyKeys() YIELD propertyKey").await?;
                let places = labels.iter().map(|name| (PlaceKind::Label, name));
                let places =
                    places.chain(types.iter().map(|name| (PlaceKind::RelationshipType, name)));
                let texts: Vec<String> = places.map(|(kind, name)| count(kind, name)).collect();
                let counts = counts(work, database, &texts).await?;
                Ok((labels, types, properties, counts))
            })?;
        self.names
            .add_all(database, labels.clone(), types.clone(), properties);
        let labels = labels.into_iter().map(|name| (PlaceKind::Label, name));
        let types = types
            .into_iter()
            .map(|name| (PlaceKind::RelationshipType, name));
        let entries = labels.chain(types).zip(counts);
        Ok(entries
            .map(|((kind, name), count)| PlaceEntry {
                place: Place::new(kind, [database, &name]),
                count,
                is_system: false,
            })
            .collect())
    }
}

/// Returns the first text of each row.
pub(super) fn texts(rows: &[Vec<Data>]) -> impl Iterator<Item = String> {
    let texts = rows.iter().filter_map(|row| row.first()?.as_text());
    texts.map(str::to_owned)
}

/// Writes a statement that reads the number of nodes or relationships from the records of
/// the database.
pub(super) fn count(kind: PlaceKind, name: &str) -> String {
    let name = quote(name);
    match kind {
        PlaceKind::RelationshipType => format!("MATCH ()-[r:{name}]->() RETURN count(r) AS count"),
        _ => format!("MATCH (n:{name}) RETURN count(n) AS count"),
    }
}

/// Runs several statements for a number together.
async fn counts(
    work: &Work<'_>,
    database: &str,
    texts: &[String],
) -> Result<Vec<Option<u64>>, Error> {
    let mut counts = Vec::with_capacity(texts.len());
    for part in texts.chunks(COUNTS_PER_STATEMENT) {
        let statement = Statement::read(part.join(" UNION ALL "));
        let rows = work.rows(database, &statement).await?;
        let numbers = rows.iter().map(|row| row.first()?.as_integer());
        counts.extend(numbers.map(|number| number.and_then(|number| number.try_into().ok())));
        counts.resize(counts.len().next_multiple_of(COUNTS_PER_STATEMENT), None);
    }
    counts.truncate(texts.len());
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_contains_the_quoted_name() {
        assert_eq!(
            count(PlaceKind::Label, "a`b"),
            "MATCH (n:`a``b`) RETURN count(n) AS count"
        );
        assert_eq!(
            count(PlaceKind::RelationshipType, "BOUGHT"),
            "MATCH ()-[r:`BOUGHT`]->() RETURN count(r) AS count"
        );
    }
}
