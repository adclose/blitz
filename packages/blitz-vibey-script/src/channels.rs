//! `BroadcastChannel`: messages to all documents of an origin that listen to the same name

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::task::Waker;

use boa_engine::{Context, JsArgs, JsResult, JsValue};
use boa_runtime::store::JsValueStore;

use crate::dom::frames::Message;
use crate::dom::{NativeFnPtr, dom_ctx, dom_exception, to_rust_string};
use crate::state::DomCtx;

/// The functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[open, post, close];

struct Sent {
    port: u64,
    data: JsValueStore,
    origin: Arc<str>,
    is_error: bool,
}

/// What other documents and workers have sent to a document
#[derive(Default)]
pub(crate) struct ChannelInbox {
    /// The ports that these are for, and the origin of the sender
    messages: Mutex<Vec<Sent>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl ChannelInbox {
    pub fn new(waker: Arc<Mutex<Option<Waker>>>) -> Self {
        Self {
            waker,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.messages).is_empty()
    }

    pub fn take(&self) -> Vec<Message> {
        let messages = std::mem::take(&mut *lock(&self.messages));
        messages
            .into_iter()
            .map(|it| Message::to_port(it.port, it.data, &it.origin, it.is_error))
            .collect()
    }

    /// Send something to `port`, or tell it about an error.
    pub fn add(&self, port: u64, data: JsValueStore, origin: Arc<str>, is_error: bool) {
        lock(&self.messages).push(Sent {
            port,
            data,
            origin,
            is_error,
        });
        if let Some(waker) = lock(&self.waker).as_ref() {
            waker.wake_by_ref();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Listener {
    inbox: Weak<ChannelInbox>,
    port: u64,
}

/// Who listens, by the key of the storage and the name of the channel
#[derive(Default)]
pub(crate) struct Channels(Mutex<HashMap<(String, String), Vec<Listener>>>);

impl Channels {
    fn add(&self, key: (String, String), inbox: &Arc<ChannelInbox>, port: u64) {
        let inbox = Arc::downgrade(inbox);
        let mut channels = lock(&self.0);
        channels.retain(|_, listeners| {
            listeners.retain(|listener| listener.inbox.strong_count() > 0);
            !listeners.is_empty()
        });
        channels
            .entry(key)
            .or_default()
            .push(Listener { inbox, port });
    }

    fn remove(&self, key: &(String, String), inbox: &Arc<ChannelInbox>, port: u64) {
        if let Some(listeners) = lock(&self.0).get_mut(key) {
            let inbox = Arc::downgrade(inbox);
            listeners.retain(|it| it.port != port || !it.inbox.ptr_eq(&inbox));
        }
    }

    /// Send `data` to everyone but the port that it comes from.
    fn send(
        &self,
        key: &(String, String),
        inbox: &Arc<ChannelInbox>,
        port: u64,
        data: &JsValueStore,
        origin: &Arc<str>,
    ) {
        let sender = Arc::downgrade(inbox);
        let channels = lock(&self.0);
        for listener in channels.get(key).into_iter().flatten() {
            if listener.port == port && listener.inbox.ptr_eq(&sender) {
                continue;
            }
            let Some(inbox) = listener.inbox.upgrade() else {
                continue;
            };
            inbox.add(listener.port, data.clone(), Arc::clone(origin), false);
        }
    }
}

impl DomCtx {
    fn channel_key(&self, name: &JsValue, context: &mut Context) -> JsResult<(String, String)> {
        let Some(key) = self.storage_key() else {
            let message = "This document can't use channels";
            return Err(dom_exception(context, "SecurityError", message));
        };
        Ok((key, to_rust_string(name, context)?))
    }
}

/// `(name)`: the number of a port that gets the messages
fn open(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let key = ctx.channel_key(args.get_or_undefined(0), context)?;
    let page = ctx.page()?;
    let port = page.next_port.get();
    page.next_port.set(port + 1);
    let inbox = Arc::clone(&ctx.state.borrow().channel_inbox);
    page.local_storage
        .borrow()
        .channels()
        .add(key, &inbox, port);
    Ok(JsValue::from(port as f64))
}

/// `(name, port, data)`
fn post(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let key = ctx.channel_key(args.get_or_undefined(0), context)?;
    let port = args.get_or_undefined(1).to_number(context)? as u64;
    let data = JsValueStore::try_from_js(args.get_or_undefined(2), context, Vec::new())?;
    let inbox = Arc::clone(&ctx.state.borrow().channel_inbox);
    let origin = ctx.frame.origin.ascii_serialization().into();
    let page = ctx.page()?;
    let storage = page.local_storage.borrow();
    storage.channels().send(&key, &inbox, port, &data, &origin);
    Ok(JsValue::undefined())
}

/// `(name, port)`
fn close(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let key = ctx.channel_key(args.get_or_undefined(0), context)?;
    let port = args.get_or_undefined(1).to_number(context)? as u64;
    let inbox = Arc::clone(&ctx.state.borrow().channel_inbox);
    let page = ctx.page()?;
    page.local_storage
        .borrow()
        .channels()
        .remove(&key, &inbox, port);
    Ok(JsValue::undefined())
}
