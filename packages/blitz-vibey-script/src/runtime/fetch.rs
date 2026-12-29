//! The native resource bridge used by the JavaScript fetch implementation.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::task::Waker;
use std::time::Duration;

use blitz_dom::csp::Purpose;
use blitz_traits::net::http::{HeaderName, HeaderValue, header};
use blitz_traits::net::{
    AbortSignal, Body, CredentialsMode, HeaderMap, Method, RedirectMode, RequestMode, ResponseKind,
    ScriptRequest, ScriptResponse, SocketEvent,
};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue};
use url::Url;

use super::bodies::{self, IncomingBody};
use super::{ScriptRuntime, events::report_js_error};
use crate::dom::dom_ctx;
use crate::fetch::{FetchError, document_may_load};

/// How long a synchronous request may block the page
const MAX_BLOCKING_TIME: Duration = Duration::from_secs(60);

/// What has arrived over the network for a request or a connection
pub(super) enum Arrival {
    Response(Result<ScriptResponse, String>),
    /// A script that waits for a body can read it now.
    Body,
    Socket(SocketEvent),
}

/// What has arrived, and what for
struct Arrived {
    id: u64,
    arrival: Arrival,
}

/// What requests share with the threads that they complete on
#[derive(Default)]
pub(super) struct Shared {
    completed: Mutex<Vec<Arrived>>,
    /// Notified when something is added to [`Self::completed`]
    has_completed: Condvar,
    waker: Arc<Mutex<Option<Waker>>>,
}

/// The requests that `fetch()` has made over the network
#[derive(Default)]
pub(crate) struct NetworkRequests {
    next_id: u64,
    /// What to call once a request has completed
    callbacks: HashMap<u64, JsObject>,
    /// What to call once a body can be read
    readers: HashMap<u64, JsObject>,
    /// The bodies of the responses that haven't arrived yet
    bodies: HashMap<u64, JsValue>,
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

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    pub(super) fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Call `reader` once the body `id` can be read.
    pub(super) fn wait(&mut self, id: u64, reader: JsObject) {
        self.readers.insert(id, reader);
    }
}

impl Shared {
    pub(super) fn add(&self, id: u64, arrival: Arrival) {
        let arrived = Arrived { id, arrival };
        self.completed.lock().unwrap().push(arrived);
        self.has_completed.notify_all();
        if let Some(waker) = self.waker.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }

    /// Block until the request `id` has completed.
    fn wait_for(&self, id: u64) -> Result<ScriptResponse, String> {
        let completed = self.completed.lock().unwrap();
        let is_pending = |completed: &mut Vec<Arrived>| completed.iter().all(|c| c.id != id);
        let (mut completed, _) = self
            .has_completed
            .wait_timeout_while(completed, MAX_BLOCKING_TIME, is_pending)
            .unwrap();
        let index = completed.iter().position(|completed| completed.id == id);
        match index.map(|index| completed.remove(index).arrival) {
            Some(Arrival::Response(result)) => result,
            _ => Err("it took too long".to_string()),
        }
    }
}

/// `[status, url, body, type, redirected, [name, value, …], statusText]`, as `bootstrap/fetch.js` expects it
/// `body` is what the body will arrive in, if that isn't here yet.
fn to_js(
    response: &ScriptResponse,
    body: Option<JsValue>,
    context: &mut Context,
) -> JsResult<JsValue> {
    let kind = match response.kind {
        ResponseKind::Basic => "basic",
        ResponseKind::Cors => "cors",
        ResponseKind::Opaque => "opaque",
        ResponseKind::OpaqueRedirect => "opaqueredirect",
    };
    let headers: Vec<JsValue> = response
        .headers
        .iter()
        .flat_map(|(name, value)| [name.as_str().into(), value.as_bytes().escape_latin1()])
        .map(|text: std::borrow::Cow<'_, str>| JsString::from(&*text).into())
        .collect();
    let body = match body {
        Some(body) => body,
        None => {
            let body = AlignedVec::from_slice(0, &response.body);
            JsArrayBuffer::from_byte_block(body, context)?.into()
        }
    };
    let parts = [
        response.status.into(),
        JsString::from(response.url.as_str()).into(),
        body,
        JsString::from(kind).into(),
        response.redirected.into(),
        JsArray::from_iter(headers, context).into(),
        JsString::from(response.status_text.as_str()).into(),
    ];
    Ok(JsArray::from_iter(parts, context).into())
}

trait Latin1 {
    fn escape_latin1(&self) -> std::borrow::Cow<'_, str>;
}

impl Latin1 for [u8] {
    /// Each byte as the character with this code, which is how scripts see headers
    fn escape_latin1(&self) -> std::borrow::Cow<'_, str> {
        match std::str::from_utf8(self) {
            Ok(text) if text.is_ascii() => text.into(),
            _ => self.iter().map(|byte| char::from(*byte)).collect(),
        }
    }
}

/// The type that a `data:` URL gives
fn content_type(url: &Url) -> Option<HeaderValue> {
    let data = url.as_str().strip_prefix("data:")?;
    let (ty, _) = data.split_once(',')?;
    let ty = ty.strip_suffix(";base64").unwrap_or(ty);
    let ty = if ty.is_empty() || ty.starts_with(';') {
        format!(
            "text/plain{}",
            if ty.is_empty() {
                ";charset=US-ASCII"
            } else {
                ty
            }
        )
    } else {
        ty.to_string()
    };
    HeaderValue::from_str(&ty).ok()
}

/// A response for something that wasn't requested over the network
fn local_response(status: u16, url: &Url, body: Vec<u8>) -> ScriptResponse {
    ScriptResponse {
        kind: ResponseKind::Basic,
        url: url.to_string(),
        redirected: false,
        status,
        status_text: match status {
            404 => "Not Found".to_string(),
            _ => "OK".to_string(),
        },
        headers: content_type(url)
            .map(|value| (header::CONTENT_TYPE, value))
            .into_iter()
            .collect(),
        body: body.into(),
    }
}

fn network_error(url: &str, error: &str) -> JsNativeError {
    JsNativeError::typ().with_message(format!("Failed to fetch {url}: {error}"))
}

/// Whether only the browser itself may set a header
/// <https://fetch.spec.whatwg.org/#forbidden-request-header>
fn is_forbidden_header(name: &HeaderName, value: &[u8]) -> bool {
    let name = name.as_str();
    if matches!(
        name,
        "x-http-method" | "x-http-method-override" | "x-method-override"
    ) {
        return value
            .split(|byte| *byte == b',')
            .any(|method| is_forbidden_method(method.trim_ascii()));
    }
    name.starts_with("proxy-")
        || name.starts_with("sec-")
        || matches!(
            name,
            "accept-charset"
                | "accept-encoding"
                | "access-control-request-headers"
                | "access-control-request-method"
                | "access-control-request-private-network"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
        )
}

fn is_forbidden_method(method: &[u8]) -> bool {
    [&b"CONNECT"[..], b"TRACE", b"TRACK"]
        .iter()
        .any(|forbidden| method.eq_ignore_ascii_case(forbidden))
}

fn header_map(headers: &JsValue, mode: RequestMode, context: &mut Context) -> JsResult<HeaderMap> {
    let headers = JsArray::from_object(headers.to_object(context)?)?;
    let mut map = HeaderMap::new();
    for index in 0..headers.length(context)? / 2 {
        let name = headers.get(index * 2, context)?.to_string(context)?;
        let value = headers.get(index * 2 + 1, context)?.to_string(context)?;
        // The characters of a value are its bytes.
        let bytes: Option<Vec<u8>> = value.iter().map(|unit| u8::try_from(unit).ok()).collect();
        let name = HeaderName::from_bytes(name.to_std_string_lossy().as_bytes()).ok();
        let value = bytes.and_then(|bytes| HeaderValue::from_bytes(&bytes).ok());
        let (Some(name), Some(value)) = (name, value) else {
            return Err(JsNativeError::typ().with_message("invalid header").into());
        };
        let is_simple = [
            header::ACCEPT,
            header::ACCEPT_LANGUAGE,
            header::CONTENT_LANGUAGE,
            header::CONTENT_TYPE,
        ]
        .contains(&name);
        if !is_forbidden_header(&name, value.as_bytes())
            && (is_simple || mode != RequestMode::NoCors)
        {
            map.append(name, value);
        }
    }
    map.entry(header::ACCEPT)
        .or_insert(HeaderValue::from_static("*/*"));
    Ok(map)
}

/// `__blitz_decode(buffer, label)`: the text that `buffer` has in the encoding `label`, or in UTF-8
/// if there is no such encoding. A byte order mark has priority.
pub(super) fn decode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let buffer = JsArrayBuffer::from_object(args.get_or_undefined(0).to_object(context)?)?;
    let label = args.get_or_undefined(1).to_string(context)?;
    let encoding = encoding_rs::Encoding::for_label(label.to_std_string_lossy().as_bytes());
    let bytes = buffer.to_vec().unwrap_or_default();
    let (text, ..) = encoding.unwrap_or(encoding_rs::UTF_8).decode(&bytes);
    Ok(JsString::from(&*text).into())
}

/// `__blitz_fetch(url, method, headers, body, options, callback)`:
/// resolve `url` against the document base URL and get it from the document's
/// [`ScriptFetcher`](crate::fetch::ScriptFetcher), or else request it over the network.
///
/// This returns a response (see [`to_js`]), or `undefined` if `callback` will be called later
/// with a response, or with `undefined` and an error. Errors are network errors in `fetch()`
/// terms, but a missing file yields a 404 like it would from an HTTP server.
///
/// Without a `callback`, this blocks until there is a response. `options` are the mode, the
/// credentials mode, the redirect mode, the cache mode, and whether to always ask other origins
/// first.
pub(super) fn fetch(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut text = |value: &JsValue| -> JsResult<String> {
        Ok(value.to_string(context)?.to_std_string_lossy())
    };
    let input = text(args.get_or_undefined(0))?;
    let method = text(args.get_or_undefined(1))?;
    let options = args.get_or_undefined(4).to_object(context)?;
    let mut option = |index: u32| -> JsResult<String> {
        let value = options.get(index, context)?;
        Ok(value.to_string(context)?.to_std_string_lossy())
    };
    let mode = match option(0)?.as_str() {
        "no-cors" => RequestMode::NoCors,
        "same-origin" => RequestMode::SameOrigin,
        _ => RequestMode::Cors,
    };
    let credentials = match option(1)?.as_str() {
        "omit" => CredentialsMode::Omit,
        "include" => CredentialsMode::Include,
        _ => CredentialsMode::SameOrigin,
    };
    let redirect = match option(2)?.as_str() {
        "error" => RedirectMode::Error,
        "manual" => RedirectMode::Manual,
        _ => RedirectMode::Follow,
    };
    let may_use_cache = !matches!(option(3)?.as_str(), "no-store" | "reload" | "no-cache");

    let needs_preflight = options.get(4, context)?.to_boolean();
    let is_streamed = options.get(5, context)?.to_boolean();

    let fetcher = ctx.state.borrow().fetcher.clone();
    let url = match ctx.base_url() {
        Some(base) => base.join(&input),
        None => Url::parse(&input),
    }
    .map_err(|_| JsNativeError::typ().with_message(format!("Failed to parse URL from {input}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(JsNativeError::typ()
            .with_message("the URL has credentials")
            .into());
    }

    if url.scheme() == "blob" {
        let blob = crate::blob::get(&url, Some(&ctx.frame.origin))
            .filter(|_| method == "GET")
            .ok_or_else(|| network_error(url.as_str(), "there is no such blob"))?;
        let mut response = local_response(200, &url, blob.bytes.to_vec());
        if let Ok(value) = HeaderValue::from_str(&blob.content_type) {
            response.headers.insert(header::CONTENT_TYPE, value);
        }
        return to_js(&response, None, context);
    }

    let is_http = matches!(url.scheme(), "http" | "https");
    let may_use_fetcher = if is_http {
        matches!(method.as_str(), "GET" | "HEAD") && ctx.frame.origin == url.origin()
    } else {
        ctx.frame.may_read_files && document_may_load(ctx.frame.base_url.as_ref(), &url)
    };
    let result = match fetcher {
        Some(fetcher) if may_use_fetcher => fetcher.borrow().fetch_bytes(&url),
        _ if is_http => Err(FetchError::UnsupportedScheme(url.scheme().to_string())),
        _ => Err(FetchError::Forbidden(url.clone())),
    };
    match result {
        Ok(body) => return to_js(&local_response(200, &url, body), None, context),
        Err(FetchError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return to_js(&local_response(404, &url, Vec::new()), None, context);
        }
        Err(FetchError::UnsupportedScheme(_))
            if is_http && !ctx.doc.borrow().net_provider.is_noop() => {}
        Err(error) => return Err(network_error(url.as_str(), &error.to_string()).into()),
    }

    let method = Method::from_bytes(method.as_bytes())
        .ok()
        .filter(|method| !is_forbidden_method(method.as_str().as_bytes()))
        .ok_or_else(|| JsNativeError::typ().with_message("the method isn't allowed"))?;
    let headers = header_map(args.get_or_undefined(2), mode, context)?;
    let body = match args.get_or_undefined(3).as_object() {
        Some(body) => {
            let bytes = JsArrayBuffer::from_object(body)?.to_vec();
            Body::Bytes(bytes.unwrap_or_default().into())
        }
        None => Body::Empty,
    };
    let callback = args.get_or_undefined(5).as_object();
    let (id, shared) = {
        let mut state = ctx.state.borrow_mut();
        let requests = &mut state.network_requests;
        let id = requests.next_id();
        if let Some(callback) = &callback {
            requests.callbacks.insert(id, callback.clone());
        }
        (id, Arc::clone(&requests.shared))
    };
    let doc = ctx.doc.borrow();
    let mut request = doc.build_request(url);
    request.method = method;
    request.headers = headers;
    request.body = body;
    let incoming = is_streamed.then(|| IncomingBody::new(id, &shared));
    let purpose = Purpose::new("connect-src");
    if !doc.policies().allows_request(&mut request, &purpose) {
        let error = network_error(&input, "the page doesn't allow this");
        ctx.state
            .borrow_mut()
            .network_requests
            .callbacks
            .remove(&id);
        return Err(error.into());
    }
    let signal = AbortSignal::default();
    request.signal = Some(signal.clone());
    let request = ScriptRequest {
        request,
        origin: ctx.frame.origin.clone(),
        mode,
        credentials,
        redirect,
        may_use_cache,
        needs_preflight,
        body_sink: incoming.as_ref().map(IncomingBody::sink),
    };
    if let Some(body) = incoming {
        let body = bodies::to_js(body, signal);
        ctx.state
            .borrow_mut()
            .network_requests
            .bodies
            .insert(id, body);
    }
    let handle = Arc::clone(&shared);
    let complete = Box::new(move |result| handle.add(id, Arrival::Response(result)));
    doc.net_provider
        .fetch_for_script(doc.id(), request, complete);
    drop(doc);
    if callback.is_none() {
        let response = shared.wait_for(id);
        let response = response.map_err(|error| network_error(&input, &error))?;
        return to_js(&response, None, context);
    }
    Ok(JsValue::undefined())
}

impl ScriptRuntime {
    /// Tell scripts about requests that have completed. Returns `true` if any JavaScript was run.
    pub fn deliver_responses(&mut self) -> bool {
        let shared = Arc::clone(&self.ctx.state.borrow().network_requests.shared);
        let completed = std::mem::take(&mut *shared.completed.lock().unwrap());
        if completed.is_empty() {
            return false;
        }
        for Arrived { id, arrival } in completed {
            let (result, callback, body) = match arrival {
                Arrival::Response(result) => {
                    let requests = &mut self.ctx.state.borrow_mut().network_requests;
                    let body = requests.bodies.remove(&id);
                    (result, requests.callbacks.remove(&id), body)
                }
                Arrival::Body => {
                    let mut state = self.ctx.state.borrow_mut();
                    let reader = state.network_requests.readers.remove(&id);
                    drop(state);
                    self.read_body(reader);
                    continue;
                }
                Arrival::Socket(event) => {
                    self.report_socket_event(id, event);
                    self.run_jobs("WebSocket");
                    continue;
                }
            };
            let Some(callback) = callback else { continue };

            let context = &mut self.context;
            let args = match result {
                Ok(response) => {
                    // Not every provider gives bodies in parts.
                    let body = body.filter(|_| response.body.is_empty());
                    to_js(&response, body, context).map(|response| vec![response])
                }
                Err(error) => Err(JsNativeError::typ()
                    .with_message(format!("Failed to fetch: {error}"))
                    .into()),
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
    /// Tell a script that it can read a body.
    fn read_body(&mut self, reader: Option<JsObject>) {
        let Some(reader) = reader else { return };
        if let Err(error) = reader.call(&JsValue::undefined(), &[], &mut self.context) {
            report_js_error(&self.ctx, &mut self.context, "body", &error);
        }
        self.run_jobs("body");
    }
}
