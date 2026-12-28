//! What `localStorage` and `sessionStorage` keep, and where all data of pages is saved

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Waker;

use boa_engine::JsString;

use crate::channels::{ChannelInbox, Channels};
use crate::databases::{Client, Databases};

/// How many UTF-16 code units the keys and values of an origin can have together, like in other
/// browsers
const MAX_UNITS: usize = 5 * 1024 * 1024;
/// How many changes a document can miss before the oldest are forgotten
const MAX_CHANGES: usize = 1000;
/// What saved data starts with. The number is that of the format.
const MAGIC: &[u8; 4] = b"BSt1";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A string of a script, which doesn't have to be valid Unicode
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Text {
    Latin1(Box<[u8]>),
    Utf16(Box<[u16]>),
}

impl Text {
    fn new(text: &JsString) -> Self {
        let narrow: Option<Box<[u8]>> = text.iter().map(|unit| u8::try_from(unit).ok()).collect();
        match narrow {
            Some(bytes) => Self::Latin1(bytes),
            None => Self::Utf16(text.iter().collect()),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Latin1(bytes) => bytes.len(),
            Self::Utf16(units) => units.len(),
        }
    }

    fn to_js(&self) -> JsString {
        match self {
            Self::Latin1(bytes) => {
                let units: Vec<u16> = bytes.iter().copied().map(u16::from).collect();
                JsString::from(&units[..])
            }
            Self::Utf16(units) => JsString::from(&units[..]),
        }
    }

    fn write(&self, data: &mut Vec<u8>) {
        let (kind, len) = match self {
            Self::Latin1(bytes) => (0, bytes.len()),
            Self::Utf16(units) => (1, units.len()),
        };
        data.push(kind);
        data.extend(u32::try_from(len).unwrap_or(0).to_le_bytes());
        match self {
            Self::Latin1(bytes) => data.extend(bytes),
            Self::Utf16(units) => data.extend(units.iter().flat_map(|unit| unit.to_le_bytes())),
        }
    }

    fn read(data: &mut &[u8]) -> Option<Self> {
        let kind = *data.split_off_first()?;
        let len = u32::from_le_bytes(data.split_off(..4)?.try_into().ok()?);
        let len = usize::try_from(len).ok()?;
        match kind {
            0 => Some(Self::Latin1(data.split_off(..len)?.into())),
            1 => {
                let bytes = data.split_off(..len.checked_mul(2)?)?;
                let (units, _) = bytes.as_chunks::<2>();
                let units = units.iter().map(|unit| u16::from_le_bytes(*unit));
                Some(Self::Utf16(units.collect()))
            }
            _ => None,
        }
    }
}

/// Where [`Storage`] saves data for the next session. `key` identifies an origin.
pub trait StorageBackend: Send + Sync + 'static {
    fn load(&self, key: &str) -> Option<Vec<u8>>;
    /// `data` is `None` if there is nothing left.
    fn save(&self, key: &str, data: Option<&[u8]>);
    /// Remove everything, also what hasn't been loaded.
    fn clear(&self);

    /// Whether the functions below do something. Otherwise the databases of `indexedDB` are only
    /// in memory.
    fn has_databases(&self) -> bool {
        false
    }
    /// The file with the databases of an origin, which can be read and written. If there is none,
    /// `create` is whether to add one that is empty. Nobody else may use it at the same time.
    fn open_database(&self, _key: &str, _create: bool) -> Option<File> {
        None
    }
    /// Replace this file by one with what `write` writes, unless that fails.
    fn replace_database(
        &self,
        _key: &str,
        _write: &mut dyn FnMut(&mut File) -> io::Result<()>,
    ) -> Option<File> {
        None
    }
    fn remove_database(&self, _key: &str) {}
}

/// The entries of an origin, in the order that they were added
#[derive(Default)]
struct Entries {
    /// The value and its position in `order`
    values: HashMap<Text, (Text, u64)>,
    order: std::collections::BTreeMap<u64, Text>,
    next: u64,
    units: usize,
}

impl Entries {
    fn read(mut data: &[u8]) -> Option<Self> {
        let mut entries = Self::default();
        if data.split_off(..4)? != MAGIC {
            return None;
        }
        while !data.is_empty() {
            let key = Text::read(&mut data)?;
            let value = Text::read(&mut data)?;
            entries.set(key, value).ok()?;
        }
        Some(entries)
    }

    fn write(&self) -> Option<Vec<u8>> {
        if self.values.is_empty() {
            return None;
        }
        let mut data = MAGIC.to_vec();
        for key in self.order.values() {
            key.write(&mut data);
            self.values[key].0.write(&mut data);
        }
        Some(data)
    }

    fn set(&mut self, key: Text, value: Text) -> Result<Option<Text>, QuotaExceeded> {
        let old = self.values.get(&key);
        let old_units = old.map_or(0, |(old, _)| key.len() + old.len());
        let units = self.units - old_units + key.len() + value.len();
        // Making something shorter is always possible.
        if units > MAX_UNITS && units > self.units {
            return Err(QuotaExceeded);
        }
        self.units = units;
        if let Some((old, _)) = self.values.get_mut(&key) {
            return Ok(Some(std::mem::replace(old, value)));
        }
        self.order.insert(self.next, key.clone());
        self.values.insert(key, (value, self.next));
        self.next += 1;
        Ok(None)
    }

    fn remove(&mut self, key: &Text) -> Option<Text> {
        let (value, position) = self.values.remove(key)?;
        self.order.remove(&position);
        self.units -= key.len() + value.len();
        Some(value)
    }
}

pub(crate) struct QuotaExceeded;

/// Something has changed in another document. Everything has been removed if there is no `key`.
#[derive(Clone, Debug)]
pub(crate) struct StorageChange {
    pub key: Option<JsString>,
    pub old: Option<JsString>,
    pub new: Option<JsString>,
    /// The URL of the document that did it
    pub url: String,
    pub is_local: bool,
}

/// The changes that a document hasn't been told yet
#[derive(Default)]
pub(crate) struct StorageInbox {
    changes: Mutex<Vec<RawChange>>,
    waker: Mutex<Arc<Mutex<Option<Waker>>>>,
}

/// Like [`StorageChange`], but it can go to another thread.
#[derive(Clone)]
struct RawChange {
    key: Option<Text>,
    old: Option<Text>,
    new: Option<Text>,
    url: Arc<str>,
    is_local: bool,
}

impl StorageInbox {
    pub fn new(waker: Arc<Mutex<Option<Waker>>>) -> Self {
        Self {
            changes: Mutex::default(),
            waker: Mutex::new(waker),
        }
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.changes).is_empty()
    }

    pub fn take(&self) -> Vec<StorageChange> {
        let changes = std::mem::take(&mut *lock(&self.changes)).into_iter();
        let text = |text: Option<Text>| text.map(|text| text.to_js());
        let convert = |change: RawChange| StorageChange {
            key: text(change.key),
            old: text(change.old),
            new: text(change.new),
            url: change.url.to_string(),
            is_local: change.is_local,
        };
        changes.map(convert).collect()
    }

    fn add(&self, change: RawChange) {
        let mut changes = lock(&self.changes);
        if changes.len() >= MAX_CHANGES {
            changes.remove(0);
        }
        changes.push(change);
        drop(changes);
        if let Some(waker) = lock(&lock(&self.waker)).as_ref() {
            waker.wake_by_ref();
        }
    }
}

#[derive(Default)]
struct Shared {
    areas: Mutex<HashMap<String, Arc<Mutex<Entries>>>>,
    inboxes: Mutex<HashMap<String, Vec<Weak<StorageInbox>>>>,
    /// The origins with changes that haven't been saved
    unsaved: Mutex<HashSet<String>>,
    backend: Option<Arc<dyn StorageBackend>>,
    /// Channels connect the same documents as `localStorage`.
    channels: Channels,
    databases: Databases,
    on_change: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

/// The data that scripts keep with `localStorage` or `sessionStorage`, by origin. Clones share it.
///
/// `localStorage` is shared by all documents, and `sessionStorage` by those that a tab shows one
/// after the other.
#[derive(Clone, Default)]
pub struct Storage(Arc<Shared>);

impl Storage {
    /// This only keeps data in memory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Data is loaded from `backend` when an origin needs it. The embedder has to call
    /// [`save`](Self::save) to save changes.
    pub fn with_backend(backend: impl StorageBackend) -> Self {
        Self(Arc::new(Shared {
            backend: Some(Arc::new(backend)),
            ..Default::default()
        }))
    }

    /// `on_change` is called after each change, which can be on any thread.
    pub fn on_change(&self, on_change: impl Fn() + Send + Sync + 'static) {
        *lock(&self.0.on_change) = Some(Box::new(on_change));
    }

    /// Save what has changed since the last time. This can take a while.
    pub fn save(&self) {
        let Some(backend) = &self.0.backend else {
            return;
        };
        let unsaved = std::mem::take(&mut *lock(&self.0.unsaved));
        for key in unsaved {
            let area = lock(&self.0.areas).get(&key).cloned();
            if let Some(area) = area {
                let data = lock(&area).write();
                backend.save(&key, data.as_deref());
            }
        }
        // Nothing is lost if an origin has to be loaded again.
        let unsaved = lock(&self.0.unsaved);
        lock(&self.0.areas)
            .retain(|key, area| Arc::strong_count(area) > 1 || unsaved.contains(key));
    }

    /// Remove the data of all origins, also what is saved.
    pub fn clear(&self) {
        for area in lock(&self.0.areas).values() {
            *lock(area) = Entries::default();
        }
        lock(&self.0.unsaved).clear();
        self.0.databases.clear();
        if let Some(backend) = &self.0.backend {
            backend.clear();
        }
    }

    /// Use the databases of an origin, and hear of changes at `port`.
    pub(crate) fn connect(&self, key: &str, inbox: Arc<ChannelInbox>, port: u64) -> Client {
        let backend = self.0.backend.as_ref();
        self.0.databases.connect(key, backend, inbox, port)
    }

    pub(crate) fn channels(&self) -> &Channels {
        &self.0.channels
    }

    pub(crate) fn subscribe(&self, key: &str, inbox: &Arc<StorageInbox>) {
        let mut inboxes = lock(&self.0.inboxes);
        inboxes.retain(|_, inboxes| {
            inboxes.retain(|inbox| inbox.strong_count() > 0);
            !inboxes.is_empty()
        });
        let inboxes = inboxes.entry(key.to_string()).or_default();
        inboxes.push(Arc::downgrade(inbox));
    }

    pub(crate) fn area(&self, key: &str) -> StorageArea {
        let mut areas = lock(&self.0.areas);
        let entries = areas.entry(key.to_string()).or_insert_with(|| {
            let backend = self.0.backend.as_ref();
            let data = backend.and_then(|backend| backend.load(key));
            let entries = data.and_then(|data| Entries::read(&data));
            Arc::new(Mutex::new(entries.unwrap_or_default()))
        });
        StorageArea {
            key: key.to_string(),
            entries: Arc::clone(entries),
            storage: self.clone(),
        }
    }
}

/// The data of an origin
#[derive(Clone)]
pub(crate) struct StorageArea {
    key: String,
    entries: Arc<Mutex<Entries>>,
    storage: Storage,
}

/// Who changes something, and so doesn't need to be told
pub(crate) struct Changer<'a> {
    pub inbox: &'a Arc<StorageInbox>,
    pub url: &'a str,
    pub is_local: bool,
}

impl StorageArea {
    pub fn len(&self) -> usize {
        lock(&self.entries).values.len()
    }

    pub fn keys(&self) -> Vec<JsString> {
        let entries = lock(&self.entries);
        entries.order.values().map(Text::to_js).collect()
    }

    pub fn key(&self, index: usize) -> Option<JsString> {
        let entries = lock(&self.entries);
        entries.order.values().nth(index).map(Text::to_js)
    }

    pub fn get(&self, key: &JsString) -> Option<JsString> {
        let entries = lock(&self.entries);
        let (value, _) = entries.values.get(&Text::new(key))?;
        Some(value.to_js())
    }

    pub fn set(
        &self,
        key: &JsString,
        value: &JsString,
        changer: &Changer<'_>,
    ) -> Result<(), QuotaExceeded> {
        let (key, value) = (Text::new(key), Text::new(value));
        let old = lock(&self.entries).set(key.clone(), value.clone())?;
        if old.as_ref() != Some(&value) {
            self.report(Some(key), old, Some(value), changer);
        }
        Ok(())
    }

    pub fn remove(&self, key: &JsString, changer: &Changer<'_>) {
        let key = Text::new(key);
        let old = lock(&self.entries).remove(&key);
        if old.is_some() {
            self.report(Some(key), old, None, changer);
        }
    }

    pub fn clear(&self, changer: &Changer<'_>) {
        let old = std::mem::take(&mut *lock(&self.entries));
        if !old.values.is_empty() {
            self.report(None, None, None, changer);
        }
    }

    fn report(&self, key: Option<Text>, old: Option<Text>, new: Option<Text>, by: &Changer<'_>) {
        let shared = &self.storage.0;
        if let Some(inboxes) = lock(&shared.inboxes).get(&self.key) {
            let change = RawChange {
                key,
                old,
                new,
                url: by.url.into(),
                is_local: by.is_local,
            };
            for inbox in inboxes.iter().filter_map(Weak::upgrade) {
                if !Arc::ptr_eq(&inbox, by.inbox) {
                    inbox.add(change.clone());
                }
            }
        }
        if shared.backend.is_some() {
            lock(&shared.unsaved).insert(self.key.clone());
        }
        if let Some(on_change) = &*lock(&shared.on_change) {
            on_change();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Clone)]
    struct Memory(Arc<Mutex<HashMap<String, Vec<u8>>>>);

    impl StorageBackend for Memory {
        fn load(&self, key: &str) -> Option<Vec<u8>> {
            lock(&self.0).get(key).cloned()
        }
        fn save(&self, key: &str, data: Option<&[u8]>) {
            match data {
                Some(data) => lock(&self.0).insert(key.to_string(), data.to_vec()),
                None => lock(&self.0).remove(key),
            };
        }
        fn clear(&self) {
            lock(&self.0).clear();
        }
    }

    #[test]
    fn data_is_saved_and_loaded() {
        let inbox = Arc::default();
        let changer = Changer {
            inbox: &inbox,
            url: "",
            is_local: true,
        };
        let text = |units: &[u16]| JsString::from(units);
        // This isn't valid Unicode.
        let (key, value) = (text(&[0xe4, 0x20]), text(&[0xd800, 0x41, 0xffff]));
        let backend = Memory::default();
        let storage = Storage::with_backend(backend.clone());
        let area = storage.area("a");
        assert!(area.set(&text(&[0x31]), &text(&[]), &changer).is_ok());
        assert!(area.set(&key, &value, &changer).is_ok());
        drop(area);
        storage.save();
        assert!(lock(&storage.0.areas).is_empty(), "nobody uses it");

        let storage = Storage::with_backend(backend.clone());
        let area = storage.area("a");
        assert_eq!(area.keys(), [text(&[0x31]), key.clone()]);
        assert_eq!(area.get(&key), Some(value));
        assert_eq!(storage.area("b").len(), 0);
        area.clear(&changer);
        storage.save();
        assert!(lock(&backend.0).is_empty());

        // Damaged files don't do any harm.
        let data = Entries::default().write();
        assert!(data.is_none());
        for data in [&b""[..], b"BSt1\0\xff\xff\xff\xff", b"BSt1\x01\x01\0\0\0a"] {
            assert!(Entries::read(data).is_none());
        }
    }
}
