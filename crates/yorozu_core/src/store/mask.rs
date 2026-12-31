//! The text in place of a password that a command contains.

/// The same placeholder as in the SQL console. A text without quotation marks prevents
/// that a command from the history sets the placeholder as the password.
pub(super) const MASK: &str = "<hidden>";
