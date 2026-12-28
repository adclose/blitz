//! The files with what pages keep in `localStorage` and `indexedDB`, one of each for each origin.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::cookie_file::{lock, replace};
use crate::private;

/// More than pages can store
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// A directory with a file for each origin. Like [`CookieFile`](crate::CookieFile), only one
/// process can write it, and errors are only logged.
pub struct StorageDir {
    path: Option<PathBuf>,
    /// Held for as long as this process may write the files
    lock: Option<File>,
}

impl StorageDir {
    /// The one of the current user. There is none on mobile systems.
    pub fn open() -> Self {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        match crate::data_dir() {
            Ok(dir) => return Self::open_in(&dir),
            Err(error) => tracing::warn!("the data of pages isn't saved: {error}"),
        }
        Self {
            path: None,
            lock: None,
        }
    }

    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    fn open_in(dir: &Path) -> Self {
        let path = dir.join("storage");
        let lock = private::create_dir(&path).and_then(|()| lock(&dir.join("storage.lock")));
        let lock = lock.unwrap_or_else(|error| {
            tracing::warn!("the data of pages isn't saved: {error}");
            None
        });
        Self {
            path: Some(path),
            lock,
        }
    }

    /// Whether there is something in it
    pub fn has_data(&self) -> bool {
        let entries = self.path.as_ref().map(std::fs::read_dir);
        entries.is_some_and(|entries| entries.is_ok_and(|mut entries| entries.next().is_some()))
    }

    /// The data that has been saved for `key`
    pub fn read(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.path.as_ref()?.join(file_name(key));
        let mut content = Vec::new();
        let result =
            File::open(&path).and_then(|file| file.take(MAX_BYTES).read_to_end(&mut content));
        if let Err(error) = result {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!("can't read the data of a page: {error}");
            }
            return None;
        }
        // It starts with the key, as others could have the same name.
        let data = content.strip_prefix(key.as_bytes())?.strip_prefix(b"\n")?;
        Some(data.to_vec())
    }

    /// Replace the data of `key`, or remove it if there is none.
    pub fn write(&self, key: &str, data: Option<&[u8]>) {
        let Some(path) = self.path.as_ref().filter(|_| self.lock.is_some()) else {
            return;
        };
        let content = data.map(|data| [key.as_bytes(), b"\n", data].concat());
        let path = path.join(file_name(key));
        if let Err(error) = replace(&path, &content.unwrap_or_default()) {
            tracing::warn!("can't save the data of a page: {error}");
        }
    }

    /// Whether databases can be saved
    pub fn has_databases(&self) -> bool {
        self.path.is_some() && self.lock.is_some()
    }

    fn database_path(&self, key: &str) -> Option<PathBuf> {
        let path = self.path.as_ref().filter(|_| self.lock.is_some())?;
        Some(path.join(file_name(key)).with_extension("db"))
    }

    /// The file with the databases of `key`. If there is none, `create` is whether to add one.
    pub fn open_database(&self, key: &str, create: bool) -> Option<File> {
        let path = self.database_path(key)?;
        match File::options().read(true).write(true).open(&path) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let file = create.then(|| private::create_file(&path))?;
                log_failure(file)
            }
            Err(error) => log_failure(Err(error)),
        }
    }

    /// Replace this file by one with what `write` writes, unless that fails.
    pub fn replace_database(
        &self,
        key: &str,
        write: &mut dyn FnMut(&mut File) -> io::Result<()>,
    ) -> Option<File> {
        let path = self.database_path(key)?;
        let temporary = path.with_extension("tmpdb");
        let mut replace = || {
            remove_file(&temporary)?;
            let mut file = private::create_file(&temporary)?;
            write(&mut file)?;
            file.sync_all()?;
            std::fs::rename(&temporary, &path)?;
            Ok(file)
        };
        let result = replace();
        if result.is_err() {
            let _ = remove_file(&temporary);
        }
        log_failure(result)
    }

    pub fn remove_database(&self, key: &str) {
        if let Some(path) = self.database_path(key) {
            log_failure(remove_file(&path));
        }
    }

    /// Remove all files.
    pub fn clear(&self) {
        let Some(path) = self.path.as_ref().filter(|_| self.lock.is_some()) else {
            return;
        };
        let result = std::fs::read_dir(path).and_then(|entries| {
            for entry in entries {
                std::fs::remove_file(entry?.path())?;
            }
            Ok(())
        });
        if let Err(error) = result {
            tracing::warn!("can't remove the data of pages: {error}");
        }
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn log_failure<T>(result: io::Result<T>) -> Option<T> {
    result
        .inspect_err(|error| tracing::warn!("can't save the databases of a page: {error}"))
        .ok()
}

/// A name that all systems allow, however long the key is
fn file_name(key: &str) -> String {
    use sha2::Digest;

    let hash = sha2::Sha256::digest(key);
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{hex}.dat")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn content(file: Option<File>) -> Vec<u8> {
        let mut content = Vec::new();
        file.unwrap().read_to_end(&mut content).unwrap();
        content
    }

    #[test]
    fn data_is_kept_by_key() {
        let name = format!("blitz-storage-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        private::create_dir(&dir).unwrap();

        let storage = StorageDir::open_in(&dir);
        assert!(!storage.has_data());
        storage.write("https://a.example", Some(b"\0\xff"));
        storage.write("https://b.example^x", Some(b"b"));
        assert!(storage.has_data());
        let other = StorageDir::open_in(&dir);
        other.write("https://a.example", None);
        assert_eq!(other.read("https://a.example"), Some(b"\0\xff".to_vec()));
        storage.write("https://a.example", None);
        assert_eq!(storage.read("https://a.example"), None);
        assert_eq!(storage.read("https://b.example^x"), Some(b"b".to_vec()));

        // Another key with the same name
        let path = dir.join("storage").join(file_name("https://c.example"));
        std::fs::write(path, b"https://d.example\nx").unwrap();
        assert_eq!(storage.read("https://c.example"), None);
        storage.clear();
        assert!(!storage.has_data());

        // Databases
        let write = |mut file: File, data: &[u8]| file.write_all(data).unwrap();
        assert!(!other.has_databases() && other.open_database("a", true).is_none());
        assert!(storage.open_database("a", false).is_none());
        write(storage.open_database("a", true).unwrap(), b"one");
        assert_eq!(content(storage.open_database("a", true)), b"one");
        let failed = storage.replace_database("a", &mut |_| Err(io::ErrorKind::Other.into()));
        assert!(failed.is_none());
        assert_eq!(content(storage.open_database("a", false)), b"one");
        let new = storage.replace_database("a", &mut |file| file.write_all(b"two"));
        // It can be read and written further.
        write(new.unwrap(), b"!");
        assert_eq!(content(storage.open_database("a", false)), b"two!");
        storage.remove_database("a");
        assert!(!storage.has_data());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
