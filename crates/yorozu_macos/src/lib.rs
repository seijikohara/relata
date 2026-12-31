//! The macOS functions that Yorozu needs.
//!
//! This crate contains all calls to the frameworks of macOS and therefore all
//! `unsafe` code of the app. It does not depend on a user interface framework.

mod defaults;
mod files;
mod instance;
mod keyboard;
mod keychain;
mod termination;
mod window_frame;

pub use defaults::{copy_missing_texts, read_text, write_text};
pub use files::file_from_url;
pub use instance::show_earlier_instance;
pub use keyboard::repeats_key;
pub use keychain::{delete_password, read_password, write_password};
pub use termination::ask_before_quit;
pub use window_frame::WindowFrame;
