//! What `indexedDB` keeps
//!
//! The databases of an origin are shared by all documents and workers that can use them. What
//! they do with a database is coordinated here: transactions wait for each other, and somebody who
//! wants to change the structure of a database waits for everyone else to close it.
//!
//! Everything but large values is in memory. The disk has a [log] of the changes.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Bound;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use boa_runtime::store::JsValueStore;

use crate::channels::ChannelInbox;
use crate::storage::StorageBackend;

pub(crate) mod keys;
mod log;

use log::{Change, Log, Op};

/// How many bytes an origin can store on the disk, or in memory if it can't use the disk
const MAX_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024;
/// The largest number that a store gives to a value
const MAX_NUMBER: u64 = 1 << 53;

pub(crate) type Name = Box<[u16]>;
pub(crate) type Bytes = Box<[u8]>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why something can't be done
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The database or the transaction doesn't exist, like after all data has been removed.
    Gone,
    QuotaExceeded,
    /// The file can't be read or written.
    Io,
}

type Result<T> = std::result::Result<T, Failure>;

/// The bytes of a value
#[derive(Clone, Debug)]
enum Value {
    Memory(Arc<[u8]>),
    /// Where it is in the log
    Disk {
        offset: u64,
        len: u32,
    },
}

impl Value {
    fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::Disk { len, .. } => u64::from(*len),
        }
    }
}

#[derive(Clone, Debug)]
struct Record {
    value: Value,
    /// Its keys in the indexes of the store. Some can be of an index that has been deleted.
    index_keys: Vec<(u32, Bytes)>,
}

impl Record {
    /// About how much space it needs
    fn size(&self, key: &[u8]) -> u64 {
        let index_keys = self.index_keys.iter().map(|(_, key)| key.len() as u64 + 16);
        key.len() as u64 + 32 + self.value.len() + index_keys.sum::<u64>()
    }
}

struct Index {
    name: Name,
    key_path: Bytes,
    is_unique: bool,
    is_multi_entry: bool,
    /// The keys, each followed by that of the record
    entries: BTreeSet<Bytes>,
}

struct Store {
    name: Name,
    key_path: Bytes,
    has_generator: bool,
    /// The number for the next value without a key
    next: u64,
    records: BTreeMap<Bytes, Record>,
    indexes: BTreeMap<u32, Index>,
}

impl Store {
    /// Returns what has been there before.
    fn replace(&mut self, key: Bytes, record: Option<Record>) -> Option<Record> {
        let old = self.records.remove(&key);
        let old_keys = old.iter().flat_map(|old| &old.index_keys);
        for (index, index_key) in old_keys {
            if let Some(index) = self.indexes.get_mut(index) {
                index.entries.remove(&*[index_key, &key[..]].concat());
            }
        }
        if let Some(record) = record {
            for (index, index_key) in &record.index_keys {
                if let Some(index) = self.indexes.get_mut(index) {
                    index.entries.insert([index_key, &key[..]].concat().into());
                }
            }
            self.records.insert(key, record);
        }
        old
    }
}

/// How something is undone
enum Undo {
    Nothing,
    Version(u64),
    Store(u32, Option<Box<Store>>),
    StoreName(u32, Name),
    Next(u32, u64),
    Index(u32, u32, Option<Box<Index>>),
    IndexName(u32, u32, Name),
    Record(u32, Bytes, Option<Record>),
    Cleared(u32, BTreeMap<Bytes, Record>, Vec<(u32, BTreeSet<Bytes>)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    ReadOnly,
    ReadWrite,
    VersionChange,
}

struct Transaction {
    id: u64,
    connection: u64,
    mode: Mode,
    scope: Vec<u32>,
    undo: Vec<Undo>,
    /// What has to be saved
    ops: Vec<Op>,
}

struct Connection {
    id: u64,
    client: u64,
    /// `close()` has been called, but there can still be transactions.
    is_closing: bool,
    /// Whether it has heard that somebody wants to change the database
    is_told: bool,
}

/// Somebody who waits to open or delete a database
struct Request {
    id: u64,
    client: u64,
}

#[derive(Default)]
struct Database {
    name: Name,
    /// 0 if it doesn't exist yet
    version: u64,
    stores: BTreeMap<u32, Store>,
    transactions: Vec<Transaction>,
    connections: Vec<Connection>,
    requests: VecDeque<Request>,
}

impl Database {
    /// Nobody needs to know about it.
    fn is_unused(&self) -> bool {
        self.version == 0 && self.connections.is_empty() && self.requests.is_empty()
    }

    /// Changes something, and returns how to undo that. `None` if there is no such thing.
    fn apply(&mut self, op: Op) -> Option<Undo> {
        let stores = &mut self.stores;
        Some(match op {
            Op::Version(version) => Undo::Version(std::mem::replace(&mut self.version, version)),
            Op::CreateStore {
                store,
                name,
                key_path,
                has_generator,
            } => {
                let new = Store {
                    name,
                    key_path,
                    has_generator,
                    next: 1,
                    records: BTreeMap::new(),
                    indexes: BTreeMap::new(),
                };
                Undo::Store(store, stores.insert(store, new).map(Box::new))
            }
            Op::DeleteStore { store } => Undo::Store(store, Some(Box::new(stores.remove(&store)?))),
            Op::RenameStore { store, name } => {
                let old = std::mem::replace(&mut stores.get_mut(&store)?.name, name);
                Undo::StoreName(store, old)
            }
            Op::Next { store, next } => {
                let old = std::mem::replace(&mut stores.get_mut(&store)?.next, next);
                Undo::Next(store, old)
            }
            Op::CreateIndex {
                store,
                index,
                name,
                key_path,
                is_unique,
                is_multi_entry,
            } => {
                let new = Index {
                    name,
                    key_path,
                    is_unique,
                    is_multi_entry,
                    entries: BTreeSet::new(),
                };
                let old = stores.get_mut(&store)?.indexes.insert(index, new);
                Undo::Index(store, index, old.map(Box::new))
            }
            Op::DeleteIndex { store, index } => {
                let old = stores.get_mut(&store)?.indexes.remove(&index)?;
                Undo::Index(store, index, Some(Box::new(old)))
            }
            Op::RenameIndex { store, index, name } => {
                let indexes = &mut stores.get_mut(&store)?.indexes;
                let old = std::mem::replace(&mut indexes.get_mut(&index)?.name, name);
                Undo::IndexName(store, index, old)
            }
            Op::Put { store, key, record } => {
                let old = stores.get_mut(&store)?.replace(key.clone(), Some(record));
                Undo::Record(store, key, old)
            }
            Op::Delete { store, key } => {
                let old = stores.get_mut(&store)?.replace(key.clone(), None);
                Undo::Record(store, key, old)
            }
            Op::Clear { store } => {
                let data = stores.get_mut(&store)?;
                let records = std::mem::take(&mut data.records);
                let entries = data.indexes.iter_mut();
                let entries = entries.map(|(id, index)| (*id, std::mem::take(&mut index.entries)));
                Undo::Cleared(store, records, entries.collect())
            }
            Op::IndexKeys {
                store,
                index,
                key,
                index_keys,
            } => {
                let Store {
                    records, indexes, ..
                } = stores.get_mut(&store)?;
                let entries = &mut indexes.get_mut(&index)?.entries;
                let record = records.get_mut(&key)?;
                for index_key in index_keys {
                    entries.insert([&index_key[..], &key].concat().into());
                    record.index_keys.push((index, index_key));
                }
                // This is only done for new indexes, which are removed as a whole.
                Undo::Nothing
            }
        })
    }

    fn undo(&mut self, undo: Undo) {
        let stores = &mut self.stores;
        match undo {
            Undo::Nothing => {}
            Undo::Version(version) => self.version = version,
            Undo::Store(id, Some(store)) => {
                stores.insert(id, *store);
            }
            Undo::Store(id, None) => {
                stores.remove(&id);
            }
            Undo::StoreName(id, name) => {
                if let Some(store) = stores.get_mut(&id) {
                    store.name = name;
                }
            }
            Undo::Next(id, next) => {
                if let Some(store) = stores.get_mut(&id) {
                    store.next = next;
                }
            }
            Undo::Index(store, id, old) => {
                if let Some(store) = stores.get_mut(&store) {
                    match old {
                        Some(index) => store.indexes.insert(id, *index),
                        None => store.indexes.remove(&id),
                    };
                }
            }
            Undo::IndexName(store, id, name) => {
                let store = stores.get_mut(&store);
                if let Some(index) = store.and_then(|store| store.indexes.get_mut(&id)) {
                    index.name = name;
                }
            }
            Undo::Record(store, key, old) => {
                if let Some(store) = stores.get_mut(&store) {
                    store.replace(key, old);
                }
            }
            Undo::Cleared(store, records, entries) => {
                if let Some(store) = stores.get_mut(&store) {
                    store.records = records;
                    for (id, entries) in entries {
                        if let Some(index) = store.indexes.get_mut(&id) {
                            index.entries = entries;
                        }
                    }
                }
            }
        }
    }

    fn roll_back(&mut self, transaction: Transaction) {
        for undo in transaction.undo.into_iter().rev() {
            self.undo(undo);
        }
    }

    fn remove_transaction(&mut self, id: u64) -> Result<Transaction> {
        let index = self.transactions.iter().position(|it| it.id == id);
        Ok(self.transactions.remove(index.ok_or(Failure::Gone)?))
    }

    /// Forget the connections that are closed and have no transactions any more.
    fn drop_closed(&mut self) {
        let transactions = &self.transactions;
        self.connections
            .retain(|it| !it.is_closing || transactions.iter().any(|tr| tr.connection == it.id));
    }

    fn size(&self) -> u64 {
        let records = self.stores.values().flat_map(|store| &store.records);
        records.map(|(key, record)| record.size(key)).sum()
    }
}

/// Something that a client has to be told
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    /// Somebody wants to change the database, or to delete it if there is no `new` version.
    VersionChange {
        connection: u64,
        old: u64,
        new: Option<u64>,
    },
    /// The data has been removed.
    Closed { connection: u64 },
}

/// A document or a worker
struct Member {
    inbox: Arc<ChannelInbox>,
    port: u64,
    events: Vec<Event>,
    /// It has been told that something has changed, but hasn't looked yet.
    is_signaled: bool,
}

impl Member {
    /// Sends a message without content to the port.
    fn signal(&mut self) {
        let is_signaled = std::mem::replace(&mut self.is_signaled, true);
        if let Some(nothing) = JsValueStore::from_bytes(&[0]).filter(|_| !is_signaled) {
            self.inbox.add(self.port, nothing, "".into(), false);
        }
    }
}

#[derive(Default)]
struct OriginData {
    databases: BTreeMap<u32, Database>,
    members: HashMap<u64, Member>,
    /// The last number of a client, connection, request or transaction
    last_id: u64,
    /// The last number of a database, store or index. These are saved.
    last_saved_id: u32,
    /// How much space the records need
    size: u64,
    log: Option<Log>,
    is_loaded: bool,
}

/// The databases of an origin
struct Origin {
    data: Mutex<OriginData>,
}

/// The databases of all origins that are in use
#[derive(Default)]
pub(crate) struct Databases(Mutex<HashMap<String, Arc<Origin>>>);

impl Databases {
    /// Adds a document or a worker, which hears of changes at `port`.
    pub fn connect(
        &self,
        key: &str,
        backend: Option<&Arc<dyn StorageBackend>>,
        inbox: Arc<ChannelInbox>,
        port: u64,
    ) -> Client {
        let mut origins = lock(&self.0);
        // What is on the disk can be loaded again.
        origins.retain(|_, origin| {
            let data = lock(&origin.data);
            !data.members.is_empty() || (data.log.is_none() && !data.databases.is_empty())
        });
        let origin = origins.entry(key.to_string()).or_insert_with(|| {
            Arc::new(Origin {
                data: Mutex::default(),
            })
        });
        let origin = Arc::clone(origin);
        // It has to be a member before somebody else can remove unused origins.
        let mut data = lock(&origin.data);
        let id = data.next_id();
        let member = Member {
            inbox,
            port,
            events: Vec::new(),
            is_signaled: false,
        };
        data.members.insert(id, member);
        drop(origins);
        if !std::mem::replace(&mut data.is_loaded, true) {
            data.log = backend.and_then(|backend| Log::new(key, Arc::clone(backend)));
            data.load();
        }
        drop(data);
        Client { origin, id }
    }

    /// Remove the data of all origins, also of those in use.
    pub fn clear(&self) {
        for origin in lock(&self.0).values() {
            let data = &mut *lock(&origin.data);
            for database in std::mem::take(&mut data.databases).into_values() {
                for Connection { id, client, .. } in database.connections {
                    if let Some(member) = data.members.get_mut(&client) {
                        member.events.push(Event::Closed { connection: id });
                    }
                }
            }
            data.size = 0;
            if let Some(log) = &mut data.log {
                log.remove();
            }
            data.signal_all();
        }
    }
}

impl OriginData {
    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn next_saved_id(&mut self) -> u32 {
        self.last_saved_id += 1;
        self.last_saved_id
    }

    fn signal_all(&mut self) {
        for member in self.members.values_mut() {
            member.signal();
        }
    }

    /// Everything that somebody could wait for is checked by the others, and by the client itself
    /// without being told.
    fn signal_others(&mut self, client: u64) {
        for (id, member) in &mut self.members {
            if *id != client {
                member.signal();
            }
        }
    }

    fn database(&mut self, id: u32) -> Result<&mut Database> {
        self.databases.get_mut(&id).ok_or(Failure::Gone)
    }

    fn store(&self, database: u32, store: u32) -> Result<&Store> {
        let database = self.databases.get(&database);
        let store = database.and_then(|database| database.stores.get(&store));
        store.ok_or(Failure::Gone)
    }

    fn drop_unused(&mut self, id: u32) {
        if self.databases.get(&id).is_some_and(Database::is_unused) {
            self.databases.remove(&id);
        }
    }

    fn update_size(&mut self) {
        self.size = self.databases.values().map(Database::size).sum();
    }

    fn load(&mut self) {
        let Some(log) = &mut self.log else {
            return;
        };
        let databases = &mut self.databases;
        let mut last = 0;
        log.replay(|id, change| {
            last = last.max(id);
            match change {
                Change::Name(name) => databases.entry(id).or_default().name = name,
                Change::DeleteDatabase => {
                    databases.remove(&id);
                }
                Change::Op(op) => {
                    last = last.max(op.highest_id());
                    databases.entry(id).or_default().apply(op);
                }
            }
        });
        databases.retain(|_, database| database.version > 0);
        self.last_saved_id = last;
        self.update_size();
        self.compact();
    }

    /// Writes the file again if most of it is out of date.
    fn compact(&mut self) {
        let mut databases = self.databases.values();
        if !databases.all(|it| it.transactions.is_empty()) {
            return;
        }
        let Some(log) = &mut self.log else {
            return;
        };
        if !log.is_wasteful(self.size) {
            return;
        }
        let mut moved = Vec::new();
        let databases = &self.databases;
        let is_done = log.rewrite(|writer| {
            moved.clear();
            for (id, database) in databases.iter().filter(|(_, it)| it.version > 0) {
                writer.write(*id, &Change::Name(database.name.clone()))?;
                writer.write(*id, &Change::Op(Op::Version(database.version)))?;
                for (store, data) in &database.stores {
                    for op in data.structure(*store) {
                        writer.write(*id, &Change::Op(op))?;
                    }
                    for (key, record) in &data.records {
                        let mut record = record.clone();
                        let is_used = |index: &u32| data.indexes.contains_key(index);
                        record.index_keys.retain(|(index, _)| is_used(index));
                        let op = Op::Put {
                            store: *store,
                            key: key.clone(),
                            record,
                        };
                        if let Some(value) = writer.write(*id, &Change::Op(op))? {
                            moved.push((*id, *store, key.clone(), value));
                        }
                    }
                }
            }
            Ok(())
        });
        if is_done {
            self.set_values(moved);
        }
    }

    /// Values of a database, a store and a key are somewhere else now.
    fn set_values(&mut self, moved: Vec<(u32, u32, Bytes, Value)>) {
        for (database, store, key, value) in moved {
            let database = self.databases.get_mut(&database);
            let store = database.and_then(|database| database.stores.get_mut(&store));
            if let Some(record) = store.and_then(|store| store.records.get_mut(&key)) {
                record.value = value;
            }
        }
    }

    fn read(&mut self, entry: Found) -> Result<Entry> {
        let value = match entry.value {
            None => None,
            Some(Value::Memory(bytes)) => Some(bytes),
            Some(Value::Disk { offset, len }) => {
                let log = self.log.as_mut().ok_or(Failure::Gone)?;
                Some(log.read(offset, len)?)
            }
        };
        Ok(Entry {
            key: entry.key,
            primary: entry.primary,
            value,
        })
    }

    /// Changes something as a part of a transaction.
    fn change(&mut self, database: u32, transaction: u64, op: Op) -> Result<()> {
        let limit = match self.log {
            Some(_) => MAX_DISK_BYTES,
            None => MAX_MEMORY_BYTES,
        };
        let added = match &op {
            Op::Put { key, record, .. } => record.size(key),
            _ => 0,
        };
        if added > 0 && self.size + added > limit {
            return Err(Failure::QuotaExceeded);
        }
        let saved = self.log.is_some().then(|| op.clone());
        let is_bulk = matches!(op, Op::Clear { .. } | Op::DeleteStore { .. });
        let database = self.database(database)?;
        let mut transactions = database.transactions.iter();
        let position = transactions.position(|it| it.id == transaction);
        let position = position.ok_or(Failure::Gone)?;
        let undo = database.apply(op).ok_or(Failure::Gone)?;
        let removed = match &undo {
            Undo::Record(_, key, Some(old)) => old.size(key),
            _ => 0,
        };
        let transaction = &mut database.transactions[position];
        transaction.undo.push(undo);
        transaction.ops.extend(saved);
        self.size = (self.size + added).saturating_sub(removed);
        if is_bulk {
            self.update_size();
        }
        Ok(())
    }

    fn commit(&mut self, id: u32, transaction: u64) -> Result<()> {
        let database = self.database(id)?;
        let mut transaction = database.remove_transaction(transaction)?;
        let name = Change::Name(database.name.clone());
        let ops = std::mem::take(&mut transaction.ops);
        let Some(log) = self.log.as_mut().filter(|_| !ops.is_empty()) else {
            return Ok(());
        };
        let mut undo = transaction.undo.iter();
        let is_new = undo.any(|undo| matches!(undo, Undo::Version(0)));
        let mut moved = Vec::new();
        let result = log.append(|writer| {
            if is_new {
                writer.write(id, &name)?;
            }
            for op in ops {
                let change = Change::Op(op);
                let value = writer.write(id, &change)?;
                if let (Some(value), Change::Op(Op::Put { store, key, .. })) = (value, change) {
                    moved.push((id, store, key, value));
                }
            }
            Ok(())
        });
        if let Err(failure) = result {
            self.database(id)?.roll_back(transaction);
            self.update_size();
            return Err(failure);
        }
        // If there are several values for a key, the last one counts. If the record has been
        // removed since, there is nothing to do.
        self.set_values(moved);
        Ok(())
    }
}

/// Which keys are meant, with the bytes of the limits
#[derive(Debug, Default)]
pub(crate) struct Range {
    pub lower: Option<Bytes>,
    pub upper: Option<Bytes>,
    pub is_lower_open: bool,
    pub is_upper_open: bool,
}

/// Something that comes after everything that starts with a key, and before the next key. No key
/// is the start of another one, and none has this byte where one starts.
fn after(key: &[u8]) -> Bytes {
    [key, &[0xff]].concat().into()
}

/// `(start, end)`: what isn't before the start, and before the end
type Bounds = (Option<Bytes>, Option<Bytes>);

impl Range {
    fn is_everything(&self) -> bool {
        self.lower.is_none() && self.upper.is_none()
    }

    fn bounds(&self) -> Bounds {
        let bound = |key: &Option<Bytes>, is_after: bool| {
            let key = key.as_ref()?;
            Some(if is_after { after(key) } else { key.clone() })
        };
        (
            bound(&self.lower, self.is_lower_open),
            bound(&self.upper, !self.is_upper_open),
        )
    }
}

fn raise(start: &mut Option<Bytes>, to: Bytes) {
    if start.as_ref().is_none_or(|start| *start < to) {
        *start = Some(to);
    }
}

fn reduce(end: &mut Option<Bytes>, to: Bytes) {
    if end.as_ref().is_none_or(|end| *end > to) {
        *end = Some(to);
    }
}

/// How a cursor moves
#[derive(Debug, Default)]
pub(crate) struct Movement {
    pub is_backward: bool,
    /// Only one entry for each key
    pub is_unique: bool,
    pub steps: usize,
    /// The key that it is at, and that of the record
    pub from: Option<(Bytes, Bytes)>,
    /// The key that it goes to, and maybe that of the record
    pub to: Option<(Bytes, Option<Bytes>)>,
}

/// Something in a store or an index
pub(crate) struct Entry {
    pub key: Bytes,
    /// The key of the record
    pub primary: Bytes,
    pub value: Option<Arc<[u8]>>,
}

/// An entry whose value hasn't been read
struct Found {
    key: Bytes,
    primary: Bytes,
    value: Option<Value>,
}

impl Store {
    /// The entries in a range, as the bytes that they are sorted by
    fn entries<'a>(
        &'a self,
        index: Option<u32>,
        (start, end): &Bounds,
    ) -> Result<Box<dyn DoubleEndedIterator<Item = &'a Bytes> + 'a>> {
        // Collections panic in this case.
        if start
            .as_ref()
            .zip(end.as_ref())
            .is_some_and(|(start, end)| start >= end)
        {
            return Ok(Box::new(std::iter::empty()));
        }
        let start = start.as_ref().map_or(Bound::Unbounded, Bound::Included);
        let bounds = (
            start,
            end.as_ref().map_or(Bound::Unbounded, Bound::Excluded),
        );
        Ok(match index {
            None => Box::new(self.records.range::<Bytes, _>(bounds).map(|(key, _)| key)),
            Some(index) => {
                let index = self.indexes.get(&index).ok_or(Failure::Gone)?;
                Box::new(index.entries.range::<Bytes, _>(bounds))
            }
        })
    }

    /// `bytes` are what the entry is sorted by.
    fn entry(&self, index: Option<u32>, bytes: &[u8], has_value: bool) -> Found {
        let (key, primary) = match index {
            None => (bytes, bytes),
            Some(_) => bytes.split_at(keys::len(bytes)),
        };
        let record = self.records.get(primary).filter(|_| has_value);
        Found {
            key: key.into(),
            primary: primary.into(),
            value: record.map(|record| record.value.clone()),
        }
    }

    fn seek(
        &self,
        index: Option<u32>,
        range: &Range,
        movement: Movement,
        has_value: bool,
    ) -> Result<Option<Found>> {
        let Movement {
            is_backward,
            is_unique,
            steps,
            from,
            to,
        } = movement;
        let entry = |key: &[u8], primary: &[u8]| -> Bytes {
            match index {
                None => key.into(),
                Some(_) => [key, primary].concat().into(),
            }
        };
        let mut bounds = range.bounds();
        if is_backward {
            let end = &mut bounds.1;
            match from {
                Some((key, _)) if is_unique => reduce(end, key),
                Some((key, primary)) => reduce(end, entry(&key, &primary)),
                None => {}
            }
            match to {
                Some((key, Some(primary))) => reduce(end, after(&entry(&key, &primary))),
                Some((key, None)) => reduce(end, after(&key)),
                None => {}
            }
        } else {
            let start = &mut bounds.0;
            match from {
                Some((key, _)) if is_unique => raise(start, after(&key)),
                Some((key, primary)) => raise(start, after(&entry(&key, &primary))),
                None => {}
            }
            match to {
                Some((key, Some(primary))) => raise(start, entry(&key, &primary)),
                Some((key, None)) => raise(start, key),
                None => {}
            }
        }
        if !is_unique {
            let mut entries = self.entries(index, &bounds)?;
            let skipped = steps.saturating_sub(1);
            let found = match is_backward {
                true => entries.nth_back(skipped),
                false => entries.nth(skipped),
            };
            return Ok(found.map(|bytes| self.entry(index, bytes, has_value)));
        }
        let mut result = None;
        for _ in 0..steps {
            let mut entries = self.entries(index, &bounds)?;
            let found = match is_backward {
                true => entries.next_back(),
                false => entries.next(),
            };
            let Some(found) = found else {
                return Ok(None);
            };
            let key = match index {
                None => found,
                Some(_) => &found[..keys::len(found)],
            };
            if is_backward {
                // Of those with the same key, the first one counts.
                let same = (Some(key.into()), Some(after(key)));
                result = self.entries(index, &same)?.next();
                bounds.1 = Some(key.into());
            } else {
                result = Some(found);
                bounds.0 = Some(after(key));
            }
        }
        Ok(result.map(|bytes| self.entry(index, bytes, has_value)))
    }

    /// What creates the store without its records
    fn structure(&self, store: u32) -> Vec<Op> {
        let create = Op::CreateStore {
            store,
            name: self.name.clone(),
            key_path: self.key_path.clone(),
            has_generator: self.has_generator,
        };
        let next = Op::Next {
            store,
            next: self.next,
        };
        let indexes = self.indexes.iter().map(|(index, data)| Op::CreateIndex {
            store,
            index: *index,
            name: data.name.clone(),
            key_path: data.key_path.clone(),
            is_unique: data.is_unique,
            is_multi_entry: data.is_multi_entry,
        });
        [create, next].into_iter().chain(indexes).collect()
    }
}

impl Index {
    /// The keys of the records with this key
    fn primaries<'a>(&'a self, key: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
        let bounds = (
            Bound::Included(Bytes::from(key)),
            Bound::Excluded(after(key)),
        );
        self.entries.range(bounds).map(|entry| &entry[key.len()..])
    }
}

/// What a store looks like
pub(crate) struct StoreInfo {
    pub id: u32,
    pub name: Name,
    pub key_path: Bytes,
    pub has_generator: bool,
    pub indexes: Vec<IndexInfo>,
}

pub(crate) struct IndexInfo {
    pub id: u32,
    pub name: Name,
    pub key_path: Bytes,
    pub is_unique: bool,
    pub is_multi_entry: bool,
}

/// Who still uses a database that somebody wants to change
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Users {
    Nobody = 0,
    /// Some haven't been told yet.
    Untold = 1,
    /// Some don't close it.
    Open = 2,
    /// All have closed it, but there are transactions.
    Closing = 3,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Added {
    Done,
    /// There is a record with this key.
    Exists,
    /// A record has this key in a unique index.
    Conflict(u32),
}

/// A store in a transaction: the numbers of the database, the transaction and the store
pub(crate) type Place = (u32, u64, u32);

/// A document or worker that uses the databases of its origin. Everything that it does is aborted
/// and closed if this is dropped.
pub(crate) struct Client {
    origin: Arc<Origin>,
    id: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut data = self.data();
        data.members.remove(&self.id);
        for database in data.databases.values_mut() {
            let connections = database.connections.iter();
            let own = connections.filter(|it| it.client == self.id);
            let own: Vec<u64> = own.map(|it| it.id).collect();
            let is_own = |it: &Transaction| own.contains(&it.connection);
            // The newest first, as it can be based on what others have changed
            while let Some(index) = database.transactions.iter().rposition(is_own) {
                let transaction = database.transactions.remove(index);
                database.roll_back(transaction);
            }
            database.connections.retain(|it| it.client != self.id);
            database.requests.retain(|it| it.client != self.id);
        }
        data.databases.retain(|_, database| !database.is_unused());
        data.update_size();
        data.signal_all();
    }
}

impl Client {
    fn data(&self) -> MutexGuard<'_, OriginData> {
        lock(&self.origin.data)
    }

    /// What the client has to know. Something that it waits for could have happened as well.
    pub fn take_events(&self) -> Vec<Event> {
        let mut data = self.data();
        let Some(member) = data.members.get_mut(&self.id) else {
            return Vec::new();
        };
        member.is_signaled = false;
        std::mem::take(&mut member.events)
    }

    /// The names and versions of all databases. Upgrades that are still running don't count.
    pub fn list(&self) -> Vec<(Name, u64)> {
        let version = |database: &Database| {
            let mut undo = database.transactions.iter().flat_map(|it| &it.undo);
            let old = undo.find_map(|undo| match undo {
                Undo::Version(version) => Some(*version),
                _ => None,
            });
            old.unwrap_or(database.version)
        };
        let data = self.data();
        let databases = data.databases.values();
        databases
            .map(|it| (it.name.clone(), version(it)))
            .filter(|(_, version)| *version > 0)
            .collect()
    }

    /// Wait until it is the turn to open or delete a database. Returns the numbers of the database
    /// and the request.
    pub fn request(&self, name: Name) -> (u32, u64) {
        let mut data = self.data();
        let known = data.databases.iter().find(|(_, it)| it.name == name);
        let known = known.map(|(id, _)| *id);
        let id = known.unwrap_or_else(|| data.next_saved_id());
        let request = data.next_id();
        let database = data.databases.entry(id).or_default();
        database.name = name;
        database.requests.push_back(Request {
            id: request,
            client: self.id,
        });
        (id, request)
    }

    pub fn is_turn(&self, database: u32, request: u64) -> bool {
        let mut data = self.data();
        // If everything has been removed, there is nothing to wait for.
        data.database(database).is_ok_and(|database| {
            let first = database.requests.front();
            first.is_some_and(|first| first.id == request)
        }) || !data.databases.contains_key(&database)
    }

    /// The next one can open or delete the database.
    pub fn finish_request(&self, id: u32, request: u64) {
        let mut data = self.data();
        if let Ok(database) = data.database(id) {
            database.requests.retain(|it| it.id != request);
        }
        data.drop_unused(id);
        data.signal_others(self.id);
    }

    pub fn version(&self, database: u32) -> Result<u64> {
        Ok(self.data().database(database)?.version)
    }

    pub fn open(&self, database: u32) -> Result<u64> {
        let mut data = self.data();
        let id = data.next_id();
        data.database(database)?.connections.push(Connection {
            id,
            client: self.id,
            is_closing: false,
            is_told: true,
        });
        Ok(id)
    }

    pub fn close(&self, id: u32, connection: u64) {
        let mut data = self.data();
        if let Ok(database) = data.database(id) {
            let mut connections = database.connections.iter_mut();
            if let Some(connection) = connections.find(|it| it.id == connection) {
                connection.is_closing = true;
                connection.is_told = true;
            }
            database.drop_closed();
        }
        data.drop_unused(id);
        data.signal_others(self.id);
    }

    /// Tell all who use a database that it is going to change.
    pub fn announce(&self, database: u32, new: Option<u64>) -> Result<()> {
        let mut data = self.data();
        let OriginData {
            databases, members, ..
        } = &mut *data;
        let database = databases.get_mut(&database).ok_or(Failure::Gone)?;
        let old = database.version;
        let connections = database.connections.iter_mut();
        for connection in connections.filter(|it| !it.is_closing) {
            if let Some(member) = members.get_mut(&connection.client) {
                connection.is_told = false;
                member.events.push(Event::VersionChange {
                    connection: connection.id,
                    old,
                    new,
                });
                member.signal();
            }
        }
        Ok(())
    }

    /// The connection has got the event.
    pub fn acknowledge(&self, database: u32, connection: u64) {
        let mut data = self.data();
        if let Ok(database) = data.database(database) {
            for it in &mut database.connections {
                it.is_told |= it.id == connection;
            }
        }
        data.signal_others(self.id);
    }

    pub fn users(&self, database: u32) -> Users {
        let mut data = self.data();
        let Ok(database) = data.database(database) else {
            return Users::Nobody;
        };
        let connections = &database.connections;
        if connections.is_empty() {
            Users::Nobody
        } else if connections.iter().any(|it| !it.is_told) {
            Users::Untold
        } else if connections.iter().any(|it| !it.is_closing) {
            Users::Open
        } else {
            Users::Closing
        }
    }

    /// Deletes a database that nobody uses, and returns the version that it had.
    pub fn delete(&self, id: u32) -> Result<u64> {
        let mut data = self.data();
        let database = data.database(id)?;
        let version = std::mem::take(&mut database.version);
        database.stores.clear();
        data.update_size();
        let is_empty = data.databases.values().all(|it| it.version == 0);
        if let Some(log) = data.log.as_mut().filter(|_| version > 0) {
            if is_empty {
                log.remove();
            } else {
                log.append(|writer| writer.write(id, &Change::DeleteDatabase).map(drop))?;
            }
        }
        data.compact();
        Ok(version)
    }

    pub fn schema(&self, database: u32) -> Result<Vec<StoreInfo>> {
        let mut data = self.data();
        let stores = data.database(database)?.stores.iter();
        let index_info = |(id, index): (&u32, &Index)| IndexInfo {
            id: *id,
            name: index.name.clone(),
            key_path: index.key_path.clone(),
            is_unique: index.is_unique,
            is_multi_entry: index.is_multi_entry,
        };
        let info = stores.map(|(id, store)| StoreInfo {
            id: *id,
            name: store.name.clone(),
            key_path: store.key_path.clone(),
            has_generator: store.has_generator,
            indexes: store.indexes.iter().map(index_info).collect(),
        });
        Ok(info.collect())
    }

    pub fn begin(
        &self,
        database: u32,
        connection: u64,
        mode: Mode,
        scope: Vec<u32>,
    ) -> Result<u64> {
        let mut data = self.data();
        let id = data.next_id();
        data.database(database)?.transactions.push(Transaction {
            id,
            connection,
            mode,
            scope,
            undo: Vec::new(),
            ops: Vec::new(),
        });
        Ok(id)
    }

    /// Transactions wait for those before them that use the same stores, unless all only read.
    pub fn can_start(&self, database: u32, transaction: u64) -> bool {
        let mut data = self.data();
        let Ok(database) = data.database(database) else {
            return true;
        };
        let transactions = &database.transactions;
        let index = transactions.iter().position(|it| it.id == transaction);
        let (before, own) = match index {
            Some(index) => (&transactions[..index], &transactions[index]),
            None => return true,
        };
        before.iter().all(|other| {
            let is_shared = other.mode == Mode::ReadOnly && own.mode == Mode::ReadOnly;
            is_shared || !other.scope.iter().any(|store| own.scope.contains(store))
        })
    }

    /// If this fails, everything has been undone.
    pub fn commit(&self, id: u32, transaction: u64) -> Result<()> {
        let mut data = self.data();
        let result = data.commit(id, transaction);
        if let Ok(database) = data.database(id) {
            database.drop_closed();
        }
        data.compact();
        data.drop_unused(id);
        data.signal_others(self.id);
        result
    }

    pub fn abort(&self, id: u32, transaction: u64) {
        let mut data = self.data();
        if let Ok(database) = data.database(id) {
            if let Ok(transaction) = database.remove_transaction(transaction) {
                database.roll_back(transaction);
            }
            database.drop_closed();
        }
        data.update_size();
        data.signal_others(self.id);
    }

    pub fn set_version(&self, database: u32, transaction: u64, version: u64) -> Result<()> {
        let mut data = self.data();
        data.change(database, transaction, Op::Version(version))
    }

    /// The numbers and the indexes of `info` don't count.
    pub fn create_store(&self, database: u32, transaction: u64, info: StoreInfo) -> Result<u32> {
        let mut data = self.data();
        let store = data.next_saved_id();
        let op = Op::CreateStore {
            store,
            name: info.name,
            key_path: info.key_path,
            has_generator: info.has_generator,
        };
        data.change(database, transaction, op)?;
        Ok(store)
    }

    pub fn create_index(
        &self,
        (database, transaction, store): Place,
        info: IndexInfo,
    ) -> Result<u32> {
        let mut data = self.data();
        let index = data.next_saved_id();
        let op = Op::CreateIndex {
            store,
            index,
            name: info.name,
            key_path: info.key_path,
            is_unique: info.is_unique,
            is_multi_entry: info.is_multi_entry,
        };
        data.change(database, transaction, op)?;
        Ok(index)
    }

    /// Delete a store, or one of its indexes.
    pub fn drop_part(
        &self,
        (database, transaction, store): Place,
        index: Option<u32>,
    ) -> Result<()> {
        let op = match index {
            Some(index) => Op::DeleteIndex { store, index },
            None => Op::DeleteStore { store },
        };
        self.data().change(database, transaction, op)
    }

    /// Give another name to a store, or to one of its indexes.
    pub fn rename(
        &self,
        (database, transaction, store): Place,
        index: Option<u32>,
        name: Name,
    ) -> Result<()> {
        let op = match index {
            Some(index) => Op::RenameIndex { store, index, name },
            None => Op::RenameStore { store, name },
        };
        self.data().change(database, transaction, op)
    }

    /// Adds the keys that a record has in a new index. Returns whether they are unique, if they
    /// have to be.
    pub fn add_index_keys(
        &self,
        (database, transaction, store): Place,
        index: u32,
        key: Bytes,
        index_keys: Vec<Bytes>,
    ) -> Result<bool> {
        let mut data = self.data();
        let indexes = &data.store(database, store)?.indexes;
        let info = indexes.get(&index).ok_or(Failure::Gone)?;
        let is_known = |key: &Bytes| info.primaries(key).next().is_some();
        if info.is_unique && index_keys.iter().any(is_known) {
            return Ok(false);
        }
        let op = Op::IndexKeys {
            store,
            index,
            key,
            index_keys,
        };
        data.change(database, transaction, op)?;
        Ok(true)
    }

    /// A number for a value without a key. `None` if there are none left.
    pub fn next_number(&self, (database, _, store): Place) -> Result<Option<u64>> {
        let number = self.data().store(database, store)?.next;
        Ok(Some(number).filter(|number| *number <= MAX_NUMBER))
    }

    /// The next numbers for values are higher than this.
    fn skip_numbers(
        data: &mut OriginData,
        (database, transaction, store): Place,
        number: f64,
    ) -> Result<()> {
        let info = data.store(database, store)?;
        if !info.has_generator || number < info.next as f64 {
            return Ok(());
        }
        // The range has been checked, or is saturated.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let next = number.floor().min(MAX_NUMBER as f64) as u64 + 1;
        data.change(database, transaction, Op::Next { store, next })
    }

    /// `number` is the key if that is a number.
    pub fn put(
        &self,
        (database, transaction, store): Place,
        (key, number): (Bytes, Option<f64>),
        value: Vec<u8>,
        index_keys: Vec<(u32, Bytes)>,
        can_replace: bool,
    ) -> Result<Added> {
        let mut data = self.data();
        let info = data.store(database, store)?;
        if !can_replace && info.records.contains_key(&key) {
            return Ok(Added::Exists);
        }
        for (index, index_key) in &index_keys {
            let info = info.indexes.get(index).filter(|index| index.is_unique);
            // The record that is replaced doesn't count.
            let has_other = |info: &Index| info.primaries(index_key).any(|it| it != &*key);
            if info.is_some_and(has_other) {
                return Ok(Added::Conflict(*index));
            }
        }
        if let Some(number) = number {
            Self::skip_numbers(&mut data, (database, transaction, store), number)?;
        }
        let record = Record {
            value: Value::Memory(value.into()),
            index_keys,
        };
        data.change(database, transaction, Op::Put { store, key, record })?;
        Ok(Added::Done)
    }

    pub fn remove(&self, (database, transaction, store): Place, range: &Range) -> Result<()> {
        let mut data = self.data();
        if range.is_everything() {
            return data.change(database, transaction, Op::Clear { store });
        }
        let info = data.store(database, store)?;
        let keys: Vec<Bytes> = info.entries(None, &range.bounds())?.cloned().collect();
        for key in keys {
            data.change(database, transaction, Op::Delete { store, key })?;
        }
        Ok(())
    }

    pub fn count(&self, place: Place, index: Option<u32>, range: &Range) -> Result<usize> {
        let data = self.data();
        let store = data.store(place.0, place.2)?;
        if index.is_none() && range.is_everything() {
            return Ok(store.records.len());
        }
        Ok(store.entries(index, &range.bounds())?.count())
    }

    pub fn find(
        &self,
        place: Place,
        index: Option<u32>,
        range: &Range,
        movement: &Movement,
        has_values: bool,
    ) -> Result<Vec<Entry>> {
        let mut data = self.data();
        let store = data.store(place.0, place.2)?;
        let entries = store.entries(index, &range.bounds())?;
        let entries = match movement.is_backward {
            true => Box::new(entries.rev()),
            false => entries as Box<dyn Iterator<Item = &Bytes>>,
        };
        let mut found: Vec<&Bytes> = Vec::new();
        for entry in entries {
            // Entries with the same key follow each other. The first one in the index counts.
            let is_same = |last: &&Bytes| entry.starts_with(&last[..keys::len(last)]);
            if movement.is_unique && index.is_some() && found.last().is_some_and(is_same) {
                if movement.is_backward {
                    found.pop();
                    found.push(entry);
                }
                continue;
            }
            if found.len() >= movement.steps {
                break;
            }
            found.push(entry);
        }
        let entries = found.into_iter();
        let entries = entries.map(|bytes| store.entry(index, bytes, has_values));
        let entries: Vec<Found> = entries.collect();
        entries.into_iter().map(|entry| data.read(entry)).collect()
    }

    pub fn seek(
        &self,
        place: Place,
        index: Option<u32>,
        range: &Range,
        movement: Movement,
        has_value: bool,
    ) -> Result<Option<Entry>> {
        let mut data = self.data();
        let store = data.store(place.0, place.2)?;
        let entry = store.seek(index, range, movement, has_value)?;
        entry.map(|entry| data.read(entry)).transpose()
    }
}
