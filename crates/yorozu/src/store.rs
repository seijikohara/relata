//! The files of the app in the folder Application Support.

use std::{
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use jiff::Timestamp;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use tempfile::NamedTempFile;
use yorozu_core::flush;

/// Reads and writes the files of the app.
#[derive(Clone, Debug)]
pub struct Store {
    /// `None` means that the app forgets everything at its end.
    folder: Option<PathBuf>,
    /// Whether the store rejects all files. See [`Self::take_over`].
    is_locked: bool,
}

/// The content of a file.
#[derive(Debug)]
pub struct Loaded<T> {
    pub content: T,
    /// Explains that the file was damaged, and where its content is now.
    pub problem: Option<String>,
    /// Whether the app can replace the file. If not, the file contains the only
    /// copy of something that the app could not read.
    pub is_replaceable: bool,
}

impl Store {
    /// Uses the folder of an app in Application Support.
    pub fn of_app(name: &str) -> Self {
        Self {
            folder: std::env::home_dir()
                .map(|home| home.join("Library/Application Support").join(name)),
            is_locked: false,
        }
    }

    /// Uses another folder.
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            folder: Some(folder.to_owned()),
            is_locked: false,
        }
    }

    /// Saves nothing.
    pub fn temporary() -> Self {
        Self {
            folder: None,
            is_locked: false,
        }
    }

    /// Copies all files of an earlier app, unless this store already has a folder.
    ///
    /// # Errors
    ///
    /// Returns an error if a file is not readable, or if the disk is full. The store
    /// then has no folder, and it rejects all files. The next start of the app can
    /// therefore repeat the copy.
    pub fn take_over(&mut self, earlier: &Self) -> io::Result<()> {
        let result = self.copy_from(earlier);
        self.is_locked = result.is_err();
        result
    }

    fn copy_from(&self, earlier: &Self) -> io::Result<()> {
        let (Some(folder), Some(earlier)) = (&self.folder, &earlier.folder) else {
            return Ok(());
        };
        if folder.exists() || !earlier.is_dir() {
            return Ok(());
        }
        let parent = folder.parent().unwrap_or(folder);
        let copy = tempfile::Builder::new()
            .prefix(".yorozu-")
            .tempdir_in(parent)?;
        for entry in std::fs::read_dir(earlier)? {
            let entry = entry?;
            // The earlier app can run at the same time. Its hidden files are temporary,
            // and they can disappear during the copy.
            let is_hidden = entry.file_name().as_encoded_bytes().starts_with(b".");
            if !is_hidden && entry.file_type()?.is_file() {
                std::fs::copy(entry.path(), copy.path().join(entry.file_name()))?;
            }
        }
        // The rename is the last step, so an incomplete copy never counts.
        std::fs::rename(copy.path(), folder)
    }

    /// Reads a file. A missing file has the default content. A damaged file
    /// keeps its content under another name, because the app writes a new one.
    pub fn read<T: DeserializeOwned + Default>(&self, name: &str) -> Loaded<T> {
        let intact = |content| Loaded {
            content,
            problem: None,
            is_replaceable: true,
        };
        let Some(file) = self.file(name) else {
            return intact(T::default());
        };
        let result = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(content) => intact(content),
            Err(reason) => {
                let (problem, is_replaceable) = set_aside(&file, &reason);
                Loaded {
                    content: T::default(),
                    problem: Some(problem),
                    is_replaceable,
                }
            }
        }
    }

    /// Reads a file with a list. An item that the app cannot read does not hide
    /// the other items. It moves to another file, and the problem names it.
    pub fn read_list<T: DeserializeOwned>(&self, name: &str) -> Loaded<Vec<T>> {
        let loaded = self.read::<Vec<Value>>(name);
        let (mut content, mut intact) = (Vec::new(), Vec::new());
        let (mut damaged, mut reasons) = (Vec::new(), Vec::new());
        for item in loaded.content {
            match T::deserialize(&item) {
                Ok(value) => {
                    content.push(value);
                    intact.push(item);
                }
                Err(error) => {
                    let title = item.get("name").and_then(Value::as_str);
                    reasons.push(format!("{} ({error})", title.unwrap_or("without a name")));
                    damaged.push(item);
                }
            }
        }
        if damaged.is_empty() {
            return Loaded {
                content,
                problem: loaded.problem,
                is_replaceable: loaded.is_replaceable,
            };
        }
        let copy = name_of_copy(Path::new(name));
        let moved = self
            .write(&copy, &damaged)
            .and_then(|()| self.write(name, &intact));
        let location = match &moved {
            Ok(()) => {
                let copy = self.file(&copy).unwrap_or_default();
                format!("The file {} contains them now.", crate::format::path(&copy))
            }
            Err(error) => format!("Yorozu could not move them to another file: {error}."),
        };
        Loaded {
            content,
            problem: Some(format!(
                "Yorozu could not read these items of {name}: {}. {location}",
                reasons.join(", ")
            )),
            is_replaceable: moved.is_ok(),
        }
    }

    /// Replaces a file. Another process never sees a part of the content.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder is not writable, or if the store rejects all
    /// files. See [`Self::take_over`].
    pub fn write<T: Serialize>(&self, name: &str, content: &T) -> io::Result<()> {
        if self.is_locked {
            return Err(io::Error::other(
                "Yorozu could not copy the data of the earlier app, so it saves nothing",
            ));
        }
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        std::fs::create_dir_all(folder)?;
        // Only the user can read the temporary file, and the final file keeps
        // these permissions.
        let mut file = NamedTempFile::new_in(folder)?;
        file.write_all(&serde_json::to_vec_pretty(content)?)?;
        flush(file.as_file())?;
        file.persist(folder.join(name))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn file(&self, name: &str) -> Option<PathBuf> {
        self.folder.as_ref().map(|folder| folder.join(name))
    }
}

/// Returns the name of the file for content that the app cannot read.
fn name_of_copy(file: &Path) -> String {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let time = Timestamp::now().strftime("%Y%m%d-%H%M%S");
    format!("{stem}-damaged-{time}.json")
}

/// Renames a file that the app cannot read. Returns a description of the
/// result, and whether the file has the new name.
fn set_aside(file: &Path, reason: &str) -> (String, bool) {
    let copy = file.with_file_name(name_of_copy(file));
    let renamed = std::fs::rename(file, &copy);
    let location = match &renamed {
        Ok(()) => format!("The file is now {}.", crate::format::path(&copy)),
        Err(error) => format!("Yorozu could not rename it: {error}."),
    };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    (
        format!("Yorozu could not read {name}: {reason}. {location}"),
        renamed.is_ok(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_returns_its_content() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::in_folder(&folder.path().join("new"));
        assert!(store.read::<Vec<u8>>("a.json").content.is_empty());
        store.write("a.json", &[1, 2]).unwrap();
        let loaded = store.read::<Vec<u8>>("a.json");
        assert_eq!(loaded.content, [1, 2]);
        assert_eq!(loaded.problem, None);
    }

    #[test]
    fn a_new_store_takes_over_the_files_of_an_earlier_app() {
        let folder = tempfile::tempdir().unwrap();
        let earlier = Store::in_folder(&folder.path().join("Earlier"));
        let mut store = Store::in_folder(&folder.path().join("New"));
        store.take_over(&earlier).unwrap();
        assert!(!folder.path().join("New").exists());

        earlier.write("a.json", &[1]).unwrap();
        std::fs::write(folder.path().join("Earlier/.tmpXYZ"), "[").unwrap();
        store.take_over(&earlier).unwrap();
        assert_eq!(store.read::<Vec<u8>>("a.json").content, [1]);
        assert_eq!(earlier.read::<Vec<u8>>("a.json").content, [1]);
        let count = |folder: &Path| std::fs::read_dir(folder).unwrap().count();
        assert_eq!(count(folder.path()), 2, "no temporary folder stays");
        assert_eq!(
            count(&folder.path().join("New")),
            1,
            "a temporary file came"
        );
    }

    #[test]
    fn a_store_with_a_folder_takes_over_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let earlier = Store::in_folder(&folder.path().join("Earlier"));
        let mut store = Store::in_folder(&folder.path().join("New"));
        earlier.write("a.json", &[1]).unwrap();
        store.write("a.json", &[2]).unwrap();
        store.take_over(&earlier).unwrap();
        assert_eq!(store.read::<Vec<u8>>("a.json").content, [2]);
    }

    #[test]
    fn the_next_start_repeats_an_incomplete_copy() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = tempfile::tempdir().unwrap();
        let earlier = Store::in_folder(&folder.path().join("Earlier"));
        let mut store = Store::in_folder(&folder.path().join("New"));
        earlier.write("a.json", &[1]).unwrap();
        let file = folder.path().join("Earlier/a.json");
        let set_mode = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o000);
        assert!(store.take_over(&earlier).is_err());
        // The app writes files while it runs and at its end.
        assert!(store.write("b.json", &[2]).is_err());
        assert!(!folder.path().join("New").exists());

        set_mode(0o600);
        store.take_over(&earlier).unwrap();
        assert_eq!(store.read::<Vec<u8>>("a.json").content, [1]);
        store.write("b.json", &[2]).unwrap();
    }

    #[test]
    fn a_damaged_file_stays_available() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.json"), "[1,").unwrap();
        let store = Store::in_folder(folder.path());
        let loaded = store.read::<Vec<u8>>("a.json");
        assert!(loaded.content.is_empty());
        assert!(loaded.problem.unwrap().contains("a-damaged-"));
        store.write("a.json", &[3]).unwrap();
        let mut texts: Vec<String> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
            .collect();
        texts.sort();
        assert_eq!(texts, ["[\n  3\n]", "[1,"]);
    }

    #[test]
    fn a_temporary_store_writes_nothing() {
        let store = Store::temporary();
        store.write("a.json", &[1]).unwrap();
        assert!(store.read::<Vec<u8>>("a.json").content.is_empty());
    }
}
