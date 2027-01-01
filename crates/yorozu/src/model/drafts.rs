//! The texts of the editors that the user has not finished.

use gpui_kit::SharedString;
use serde::{Deserialize, Serialize};
use yorozu_core::Place;

use super::ConnectionId;
use crate::store::Store;

const FILE: &str = "editors.json";

/// The content of an SQL editor or of a console. The next start of the app shows it
/// again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub connection: Option<ConnectionId>,
    /// The database for the commands of a console.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// The SQL text, or the commands of a console.
    pub sql: SharedString,
}

/// Reads the drafts of the previous start.
pub fn load(store: &Store) -> Vec<Draft> {
    let loaded = store.read::<Vec<Draft>>(FILE);
    if let Some(problem) = loaded.problem {
        log::error!("The editors are not available: {problem}");
    }
    loaded.content
}

/// Replaces the drafts for the next start.
pub fn save(store: &Store, drafts: &[Draft]) {
    if let Err(error) = store.write(FILE, &drafts) {
        log::error!("The editors are not saved: {error}");
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::PlaceKind;

    use super::*;

    #[test]
    fn the_keyspace_of_a_console_survives_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::in_folder(folder.path());
        let drafts = [Draft {
            connection: Some("1".into()),
            place: Some(Place::new(PlaceKind::Namespace, ["shop"])),
            sql: "SELECT * FROM orders".into(),
        }];
        save(&store, &drafts);
        assert_eq!(load(&store), drafts);
    }
}
