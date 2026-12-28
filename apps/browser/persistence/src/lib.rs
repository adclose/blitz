//! Persistence layer for the browser app.
//!
//! Exposes [`HistoryStore`], an on-disk browsing-history store, [`CookieFile`] and [`StorageDir`]. Only the user
//! can read the files.
//!
//! ## Best-effort durability
//!
//! Every write path here is best-effort and may silently no-op:
//!
//! - On desktop, if `ProjectDirs::from` returns `None` or the data dir is
//!   unwritable, the database is in-memory only — the on-disk view
//!   is empty across restarts but the in-process store still works.
//! - On mobile (Android, iOS) the store always opens an in-memory database;
//!   history is in-process only and does not persist across launches.
//! - Database errors are logged at `warn` and swallowed; callers
//!   never see a `Result`.
//!
//! This is intentional: history is UX state, not load-bearing on the rest of
//! the browser, and a transient disk failure must not propagate into a
//! navigation error. Callers must not rely on a write being durable.
//!
//! ## Threading
//!
//! All methods are synchronous and will block on disk I/O. The crate is
//! runtime-agnostic — callers are responsible for keeping disk work off any
//! latency-sensitive thread (e.g. by wrapping calls in `spawn_blocking`).

mod cookie_file;
mod private;
mod storage_dir;

pub use cookie_file::CookieFile;
pub use storage_dir::StorageDir;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use redb::backends::InMemoryBackend;
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use url::Url;

/// `(visited_at in unix seconds, tie-breaker)`, so that iteration order is visit order.
type Key = (u64, u64);
/// `(url, title, favicon_url)`
type Value = (&'static str, &'static str, Option<&'static str>);

// The table name carries the schema version: a change to `Key` or `Value` needs a new name.
const HISTORY: TableDefinition<Key, Value> = TableDefinition::new("history_v1");

/// The whole table is at most [`MAX_HISTORY_ENTRIES`] small rows, so redb's default 1 GiB cache
/// limit is far more than is useful.
const CACHE_BYTES: usize = 1024 * 1024;

pub const MAX_HISTORY_ENTRIES: usize = 1000;

pub type HistoryEntryId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: HistoryEntryId,
    pub url: Url,
    pub title: String,
    pub favicon_url: Option<Url>,
    pub visited_at: SystemTime,
}

impl HistoryEntry {
    pub fn new(url: Url, title: String, favicon_url: Option<Url>) -> Self {
        Self {
            id: next_history_entry_id(),
            url,
            title,
            favicon_url,
            visited_at: SystemTime::now(),
        }
    }

    /// Construct an entry from persisted parts, assigning a fresh in-memory id.
    fn from_parts(
        url: Url,
        title: String,
        favicon_url: Option<Url>,
        visited_at: SystemTime,
    ) -> Self {
        Self {
            id: next_history_entry_id(),
            url,
            title,
            favicon_url,
            visited_at,
        }
    }
}

fn next_history_entry_id() -> HistoryEntryId {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
pub struct HistoryStore {
    db: Arc<Database>,
}

impl HistoryStore {
    pub fn open() -> Self {
        Self {
            db: Arc::new(open_database()),
        }
    }

    pub fn load_recent(&self, limit: usize) -> Vec<HistoryEntry> {
        load_recent_inner(&self.db, limit)
    }

    pub fn record_visit(&self, entry: &HistoryEntry) {
        record_visit_inner(&self.db, entry);
    }

    pub fn clear(&self) {
        clear_inner(&self.db);
    }

    // Patch the favicon for every row of `page_url` that doesn't yet have
    // one. Used by the background favicon probe so a successful resolution
    // survives across restarts.
    //
    // Note the asymmetry vs. `BrowsingHistory::set_favicon_by_id`: in memory
    // we patch a single entry by id, but on disk we patch *every* still-NULL
    // row for that URL. This matters when the user navigates A → B → A
    // before the first probe finishes — both A rows want the same icon,
    // and the disk catches up everywhere on the next restart-load.
    //
    // Skipping rows that have a favicon prevents a stale probe from
    // clobbering a fresher resolution that landed first.
    pub fn set_favicon_by_url(&self, page_url: &Url, favicon_url: &Url) {
        set_favicon_by_url_inner(&self.db, page_url, favicon_url);
    }
}

fn load_recent_inner(db: &Database, limit: usize) -> Vec<HistoryEntry> {
    try_load_recent(db, limit).unwrap_or_else(|e| {
        tracing::warn!("history_store: load_recent failed: {e}");
        Vec::new()
    })
}

fn try_load_recent(db: &Database, limit: usize) -> Result<Vec<HistoryEntry>, redb::Error> {
    let tx = db.begin_read()?;
    let table = match tx.open_table(HISTORY) {
        Ok(table) => table,
        // Nothing has been recorded yet.
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };

    let mut entries = Vec::new();
    for row in table.iter()?.rev().take(limit) {
        let (key, value) = row?;
        let (visited_secs, _) = key.value();
        let (url, title, favicon_url) = value.value();
        let Ok(url) = Url::parse(url) else { continue };
        entries.push(HistoryEntry::from_parts(
            url,
            title.to_owned(),
            favicon_url.and_then(|s| Url::parse(s).ok()),
            UNIX_EPOCH + Duration::from_secs(visited_secs),
        ));
    }
    Ok(entries)
}

fn record_visit_inner(db: &Database, entry: &HistoryEntry) {
    if let Err(e) = try_record_visit(db, entry) {
        tracing::warn!("history_store: record_visit failed: {e}");
    }
}

// The upsert and prune share a transaction so a crash between the two can't
// leave the on-disk row count over `MAX_HISTORY_ENTRIES`.
fn try_record_visit(db: &Database, entry: &HistoryEntry) -> Result<(), redb::Error> {
    let visited_secs = entry
        .visited_at
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let url = entry.url.as_str();

    let tx = db.begin_write()?;
    {
        let mut table = tx.open_table(HISTORY)?;

        // Mirror the in-memory consecutive-fold rule: if the most-recent row
        // has the same URL, replace it rather than adding a new row. Keeps
        // post-restart history aligned with the in-memory view.
        let head_to_replace = table
            .last()?
            .filter(|(_, value)| value.value().0 == url)
            .map(|(key, _)| key.value());
        if let Some(key) = head_to_replace {
            table.remove(key)?;
        }

        let tie_breaker = table
            .range((visited_secs, 0)..=(visited_secs, u64::MAX))?
            .next_back()
            .transpose()?
            .map_or(0, |(key, _)| key.value().1 + 1);
        table.insert(
            (visited_secs, tie_breaker),
            (
                url,
                entry.title.as_str(),
                entry.favicon_url.as_ref().map(Url::as_str),
            ),
        )?;

        // Prune rows beyond the in-memory cap so the disk view doesn't
        // diverge from the on-restart hydrated view.
        while table.len()? > MAX_HISTORY_ENTRIES as u64 {
            table.pop_first()?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn clear_inner(db: &Database) {
    let clear = || -> Result<(), redb::Error> {
        let tx = db.begin_write()?;
        tx.delete_table(HISTORY)?;
        tx.commit()?;
        Ok(())
    };
    if let Err(e) = clear() {
        tracing::warn!("history_store: clear failed: {e}");
    }
}

fn set_favicon_by_url_inner(db: &Database, page_url: &Url, favicon_url: &Url) {
    if let Err(e) = try_set_favicon_by_url(db, page_url, favicon_url) {
        tracing::warn!("history_store: set_favicon_by_url failed: {e}");
    }
}

fn try_set_favicon_by_url(
    db: &Database,
    page_url: &Url,
    favicon_url: &Url,
) -> Result<(), redb::Error> {
    let tx = db.begin_write()?;
    {
        let mut table = tx.open_table(HISTORY)?;
        let mut unresolved: Vec<(Key, String)> = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let (url, title, favicon) = value.value();
            if favicon.is_none() && url == page_url.as_str() {
                unresolved.push((key.value(), title.to_owned()));
            }
        }
        for (key, title) in &unresolved {
            table.insert(
                *key,
                (
                    page_url.as_str(),
                    title.as_str(),
                    Some(favicon_url.as_str()),
                ),
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The directory for the files of the browser, which it creates if there is none
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn data_dir() -> Result<std::path::PathBuf, String> {
    let dirs = directories::ProjectDirs::from("com", "DioxusLabs", "Blitz")
        .ok_or_else(|| "ProjectDirs::from returned None".to_string())?;
    let dir = dirs.data_dir();
    private::create_dir(dir).map_err(|e| format!("create_dir({}): {e}", dir.display()))?;
    Ok(dir.to_path_buf())
}

// Mobile (Android, iOS) skips the file path entirely and always lands in
// in-memory mode. `directories` isn't pulled in for those targets.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn open_file_database() -> Result<Database, String> {
    let db_path = data_dir()?.join("history.redb");
    Database::builder()
        .set_cache_size(CACHE_BYTES)
        .create(&db_path)
        .map_err(|e| format!("open({}): {e}", db_path.display()))
}

fn open_database() -> Database {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        match open_file_database() {
            Ok(c) => return c,
            Err(e) => tracing::warn!(
                "history_store: file-backed open failed: {e}; falling back to in-memory"
            ),
        }
    }
    open_in_memory()
}

fn open_in_memory() -> Database {
    Database::builder()
        .set_cache_size(CACHE_BYTES)
        .create_with_backend(InMemoryBackend::new())
        .expect("in-memory open must not fail")
}

// Tests target the inner fns directly so a fresh in-memory
// database can be passed in without standing up the full `HistoryStore`
// wrapper. The behavior we care about — fold semantics, prune cap, unset-only
// patching — lives in the inner fns.
#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use url::Url;

    use super::{
        HistoryEntry, MAX_HISTORY_ENTRIES, clear_inner, load_recent_inner, open_in_memory,
        record_visit_inner, set_favicon_by_url_inner,
    };

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn entry_at(u: &str, secs: u64) -> HistoryEntry {
        HistoryEntry::from_parts(
            url(u),
            format!("Title for {u}"),
            None,
            UNIX_EPOCH + Duration::from_secs(secs),
        )
    }

    #[test]
    fn fresh_store_is_empty() {
        let db = open_in_memory();
        let entries = load_recent_inner(&db, 10);
        assert!(entries.is_empty());
    }

    #[test]
    fn record_and_load_round_trip() {
        let db = open_in_memory();
        let e = entry_at("https://example.com/", 1_000_000);
        record_visit_inner(&db, &e);
        let loaded = load_recent_inner(&db, 10);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].url, e.url);
        assert_eq!(loaded[0].title, e.title);
        assert_eq!(loaded[0].favicon_url, e.favicon_url);
        // visited_at round-trips to the second.
        let stored_secs = loaded[0]
            .visited_at
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(stored_secs, 1_000_000);
    }

    #[test]
    fn load_recent_ordered_desc_by_visited_at() {
        let db = open_in_memory();
        record_visit_inner(&db, &entry_at("https://first.test/", 1_000));
        record_visit_inner(&db, &entry_at("https://second.test/", 3_000));
        record_visit_inner(&db, &entry_at("https://third.test/", 2_000));

        let loaded = load_recent_inner(&db, 10);
        assert_eq!(loaded.len(), 3);
        // Most recent first.
        assert_eq!(loaded[0].url, url("https://second.test/"));
        assert_eq!(loaded[1].url, url("https://third.test/"));
        assert_eq!(loaded[2].url, url("https://first.test/"));
    }

    #[test]
    fn clear_empties_table() {
        let db = open_in_memory();
        record_visit_inner(&db, &entry_at("https://a.test/", 1_000));
        record_visit_inner(&db, &entry_at("https://b.test/", 2_000));
        clear_inner(&db);
        assert!(load_recent_inner(&db, 10).is_empty());
    }

    #[test]
    fn folds_consecutive_same_url_visits() {
        let db = open_in_memory();
        let first = HistoryEntry::from_parts(
            url("https://example.com/"),
            "Old title".to_string(),
            None,
            UNIX_EPOCH + Duration::from_secs(1_000),
        );
        let second = HistoryEntry::from_parts(
            url("https://example.com/"),
            "New title".to_string(),
            Some(url("https://example.com/favicon.ico")),
            UNIX_EPOCH + Duration::from_secs(2_000),
        );
        record_visit_inner(&db, &first);
        record_visit_inner(&db, &second);

        let loaded = load_recent_inner(&db, 10);
        assert_eq!(
            loaded.len(),
            1,
            "consecutive same-URL visits fold to one row"
        );
        assert_eq!(loaded[0].title, "New title");
        assert_eq!(
            loaded[0].favicon_url.as_ref().map(|u| u.as_str()),
            Some("https://example.com/favicon.ico")
        );
        let secs = loaded[0]
            .visited_at
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(secs, 2_000);
    }

    #[test]
    fn keeps_non_consecutive_revisits() {
        let db = open_in_memory();
        record_visit_inner(&db, &entry_at("https://a.test/", 1_000));
        record_visit_inner(&db, &entry_at("https://b.test/", 2_000));
        record_visit_inner(&db, &entry_at("https://a.test/", 3_000));

        let loaded = load_recent_inner(&db, 10);
        assert_eq!(loaded.len(), 3, "non-consecutive revisits are not folded");
    }

    #[test]
    fn set_favicon_patches_all_null_rows_for_url() {
        // Regression for the A → B → A case: the first probe must patch every
        // still-unresolved row for that URL, not just the most-recent one.
        let db = open_in_memory();
        record_visit_inner(&db, &entry_at("https://a.test/", 1_000));
        record_visit_inner(&db, &entry_at("https://b.test/", 2_000));
        record_visit_inner(&db, &entry_at("https://a.test/", 3_000));

        let favicon = url("https://a.test/favicon.ico");
        set_favicon_by_url_inner(&db, &url("https://a.test/"), &favicon);

        let loaded = load_recent_inner(&db, 10);
        let a_rows: Vec<_> = loaded
            .iter()
            .filter(|e| e.url == url("https://a.test/"))
            .collect();
        assert_eq!(a_rows.len(), 2);
        for row in a_rows {
            assert_eq!(row.favicon_url.as_ref(), Some(&favicon));
        }
        let b_row = loaded
            .iter()
            .find(|e| e.url == url("https://b.test/"))
            .expect("b row present");
        assert!(b_row.favicon_url.is_none());
    }

    #[test]
    fn set_favicon_does_not_overwrite_existing() {
        // A row that already has a favicon (e.g. resolved by a fresher probe)
        // must not be clobbered by a stale resolution.
        let db = open_in_memory();
        record_visit_inner(&db, &entry_at("https://a.test/", 1_000));
        let original = url("https://a.test/v1.ico");
        set_favicon_by_url_inner(&db, &url("https://a.test/"), &original);

        let stale = url("https://a.test/stale.ico");
        set_favicon_by_url_inner(&db, &url("https://a.test/"), &stale);

        let loaded = load_recent_inner(&db, 10);
        assert_eq!(loaded[0].favicon_url.as_ref(), Some(&original));
    }

    #[test]
    fn prune_keeps_most_recent_max_entries() {
        let db = open_in_memory();
        let overflow = (MAX_HISTORY_ENTRIES + 100) as u64;
        for i in 0u64..overflow {
            record_visit_inner(&db, &entry_at(&format!("https://site{i}.test/"), i + 1));
        }
        let loaded = load_recent_inner(&db, overflow as usize * 2);
        assert_eq!(loaded.len(), MAX_HISTORY_ENTRIES);
        // Most recent visit had visited_at = overflow.
        let top_secs = loaded[0]
            .visited_at
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(top_secs, overflow);
    }
}
