//! Responses whose bodies arrive in parts

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use blitz_traits::net::{AbortController, AbortSignal, BodyPart, BodySink, Bytes};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer};
use boa_engine::{Context, Finalize, JsArgs, JsData, JsNativeError, JsResult, JsValue, Trace};

use super::fetch::{Arrival, Shared};
use crate::dom::dom_ctx;

/// The part of a body that has arrived but that no script has read yet
#[derive(Default)]
struct Pending {
    parts: Vec<Bytes>,
    /// Set once nothing else will arrive
    end: Option<Result<(), String>>,
    /// Whether a script waits for the whole body, if one waits
    waits_for_all: Option<bool>,
    is_canceled: bool,
}

pub(super) struct IncomingBody {
    id: u64,
    pending: Mutex<Pending>,
    shared: Arc<Shared>,
}

impl IncomingBody {
    pub fn new(id: u64, shared: &Arc<Shared>) -> Arc<Self> {
        Arc::new(Self {
            id,
            pending: Mutex::default(),
            shared: Arc::clone(shared),
        })
    }

    fn pending(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the network gives the parts to
    pub fn sink(self: &Arc<Self>) -> BodySink {
        let sender = Sender(Arc::clone(self));
        BodySink(Arc::new(move |part| sender.0.receive(part)))
    }

    fn receive(&self, part: BodyPart) -> bool {
        let mut pending = self.pending();
        if pending.is_canceled {
            return false;
        }
        match part {
            BodyPart::Data(bytes) => pending.parts.push(bytes),
            BodyPart::End => pending.end = Some(Ok(())),
            BodyPart::Error(error) => pending.end = Some(Err(error)),
        }
        let is_ready = match pending.waits_for_all {
            Some(true) => pending.end.is_some(),
            Some(false) => true,
            None => false,
        };
        if is_ready {
            pending.waits_for_all = None;
            drop(pending);
            self.shared.add(self.id, Arrival::Body);
        }
        true
    }
}

/// Makes sure that the body ends.
struct Sender(Arc<IncomingBody>);

impl Drop for Sender {
    fn drop(&mut self) {
        if self.0.pending().end.is_none() {
            self.0.receive(BodyPart::End);
        }
    }
}

/// What a script has of a body. The rest isn't loaded once this is gone.
#[derive(Trace, Finalize, JsData)]
struct BodyRef {
    #[unsafe_ignore_trace]
    inner: BodyOwner,
}

struct BodyOwner {
    body: Arc<IncomingBody>,
    signal: AbortSignal,
}

impl BodyOwner {
    fn cancel(&self) {
        let signal = self.signal.clone();
        AbortController { signal }.abort();
        let mut pending = self.body.pending();
        pending.is_canceled = true;
        pending.parts = Vec::new();
    }
}

impl Drop for BodyOwner {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) fn to_js(body: Arc<IncomingBody>, signal: AbortSignal) -> JsValue {
    let inner = BodyOwner { body, signal };
    JsObject::from_proto_and_data(None, BodyRef { inner }).into()
}

fn with_body<T>(args: &[JsValue], with: impl FnOnce(&BodyOwner) -> T) -> JsResult<T> {
    let object = args.get_or_undefined(0).as_object();
    let body = object.as_ref().and_then(|it| it.downcast_ref::<BodyRef>());
    let body = body.ok_or_else(|| JsNativeError::typ().with_message("this isn't a body"))?;
    Ok(with(&body.inner))
}

/// `__blitz_read_body(body, all, callback)`: a buffer with what has arrived, or `null` at the end.
/// If there is nothing yet, or if `all` is wanted and something is missing, this returns
/// `undefined`, and calls `callback` when it is worth trying again.
pub(super) fn read(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let all = args.get_or_undefined(1).to_boolean();
    let (id, parts) = with_body(args, |BodyOwner { body, .. }| {
        let mut pending = body.pending();
        if let Some(Err(error)) = &pending.end {
            return (body.id, Err(error.clone()));
        }
        let is_ready = pending.end.is_some() || (!all && !pending.parts.is_empty());
        if !is_ready {
            pending.waits_for_all = Some(all);
            return (body.id, Ok(None));
        }
        (body.id, Ok(Some(std::mem::take(&mut pending.parts))))
    })?;
    let parts = parts.map_err(|error| {
        JsNativeError::typ().with_message(format!("The response is incomplete: {error}"))
    })?;
    let Some(parts) = parts else {
        if let Some(callback) = args.get_or_undefined(2).as_object() {
            let ctx = dom_ctx(context)?;
            let mut state = ctx.state.borrow_mut();
            state.network_requests.wait(id, callback);
        }
        return Ok(JsValue::undefined());
    };
    if parts.is_empty() {
        return Ok(JsValue::null());
    }
    let mut bytes = AlignedVec::with_capacity(0, parts.iter().map(Bytes::len).sum());
    for part in &parts {
        bytes.extend_from_slice(part);
    }
    Ok(JsArrayBuffer::from_byte_block(bytes, context)?.into())
}

/// `__blitz_cancel_body(body)`: nobody will read the rest.
pub(super) fn cancel(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    with_body(args, BodyOwner::cancel)?;
    Ok(JsValue::undefined())
}
