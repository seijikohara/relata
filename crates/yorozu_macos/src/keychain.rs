//! The passwords of the connections in the Keychain of the user.

use std::io;

use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

/// The name of the items in the Keychain. The account is the connection.
const SERVICE: &str = "io.github.seijikohara.yorozu";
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
pub fn read_password(connection: &str) -> io::Result<Option<String>> {
    match get_generic_password(SERVICE, connection) {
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
pub fn write_password(connection: &str, password: &str) -> io::Result<()> {
    set_generic_password(SERVICE, connection, password.as_bytes()).map_err(io::Error::other)
}

/// Removes the password of a connection. A missing password is not an error.
///
/// # Errors
///
/// Returns an error if the Keychain does not remove the password.
pub fn delete_password(connection: &str) -> io::Result<()> {
    match delete_generic_password(SERVICE, connection) {
        Err(error) if error.code() != ITEM_NOT_FOUND => Err(io::Error::other(error)),
        _ => Ok(()),
    }
}
