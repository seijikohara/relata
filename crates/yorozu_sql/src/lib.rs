//! Reads SQL text in the dialects of MySQL, PostgreSQL, SQLite, and SQL Server.
//!
//! The crate has no connection to a database. Every function takes the text and
//! returns at once with a result, also for unfinished text. All positions count
//! bytes from the start of the text.
//!
//! - An editor calls [`tokenize_line`] for each line, and stores one [`LineState`]
//!   for each line. After an edit, the editor starts at the changed line. It stops
//!   at the first line whose new state is equal to the stored state.
//! - [`statement_at`] finds the statement that runs at the cursor, and
//!   [`split_statements`] finds all statements of a script.
//! - [`classify()`] decides whether a statement can write. A protected connection
//!   refuses a statement for which [`StatementKind::may_write`] is true.
//! - [`find_dangers`] explains why the user confirms a statement first.
//! - [`check_expression`] finds out whether a condition that the user typed can be a
//!   part of a longer statement.
//! - [`mask_secrets`] hides the passwords of a statement before an app stores it.
//!   [`mask_failed_statement`] and [`mask_message`] do the same for a statement with a
//!   mistake, and for the answer of the server. [`mask_addresses`] hides only the
//!   passwords in addresses, in a text of any language.
//! - [`complete()`] tells what the editor suggests at the cursor, and which tables
//!   the statement has there.
//! - [`format()`] changes the white space, and keeps every token.
//!
//! ```
//! use yorozu_sql::{Dialect, classify, find_dangers, statement_at};
//!
//! let script = "SELECT 1;\nDELETE FROM users;";
//! let statement = statement_at(Dialect::Postgres, script, 12).unwrap();
//! let text = &script[statement.range];
//! assert_eq!(text, "DELETE FROM users");
//! assert!(classify(Dialect::Postgres, text).may_write());
//! let dangers = find_dangers(Dialect::Postgres, text);
//! assert_eq!(
//!     dangers[0].reason,
//!     "DELETE has no WHERE clause. The statement removes every row of users.",
//! );
//! ```

#![forbid(unsafe_code)]

mod classify;
mod code;
mod complete;
mod condition;
mod danger;
mod dialect;
mod expression;
mod format;
mod functions;
mod keywords;
mod layout;
mod lexer;
mod scope;
mod secret;
mod spacing;
mod split;
mod token;

pub use classify::{StatementKind, changes_names, classify};
pub use complete::{Completion, Suggestion, complete};
pub use danger::{Danger, DangerKind, find_dangers};
pub use dialect::Dialect;
pub use expression::{ExpressionError, check_expression};
pub use format::{FormatOptions, KeywordCase, format};
pub use lexer::{tokenize, tokenize_line};
pub use scope::TableReference;
pub use secret::{mask_addresses, mask_failed_statement, mask_message, mask_secrets};
pub use split::{Statement, split_statements, statement_at};
pub use token::{LineState, Token, TokenKind};
