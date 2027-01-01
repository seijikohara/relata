//! Lists the tables and their indexes.

use futures_util::{StreamExt as _, TryStreamExt as _, stream};

use super::{
    DynamoStore, Place, PlaceEntry, PlaceKind,
    request::{Read, TABLE_PAGE},
    table::{Table, list_at},
    work::Work,
};
use crate::{Access, Control, Error};

/// The number of descriptions that Yorozu reads at the same time.
const PARALLEL: usize = 8;
/// The number of tables with a description in the list. The other ones have only a name until
/// the user opens them, because a region can have thousands of tables.
const MAX_DESCRIBED: usize = 200;

impl DynamoStore {
    /// Returns the tables in the order of the server. The indexes follow their table.
    pub fn tables(&self, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.api.run(control, Access::Read, async |work| {
            let names = work.table_names().await?;
            let described = names.len().min(MAX_DESCRIBED);
            let tables: Vec<Table> = stream::iter(&names[..described])
                .map(|name| work.table(name))
                .buffered(PARALLEL)
                .try_collect()
                .await?;
            self.api.keep(&names);
            let others = names[described..].iter().map(|name| named(name));
            Ok(tables.into_iter().chain(others).flat_map(entries).collect())
        })
    }
}

impl Work<'_> {
    async fn table_names(&self) -> Result<Vec<String>, Error> {
        let mut names: Vec<String> = Vec::new();
        let mut last: Option<String> = None;
        loop {
            let answer = self
                .read(&Read::tables(TABLE_PAGE, last.as_deref()))
                .await?;
            let part = list_at(&answer, "TableNames").iter();
            names.extend(part.filter_map(|name| name.as_str().map(str::to_owned)));
            last = answer["LastEvaluatedTableName"].as_str().map(str::to_owned);
            if last.is_none() {
                return Ok(names);
            }
        }
    }

    /// Describes a table. The result has only the name if the user does not have the permission,
    /// or if another user deleted the table.
    async fn table(&self, name: &str) -> Result<Table, Error> {
        match self.describe(name).await {
            Ok((table, _)) => Ok(Table::clone(&table)),
            Err(Error::Server(error)) => {
                log::debug!("The description of {name} is unknown: {error}");
                Ok(named(name))
            }
            Err(error) => Err(error),
        }
    }
}

fn named(name: &str) -> Table {
    Table {
        name: name.to_owned(),
        ..Table::default()
    }
}

/// Creates the entries of a table and of its indexes.
fn entries(table: Table) -> Vec<PlaceEntry> {
    let entry = |place, count| PlaceEntry {
        place,
        count,
        is_system: false,
    };
    let indexes = table.indexes.iter().map(|index| {
        let path = [&table.name, &index.name];
        entry(Place::new(PlaceKind::SecondaryIndex, path), index.count)
    });
    [entry(
        Place::new(PlaceKind::Table, [&table.name]),
        table.count,
    )]
    .into_iter()
    .chain(indexes)
    .collect()
}
