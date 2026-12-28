//! The file with the cookies that outlast a session.

use std::fs::{File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::private;

/// More than the browser ever saves
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// A file with secrets, which is always replaced as a whole. That way it is never incomplete, and
/// nothing of what has been removed is left in it.
///
/// Errors are logged rather than returned, like those of the history.
pub struct CookieFile {
    path: Option<PathBuf>,
    /// Held for as long as this process may write the file
    _lock: Option<File>,
}

impl CookieFile {
    /// The file of the current user. There is none on mobile systems.
    ///
    /// If another process uses it, this one can read the file but not write it: they would undo
    /// each other's changes.
    pub fn open() -> Self {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        match crate::data_dir() {
            Ok(dir) => return Self::open_in(&dir),
            Err(error) => tracing::warn!("cookies aren't saved: {error}"),
        }
        Self {
            path: None,
            _lock: None,
        }
    }

    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    fn open_in(dir: &Path) -> Self {
        let lock = match lock(&dir.join("cookies.lock")) {
            Ok(lock) => lock,
            Err(error) => {
                tracing::warn!("cookies aren't saved: {error}");
                None
            }
        };
        Self {
            path: Some(dir.join("cookies.txt")),
            _lock: lock,
        }
    }

    /// Whether changes are saved
    pub fn is_writable(&self) -> bool {
        self.path.is_some() && self._lock.is_some()
    }

    /// The content of the file, or an empty string if there is none
    pub fn read(&self) -> String {
        let Some(path) = &self.path else {
            return String::new();
        };
        let mut content = String::new();
        let result =
            File::open(path).and_then(|file| file.take(MAX_BYTES).read_to_string(&mut content));
        match result {
            Ok(_) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                tracing::warn!("can't read the saved cookies: {error}");
                String::new()
            }
        }
    }

    /// Replace the content of the file, or remove the file if `content` is empty.
    pub fn write(&self, content: &str) {
        let Some(path) = self.path.as_ref().filter(|_| self.is_writable()) else {
            return;
        };
        if let Err(error) = replace(path, content.as_bytes()) {
            tracing::warn!("can't save cookies: {error}");
        }
    }
}

/// Returns `None` if another process has the lock.
pub(crate) fn lock(path: &Path) -> io::Result<Option<File>> {
    let file = match private::create_file(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            File::options().write(true).open(path)?
        }
        result => result?,
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub(crate) fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let remove = |path: &Path| match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let temporary = path.with_extension("tmp");
    // It is left if the browser was stopped while writing.
    remove(&temporary)?;
    if content.is_empty() {
        return remove(path);
    }
    let mut file = private::create_file(&temporary)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let name = format!("blitz-cookies-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&path);
            private::create_dir(&path).unwrap();
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let entries = std::fs::read_dir(&self.0).unwrap();
            let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn replaces_and_removes_the_file() {
        let dir = TempDir::new("replace");
        let file = CookieFile::open_in(&dir.0);
        assert_eq!(file.read(), "");
        file.write("a much longer secret");
        file.write("ü");
        assert_eq!(file.read(), "ü");
        assert_eq!(dir.names(), ["cookies.lock", "cookies.txt"]);

        // What is left of an interrupted attempt doesn't matter.
        std::fs::write(dir.0.join("cookies.tmp"), "secret").unwrap();
        file.write("");
        assert_eq!(file.read(), "");
        assert_eq!(dir.names(), ["cookies.lock"]);
        file.write("");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_files() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("private");
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        private::create_dir(&dir.0).unwrap();
        CookieFile::open_in(&dir.0).write("secret");
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.0), 0o700);
        for name in dir.names() {
            assert_eq!(mode(&dir.0.join(&name)), 0o600, "{name}");
        }
    }

    #[test]
    fn only_one_browser_writes() {
        let dir = TempDir::new("lock");
        let first = CookieFile::open_in(&dir.0);
        first.write("first");
        let second = CookieFile::open_in(&dir.0);
        assert!(first.is_writable() && !second.is_writable());
        second.write("second");
        assert_eq!(second.read(), "first");
        drop(first);
        assert!(CookieFile::open_in(&dir.0).is_writable());
    }
}
