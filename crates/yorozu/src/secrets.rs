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

/// Takes over the passwords of an earlier app when the user needs them.
///
/// macOS can ask for a permission for each password of another app. A copy of
/// all passwords at the start of the app would cause many questions at once.
#[derive(Debug)]
pub struct WithEarlier<S, E> {
    current: S,
    earlier: E,
    /// macOS can ask the user in the middle of a function. Another thread must not
    /// change the password at that time, because an earlier password could replace
    /// the new one.
    order: Mutex<()>,
}

impl<S, E> WithEarlier<S, E> {
    pub fn new(current: S, earlier: E) -> Self {
        Self {
            current,
            earlier,
            order: Mutex::default(),
        }
    }
}

impl<S: Secrets, E: Secrets> Secrets for WithEarlier<S, E> {
    fn read(&self, connection: &str) -> io::Result<Option<String>> {
        let _order = self.order.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(password) = self.current.read(connection)? {
            return Ok(Some(password));
        }
        let earlier = self.earlier.read(connection)?;
        if let Some(password) = &earlier
            && let Err(error) = self.current.write(connection, password)
        {
            // The password is correct, and the next connection can copy it.
            log::warn!("The Keychain did not accept the copy of an earlier password: {error}");
        }
        Ok(earlier)
    }

    fn write(&self, connection: &str, password: &str) -> io::Result<()> {
        let _order = self.order.lock().unwrap_or_else(PoisonError::into_inner);
        self.current.write(connection, password)
    }

    /// Removes both passwords, the earlier one first. If the second step fails, an
    /// earlier password cannot return.
    fn delete(&self, connection: &str) -> io::Result<()> {
        let _order = self.order.lock().unwrap_or_else(PoisonError::into_inner);
        self.earlier.delete(connection)?;
        self.current.delete(connection)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn with_earlier(password: &str) -> WithEarlier<Memory, Memory> {
        let secrets = WithEarlier::new(Memory::default(), Memory::default());
        secrets.earlier.write("shop", password).unwrap();
        secrets
    }

    /// Contains a password that the user protected against changes.
    #[derive(Debug)]
    struct Locked;

    impl Secrets for Locked {
        fn read(&self, _: &str) -> io::Result<Option<String>> {
            Ok(None)
        }

        fn write(&self, _: &str, _: &str) -> io::Result<()> {
            Err(io::Error::other("locked"))
        }

        fn delete(&self, _: &str) -> io::Result<()> {
            Err(io::Error::other("locked"))
        }
    }

    #[test]
    fn a_connection_takes_over_its_earlier_password() {
        let secrets = with_earlier("old");
        assert_eq!(secrets.current.read("shop").unwrap(), None);
        assert_eq!(secrets.read("shop").unwrap().as_deref(), Some("old"));
        assert_eq!(
            secrets.current.read("shop").unwrap().as_deref(),
            Some("old")
        );
        assert_eq!(secrets.read("other").unwrap(), None);
    }

    #[test]
    fn a_new_password_replaces_the_earlier_one() {
        let secrets = with_earlier("old");
        secrets.write("shop", "new").unwrap();
        assert_eq!(secrets.read("shop").unwrap().as_deref(), Some("new"));
        assert_eq!(
            secrets.earlier.read("shop").unwrap().as_deref(),
            Some("old")
        );
    }

    #[test]
    fn a_removed_password_does_not_return() {
        let secrets = with_earlier("old");
        secrets.delete("shop").unwrap();
        assert_eq!(secrets.read("shop").unwrap(), None);
    }

    #[test]
    fn a_failed_copy_does_not_prevent_the_connection() {
        let secrets = WithEarlier::new(Locked, Memory::default());
        secrets.earlier.write("shop", "old").unwrap();
        assert_eq!(secrets.read("shop").unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn a_failed_removal_keeps_the_current_password() {
        let secrets = WithEarlier::new(Memory::default(), Locked);
        secrets.write("shop", "new").unwrap();
        assert!(secrets.delete("shop").is_err());
        assert_eq!(secrets.read("shop").unwrap().as_deref(), Some("new"));
    }
}
