//! The passwords of the connections.

use std::{
    collections::HashMap,
    fmt, io,
    sync::{Mutex, PoisonError},
};

/// A place for passwords. The functions can block, because macOS can ask the
/// user for a permission.
pub trait Secrets: fmt::Debug + Send + Sync {
    /// Returns the password of a connection, or `None` if no password exists.
    ///
    /// # Errors
    ///
    /// Returns an error if the user rejects the access.
    fn read(&self, connection: &str) -> io::Result<Option<String>>;

    /// Stores the password of a connection.
    ///
    /// # Errors
    ///
    /// Returns an error if the place does not accept the password.
    fn write(&self, connection: &str, password: &str) -> io::Result<()>;

    /// Removes the password of a connection.
    ///
    /// # Errors
    ///
    /// Returns an error if the place does not remove the password.
    fn delete(&self, connection: &str) -> io::Result<()>;
}

/// The items of one app in the Keychain of the user.
#[derive(Clone, Copy, Debug)]
pub struct Keychain {
    /// The name of the items.
    pub service: &'static str,
}

impl Secrets for Keychain {
    fn read(&self, connection: &str) -> io::Result<Option<String>> {
        yorozu_macos::read_password(self.service, connection)
    }

    fn write(&self, connection: &str, password: &str) -> io::Result<()> {
        yorozu_macos::write_password(self.service, connection, password)
    }

    fn delete(&self, connection: &str) -> io::Result<()> {
        yorozu_macos::delete_password(self.service, connection)
    }
}

/// Keeps the passwords until the app ends. The tests and the pictures use this
/// type, so they never read the Keychain.
#[derive(Default)]
pub struct Memory(Mutex<HashMap<String, String>>);

impl fmt::Debug for Memory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Memory")
    }
}

impl Secrets for Memory {
    fn read(&self, connection: &str) -> io::Result<Option<String>> {
        let passwords = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(passwords.get(connection).cloned())
    }

    fn write(&self, connection: &str, password: &str) -> io::Result<()> {
        let mut passwords = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        passwords.insert(connection.to_owned(), password.to_owned());
        Ok(())
    }

    fn delete(&self, connection: &str) -> io::Result<()> {
        let mut passwords = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        passwords.remove(connection);
        Ok(())
    }
}
