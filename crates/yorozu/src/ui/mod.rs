//! The window and its parts.

pub mod changes;
mod commands;
pub mod compare;
pub mod console;
pub mod data_editor;
pub mod data_tree;
pub mod dialogs;
pub mod documents;
pub mod elements;
pub mod exchange;
pub mod graph;
pub mod grid;
mod history;
pub mod keys;
pub(crate) mod notices;
pub mod palette;
pub mod repeats;
pub mod shell;
mod sidebar;
pub mod sql;
pub mod table;
mod title_bar;
mod welcome;

pub use shell::Shell;
