//! The state behind the window.

mod address;
mod connections;
pub mod drafts;
mod history;
mod saved;

pub use address::{Address, parse_address};
pub use connections::{
    Connections, ConnectionsEvent, Entry, Open, OpenStore, Opened, PlaceList, SchemaContent,
    SchemaEntry, State,
};
pub use history::{HISTORY_LIMIT, History, Run};
pub use saved::{ConnectionId, PasswordSource, SavedConnection};
