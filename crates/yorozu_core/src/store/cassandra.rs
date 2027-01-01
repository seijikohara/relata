//! Apache Cassandra, with its binary protocol.

mod api;
mod apply;
mod changes;
mod condition;
mod console;
mod cql;
mod documents;
mod failure;
mod filter;
mod link;
mod literal;
mod number;
mod places;
mod request;
mod settle;
mod structure;
mod table;
mod time;
mod tokens;
mod value;
mod work;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use super::{
    Backend, ChangePlan, ChangeReport, Console, Context, Document, DocumentChange, DocumentPage,
    DocumentQuery, Documents, Mark, Permit, Place, PlaceEntry, PlaceKind, Structure,
};
use crate::{Control, Error, ServerInfo, connection::lock};
use api::Api;
use request::Read;
use table::{CALCULATED, STORED, Schema, Table};
use work::{Header, Work};

pub use condition::write_condition;

const PRODUCT: &str = "Apache Cassandra";
/// The first version that describes its tables itself.
const FIRST_VERSION: u32 = 4;

/// Connects to a server.
pub(super) fn open(context: Context, control: &Control) -> Result<Box<dyn Backend>, Error> {
    let server = context.connector.profile.server();
    let keyspace = server.and_then(|server| server.database.clone());
    let keyspace = keyspace.filter(|keyspace| !keyspace.is_empty());
    let api = Api::new(context);
    let version = api.run(control, async |work| {
        let rows = work.rows(&Read::version()).await?;
        let version = rows.first().and_then(|row| row.first()?.as_text());
        let version = version.unwrap_or_default().to_owned();
        check_version(&version)?;
        if let Some(keyspace) = &keyspace {
            check_keyspace(work, keyspace).await?;
        }
        Ok(version)
    })?;
    Ok(Box::new(CassandraStore {
        api,
        info: ServerInfo {
            product: PRODUCT.to_owned(),
            version,
            database: keyspace,
        },
        tables: Mutex::default(),
    }))
}

/// Refuses a server without the statement `DESCRIBE`.
fn check_version(version: &str) -> Result<(), Error> {
    let number = version.split('.').next().and_then(|part| part.parse().ok());
    if number.is_some_and(|number: u32| number >= FIRST_VERSION) {
        return Ok(());
    }
    Err(Error::NotPossible(format!(
        "Yorozu needs {PRODUCT} {FIRST_VERSION}.0 or later. The server has the version {version}."
    )))
}

async fn check_keyspace(work: &Work<'_>, keyspace: &str) -> Result<(), Error> {
    for schema in [STORED, CALCULATED] {
        let condition = [("keyspace_name", keyspace)];
        let read = Read::schema(schema, "keyspaces", &["keyspace_name"], &condition);
        if !work.rows(&read).await?.is_empty() {
            return Ok(());
        }
    }
    Err(Error::NotPossible(format!(
        "The keyspace {keyspace} does not exist. Correct the settings of the connection. Capital \
         letters are significant."
    )))
}

/// A server with Cassandra.
#[derive(Debug)]
struct CassandraStore {
    api: Api,
    info: ServerInfo,
    /// The descriptions of the tables that the user opened, by their paths. A plan of changes
    /// cannot wait for the server.
    tables: Mutex<HashMap<Vec<String>, Arc<Table>>>,
}

impl CassandraStore {
    /// Returns the description from the last look at the table.
    fn table(&self, place: &Place) -> Option<Arc<Table>> {
        lock(&self.tables).get(&place.path).cloned()
    }

    fn learn(&self, place: &Place, schema: &Schema, header: &[Header]) -> Arc<Table> {
        let table = Arc::new(Table::new(schema, header));
        lock(&self.tables).insert(place.path.clone(), table.clone());
        table
    }
}

impl Backend for CassandraStore {
    fn info(&self) -> ServerInfo {
        self.info.clone()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        match parent {
            None => self.keyspaces(control),
            Some(place) if place.kind == PlaceKind::Namespace => self.members(place, control),
            Some(_) => Ok(Vec::new()),
        }
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.describe(place, control)
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }

    fn close(&self) {
        self.api.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_server_has_an_explanation() {
        for version in ["4.0", "4.1.3", "5.0.9", "5.1-SNAPSHOT", "10.0"] {
            assert_eq!(check_version(version), Ok(()));
        }
        for version in ["3.11.19", "3.0.8", "", "x"] {
            let error = check_version(version).unwrap_err().to_string();
            assert!(error.contains(version) && error.contains("4.0"), "{error}");
        }
    }
}
