//! The native resource bridge used by the JavaScript fetch implementation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use blitz_traits::net::{Bytes, NetHandler};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue};
use url::Url;

use super::{ScriptRuntime, events::report_js_error};
use crate::dom::dom_ctx;
use crate::fetch::{FetchError, document_may_read};

/// What a request over the network has resulted in
struct Completed {
    id: u64,
    url: String,
    result: Result<(u16, Bytes), String>,
}

/// What requests share with the threads that they complete on
#[derive(Default)]
struct Shared {
    completed: Mutex<Vec<Completed>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

/// The requests that `fetch()` has made over the network
#[derive(Default)]
pub(crate) struct NetworkRequests {
    next_id: u64,
    /// What to call once a request has completed
    callbacks: HashMap<u64, JsObject>,
    shared: Arc<Shared>,
}

impl NetworkRequests {
    /// `waker` wakes the event loop, so that it polls the document.
    pub fn new(waker: Arc<Mutex<Option<Waker>>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                waker,
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

struct FetchHandler {
    id: u64,
    shared: Arc<Shared>,
}

impl FetchHandler {
    fn complete(&self, url: String, result: Result<(u16, Bytes), String>) {
        let id = self.id;
        let completed = Completed { id, url, result };
        self.shared.completed.lock().unwrap().push(completed);
        if let Some(waker) = self.shared.waker.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }
}

impl NetHandler for FetchHandler {
    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        self.complete(resolved_url, Ok((200, bytes)));
    }

    fn error(self: Box<Self>, url: String, error: String) {
        self.complete(url, Err(error));
    }

    fn http_error(self: Box<Self>, url: String, status: u16, _error: String) {
        self.complete(url, Ok((status, Bytes::new())));
    }
}

/// `[status, url, body]`, as `bootstrap/fetch.js` expects it
fn response(status: u16, url: &str, body: &[u8], context: &mut Context) -> JsResult<JsValue> {
    let body = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, body), context)?;
    let parts = [status.into(), JsString::from(url).into(), body.into()];
    Ok(JsArray::from_iter(parts, context).into())
}

fn network_error(url: &str, error: &str) -> JsNativeError {
    JsNativeError::typ().with_message(format!("Failed to fetch {url}: {error}"))
}

/// `__blitz_fetch(url, callback)`: resolve `url` against the document base URL and
/// fetch it via the document's [`ScriptFetcher`](crate::fetch::ScriptFetcher) if the
/// document may read it ([`document_may_read`]). Returns `[status, url, body]`:
/// a missing resource yields a 404 (like an HTTP server would), any other
/// failure throws a `TypeError` (a network error, in `fetch()` terms).
///
/// What that doesn't support is requested over the network. This returns `undefined`, and
/// calls `callback` with the same array or with `undefined` and an error later.
pub(super) fn fetch(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let input = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_string(context)?
        .to_std_string_lossy();

    let (base_url, fetcher) = {
        let state = ctx.state.borrow();
        (state.base_url.clone(), state.fetcher.clone())
    };
    let url = match &base_url {
        Some(base) => base.join(&input),
        None => Url::parse(&input),
    }
    .map_err(|_| JsNativeError::typ().with_message(format!("Failed to parse URL from {input}")))?;
    let fetcher =
        fetcher.ok_or_else(|| JsNativeError::typ().with_message("fetch is unavailable"))?;

    let result = if document_may_read(base_url.as_ref(), &url) {
        fetcher.borrow().fetch_bytes(&url)
    } else {
        Err(FetchError::Forbidden(url.clone()))
    };
    match result {
        Ok(body) => response(200, url.as_str(), &body, context),
        Err(FetchError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            response(404, url.as_str(), &[], context)
        }
        Err(FetchError::UnsupportedScheme(_))
            if matches!(url.scheme(), "http" | "https")
                && !ctx.doc.borrow().net_provider.is_noop() =>
        {
            let callback = args.get(1).and_then(JsValue::as_object);
            let callback = callback.ok_or_else(JsNativeError::typ)?;
            let handler = {
                let mut state = ctx.state.borrow_mut();
                let requests = &mut state.network_requests;
                let id = requests.next_id;
                requests.next_id += 1;
                requests.callbacks.insert(id, callback);
                let shared = Arc::clone(&requests.shared);
                FetchHandler { id, shared }
            };
            let doc = ctx.doc.borrow();
            let request = doc.build_request(url);
            doc.net_provider.fetch(doc.id(), request, Box::new(handler));
            Ok(JsValue::undefined())
        }
        Err(error) => Err(network_error(url.as_str(), &error.to_string()).into()),
    }
}

impl ScriptRuntime {
    /// Tell scripts about requests that have completed. Returns `true` if any JavaScript was run.
    pub fn deliver_responses(&mut self) -> bool {
        let shared = Arc::clone(&self.ctx.state.borrow().network_requests.shared);
        let completed = std::mem::take(&mut *shared.completed.lock().unwrap());
        if completed.is_empty() {
            return false;
        }
        let base_url = self.ctx.state.borrow().base_url.clone();
        for Completed { id, url, result } in completed {
            let mut state = self.ctx.state.borrow_mut();
            let callback = state.network_requests.callbacks.remove(&id);
            drop(state);
            let Some(callback) = callback else { continue };

            // A redirect may have led to another origin.
            let may_read =
                Url::parse(&url).is_ok_and(|url| document_may_read(base_url.as_ref(), &url));
            let context = &mut self.context;
            let args = match result {
                Ok((status, body)) if may_read => {
                    response(status, &url, &body, context).map(|response| vec![response])
                }
                Ok(_) => Err(network_error(&url, "it is on another origin").into()),
                Err(error) => Err(network_error(&url, &error).into()),
            };
            let args = args.or_else(|error| {
                let error = error.into_opaque(context)?;
                Ok::<_, boa_engine::JsError>(vec![JsValue::undefined(), error])
            });
            let result = args.and_then(|args| callback.call(&JsValue::undefined(), &args, context));
            if let Err(error) = result {
                report_js_error(&self.ctx, &mut self.context, "fetch callback", &error);
            }
        }
        self.run_jobs("fetch microtasks");
        true
    }
}
