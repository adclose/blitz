//! The file with the databases of an origin
//!
//! Changes are added at the end, and those of a transaction count once there is a [`COMMIT`]
//! after them. So the file is never in between, even if the browser is stopped at a bad time.
//! It is written again if most of it is out of date.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use super::{Bytes, Failure, Name, Record, Value};
use crate::storage::StorageBackend;

/// What the file starts with. The number is that of the format. The key follows.
const MAGIC: &[u8; 4] = b"BDb1";
/// Larger values are read from the file when they are needed.
const MAX_INLINE: u64 = 512;
/// Smaller files aren't written again.
const MIN_WASTE: u64 = 1024 * 1024;

/// Something that a transaction does. The numbers are those of the stores and indexes.
#[derive(Clone, Debug)]
pub(crate) enum Op {
    Version(u64),
    CreateStore {
        store: u32,
        name: Name,
        key_path: Bytes,
        has_generator: bool,
    },
    DeleteStore {
        store: u32,
    },
    RenameStore {
        store: u32,
        name: Name,
    },
    Next {
        store: u32,
        next: u64,
    },
    CreateIndex {
        store: u32,
        index: u32,
        name: Name,
        key_path: Bytes,
        is_unique: bool,
        is_multi_entry: bool,
    },
    DeleteIndex {
        store: u32,
        index: u32,
    },
    RenameIndex {
        store: u32,
        index: u32,
        name: Name,
    },
    Put {
        store: u32,
        key: Bytes,
        record: Record,
    },
    Delete {
        store: u32,
        key: Bytes,
    },
    Clear {
        store: u32,
    },
    /// Keys of a record in a new index
    IndexKeys {
        store: u32,
        index: u32,
        key: Bytes,
        index_keys: Vec<Bytes>,
    },
}

impl Op {
    /// The highest number that it gives to something
    pub fn highest_id(&self) -> u32 {
        match self {
            Self::CreateStore { store, .. } => *store,
            Self::CreateIndex { index, .. } => *index,
            _ => 0,
        }
    }
}

/// What the file consists of, each with the number of a database
#[derive(Debug)]
pub(crate) enum Change {
    /// A database is created.
    Name(Name),
    DeleteDatabase,
    Op(Op),
}

/// The first byte of an entry, after the number of the database
const COMMIT: u8 = 0;
const NAME: u8 = 1;
const DELETE_DATABASE: u8 = 2;
const VERSION: u8 = 3;
const CREATE_STORE: u8 = 4;
const DELETE_STORE: u8 = 5;
const RENAME_STORE: u8 = 6;
const NEXT: u8 = 7;
const CREATE_INDEX: u8 = 8;
const DELETE_INDEX: u8 = 9;
const RENAME_INDEX: u8 = 10;
const PUT: u8 = 11;
const DELETE: u8 = 12;
const CLEAR: u8 = 13;
const INDEX_KEYS: u8 = 14;

fn push_bytes(bytes: &mut Vec<u8>, data: &[u8]) {
    bytes.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
    bytes.extend(data);
}

fn push_name(bytes: &mut Vec<u8>, name: &Name) {
    let units: Vec<u8> = name.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    push_bytes(bytes, &units);
}

/// What `change` is written as. The value of a record isn't added, but would be at the end.
fn encode(database: u32, change: &Change) -> Vec<u8> {
    let mut bytes = database.to_le_bytes().to_vec();
    let start = |bytes: &mut Vec<u8>, tag: u8, ids: &[u32]| {
        bytes.push(tag);
        bytes.extend(ids.iter().flat_map(|id| id.to_le_bytes()));
    };
    let bytes_ref = &mut bytes;
    match change {
        Change::Name(name) => {
            start(bytes_ref, NAME, &[]);
            push_name(bytes_ref, name);
        }
        Change::DeleteDatabase => start(bytes_ref, DELETE_DATABASE, &[]),
        Change::Op(op) => match op {
            Op::Version(version) => {
                start(bytes_ref, VERSION, &[]);
                bytes_ref.extend(version.to_le_bytes());
            }
            Op::CreateStore {
                store,
                name,
                key_path,
                has_generator,
            } => {
                start(bytes_ref, CREATE_STORE, &[*store]);
                bytes_ref.push(u8::from(*has_generator));
                push_name(bytes_ref, name);
                push_bytes(bytes_ref, key_path);
            }
            Op::DeleteStore { store } => start(bytes_ref, DELETE_STORE, &[*store]),
            Op::RenameStore { store, name } => {
                start(bytes_ref, RENAME_STORE, &[*store]);
                push_name(bytes_ref, name);
            }
            Op::Next { store, next } => {
                start(bytes_ref, NEXT, &[*store]);
                bytes_ref.extend(next.to_le_bytes());
            }
            Op::CreateIndex {
                store,
                index,
                name,
                key_path,
                is_unique,
                is_multi_entry,
            } => {
                start(bytes_ref, CREATE_INDEX, &[*store, *index]);
                bytes_ref.extend([u8::from(*is_unique), u8::from(*is_multi_entry)]);
                push_name(bytes_ref, name);
                push_bytes(bytes_ref, key_path);
            }
            Op::DeleteIndex { store, index } => start(bytes_ref, DELETE_INDEX, &[*store, *index]),
            Op::RenameIndex { store, index, name } => {
                start(bytes_ref, RENAME_INDEX, &[*store, *index]);
                push_name(bytes_ref, name);
            }
            Op::Put { store, key, record } => {
                start(bytes_ref, PUT, &[*store]);
                push_bytes(bytes_ref, key);
                let count = u32::try_from(record.index_keys.len()).unwrap_or(0);
                bytes_ref.extend(count.to_le_bytes());
                for (index, key) in &record.index_keys {
                    bytes_ref.extend(index.to_le_bytes());
                    push_bytes(bytes_ref, key);
                }
            }
            Op::Delete { store, key } => {
                start(bytes_ref, DELETE, &[*store]);
                push_bytes(bytes_ref, key);
            }
            Op::Clear { store } => start(bytes_ref, CLEAR, &[*store]),
            Op::IndexKeys {
                store,
                index,
                key,
                index_keys,
            } => {
                start(bytes_ref, INDEX_KEYS, &[*store, *index]);
                push_bytes(bytes_ref, key);
                for key in index_keys {
                    push_bytes(bytes_ref, key);
                }
            }
        },
    }
    bytes
}

/// Reads the parts of an entry.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn byte(&mut self) -> Option<u8> {
        self.0.split_off_first().copied()
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.byte()? != 0)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.0.split_off(..4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.0.split_off(..8)?.try_into().ok()?))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = usize::try_from(self.u32()?).ok()?;
        self.0.split_off(..len)
    }

    fn name(&mut self) -> Option<Name> {
        let (units, _) = self.bytes()?.as_chunks::<2>();
        Some(units.iter().map(|unit| u16::from_le_bytes(*unit)).collect())
    }
}

/// `offset` is where the entry is in the file.
fn decode(tag: u8, parts: &[u8], offset: u64) -> Option<Change> {
    let len = parts.len();
    let mut parts = Parts(parts);
    Some(Change::Op(match tag {
        NAME => return Some(Change::Name(parts.name()?)),
        DELETE_DATABASE => return Some(Change::DeleteDatabase),
        VERSION => Op::Version(parts.u64()?),
        CREATE_STORE => Op::CreateStore {
            store: parts.u32()?,
            has_generator: parts.flag()?,
            name: parts.name()?,
            key_path: parts.bytes()?.into(),
        },
        DELETE_STORE => Op::DeleteStore {
            store: parts.u32()?,
        },
        RENAME_STORE => Op::RenameStore {
            store: parts.u32()?,
            name: parts.name()?,
        },
        NEXT => Op::Next {
            store: parts.u32()?,
            next: parts.u64()?,
        },
        CREATE_INDEX => Op::CreateIndex {
            store: parts.u32()?,
            index: parts.u32()?,
            is_unique: parts.flag()?,
            is_multi_entry: parts.flag()?,
            name: parts.name()?,
            key_path: parts.bytes()?.into(),
        },
        DELETE_INDEX => Op::DeleteIndex {
            store: parts.u32()?,
            index: parts.u32()?,
        },
        RENAME_INDEX => Op::RenameIndex {
            store: parts.u32()?,
            index: parts.u32()?,
            name: parts.name()?,
        },
        PUT => {
            let store = parts.u32()?;
            let key = parts.bytes()?.into();
            let mut index_keys = Vec::new();
            for _ in 0..parts.u32()? {
                index_keys.push((parts.u32()?, parts.bytes()?.into()));
            }
            let value = parts.0;
            let value = match value.len() as u64 > MAX_INLINE {
                true => Value::Disk {
                    offset: offset + (len - value.len()) as u64,
                    len: u32::try_from(value.len()).ok()?,
                },
                false => Value::Memory(value.into()),
            };
            let record = Record { value, index_keys };
            Op::Put { store, key, record }
        }
        DELETE => Op::Delete {
            store: parts.u32()?,
            key: parts.bytes()?.into(),
        },
        CLEAR => Op::Clear {
            store: parts.u32()?,
        },
        INDEX_KEYS => {
            let (store, index) = (parts.u32()?, parts.u32()?);
            let key = parts.bytes()?.into();
            let mut index_keys = Vec::new();
            while !parts.0.is_empty() {
                index_keys.push(parts.bytes()?.into());
            }
            Op::IndexKeys {
                store,
                index,
                key,
                index_keys,
            }
        }
        _ => return None,
    }))
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = (value >> 1) ^ (0xedb8_8320 * (value & 1));
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};

/// Tells whether an entry is damaged.
fn checksum(parts: &[&[u8]]) -> u32 {
    let mut value = u32::MAX;
    for byte in parts.iter().copied().flatten() {
        let index = (value.to_le_bytes()[0] ^ byte) as usize;
        value = (value >> 8) ^ CRC_TABLE[index];
    }
    !value
}

/// How long an entry is without its content: the length and the checksum
const FRAME: u64 = 8;

fn read_at(file: &mut File, offset: u64, len: u32) -> io::Result<Arc<[u8]>> {
    let mut bytes = vec![0; len as usize];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes.into())
}

/// Writes entries, and knows where they are.
pub(crate) struct Writer<'a> {
    file: BufWriter<&'a mut File>,
    /// Where values are that have been written before
    old: Option<&'a mut File>,
    position: u64,
}

impl Writer<'_> {
    /// Returns where the value of a record is from now on, if that isn't kept in memory.
    pub fn write(&mut self, database: u32, change: &Change) -> io::Result<Option<Value>> {
        let head = encode(database, change);
        let value = match change {
            Change::Op(Op::Put { record, .. }) => match (&record.value, &mut self.old) {
                (Value::Memory(bytes), _) => Arc::clone(bytes),
                (Value::Disk { offset, len }, Some(old)) => read_at(old, *offset, *len)?,
                (Value::Disk { .. }, None) => return Err(io::ErrorKind::NotFound.into()),
            },
            _ => Arc::default(),
        };
        self.entry(&head, &value)?;
        if value.len() as u64 <= MAX_INLINE {
            return Ok(None);
        }
        Ok(Some(Value::Disk {
            offset: self.position - value.len() as u64,
            len: u32::try_from(value.len()).map_err(io::Error::other)?,
        }))
    }

    fn entry(&mut self, head: &[u8], value: &[u8]) -> io::Result<()> {
        let len = u32::try_from(head.len() + value.len()).map_err(io::Error::other)?;
        self.file.write_all(&len.to_le_bytes())?;
        self.file
            .write_all(&checksum(&[head, value]).to_le_bytes())?;
        self.file.write_all(head)?;
        self.file.write_all(value)?;
        self.position += FRAME + u64::from(len);
        Ok(())
    }

    /// Returns how long the file is.
    fn finish(mut self) -> io::Result<u64> {
        self.entry(&[0, 0, 0, 0, COMMIT], &[])?;
        self.file.flush()?;
        Ok(self.position)
    }
}

pub(crate) struct Log {
    key: String,
    backend: Arc<dyn StorageBackend>,
    /// There is none as long as nothing has been stored.
    file: Option<File>,
    len: u64,
}

impl Log {
    /// `None` if databases can't be saved
    pub fn new(key: &str, backend: Arc<dyn StorageBackend>) -> Option<Self> {
        backend.has_databases().then(|| Self {
            key: key.to_string(),
            backend,
            file: None,
            len: 0,
        })
    }

    fn header(&self) -> Vec<u8> {
        let mut header = MAGIC.to_vec();
        push_bytes(&mut header, self.key.as_bytes());
        header
    }

    /// Calls `apply` with everything that has been saved.
    pub fn replay(&mut self, mut apply: impl FnMut(u32, Change)) {
        let Some(mut file) = self.backend.open_database(&self.key, false) else {
            return;
        };
        match self.read_all(&mut file, &mut apply) {
            // What has been started, but isn't complete, is overwritten.
            Ok(len) if len > 0 => {
                self.len = len;
                self.file = Some(file);
            }
            // This is a file of something else.
            Ok(_) => {}
            Err(error) => {
                report(error);
            }
        }
    }

    /// Returns how long the valid part of the file is.
    fn read_all(&self, file: &mut File, apply: &mut impl FnMut(u32, Change)) -> io::Result<u64> {
        let total = file.metadata()?.len();
        let mut reader = BufReader::new(&mut *file);
        let expected = self.header();
        let mut header = vec![0; expected.len()];
        if total < header.len() as u64 {
            return Ok(0);
        }
        reader.read_exact(&mut header)?;
        if header != expected {
            return Ok(0);
        }
        let mut position = header.len() as u64;
        let mut valid = position;
        let mut pending = Vec::new();
        while position + FRAME <= total {
            let mut frame = [0; FRAME as usize];
            reader.read_exact(&mut frame)?;
            let mut parts = Parts(&frame);
            let (Some(len), Some(sum)) = (parts.u32(), parts.u32()) else {
                break;
            };
            position += FRAME;
            if len < 5 || position + u64::from(len) > total {
                break;
            }
            let mut content = vec![0; len as usize];
            reader.read_exact(&mut content)?;
            if checksum(&[&content]) != sum {
                break;
            }
            let mut parts = Parts(&content);
            let (Some(database), Some(tag)) = (parts.u32(), parts.byte()) else {
                break;
            };
            if tag == COMMIT {
                for (database, change) in pending.drain(..) {
                    apply(database, change);
                }
                valid = position + u64::from(len);
            } else {
                let Some(change) = decode(tag, parts.0, position + 5) else {
                    break;
                };
                pending.push((database, change));
            }
            position += u64::from(len);
        }
        Ok(valid)
    }

    /// Adds the changes of a transaction, or none of them. `write` gets the changes.
    pub fn append(
        &mut self,
        write: impl FnOnce(&mut Writer<'_>) -> io::Result<()>,
    ) -> Result<(), Failure> {
        if self.file.is_none() {
            let mut file = self.backend.open_database(&self.key, true);
            let header = self.header();
            let start = |file: &mut File| {
                file.set_len(0)?;
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&header)
            };
            if let Some(file) = &mut file {
                start(file).map_err(report)?;
                self.len = header.len() as u64;
            }
            self.file = file;
        }
        let file = self.file.as_mut().ok_or(Failure::Io)?;
        let len = self.len;
        let add = |file: &mut File| {
            file.set_len(len)?;
            file.seek(SeekFrom::Start(len))?;
            let mut writer = Writer {
                file: BufWriter::new(file),
                old: None,
                position: len,
            };
            write(&mut writer)?;
            writer.finish()
        };
        match add(file) {
            Ok(len) => {
                self.len = len;
                Ok(())
            }
            Err(error) => {
                // Without a commit, the rest doesn't count.
                let _ = file.set_len(len);
                Err(report(error))
            }
        }
    }

    /// Whether the file is much larger than the data in it
    pub fn is_wasteful(&self, size: u64) -> bool {
        self.file.is_some() && self.len > 2 * size + MIN_WASTE
    }

    /// Replaces everything by what `write` writes. Returns whether that was possible.
    pub fn rewrite(&mut self, mut write: impl FnMut(&mut Writer<'_>) -> io::Result<()>) -> bool {
        let header = self.header();
        let Some(old) = &mut self.file else {
            return false;
        };
        let mut len = 0;
        let new = self.backend.replace_database(&self.key, &mut |file| {
            file.write_all(&header)?;
            let mut writer = Writer {
                file: BufWriter::new(file),
                old: Some(&mut *old),
                position: header.len() as u64,
            };
            write(&mut writer)?;
            len = writer.finish()?;
            Ok(())
        });
        let is_done = new.is_some();
        if is_done {
            self.file = new;
            self.len = len;
        }
        is_done
    }

    pub fn read(&mut self, offset: u64, len: u32) -> Result<Arc<[u8]>, Failure> {
        let file = self.file.as_mut().ok_or(Failure::Gone)?;
        read_at(file, offset, len).map_err(report)
    }

    /// Removes the file.
    pub fn remove(&mut self) {
        self.file = None;
        self.len = 0;
        self.backend.remove_database(&self.key);
    }
}

#[allow(clippy::needless_pass_by_value)]
fn report(error: io::Error) -> Failure {
    #[cfg(feature = "tracing")]
    tracing::warn!("can't access the databases of a page: {error}");
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Failure::QuotaExceeded,
        _ => Failure::Io,
    }
}
