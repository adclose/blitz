//! Abstractions of networking so that custom networking implementations can be provided

pub use bytes::Bytes;
pub use http::{self, HeaderMap, Method};
use serde::{
    Serialize,
    ser::{SerializeSeq, SerializeTuple},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{ops::Deref, path::PathBuf};
pub use url::{Origin, Url};

/// A type that fetches resources for a Document.
///
/// This may be over the network via http(s), via the filesystem, or some other method.
pub trait NetProvider: Send + Sync + 'static {
    fn fetch(&self, doc_id: usize, request: Request, handler: Box<dyn NetHandler>);

    /// Make a request on behalf of a script, following the protocol for
    /// [CORS](https://fetch.spec.whatwg.org/#http-cors-protocol). The provider has to make sure
    /// that `callback` only gets what a script of `request.origin` may see.
    ///
    /// Not supported by default.
    fn fetch_for_script(&self, _doc_id: usize, _request: ScriptRequest, callback: ScriptCallback) {
        callback(Err("requests of scripts are not supported".to_string()));
    }

    /// Open a WebSocket connection for a script. `report` is told what happens, on any thread.
    /// The connection is closed when the sender that this returns is dropped.
    ///
    /// Not supported by default.
    fn open_socket(
        &self,
        _doc_id: usize,
        _request: SocketRequest,
        _report: SocketCallback,
    ) -> Option<SocketSender> {
        None
    }

    /// Whether this provider is a no-op (e.g. `DummyNetProvider`) that will never
    /// deliver resources. When true, callers must NOT register resources as
    /// "pending critical" — doing so blocks painting forever, since the
    /// completion callback never fires. Used by integrations that feed a
    /// pre-rendered DOM and perform no sub-fetches (e.g. aginxbrowser).
    fn is_noop(&self) -> bool {
        false
    }
}

/// A type that parses raw bytes from a network request into a Data and then calls
/// the NetCallack with the result.
pub trait NetHandler: Send + Sync + 'static {
    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes);

    /// Providers that know the headers of the response call this first.
    fn headers(&mut self, _headers: &HeaderMap) {}

    /// Like [`bytes`](Self::bytes), with the `Content-Type` of the response, which can have the
    /// encoding of text. Providers call this instead if they know it.
    fn response(
        self: Box<Self>,
        resolved_url: String,
        _content_type: Option<String>,
        bytes: Bytes,
    ) {
        self.bytes(resolved_url, bytes);
    }

    /// Called when fetching fails, including HTTP error statuses and cancellation.
    fn error(self: Box<Self>, _url: String, _error: String) {}
}

/// A callback which gets called every time a network request completes
// Q: Should we use std::task::Waker for this?
pub trait NetWaker: Send + Sync + 'static {
    fn wake(&self, client_id: usize);
}

impl<F: Fn(usize) + Send + Sync + 'static> NetWaker for F {
    fn wake(&self, doc_id: usize) {
        self(doc_id)
    }
}

#[non_exhaustive]
#[derive(Debug, Clone)]
/// A request type loosely representing <https://fetch.spec.whatwg.org/#requests>
pub struct Request {
    pub url: Url,
    pub method: Method,
    pub content_type: Option<String>,
    pub headers: HeaderMap,
    pub body: Body,
    pub signal: Option<AbortSignal>,
    /// Where the request comes from, which decides about the cookies that it is sent with
    pub source: RequestSource,
    /// Decides about redirects
    pub policy: Option<RequestPolicy>,
}

/// Where a request may be redirected to. The URL that it has been made to is fine already.
#[derive(Clone)]
pub struct RequestPolicy(pub Arc<dyn Fn(&Url) -> bool + Send + Sync>);

impl RequestPolicy {
    pub fn allows(&self, url: &Url) -> bool {
        (self.0)(url)
    }
}

impl std::fmt::Debug for RequestPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RequestPolicy")
    }
}

/// Who has caused a request. Providers need this for
/// [`SameSite`](https://httpwg.org/http-extensions/draft-ietf-httpbis-rfc6265bis.html#name-same-site-and-cross-site-re)
/// cookies.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum RequestSource {
    /// The user, for example with an address bar, or the application itself
    #[default]
    User,
    /// A document needs something, or a frame in it. This has the origins of the document and of
    /// all that it is embedded in.
    Document(Arc<[Origin]>),
    /// A document of this origin opens a page, which replaces it or gets a window of its own.
    Navigation(Origin),
}

impl Request {
    /// A get request to the specified Url and an empty body
    pub fn get(url: Url) -> Self {
        Self {
            url,
            method: Method::GET,
            content_type: None,
            headers: HeaderMap::new(),
            body: Body::Empty,
            signal: None,
            source: RequestSource::User,
            policy: None,
        }
    }

    pub fn with_source(mut self, source: RequestSource) -> Self {
        self.source = source;
        self
    }

    pub fn signal(mut self, signal: AbortSignal) -> Self {
        self.signal = Some(signal);
        self
    }
}

/// What gets the result of [`NetProvider::fetch_for_script`]
pub type ScriptCallback = Box<dyn FnOnce(Result<ScriptResponse, String>) + Send + Sync + 'static>;

/// A request that a script makes, for example with `fetch()`
#[derive(Debug, Clone)]
pub struct ScriptRequest {
    pub request: Request,
    /// The origin of the document that the script belongs to
    pub origin: Origin,
    pub mode: RequestMode,
    pub credentials: CredentialsMode,
    pub redirect: RedirectMode,
    /// Whether the response may come from a cache
    pub may_use_cache: bool,
    /// Whether another origin has to be asked first even if any page could make the request with
    /// a form
    pub needs_preflight: bool,
    /// Gets the body in parts, after the callback has been given a response without one. Without
    /// this the callback waits for the body.
    pub body_sink: Option<BodySink>,
}

/// What receives a body in parts, on any thread
#[derive(Clone)]
pub struct BodySink(pub Arc<dyn Fn(BodyPart) -> bool + Send + Sync>);

impl BodySink {
    /// Returns whether the rest is wanted.
    pub fn send(&self, part: BodyPart) -> bool {
        (self.0)(part)
    }
}

impl std::fmt::Debug for BodySink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BodySink")
    }
}

#[derive(Debug, Clone)]
pub enum BodyPart {
    Data(Bytes),
    /// The body is complete.
    End,
    /// The rest can't be loaded.
    Error(String),
}

/// A WebSocket connection that a script wants to open
#[derive(Debug, Clone)]
pub struct SocketRequest {
    /// The URL can have the scheme `ws` or `wss`.
    pub request: Request,
    /// The origin of the document that the script belongs to
    pub origin: Origin,
    /// The protocols that the server can choose from
    pub protocols: Vec<String>,
}

pub type SocketCallback = Box<dyn Fn(SocketEvent) + Send + Sync + 'static>;
pub type SocketSender = Box<dyn Fn(SocketCommand) + Send + Sync + 'static>;

/// What happens to a WebSocket connection
#[derive(Debug, Clone)]
pub enum SocketEvent {
    /// This has the protocol that the server has chosen, which can be empty.
    Opened {
        protocol: String,
    },
    Text(String),
    Binary(Bytes),
    /// A message of this many bytes has been sent.
    Sent(usize),
    /// Something went wrong. [`Closed`](Self::Closed) follows.
    Failed(String),
    /// This is the last event.
    Closed {
        code: u16,
        reason: String,
        was_clean: bool,
    },
}

/// What a script does with a WebSocket connection
#[derive(Debug, Clone)]
pub enum SocketCommand {
    Text(String),
    Binary(Bytes),
    /// With the code and the reason to give, if any
    Close(Option<(u16, String)>),
}

/// <https://fetch.spec.whatwg.org/#concept-request-mode>
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RequestMode {
    /// Only responses that another origin allows to read
    #[default]
    Cors,
    /// Nothing from other origins
    SameOrigin,
    /// Requests that need no permission, whose response can't be read
    NoCors,
}

/// <https://fetch.spec.whatwg.org/#concept-request-credentials-mode>
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CredentialsMode {
    Omit,
    #[default]
    SameOrigin,
    Include,
}

/// <https://fetch.spec.whatwg.org/#concept-request-redirect-mode>
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RedirectMode {
    #[default]
    Follow,
    Error,
    Manual,
}

/// The part of a response that a script may see
#[derive(Debug, Clone)]
pub struct ScriptResponse {
    pub kind: ResponseKind,
    /// Empty if the response is opaque
    pub url: String,
    pub redirected: bool,
    /// Zero if the response is opaque
    pub status: u16,
    pub status_text: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

/// <https://fetch.spec.whatwg.org/#concept-response-type>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseKind {
    Basic,
    Cors,
    Opaque,
    OpaqueRedirect,
}

#[derive(Debug, Clone)]
pub enum Body {
    Bytes(Bytes),
    Form(FormData),
    Empty,
}

/// A list of form entries used for form submission
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FormData(pub Vec<Entry>);
impl FormData {
    /// Creates a new empty FormData
    pub fn new() -> Self {
        FormData(Vec::new())
    }
}
impl Serialize for FormData {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut seq_serializer = serializer.serialize_seq(Some(self.len()))?;
        for entry in &self.0 {
            seq_serializer.serialize_element(entry)?;
        }
        seq_serializer.end()
    }
}
impl Deref for FormData {
    type Target = Vec<Entry>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A single form entry consisting of a name and value
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub value: EntryValue,
}
impl Serialize for Entry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut serializer = serializer.serialize_tuple(2)?;
        serializer.serialize_element(&self.name)?;
        match &self.value {
            EntryValue::String(s) => serializer.serialize_element(s)?,
            EntryValue::File(p) => serializer.serialize_element(p.to_str().unwrap_or_default())?,
            EntryValue::Blob { name, .. } => serializer.serialize_element(name)?,
            EntryValue::EmptyFile => serializer.serialize_element("")?,
        }
        serializer.end()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EntryValue {
    String(String),
    File(PathBuf),
    /// A file that a script has made
    Blob {
        name: String,
        content_type: String,
        bytes: Bytes,
    },
    EmptyFile,
}
impl AsRef<str> for EntryValue {
    fn as_ref(&self) -> &str {
        match self {
            EntryValue::String(s) => s,
            EntryValue::File(p) => p.to_str().unwrap_or_default(),
            EntryValue::Blob { name, .. } => name,
            EntryValue::EmptyFile => "",
        }
    }
}

impl From<&str> for EntryValue {
    fn from(value: &str) -> Self {
        EntryValue::String(value.to_string())
    }
}
impl From<PathBuf> for EntryValue {
    fn from(value: PathBuf) -> Self {
        EntryValue::File(value)
    }
}

/// A default noop NetProvider
#[derive(Default)]
pub struct DummyNetProvider;
impl NetProvider for DummyNetProvider {
    fn fetch(&self, _doc_id: usize, _request: Request, _handler: Box<dyn NetHandler>) {}
    fn is_noop(&self) -> bool {
        true
    }
}

/// A [`NetProvider`] implementation that only supports `data:` URIs.
#[cfg(feature = "data-uri")]
#[cfg_attr(docsrs, doc(cfg(feature = "data-uri")))]
#[derive(Default)]
pub struct DataUriNetProvider {
    #[allow(unused)]
    waker: Option<Arc<dyn NetWaker>>,
}

#[cfg(feature = "data-uri")]
#[cfg_attr(docsrs, doc(cfg(feature = "data-uri")))]
impl DataUriNetProvider {
    pub fn new(waker: Option<Arc<dyn NetWaker>>) -> Self {
        Self { waker }
    }

    pub fn shared(waker: Option<Arc<dyn NetWaker>>) -> Arc<dyn NetProvider> {
        Arc::new(Self::new(waker))
    }
}

#[cfg(feature = "data-uri")]
#[cfg_attr(docsrs, doc(cfg(feature = "data-uri")))]
impl NetProvider for DataUriNetProvider {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        if request.url.scheme() == "data" {
            let Ok(data_url) = data_url::DataUrl::process(request.url.as_str()) else {
                return;
            };
            let Ok(decoded) = data_url.decode_to_vec() else {
                return;
            };
            let bytes = Bytes::from(decoded.0);
            handler.bytes(request.url.to_string(), bytes);
        }
    }
}

/// The AbortController interface represents a controller object that
/// allows you to abort one or more Web requests as and when desired.
///
/// <https://developer.mozilla.org/en-US/docs/Web/API/AbortController>
#[derive(Debug, Default)]
pub struct AbortController {
    pub signal: AbortSignal,
}

impl AbortController {
    /// The abort() method of the AbortController interface aborts
    /// an asynchronous operation before it has completed.
    /// This is able to abort fetch requests.
    ///
    /// <https://developer.mozilla.org/en-US/docs/Web/API/AbortController/abort>
    pub fn abort(self) {
        self.signal.0.store(true, Ordering::SeqCst);
    }
}

/// The AbortSignal interface represents a signal object that allows you to
/// communicate with an asynchronous operation (such as a fetch request) and
/// abort it if required via an AbortController object.
///
/// <https://developer.mozilla.org/en-US/docs/Web/API/AbortSignal>
#[derive(Debug, Default, Clone)]
pub struct AbortSignal(Arc<AtomicBool>);

impl AbortSignal {
    /// The aborted read-only property returns a value that indicates whether
    /// the asynchronous operations the signal is communicating with are
    /// aborted (true) or not (false).
    ///
    /// <https://developer.mozilla.org/en-US/docs/Web/API/AbortSignal/aborted>
    pub fn aborted(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
