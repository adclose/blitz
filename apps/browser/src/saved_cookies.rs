//! Keeps the cookies on the disk up to date with those that requests use.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use blitz_net::CookieJar;
use browser_persistence::CookieFile;

/// Changes come in groups, which are saved together.
const SAVE_DELAY: Duration = Duration::from_secs(1);

static SAVED_COOKIES: OnceLock<SavedCookies> = OnceLock::new();

#[derive(Clone)]
pub struct SavedCookies {
    jar: Arc<CookieJar>,
    file: Arc<Mutex<CookieFile>>,
}

impl SavedCookies {
    /// Load the cookies of the last session into `jar`, and save its changes from now on.
    pub fn open(jar: Arc<CookieJar>) -> Self {
        let file = CookieFile::open();
        jar.restore(&file.read());
        let this = Self {
            jar,
            file: Arc::new(Mutex::new(file)),
        };
        let _ = SAVED_COOKIES.set(this.clone());

        let saver = this.clone();
        let mut changes = saver.jar.subscribe();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                tokio::time::sleep(SAVE_DELAY).await;
                changes.mark_unchanged();
                let saver = saver.clone();
                let _ = tokio::task::spawn_blocking(move || saver.save()).await;
            }
        });
        this
    }

    pub fn jar(&self) -> &Arc<CookieJar> {
        &self.jar
    }

    /// Whether cookies are kept for the next session
    pub fn is_saving(&self) -> bool {
        self.lock_file().is_writable()
    }

    /// Forget all cookies, on the disk as well.
    pub fn clear(&self) {
        self.jar.clear();
        self.save();
    }

    fn save(&self) {
        // The cookies are read with the lock held, so older ones never replace newer ones.
        let file = self.lock_file();
        file.write(&self.jar.save());
    }

    fn lock_file(&self) -> std::sync::MutexGuard<'_, CookieFile> {
        self.file.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Save the last changes when the browser is closed.
pub fn save_on_exit() {
    if let Some(cookies) = SAVED_COOKIES.get() {
        cookies.save();
    }
}
