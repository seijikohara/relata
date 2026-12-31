//! The passwords of the connections in the Keychain of the user.
//!
//! The service is the name of the items, and the account is the connection.

use std::io;

use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

/// The code of the Security framework for a missing item.
const ITEM_NOT_FOUND: i32 = -25_300;

/// Reads the password of a connection. Returns `None` if no password exists.
///
/// macOS can ask the user for a permission, so call the function outside the
/// main thread.
///
/// # Errors
///
/// Returns an error if the user rejects the access, or if the password is not a
/// text.
pub fn read_password(service: &str, connection: &str) -> io::Result<Option<String>> {
    match get_generic_password(service, connection) {
        Ok(password) => String::from_utf8(password)
            .map(Some)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData)),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
        Err(error) => Err(io::Error::other(error)),
    }
}

/// Stores the password of a connection, and replaces the previous one.
///
/// # Errors
///
/// Returns an error if the Keychain does not accept the password.
pub fn write_password(service: &str, connection: &str, password: &str) -> io::Result<()> {
    set_generic_password(service, connection, password.as_bytes()).map_err(io::Error::other)
}

/// Removes the password of a connection. A missing password is not an error.
///
/// # Errors
///
/// Returns an error if the Keychain does not remove the password.
pub fn delete_password(service: &str, connection: &str) -> io::Result<()> {
    match delete_generic_password(service, connection) {
        Err(error) if error.code() != ITEM_NOT_FOUND => Err(io::Error::other(error)),
        _ => Ok(()),
    }
}
