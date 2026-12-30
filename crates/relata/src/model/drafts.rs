//! The SQL texts that the user has not finished.

use gpui_kit::SharedString;
use serde::{Deserialize, Serialize};

use super::ConnectionId;
use crate::store::Store;

const FILE: &str = "editors.json";

/// The content of an SQL editor. The next start of the app shows it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub connection: Option<ConnectionId>,
    pub sql: SharedString,
}

/// Reads the drafts of the previous start.
pub fn load(store: &Store) -> Vec<Draft> {
    let loaded = store.read::<Vec<Draft>>(FILE);
    if let Some(problem) = loaded.problem {
        log::error!("The SQL editors are not available: {problem}");
    }
    loaded.content
}

/// Replaces the drafts for the next start.
pub fn save(store: &Store, drafts: &[Draft]) {
    if let Err(error) = store.write(FILE, &drafts) {
        log::error!("The SQL editors are not saved: {error}");
    }
}
