//! What `bootstrap/indexed_db.js` is built on
//!
//! Databases, connections, transactions and so on are numbers here, and keys are
//! `{ type, value }`. Paths of keys are JSON, which only the script reads.

use std::rc::Rc;
use std::sync::Arc;

use boa_engine::object::builtins::JsArray;
use boa_engine::value::TryIntoJs;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, js_string};
use boa_runtime::store::JsValueStore;

use super::{NativeFnPtr, dom_ctx, dom_exception};
use crate::databases::{
    Added, Bytes, Client, Entry, Event, Failure, IndexInfo, Mode, Movement, Name, Place, Range,
    StoreInfo, keys,
};

/// The functions that the script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    connect,
    take_events,
    list,
    request,
    is_turn,
    finish_request,
    version,
    open,
    close,
    announce,
    acknowledge,
    users,
    delete_database,
    schema,
    begin,
    can_start,
    commit,
    abort,
    set_version,
    create_store,
    create_index,
    drop_part,
    rename,
    add_index_keys,
    next_number,
    put,
    remove,
    count,
    find,
    seek,
    after_jobs,
];

/// The arguments of a function, one after the other
struct Args<'a> {
    client: Rc<Client>,
    rest: std::slice::Iter<'a, JsValue>,
    context: &'a mut Context,
}

impl<'a> Args<'a> {
    fn new(args: &'a [JsValue], context: &'a mut Context) -> JsResult<Self> {
        let ctx = dom_ctx(context)?;
        let client = ctx.state.borrow().databases.clone();
        let client = client.ok_or_else(|| invalid("Nothing is connected"))?;
        Ok(Self {
            client,
            rest: args.iter(),
            context,
        })
    }

    fn next(&mut self) -> JsValue {
        self.rest.next().cloned().unwrap_or_default()
    }

    /// The numbers come from here, so that they are always valid.
    fn id(&mut self) -> JsResult<u64> {
        self.next().to_length(self.context)
    }

    fn short_id(&mut self) -> JsResult<u32> {
        self.next().to_u32(self.context)
    }

    fn optional_id(&mut self) -> JsResult<Option<u32>> {
        let value = self.next();
        let value = (!value.is_null_or_undefined()).then_some(value);
        value.map(|value| value.to_u32(self.context)).transpose()
    }

    fn flag(&mut self) -> bool {
        self.next().to_boolean()
    }

    fn name(&mut self) -> JsResult<Name> {
        Ok(self.next().to_string(self.context)?.iter().collect())
    }

    fn key_path(&mut self) -> JsResult<Bytes> {
        let path = self.next().to_string(self.context)?;
        Ok(path.to_std_string_lossy().into_bytes().into())
    }

    /// `(database, transaction, store)`
    fn place(&mut self) -> JsResult<Place> {
        Ok((self.short_id()?, self.id()?, self.short_id()?))
    }

    fn key(&mut self) -> JsResult<Bytes> {
        let key = self.next();
        keys::from_js(&key, self.context)
    }

    fn optional_key(&mut self) -> JsResult<Option<Bytes>> {
        let key = self.next();
        let key = (!key.is_null_or_undefined()).then_some(key);
        key.map(|key| keys::from_js(&key, self.context)).transpose()
    }

    fn array(&mut self) -> JsResult<Vec<JsValue>> {
        array(&self.next(), self.context)
    }

    /// `{ lower, upper, lowerOpen, upperOpen }`
    fn range(&mut self) -> JsResult<Range> {
        let range = self.next();
        let range = range
            .as_object()
            .ok_or_else(|| invalid("This isn't a range"))?;
        let key = |name: JsString, context: &mut Context| {
            let key = range.get(name, context)?;
            let key = (!key.is_null_or_undefined()).then_some(key);
            key.map(|key| keys::from_js(&key, context)).transpose()
        };
        let lower = key(js_string!("lower"), self.context)?;
        let upper = key(js_string!("upper"), self.context)?;
        let is_lower_open = range.get(js_string!("lowerOpen"), self.context)?;
        let is_upper_open = range.get(js_string!("upperOpen"), self.context)?;
        Ok(Range {
            lower,
            upper,
            is_lower_open: is_lower_open.to_boolean(),
            is_upper_open: is_upper_open.to_boolean(),
        })
    }

    fn check<T>(&mut self, result: Result<T, Failure>) -> JsResult<T> {
        result.map_err(|failure| {
            let (name, message) = match failure {
                Failure::Gone => ("AbortError", "The data has been removed"),
                Failure::QuotaExceeded => ("QuotaExceededError", "There is no space left for this"),
                Failure::Io => ("UnknownError", "The database can't be read or written"),
            };
            dom_exception(self.context, name, message)
        })
    }

    /// `[key, primaryKey, value]`
    fn entry(&mut self, entry: Entry) -> JsResult<JsValue> {
        let Entry {
            key,
            primary,
            value,
        } = entry;
        let mut parts = vec![keys::to_js(&key, self.context)?];
        parts.push(keys::to_js(&primary, self.context)?);
        if let Some(value) = value {
            let value = JsValueStore::from_bytes(&value);
            let value = value.ok_or(Failure::Io);
            parts.push(self.check(value)?.try_into_js(self.context)?);
        }
        Ok(JsArray::from_iter(parts, self.context).into())
    }
}

fn invalid(message: &'static str) -> boa_engine::JsError {
    JsNativeError::typ().with_message(message).into()
}

fn array(value: &JsValue, context: &mut Context) -> JsResult<Vec<JsValue>> {
    let array = value
        .as_object()
        .ok_or_else(|| invalid("This isn't an array"))?;
    let array = JsArray::from_object(array)?;
    let length = array.length(context)?;
    (0..length).map(|index| array.get(index, context)).collect()
}

fn text(name: &Name) -> JsValue {
    JsString::from(&name[..]).into()
}

fn number(number: u64) -> JsValue {
    JsValue::from(number as f64)
}

/// `()`: the number of a port that gets a message if there are events, or something that the
/// document waits for could have happened
fn connect(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(key) = ctx.storage_key() else {
        let message = "This document can't store anything";
        return Err(dom_exception(context, "SecurityError", message));
    };
    let page = ctx.page()?;
    let port = page.next_port.get();
    page.next_port.set(port + 1);
    let inbox = Arc::clone(&ctx.state.borrow().channel_inbox);
    let client = page.local_storage.borrow().connect(&key, inbox, port);
    ctx.state.borrow_mut().databases = Some(Rc::new(client));
    Ok(number(port))
}

/// `()`: `[connection, oldVersion, newVersion]` for connections that should be closed, and
/// `[connection]` for those that have been
fn take_events(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let args = Args::new(args, context)?;
    let mut events = Vec::new();
    for event in args.client.take_events() {
        let event = match event {
            Event::VersionChange {
                connection,
                old,
                new,
            } => {
                let new = new.map_or(JsValue::null(), number);
                vec![number(connection), number(old), new]
            }
            Event::Closed { connection } => vec![number(connection)],
        };
        events.push(JsArray::from_iter(event, args.context).into());
    }
    Ok(JsArray::from_iter(events, args.context).into())
}

/// `()`: `[name, version]` for each database
fn list(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let args = Args::new(args, context)?;
    let mut list = Vec::new();
    for (name, version) in args.client.list() {
        list.push(JsArray::from_iter([text(&name), number(version)], args.context).into());
    }
    Ok(JsArray::from_iter(list, args.context).into())
}

/// `(name)`: `[database, request]`
fn request(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let name = args.name()?;
    let (database, request) = args.client.request(name);
    let result = [JsValue::from(database), number(request)];
    Ok(JsArray::from_iter(result, args.context).into())
}

/// `(database, request)`
fn is_turn(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, request) = (args.short_id()?, args.id()?);
    Ok(args.client.is_turn(database, request).into())
}

/// `(database, request)`
fn finish_request(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, request) = (args.short_id()?, args.id()?);
    args.client.finish_request(database, request);
    Ok(JsValue::undefined())
}

/// `(database)`
fn version(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    let version = args.client.version(database);
    Ok(number(args.check(version)?))
}

/// `(database)`: a connection
fn open(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    let connection = args.client.open(database);
    Ok(number(args.check(connection)?))
}

/// `(database, connection)`
fn close(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, connection) = (args.short_id()?, args.id()?);
    args.client.close(database, connection);
    Ok(JsValue::undefined())
}

/// `(database, newVersion)`: tells all connections, for a deletion if the version is `null`
fn announce(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    let is_deletion = args.rest.as_slice().first().is_none_or(JsValue::is_null);
    let version = if is_deletion { None } else { Some(args.id()?) };
    let result = args.client.announce(database, version);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, connection)`: the event has been dispatched
fn acknowledge(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, connection) = (args.short_id()?, args.id()?);
    args.client.acknowledge(database, connection);
    Ok(JsValue::undefined())
}

/// `(database)`: 0 if nobody uses it, 1 if some haven't got the event yet, 2 if some keep it open,
/// or 3 if there are only transactions of closed connections
fn users(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    Ok(JsValue::from(args.client.users(database) as i32))
}

/// `(database)`: the version that it had
fn delete_database(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    let version = args.client.delete(database);
    Ok(number(args.check(version)?))
}

/// `(database)`: `[store, name, keyPath, hasGenerator, indexes]` for each store, with
/// `[index, name, keyPath, isUnique, isMultiEntry]` for each index
fn schema(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let database = args.short_id()?;
    let schema = args.client.schema(database);
    let path = |path: &Bytes| JsValue::from(JsString::from(&*String::from_utf8_lossy(path)));
    let mut stores = Vec::new();
    for store in args.check(schema)? {
        let mut indexes = Vec::new();
        for index in store.indexes {
            let info = [
                index.id.into(),
                text(&index.name),
                path(&index.key_path),
                index.is_unique.into(),
                index.is_multi_entry.into(),
            ];
            indexes.push(JsArray::from_iter(info, args.context).into());
        }
        let info = [
            store.id.into(),
            text(&store.name),
            path(&store.key_path),
            store.has_generator.into(),
            JsArray::from_iter(indexes, args.context).into(),
        ];
        stores.push(JsArray::from_iter(info, args.context).into());
    }
    Ok(JsArray::from_iter(stores, args.context).into())
}

/// `(database, connection, mode, stores)`: a transaction. The mode is 0 to read, 1 to write, or 2
/// to change the structure.
fn begin(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, connection) = (args.short_id()?, args.id()?);
    let mode = match args.short_id()? {
        0 => Mode::ReadOnly,
        1 => Mode::ReadWrite,
        _ => Mode::VersionChange,
    };
    let scope = args.array()?;
    let scope = scope.iter().map(|store| store.to_u32(args.context));
    let scope = scope.collect::<JsResult<Vec<u32>>>()?;
    let transaction = args.client.begin(database, connection, mode, scope);
    Ok(number(args.check(transaction)?))
}

/// `(database, transaction)`
fn can_start(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, transaction) = (args.short_id()?, args.id()?);
    Ok(args.client.can_start(database, transaction).into())
}

/// `(database, transaction)`
fn commit(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, transaction) = (args.short_id()?, args.id()?);
    let result = args.client.commit(database, transaction);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, transaction)`
fn abort(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, transaction) = (args.short_id()?, args.id()?);
    args.client.abort(database, transaction);
    Ok(JsValue::undefined())
}

/// `(database, transaction, version)`
fn set_version(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, transaction, version) = (args.short_id()?, args.id()?, args.id()?);
    let result = args.client.set_version(database, transaction, version);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, transaction, name, keyPath, hasGenerator)`: a store
fn create_store(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (database, transaction) = (args.short_id()?, args.id()?);
    let info = StoreInfo {
        id: 0,
        name: args.name()?,
        key_path: args.key_path()?,
        has_generator: args.flag(),
        indexes: Vec::new(),
    };
    let store = args.client.create_store(database, transaction, info);
    Ok(args.check(store)?.into())
}

/// `(database, transaction, store, name, keyPath, isUnique, isMultiEntry)`: an index without keys
fn create_index(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let place = args.place()?;
    let info = IndexInfo {
        id: 0,
        name: args.name()?,
        key_path: args.key_path()?,
        is_unique: args.flag(),
        is_multi_entry: args.flag(),
    };
    let index = args.client.create_index(place, info);
    Ok(args.check(index)?.into())
}

/// `(database, transaction, store, index)`: deletes the index, or the store if there is none
fn drop_part(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index) = (args.place()?, args.optional_id()?);
    let result = args.client.drop_part(place, index);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, transaction, store, index, name)`
fn rename(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index, name) = (args.place()?, args.optional_id()?, args.name()?);
    let result = args.client.rename(place, index, name);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, transaction, store, index, primaryKey, keys)`: whether the keys can be added
fn add_index_keys(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index, key) = (args.place()?, args.short_id()?, args.key()?);
    let index_keys = args.array()?;
    let index_keys = index_keys.iter();
    let index_keys = index_keys.map(|key| keys::from_js(key, args.context));
    let index_keys = index_keys.collect::<JsResult<Vec<Bytes>>>()?;
    let is_added = args.client.add_index_keys(place, index, key, index_keys);
    Ok(args.check(is_added)?.into())
}

/// `(database, transaction, store)`: the number for a value without a key, or `undefined` if there
/// are none left
fn next_number(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let place = args.place()?;
    let result = args.client.next_number(place);
    Ok(args.check(result)?.map_or(JsValue::undefined(), number))
}

/// `(database, transaction, store, key, value, indexKeys, canReplace)`, with `[index, key]` for
/// each key in an index. Returns `true` if there is a value with this key already, or the index
/// that has one of its keys.
fn put(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let place = args.place()?;
    let key = args.next();
    let kind = key.as_object().map(|key| {
        let kind = key.get(js_string!("type"), args.context)?;
        JsResult::Ok((kind.as_number() == Some(1.0)).then_some(key))
    });
    let numeric = kind.transpose()?.flatten();
    let numeric = numeric.map(|key| key.get(js_string!("value"), args.context));
    let numeric = numeric.transpose()?.and_then(|value| value.as_number());
    let key = keys::from_js(&key, args.context)?;
    let value = args.next();
    let value = JsValueStore::try_from_js(&value, args.context, Vec::new())?.to_bytes()?;
    let mut index_keys = Vec::new();
    for pair in args.array()? {
        let pair = array(&pair, args.context)?;
        let index = pair.get_or_undefined(0).to_u32(args.context)?;
        let key = keys::from_js(pair.get_or_undefined(1), args.context)?;
        index_keys.push((index, key));
    }
    let can_replace = args.flag();
    let client = &args.client;
    let result = client.put(place, (key, numeric), value, index_keys, can_replace);
    Ok(match args.check(result)? {
        Added::Done => JsValue::undefined(),
        Added::Exists => JsValue::from(true),
        Added::Conflict(index) => index.into(),
    })
}

/// `(database, transaction, store, range)`
fn remove(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, range) = (args.place()?, args.range()?);
    let result = args.client.remove(place, &range);
    args.check(result)?;
    Ok(JsValue::undefined())
}

/// `(database, transaction, store, index, range)`
fn count(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index, range) = (args.place()?, args.optional_id()?, args.range()?);
    let count = args.client.count(place, index, &range);
    Ok(JsValue::from(args.check(count)? as f64))
}

/// `(database, transaction, store, index, range, limit, isBackward, isUnique, hasValues)`:
/// `[key, primaryKey, value]` for each entry
fn find(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index, range) = (args.place()?, args.optional_id()?, args.range()?);
    let movement = Movement {
        steps: args.optional_id()?.map_or(usize::MAX, |it| it as usize),
        is_backward: args.flag(),
        is_unique: args.flag(),
        ..Movement::default()
    };
    let has_values = args.flag();
    let entries = args
        .client
        .find(place, index, &range, &movement, has_values);
    let entries = args.check(entries)?.into_iter();
    let entries = entries.map(|entry| args.entry(entry));
    let entries = entries.collect::<JsResult<Vec<JsValue>>>()?;
    Ok(JsArray::from_iter(entries, args.context).into())
}

/// `(database, transaction, store, index, range, isBackward, isUnique, steps, fromKey,
/// fromPrimaryKey, toKey, toPrimaryKey, hasValue)`: where a cursor is after moving, or `undefined`
fn seek(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut args = Args::new(args, context)?;
    let (place, index, range) = (args.place()?, args.optional_id()?, args.range()?);
    let (is_backward, is_unique) = (args.flag(), args.flag());
    let steps = args.short_id()? as usize;
    let from = args.optional_key()?.zip(args.optional_key()?);
    let to = args.optional_key()?;
    let to_primary = args.optional_key()?;
    let movement = Movement {
        is_backward,
        is_unique,
        steps,
        from,
        to: to.map(|to| (to, to_primary)),
    };
    let has_value = args.flag();
    let entry = args.client.seek(place, index, &range, movement, has_value);
    match args.check(entry)? {
        Some(entry) => args.entry(entry),
        None => Ok(JsValue::undefined()),
    }
}

/// `(callback)`: called once all promise jobs have run
fn after_jobs(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let callback = args.get_or_undefined(0).as_callable();
    ctx.state.borrow_mut().after_jobs.extend(callback);
    Ok(JsValue::undefined())
}
