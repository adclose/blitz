//! What `bootstrap/sockets.js` is built on

use std::collections::HashMap;
use std::sync::Arc;

use blitz_dom::csp::Purpose;
use blitz_traits::net::{SocketCommand, SocketEvent, SocketRequest, SocketSender};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, js_string};
use url::Url;

use super::ScriptRuntime;
use super::events::report_js_error;
use super::fetch::Arrival;
use crate::dom::{NativeFnPtr, dom_ctx, to_rust_string};

/// The functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[open, send, close];

/// More than this many connections of a document can't be open at the same time.
const MAX_SOCKETS: usize = 255;

struct Socket {
    sender: SocketSender,
    callback: JsObject,
}

/// The WebSocket connections of a document, which are closed when this is dropped
#[derive(Default)]
pub(crate) struct Sockets(HashMap<u64, Socket>);

/// `(url, protocols, callback)`: a number for the connection. `callback(name, ...details)` is
/// called for each [`SocketEvent`].
fn open(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = to_rust_string(args.get_or_undefined(0), context)?;
    let url = Url::parse(&url)
        .map_err(|_| JsNativeError::syntax().with_message("The URL of the socket is invalid"))?;
    let list = JsArray::from_object(args.get_or_undefined(1).to_object(context)?)?;
    let mut protocols = Vec::new();
    for index in 0..list.length(context)? {
        let protocol = list.get(index, context)?;
        protocols.push(to_rust_string(&protocol, context)?);
    }
    let callback = args.get_or_undefined(2).to_object(context)?;

    let (id, shared) = {
        let requests = &mut ctx.state.borrow_mut().network_requests;
        (requests.next_id(), Arc::clone(requests.shared()))
    };
    let mut request = ctx.doc.borrow().build_request(url);
    let policies = Arc::clone(ctx.doc.borrow().policies());
    let is_allowed = policies.allows_request(&mut request, &Purpose::new("connect-src"));
    let is_allowed = is_allowed && ctx.state.borrow().sockets.0.len() < MAX_SOCKETS;
    let sender = is_allowed.then(|| {
        let doc = ctx.doc.borrow();
        let request = SocketRequest {
            request,
            origin: ctx.frame.origin.clone(),
            protocols,
        };
        let shared = Arc::clone(&shared);
        let report = Box::new(move |event| shared.add(id, Arrival::Socket(event)));
        doc.net_provider.open_socket(doc.id(), request, report)
    });
    let sender = sender.flatten().unwrap_or_else(|| {
        let reason = "WebSocket connections aren't possible here".to_string();
        shared.add(id, Arrival::Socket(SocketEvent::Failed(reason)));
        let closed = SocketEvent::Closed {
            code: 1006,
            reason: String::new(),
            was_clean: false,
        };
        shared.add(id, Arrival::Socket(closed));
        Box::new(|_| {})
    });
    let socket = Socket { sender, callback };
    ctx.state.borrow_mut().sockets.0.insert(id, socket);
    Ok(JsValue::from(id as f64))
}

fn command(args: &[JsValue], command: SocketCommand, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = args.get_or_undefined(0).to_number(context)? as u64;
    if let Some(socket) = ctx.state.borrow().sockets.0.get(&id) {
        (socket.sender)(command);
    }
    Ok(JsValue::undefined())
}

/// `(socket, data)`: `data` is a string or a buffer. Returns how many bytes it has.
fn send(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = args.get_or_undefined(1);
    let (message, len) = match data.as_object() {
        Some(buffer) => {
            let bytes = JsArrayBuffer::from_object(buffer)?.to_vec();
            let bytes = bytes.unwrap_or_default();
            let len = bytes.len();
            (SocketCommand::Binary(bytes.into()), len)
        }
        None => {
            let text = to_rust_string(data, context)?;
            let len = text.len();
            (SocketCommand::Text(text), len)
        }
    };
    command(args, message, context)?;
    Ok(JsValue::from(len as f64))
}

/// `(socket, code, reason)`: `code` can be `undefined`.
fn close(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let code = args.get_or_undefined(1);
    let frame = match code.is_undefined() {
        true => None,
        false => Some((
            code.to_uint16(context)?,
            to_rust_string(args.get_or_undefined(2), context)?,
        )),
    };
    command(args, SocketCommand::Close(frame), context)
}

impl ScriptRuntime {
    /// Tell the script that has opened the connection `id` about `event`.
    pub(super) fn report_socket_event(&mut self, id: u64, event: SocketEvent) {
        let callback = {
            let sockets = &mut self.ctx.state.borrow_mut().sockets.0;
            match &event {
                SocketEvent::Closed { .. } => sockets.remove(&id).map(|socket| socket.callback),
                _ => sockets.get(&id).map(|socket| socket.callback.clone()),
            }
        };
        let Some(callback) = callback else { return };
        let context = &mut self.context;
        let text = |text: &str| JsValue::from(JsString::from(text));
        let args = match event {
            SocketEvent::Opened { protocol } => vec![js_string!("open").into(), text(&protocol)],
            SocketEvent::Text(message) => vec![js_string!("message").into(), text(&message)],
            SocketEvent::Binary(bytes) => {
                let bytes = AlignedVec::from_slice(0, &bytes);
                match JsArrayBuffer::from_byte_block(bytes, context) {
                    Ok(buffer) => vec![js_string!("message").into(), buffer.into()],
                    Err(_) => return,
                }
            }
            SocketEvent::Sent(len) => {
                vec![js_string!("sent").into(), JsValue::from(len as f64)]
            }
            SocketEvent::Failed(error) => vec![js_string!("error").into(), text(&error)],
            SocketEvent::Closed {
                code,
                reason,
                was_clean,
            } => vec![
                js_string!("close").into(),
                code.into(),
                text(&reason),
                was_clean.into(),
            ],
        };
        if let Err(error) = callback.call(&JsValue::undefined(), &args, context) {
            report_js_error(&self.ctx, &mut self.context, "WebSocket", &error);
        }
    }
}
