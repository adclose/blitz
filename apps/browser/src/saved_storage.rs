//! Keeps what pages have in `localStorage` and `indexedDB` on the disk.

use std::fs::File;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use blitz_vibey_script::{Storage, StorageBackend};
use browser_persistence::StorageDir;

/// Changes come in groups, which are saved together.
const SAVE_DELAY: Duration = Duration::from_secs(1);

static SAVED_STORAGE: OnceLock<SavedStorage> = OnceLock::new();

struct Files(Arc<StorageDir>);

impl StorageBackend for Files {
    fn load(&self, key: &str) -> Option<Vec<u8>> {
        self.0.read(key)
    }

    fn save(&self, key: &str, data: Option<&[u8]>) {
        self.0.write(key, data);
    }

    fn clear(&self) {
        self.0.clear();
    }

    fn has_databases(&self) -> bool {
        self.0.has_databases()
    }

    fn open_database(&self, key: &str, create: bool) -> Option<File> {
        self.0.open_database(key, create)
    }

    fn replace_database(
        &self,
        key: &str,
        write: &mut dyn FnMut(&mut File) -> io::Result<()>,
    ) -> Option<File> {
        self.0.replace_database(key, write)
    }

    fn remove_database(&self, key: &str) {
        self.0.remove_database(key);
    }
}

pub struct SavedStorage {
    storage: Storage,
    #[cfg_attr(not(feature = "cookies"), allow(dead_code))]
    files: Arc<StorageDir>,
}

impl SavedStorage {
    /// The storage of all tabs. Changes are saved from now on.
    pub fn get() -> &'static Self {
        SAVED_STORAGE.get_or_init(|| {
            let files = Arc::new(StorageDir::open());
            let storage = Storage::with_backend(Files(Arc::clone(&files)));
            let changed = Arc::new(tokio::sync::Notify::new());
            let notify = Arc::clone(&changed);
            storage.on_change(move || notify.notify_one());

            let saver = storage.clone();
            tokio::spawn(async move {
                loop {
                    changed.notified().await;
                    tokio::time::sleep(SAVE_DELAY).await;
                    let saver = saver.clone();
                    let _ = tokio::task::spawn_blocking(move || saver.save()).await;
                }
            });
            Self { storage, files }
        })
    }

    pub fn storage(&self) -> Storage {
        self.storage.clone()
    }

    #[cfg(feature = "cookies")]
    pub fn has_data(&self) -> bool {
        self.files.has_data()
    }

    /// Forget everything, on the disk as well.
    #[cfg(feature = "cookies")]
    pub fn clear(&self) {
        self.storage.clear();
    }
}

/// Save the last changes when the browser is closed.
pub fn save_on_exit() {
    if let Some(saved) = SAVED_STORAGE.get() {
        saved.storage.save();
    }
}
