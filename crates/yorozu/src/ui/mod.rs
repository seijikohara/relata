//! The window and its parts.

mod commands;
pub mod compare;
pub mod dialogs;
pub mod elements;
pub mod exchange;
pub mod grid;
mod history;
pub(crate) mod notices;
pub mod palette;
pub mod shell;
mod sidebar;
pub mod sql;
pub mod table;
mod title_bar;
mod welcome;

pub use shell::Shell;
