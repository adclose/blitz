//! The session history: `history.pushState()`, `history.back()` and so on.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Waker;

use url::Url;

/// A page in the session history, or a state of a page that a script has added
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub url: Url,
    /// What the script gave to `pushState()`, as JSON
    pub state: Option<String>,
    /// Identifies the entry among those of the tab
    pub key: u64,
}

/// The session history of a tab. The embedder shows it to the user as "back" and "forward".
pub trait SessionHistory: Send + Sync {
    /// The entry that the current document was loaded for
    fn current(&self) -> Option<HistoryEntry>;

    /// The number of entries
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Add an entry of the current document after the current entry, or replace that.
    fn add(&self, entry: HistoryEntry, replace: bool);

    /// Go to another entry. If that is one of the current document, it goes to the
    /// [`HistoryInbox`], and otherwise the document is replaced.
    fn go(&self, delta: i32);

    /// Where the document hears of the entries that the user goes to
    fn connect(&self, inbox: Arc<HistoryInbox>);
}

impl HistoryEntry {
    /// An entry that has a key of its own
    pub fn new(url: Url, state: Option<String>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        Self { url, state, key }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The entries of a document that the user or a script goes to
pub struct HistoryInbox {
    entries: Mutex<Vec<HistoryEntry>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl HistoryInbox {
    pub(crate) fn new(waker: Arc<Mutex<Option<Waker>>>) -> Self {
        Self {
            entries: Mutex::default(),
            waker,
        }
    }

    /// Show another entry of the document.
    pub fn send(&self, entry: HistoryEntry) {
        lock(&self.entries).push(entry);
        if let Some(waker) = lock(&self.waker).as_ref() {
            waker.wake_by_ref();
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        lock(&self.entries).is_empty()
    }

    pub(crate) fn take(&self) -> Vec<HistoryEntry> {
        std::mem::take(&mut lock(&self.entries))
    }
}

/// The history of a document that isn't in a browser, such as one in a test
#[derive(Default)]
pub(crate) struct LocalHistory(Mutex<Local>);

#[derive(Default)]
struct Local {
    entries: Vec<HistoryEntry>,
    index: usize,
    inbox: Option<Arc<HistoryInbox>>,
}

impl SessionHistory for LocalHistory {
    fn current(&self) -> Option<HistoryEntry> {
        let local = lock(&self.0);
        local.entries.get(local.index).cloned()
    }

    fn len(&self) -> usize {
        lock(&self.0).entries.len()
    }

    fn add(&self, entry: HistoryEntry, replace: bool) {
        /// Browsers have a limit too.
        const MAX_ENTRIES: usize = 100;
        let mut local = lock(&self.0);
        if replace && !local.entries.is_empty() {
            let index = local.index;
            local.entries[index] = entry;
            return;
        }
        let end = (local.index + 1).min(local.entries.len());
        local.entries.truncate(end);
        if local.entries.len() == MAX_ENTRIES {
            local.entries.remove(0);
        }
        local.entries.push(entry);
        local.index = local.entries.len() - 1;
    }

    fn go(&self, delta: i32) {
        let mut local = lock(&self.0);
        let index = local.index as i64 + i64::from(delta);
        let Some(entry) = usize::try_from(index)
            .ok()
            .and_then(|index| local.entries.get(index).cloned())
        else {
            return;
        };
        local.index = index as usize;
        if let Some(inbox) = local.inbox.clone() {
            drop(local);
            inbox.send(entry);
        }
    }

    fn connect(&self, inbox: Arc<HistoryInbox>) {
        lock(&self.0).inbox = Some(inbox);
    }
}
