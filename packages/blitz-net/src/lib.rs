//! Networking (HTTP, filesystem, Data URIs) for Blitz
//!
//! Provides an implementation of the [`blitz_traits::net::NetProvider`] trait.

use blitz_traits::net::{
    AbortSignal, Body, Bytes, Method, NetHandler, NetProvider, NetWaker, Origin, Request,
    RequestSource, Url,
};
use data_url::DataUrl;
use redirect::{MAX_REDIRECTS, follow_redirect};
use std::{
    collections::HashMap,
    marker::PhantomData,
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[cfg(feature = "cookies")]
mod cookies;
mod framing;
#[cfg(feature = "cookies")]
pub use cookies::CookieJar;
mod redirect;
#[cfg(not(target_arch = "wasm32"))]
mod script;
#[cfg(not(target_arch = "wasm32"))]
mod socket;

#[cfg(not(target_arch = "wasm32"))]
mod body_limit;
#[cfg(not(target_arch = "wasm32"))]
use body_limit::limit_body;
#[cfg(target_arch = "wasm32")]
fn limit_body(response: reqwest::Response) -> reqwest::Response {
    response
}

#[cfg(feature = "cache")]
use http_cache_reqwest::{
    CACacheManager, Cache, CacheMode, CacheOptions, HttpCache, HttpCacheOptions,
};

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:60.0) Gecko/20100101 Firefox/81.0";

/// Matches real browsers' per-origin cap of 6.
const PER_HOST_MAX_CONCURRENT: usize = 6;

type HostLimits = Arc<Mutex<HashMap<String, Arc<Semaphore>>>>;

#[cfg(feature = "cache")]
type Client = reqwest_middleware::ClientWithMiddleware;
#[cfg(not(feature = "cache"))]
type Client = reqwest::Client;

#[cfg(feature = "cache")]
type RequestBuilder = reqwest_middleware::RequestBuilder;
#[cfg(not(feature = "cache"))]
type RequestBuilder = reqwest::RequestBuilder;

#[cfg(feature = "cache")]
fn get_cache_path() -> std::path::PathBuf {
    // iOS apps are sandboxed with a per-app Caches directory, and the sandbox
    // only permits paths that case-match its canonical layout, so the
    // ProjectDirs convention (a mixed-case bundle-id directory) cannot be
    // created. Use a subdirectory of the app's own Caches directory instead.
    #[cfg(target_os = "ios")]
    let path = {
        let home = std::env::var_os("HOME").expect("Failed to find cache directory");
        std::path::PathBuf::from(home).join("Library/Caches/http-cache")
    };
    #[cfg(not(target_os = "ios"))]
    let path = {
        use directories::ProjectDirs;
        ProjectDirs::from("com", "DioxusLabs", "Blitz")
            .expect("Failed to find cache directory")
            .cache_dir()
            .to_owned()
    };
    #[cfg(feature = "tracing")]
    tracing::info!(path = ?path.display(), "Using cache dir");
    path
}

#[cfg(feature = "cache")]
fn limit_response<'a>(
    request: reqwest::Request,
    extensions: &'a mut blitz_traits::net::http::Extensions,
    next: reqwest_middleware::Next<'a>,
) -> Pin<Box<dyn Future<Output = reqwest_middleware::Result<reqwest::Response>> + Send + 'a>> {
    Box::pin(async move {
        let response = limit_body(next.run(request, extensions).await?);
        if let Some(uncached) = extensions.get::<Uncached>()
            && !may_cache(&response)
        {
            return Ok(uncached.keep(response));
        }
        Ok(response)
    })
}

/// Takes a response past the cache, which would wait for the whole body even if it can't store it
#[cfg(feature = "cache")]
#[derive(Clone, Default)]
struct Uncached(Arc<Mutex<Option<reqwest::Response>>>);

#[cfg(feature = "cache")]
impl Uncached {
    fn take(&self) -> Option<reqwest::Response> {
        self.0.lock().unwrap().take()
    }

    /// Returns what the cache gets instead.
    fn keep(&self, response: reqwest::Response) -> reqwest::Response {
        use blitz_traits::net::http::{self, header};
        use reqwest::ResponseBuilderExt as _;

        let placeholder = http::Response::builder()
            .url(response.url().clone())
            .status(response.status())
            .header(header::CACHE_CONTROL, "no-store")
            .body(reqwest::Body::default());
        *self.0.lock().unwrap() = Some(response);
        placeholder.unwrap().into()
    }
}

/// Whether it could make sense to store a response
#[cfg(feature = "cache")]
fn may_cache(response: &reqwest::Response) -> bool {
    use blitz_traits::net::http::header;

    let headers = response.headers();
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return true;
    }
    let text = |name: header::HeaderName| {
        let value = headers.get(name).and_then(|value| value.to_str().ok());
        value.unwrap_or_default().to_ascii_lowercase()
    };
    if text(header::CACHE_CONTROL).contains("no-store")
        || text(header::CONTENT_TYPE).starts_with("text/event-stream")
    {
        return false;
    }
    [
        header::CACHE_CONTROL,
        header::EXPIRES,
        header::ETAG,
        header::LAST_MODIFIED,
        header::CONTENT_LENGTH,
    ]
    .iter()
    .any(|name| headers.contains_key(name))
}

#[cfg(feature = "cache")]
fn with_cache(client: reqwest::Client, manager: CACacheManager) -> Client {
    reqwest_middleware::ClientBuilder::new(client)
        .with(Cache(HttpCache {
            mode: CacheMode::Default,
            manager,
            options: HttpCacheOptions {
                // Evaluate cache policy as a single-user (private) cache, like a
                // real browser, rather than a shared/proxy cache. The default
                // (`shared: true`) treats any response carrying `Set-Cookie` without
                // an explicit `Cache-Control: public`/`immutable` as immediately
                // stale, forcing a revalidation request to the server on every load.
                // Many CDNs (e.g. Wikimedia image hosts) serve images this way, so
                // the shared-cache default defeats disk caching and gets us rate
                // limited. A private cache honours heuristic freshness instead.
                cache_options: Some(CacheOptions {
                    shared: false,
                    ..Default::default()
                }),
                // Responses for other sites can be different, as they don't have all cookies.
                #[cfg(feature = "cookies")]
                cache_key: Some(Arc::new(cookies::cache_key)),
                ..Default::default()
            },
        }))
        // The cache reads responses as a whole, so this has to come before it.
        .with(limit_response)
        .build()
}

#[cfg(target_arch = "wasm32")]
fn spawn(fut: impl Future + 'static) {
    wasm_bindgen_futures::spawn_local(async move {
        fut.await;
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn<F>(fut: F)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(fut);
}

async fn host_permit(limits: &HostLimits, url: &Url) -> OwnedSemaphorePermit {
    let host_key = url.host_str().map(str::to_owned).unwrap_or_default();
    let semaphore = {
        let mut map = limits.lock().unwrap();
        map.entry(host_key)
            .or_insert_with(|| Arc::new(Semaphore::new(PER_HOST_MAX_CONCURRENT)))
            .clone()
    };
    let permit = semaphore.acquire_owned().await;
    permit.expect("per-host semaphore was closed")
}

/// Send a request. `source` tells which cookies it may have, as does the origin of the script that
/// makes it, if there is one.
#[cfg_attr(not(feature = "cookies"), allow(unused_variables))]
async fn send(
    builder: RequestBuilder,
    request: &Request,
    script_origin: Option<&Origin>,
) -> Result<reqwest::Response, ProviderError> {
    let response = builder.send();
    #[cfg(feature = "cookies")]
    let response = cookies::with_access(cookies::Access::new(request, script_origin), response);
    Ok(response.await?)
}

/// The value of the `Origin` header of a request that a page causes, if it needs one. Servers can
/// use it to refuse forms on other sites.
fn origin_header(request: &Request, is_tainted: bool) -> Option<String> {
    let RequestSource::Navigation(origin) = &request.source else {
        return None;
    };
    if matches!(request.method, Method::GET | Method::HEAD) {
        return None;
    }
    let is_downgrade = matches!(origin, Origin::Tuple(scheme, ..) if scheme == "https" && request.url.scheme() == "http");
    Some(match is_tainted || is_downgrade {
        true => "null".to_string(),
        false => origin.ascii_serialization(),
    })
}

pub struct Provider {
    client: Client,
    waker: Arc<dyn NetWaker>,
    per_host_limits: HostLimits,
    #[cfg(feature = "cache")]
    cache_manager: CACacheManager,
    #[cfg(not(target_arch = "wasm32"))]
    script_clients: script::ScriptClients,
    #[cfg(feature = "cookies")]
    cookies: Arc<CookieJar>,
}
impl Provider {
    pub fn new(waker: Option<Arc<dyn NetWaker>>) -> Self {
        let builder = reqwest::Client::builder();
        #[cfg(not(target_arch = "wasm32"))]
        let builder = builder.redirect(reqwest::redirect::Policy::none());
        #[cfg(feature = "cookies")]
        let cookies = Arc::new(CookieJar::default());
        #[cfg(feature = "cookies")]
        let builder = builder.cookie_provider(cookies.clone());
        let client = builder.build().unwrap();

        #[cfg(feature = "cache")]
        let cache_manager = CACacheManager::new(get_cache_path(), true);

        #[cfg(feature = "cache")]
        let client = with_cache(client, cache_manager.clone());

        let waker = waker.unwrap_or(Arc::new(DummyNetWaker));
        Self {
            client,
            waker,
            per_host_limits: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(feature = "cache")]
            cache_manager,
            #[cfg(not(target_arch = "wasm32"))]
            script_clients: script::ScriptClients::new(
                #[cfg(feature = "cookies")]
                cookies.clone(),
            ),
            #[cfg(feature = "cookies")]
            cookies,
        }
    }
    pub fn shared(waker: Option<Arc<dyn NetWaker>>) -> Arc<dyn NetProvider> {
        Arc::new(Self::new(waker))
    }
    /// The cookies that requests are sent with
    #[cfg(feature = "cookies")]
    pub fn cookies(&self) -> &Arc<CookieJar> {
        &self.cookies
    }
    pub fn is_empty(&self) -> bool {
        Arc::strong_count(&self.waker) == 1
    }
    pub fn count(&self) -> usize {
        Arc::strong_count(&self.waker) - 1
    }

    #[cfg(feature = "cache")]
    pub async fn clear_cache(&self) {
        if let Err(e) = self.cache_manager.clear().await {
            #[cfg(feature = "tracing")]
            tracing::error!("Failed to clear HTTP cache: {:?}", e);
            #[cfg(not(feature = "tracing"))]
            let _ = e;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.script_clients.clear_cache().await;
    }
}
/// The response to a request
pub struct Page {
    /// Where it is after redirects
    pub url: String,
    /// The `Content-Type`, if there is one
    pub content_type: Option<String>,
    /// Empty if this isn't from the network
    pub headers: blitz_traits::net::http::HeaderMap,
    pub bytes: Bytes,
}

impl Provider {
    async fn fetch_inner(
        client: Client,
        request: Request,
        per_host_limits: HostLimits,
    ) -> Result<Page, ProviderError> {
        match request.url.scheme() {
            "data" => {
                let data_url = DataUrl::process(request.url.as_str())?;
                let decoded = data_url.decode_to_vec()?;
                Ok(Page {
                    url: request.url.to_string(),
                    content_type: Some(data_url.mime_type().to_string()),
                    headers: blitz_traits::net::http::HeaderMap::new(),
                    bytes: Bytes::from(decoded.0),
                })
            }
            "file" => {
                // The URL's path is `/C:/...` on Windows, which is no file
                // there: the URL's own conversion knows the platform's paths.
                #[cfg(not(target_arch = "wasm32"))]
                let path = request.url.to_file_path().map_err(|()| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file path")
                })?;
                // `Url::to_file_path` does not exist on wasm32-unknown-unknown.
                #[cfg(target_arch = "wasm32")]
                let path = request.url.path();
                let file_content = std::fs::read(path)?;
                Ok(Page {
                    url: request.url.to_string(),
                    content_type: None,
                    headers: blitz_traits::net::http::HeaderMap::new(),
                    bytes: Bytes::from(file_content),
                })
            }
            _ => Self::fetch_http(client, request, per_host_limits).await,
        }
    }

    async fn fetch_http(
        client: Client,
        mut request: Request,
        per_host_limits: HostLimits,
    ) -> Result<Page, ProviderError> {
        // Acquire a per-host permit, held for the duration of the request, to
        // keep total in-flight requests per origin bounded.
        let mut redirects = 0;
        // Whether another site than the one which the request comes from has passed it on
        let mut is_tainted = false;
        let (response, _permit) = loop {
            let permit = host_permit(&per_host_limits, &request.url).await;
            let mut req = client
                .request(request.method.clone(), request.url.clone())
                .headers(request.headers.clone())
                .header("User-Agent", USER_AGENT);
            if let Some(content_type) = request.content_type.as_ref() {
                req = req.header("Content-Type", content_type);
            }
            if let Some(origin) = origin_header(&request, is_tainted) {
                req = req.header("Origin", origin);
            }

            let req = req
                .apply_body(request.body.clone(), request.content_type.as_deref())
                .await;
            let response = send(req, &request, None).await?;
            let previous = request.url.origin();
            if !follow_redirect(&mut request, response.status(), response.headers())? {
                break (response, permit);
            }
            redirects += 1;
            if redirects > MAX_REDIRECTS {
                let reason = "there are too many redirects".to_string();
                return Err(ProviderError::Blocked(reason));
            }
            is_tainted |= request.url.origin() != previous
                && !matches!(&request.source, RequestSource::Navigation(o) if *o == previous);
        };
        let status = response.status();
        let final_url = response.url().to_string();

        if !framing::is_allowed(&request, response.headers()) {
            let reason = "the page can't be shown in a frame".to_string();
            return Err(ProviderError::Blocked(reason));
        }
        if status.is_success() {
            let content_type = response.headers().get(reqwest::header::CONTENT_TYPE);
            let content_type = content_type.and_then(|value| value.to_str().ok());
            return Ok(Page {
                url: final_url,
                content_type: content_type.map(str::to_owned),
                headers: response.headers().clone(),
                bytes: limit_body(response).bytes().await?,
            });
        }

        #[cfg(feature = "tracing")]
        tracing::warn!(
            url = final_url.as_str(),
            status = status.as_u16(),
            "HTTP error status"
        );
        Err(ProviderError::HttpStatus {
            status,
            url: final_url,
        })
    }

    #[allow(clippy::type_complexity)]
    pub fn fetch_with_callback(
        &self,
        request: Request,
        callback: Box<dyn FnOnce(Result<(String, Bytes), ProviderError>) + Send + Sync + 'static>,
    ) {
        let callback = move |result: Result<Page, ProviderError>| {
            callback(result.map(|page| (page.url, page.bytes)))
        };
        self.fetch_page_with_callback(request, Box::new(callback));
    }

    /// Like [`fetch_with_callback`](Self::fetch_with_callback), with the type of the content
    pub fn fetch_page_with_callback(
        &self,
        request: Request,
        callback: Box<dyn FnOnce(Result<Page, ProviderError>) + Send + Sync + 'static>,
    ) {
        #[cfg(feature = "tracing")]
        let url = request.url.to_string();

        let client = self.client.clone();
        let per_host_limits = self.per_host_limits.clone();
        spawn(async move {
            let result = Self::fetch_inner(client, request, per_host_limits).await;

            #[cfg(feature = "tracing")]
            if let Err(e) = &result {
                #[cfg(feature = "tracing")]
                tracing::error!(url = url.as_str(), error = ?e, "Fetching");
            } else {
                #[cfg(feature = "tracing")]
                tracing::info!(url = url.as_str(), "Success fetching");
            }

            callback(result);
        });
    }

    pub async fn fetch_async(&self, request: Request) -> Result<(String, Bytes), ProviderError> {
        let page = self.fetch_page(request).await?;
        Ok((page.url, page.bytes))
    }

    /// Like [`fetch_async`](Self::fetch_async), with the type of the content
    pub async fn fetch_page(&self, request: Request) -> Result<Page, ProviderError> {
        #[cfg(feature = "tracing")]
        let url = request.url.to_string();

        let client = self.client.clone();
        let per_host_limits = self.per_host_limits.clone();
        let result = Self::fetch_inner(client, request, per_host_limits).await;

        #[cfg(feature = "tracing")]
        if let Err(e) = &result {
            #[cfg(feature = "tracing")]
            tracing::error!(url = url.as_str(), error = ?e, "Fetching");
        } else {
            #[cfg(feature = "tracing")]
            tracing::info!(url = url.as_str(), "Success fetching");
        }

        result
    }
}

impl NetProvider for Provider {
    fn fetch(&self, doc_id: usize, mut request: Request, mut handler: Box<dyn NetHandler>) {
        let client = self.client.clone();
        let per_host_limits = self.per_host_limits.clone();

        #[cfg(feature = "tracing")]
        tracing::info!(url = request.url.as_str(), "Fetching");

        let waker = self.waker.clone();
        spawn(async move {
            let url = request.url.to_string();

            let signal = request.signal.take();
            let result = if let Some(signal) = signal {
                AbortFetch::new(
                    signal,
                    Box::pin(
                        async move { Self::fetch_inner(client, request, per_host_limits).await },
                    ),
                )
                .await
            } else {
                Self::fetch_inner(client, request, per_host_limits).await
            };

            match result {
                Ok(page) => {
                    handler.headers(&page.headers);
                    handler.response(page.url, page.content_type, page.bytes);
                    #[cfg(feature = "tracing")]
                    tracing::info!(url = url.as_str(), "Success fetching");
                }
                Err(e) => {
                    #[cfg(feature = "tracing")]
                    tracing::error!(url = url.as_str(), error = ?e, "Error fetching");
                    handler.error(url, e.to_string());
                }
            };
            waker.wake(doc_id);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn fetch_for_script(
        &self,
        doc_id: usize,
        mut request: blitz_traits::net::ScriptRequest,
        callback: blitz_traits::net::ScriptCallback,
    ) {
        let clients = self.script_clients.clone();
        let limits = self.per_host_limits.clone();
        let waker = self.waker.clone();
        let signal = request.request.signal.take().unwrap_or_default();
        spawn(async move {
            let response = Box::pin(clients.fetch(request, limits));
            callback(
                AbortFetch::new(signal, response)
                    .await
                    .map_err(|error| error.to_string()),
            );
            waker.wake(doc_id);
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_socket(
        &self,
        doc_id: usize,
        request: blitz_traits::net::SocketRequest,
        report: blitz_traits::net::SocketCallback,
    ) -> Option<blitz_traits::net::SocketSender> {
        let clients = self.script_clients.clone();
        let waker = self.waker.clone();
        let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
        spawn(async move {
            let report = move |event| {
                report(event);
                waker.wake(doc_id);
            };
            socket::run(clients, request, commands, report).await;
        });
        Some(Box::new(move |command| {
            // This fails when the connection is closed already.
            let _ = sender.send(command);
        }))
    }
}

struct AbortFetch<F, T> {
    signal: AbortSignal,
    future: F,
    _rt: PhantomData<T>,
}

impl<F, T> AbortFetch<F, T> {
    fn new(signal: AbortSignal, future: F) -> Self {
        Self {
            signal,
            future,
            _rt: PhantomData,
        }
    }
}

impl<F, T> Future for AbortFetch<F, T>
where
    F: Future + Unpin + 'static,
    F::Output: Into<Result<T, ProviderError>> + 'static,
    T: Unpin,
{
    type Output = Result<T, ProviderError>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        if self.signal.aborted() {
            return Poll::Ready(Err(ProviderError::Abort));
        }

        match Pin::new(&mut self.future).poll(cx) {
            Poll::Ready(output) => Poll::Ready(output.into()),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    Abort,
    Io(std::io::Error),
    DataUrl(data_url::DataUrlError),
    DataUrlBase64(data_url::forgiving_base64::InvalidBase64),
    ReqwestError(reqwest::Error),
    #[cfg(feature = "cache")]
    ReqwestMiddlewareError(reqwest_middleware::Error),
    HttpStatus {
        status: reqwest::StatusCode,
        url: String,
    },
    /// A script isn't allowed to make a request, or to see its response.
    Blocked(String),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Abort => write!(f, "request aborted"),
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::DataUrl(e) => write!(f, "data url error: {e:?}"),
            Self::DataUrlBase64(e) => write!(f, "data url base64 error: {e:?}"),
            Self::ReqwestError(e) => write!(f, "reqwest error: {e}"),
            #[cfg(feature = "cache")]
            Self::ReqwestMiddlewareError(e) => write!(f, "reqwest middleware error: {e}"),
            Self::Blocked(reason) => write!(f, "{reason}"),
            Self::HttpStatus { status, url } => write!(f, "HTTP {status} for {url}"),
        }
    }
}

impl From<std::io::Error> for ProviderError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<data_url::DataUrlError> for ProviderError {
    fn from(value: data_url::DataUrlError) -> Self {
        Self::DataUrl(value)
    }
}

impl From<data_url::forgiving_base64::InvalidBase64> for ProviderError {
    fn from(value: data_url::forgiving_base64::InvalidBase64) -> Self {
        Self::DataUrlBase64(value)
    }
}

impl From<reqwest::Error> for ProviderError {
    fn from(value: reqwest::Error) -> Self {
        Self::ReqwestError(value)
    }
}

#[cfg(feature = "cache")]
impl From<reqwest_middleware::Error> for ProviderError {
    fn from(value: reqwest_middleware::Error) -> Self {
        Self::ReqwestMiddlewareError(value)
    }
}

trait ReqwestExt {
    async fn apply_body(self, body: Body, content_type: Option<&str>) -> Self;
}
impl ReqwestExt for RequestBuilder {
    async fn apply_body(self, body: Body, content_type: Option<&str>) -> Self {
        match body {
            Body::Bytes(bytes) => self.body(bytes),
            Body::Form(form_data) => match content_type {
                Some("application/x-www-form-urlencoded") => self.form(&form_data),
                #[cfg(feature = "multipart")]
                Some("multipart/form-data") => {
                    use blitz_traits::net::Entry;
                    use blitz_traits::net::EntryValue;
                    let mut form_data = form_data;
                    let mut form = reqwest::multipart::Form::new();
                    for Entry { name, value } in form_data.0.drain(..) {
                        form = match value {
                            EntryValue::String(value) => form.text(name, value),
                            EntryValue::File(path_buf) => form
                                .file(name, path_buf)
                                .await
                                .expect("Couldn't read form file from disk"),
                            EntryValue::Blob {
                                name: file_name,
                                content_type,
                                bytes,
                            } => {
                                let part = || {
                                    let part = reqwest::multipart::Part::bytes(bytes.to_vec());
                                    part.file_name(file_name.clone())
                                };
                                let typed = part().mime_str(&content_type);
                                form.part(name, typed.unwrap_or_else(|_| part()))
                            }
                            EntryValue::EmptyFile => form.part(
                                name,
                                reqwest::multipart::Part::bytes(&[])
                                    .mime_str("application/octet-stream")
                                    .unwrap(),
                            ),
                        };
                    }
                    self.multipart(form)
                }
                _ => self,
            },
            Body::Empty => self,
        }
    }
}

struct DummyNetWaker;
impl NetWaker for DummyNetWaker {
    fn wake(&self, _client_id: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Handler {
        tx: tokio::sync::oneshot::Sender<Result<Bytes, String>>,
        completed: Arc<AtomicBool>,
    }

    impl NetHandler for Handler {
        fn bytes(self: Box<Self>, _url: String, bytes: Bytes) {
            self.completed.store(true, Ordering::SeqCst);
            self.tx.send(Ok(bytes)).unwrap();
        }

        fn error(self: Box<Self>, _url: String, error: String) {
            self.completed.store(true, Ordering::SeqCst);
            self.tx.send(Err(error)).unwrap();
        }
    }

    fn fetch(url: &str) -> Result<Bytes, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let completed = Arc::new(AtomicBool::new(false));
            let observed = completed.clone();
            let provider = Provider::new(Some(Arc::new(move |doc_id| {
                assert_eq!(doc_id, 42);
                assert!(observed.load(Ordering::SeqCst));
            })));
            let (tx, rx) = tokio::sync::oneshot::channel();
            provider.fetch(
                42,
                Request::get(url.parse().unwrap()),
                Box::new(Handler { tx, completed }),
            );
            tokio::time::timeout(std::time::Duration::from_secs(5), rx)
                .await
                .expect("fetch must complete")
                .expect("handler must be called, not dropped")
        })
    }

    #[test]
    fn delivers_successful_and_empty_responses() {
        assert_eq!(
            fetch("data:text/css,body%7Bcolor:red%7D").unwrap(),
            "body{color:red}"
        );
        assert!(fetch("data:text/css,").unwrap().is_empty());
    }

    #[test]
    fn delivers_network_and_bad_url_errors() {
        assert!(fetch("file:///dev/null/missing.css").is_err());
        assert!(fetch("unsupported://example.com/missing.css").is_err());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert!(fetch(&format!("http://{addr}/missing.css")).is_err());
    }

    #[test]
    fn http_error_body_is_not_delivered_as_css() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            stream.read(&mut request).unwrap();
            stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/css\r\nContent-Length: 15\r\nConnection: close\r\n\r\nbody{color:red}").unwrap();
        });
        let error = fetch(&format!("http://{addr}/missing.css")).unwrap_err();
        assert!(error.contains("404"), "{error}");
        server.join().unwrap();
    }

    /// Both ways to make requests take compressed responses, and give what was compressed.
    #[cfg(feature = "compression")]
    #[test]
    fn compressed_responses() {
        use blitz_traits::net::*;

        let text = "body{color:red}\n".repeat(20);
        let compressed: &[(&str, &[u8])] = &[
            (
                "gzip",
                &[
                    31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 75, 202, 79, 169, 172, 78, 206, 207, 201, 47,
                    178, 42, 74, 77, 169, 229, 74, 26, 229, 147, 196, 7, 0, 81, 4, 243, 44, 64, 1,
                    0, 0,
                ],
            ),
            (
                "deflate",
                &[
                    120, 156, 75, 202, 79, 169, 172, 78, 206, 207, 201, 47, 178, 42, 74, 77, 169,
                    229, 74, 26, 229, 147, 196, 7, 0, 211, 246, 125, 81,
                ],
            ),
            (
                "br",
                &[
                    27, 63, 1, 248, 141, 147, 76, 253, 29, 7, 186, 177, 218, 109, 81, 111, 19, 6,
                    111, 34, 134, 66, 44, 24, 3, 168, 78, 180, 87, 12, 14, 183, 30,
                ],
            ),
        ];
        for &(encoding, body) in compressed {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url: Url = format!("http://{}/", listener.local_addr().unwrap())
                .parse()
                .unwrap();
            let server = std::thread::spawn(move || {
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = [0; 4096];
                    let len = stream.read(&mut request).unwrap();
                    let request = String::from_utf8_lossy(&request[..len]).to_lowercase();
                    let accepted = request.lines().find(|l| l.starts_with("accept-encoding:"));
                    assert!(accepted.unwrap().contains(encoding), "{request}");
                    let len = body.len();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Encoding: {encoding}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n").unwrap();
                    stream.write_all(body).unwrap();
                }
            });
            assert_eq!(fetch(url.as_str()).unwrap(), text);

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let request = ScriptRequest {
                origin: url.origin(),
                request: Request::get(url),
                mode: RequestMode::Cors,
                credentials: CredentialsMode::Omit,
                redirect: RedirectMode::Follow,
                may_use_cache: false,
                needs_preflight: false,
                body_sink: None,
            };
            let response = runtime.block_on(async {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let callback = Box::new(move |response| drop(tx.send(response)));
                Provider::new(None).fetch_for_script(0, request, callback);
                rx.await.unwrap().unwrap()
            });
            assert_eq!(response.body, text);
            server.join().unwrap();
        }
    }

    /// Neither the size that a server gives nor compression gets around the limit.
    #[test]
    fn responses_have_a_maximum_size() {
        let respond = |head: &str, body: Vec<u8>| {
            let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{head}\r\n");
            let response = [head.into_bytes(), body].concat();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            // The port may have been used before, which the cache on the disk would remember.
            let time = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let url = format!("http://{}/{time}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                // The client may stop reading.
                let _ = stream.write_all(&response);
            });
            fetch(&url)
        };
        const MIB: usize = 1024 * 1024;
        assert_eq!(respond("", vec![b'a'; MIB]).unwrap().len(), MIB);
        assert!(respond("", vec![b'a'; MIB + 1]).is_err());
        let len = format!("Content-Length: {}\r\n", MIB + 1);
        assert!(respond(&len, vec![b'a'; 10]).is_err());

        // Two MiB of zeros
        #[cfg(feature = "compression")]
        {
            let body = include_bytes!("../tests/zeros.gz").to_vec();
            assert!(body.len() < MIB / 100);
            assert!(respond("Content-Encoding: gzip\r\n", body).is_err());
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Parts of a body arrive before the response is complete, also if it could go to the cache.
    #[test]
    fn bodies_arrive_in_parts() {
        use blitz_traits::net::{
            AbortSignal, BodyPart, BodySink, CredentialsMode, RedirectMode, RequestMode,
            ScriptRequest,
        };

        for may_use_cache in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url: Url = format!("http://{}/", listener.local_addr().unwrap())
                .parse()
                .unwrap();
            let (go_on, wait) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n";
                stream.write_all(head.as_bytes()).unwrap();
                wait.recv().unwrap();
                stream.write_all(b"3\r\ntwo\r\n0\r\n\r\n").unwrap();
            });
            let (sender, mut parts) = tokio::sync::mpsc::unbounded_channel();
            let mut request = Request::get(url.clone());
            request.signal = Some(AbortSignal::default());
            let request = ScriptRequest {
                origin: url.origin(),
                request,
                mode: RequestMode::Cors,
                credentials: CredentialsMode::SameOrigin,
                redirect: RedirectMode::Follow,
                may_use_cache,
                needs_preflight: false,
                body_sink: Some(BodySink(Arc::new(move |part| sender.send(part).is_ok()))),
            };
            runtime().block_on(async {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let callback = Box::new(move |response| drop(tx.send(response)));
                let provider = Provider::new(None);
                provider.fetch_for_script(0, request, callback);
                let response = rx.await.unwrap().unwrap();
                assert_eq!((response.status, response.body.len()), (200, 0));
                let is = |part: Option<BodyPart>, text: &str| {
                    assert!(matches!(part, Some(BodyPart::Data(data)) if data == text));
                };
                is(parts.recv().await, "one");
                go_on.send(()).unwrap();
                is(parts.recv().await, "two");
                assert!(matches!(parts.recv().await, Some(BodyPart::End)));
            });
        }
    }

    #[test]
    fn web_sockets() {
        use blitz_traits::net::{SocketCommand, SocketEvent, SocketRequest};
        use futures_util::{SinkExt as _, StreamExt as _};
        use tokio_tungstenite::tungstenite::{Message, handshake::server as handshake};

        runtime().block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/chat", listener.local_addr().unwrap());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let check = |request: &handshake::Request, mut response: handshake::Response| {
                        assert_eq!(request.uri(), "/chat");
                        assert_eq!(request.headers()["origin"], "http://page.test");
                        let protocols = request.headers().get("sec-websocket-protocol");
                        if protocols.is_some_and(|it| it == "a, b") {
                            let headers = response.headers_mut();
                            headers.insert("sec-websocket-protocol", "b".parse().unwrap());
                        }
                        Ok(response)
                    };
                    let socket = tokio_tungstenite::accept_hdr_async(stream, check).await;
                    let mut socket = socket.unwrap();
                    while let Some(Ok(message)) = socket.next().await {
                        match message {
                            Message::Text(text) if text == "bye" => {
                                let code = 4001.into();
                                let reason = "enough".into();
                                let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame { code, reason };
                                let _ = socket.close(Some(frame)).await;
                            }
                            Message::Text(_) | Message::Binary(_) => socket.send(message).await.unwrap(),
                            _ => {}
                        }
                    }
                }
            });
            let provider = Provider::new(None);
            let open = |protocols: &[&str]| {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                let request = SocketRequest {
                    request: Request::get(url.parse().unwrap()),
                    origin: "http://page.test".parse::<Url>().unwrap().origin(),
                    protocols: protocols.iter().map(|it| it.to_string()).collect(),
                };
                let report = Box::new(move |event| drop(tx.send(event)));
                (provider.open_socket(0, request, report).unwrap(), rx)
            };

            let (send, mut events) = open(&["a", "b"]);
            let opened = events.recv().await;
            assert!(matches!(opened, Some(SocketEvent::Opened { protocol }) if protocol == "b"));
            send(SocketCommand::Text("é".to_string()));
            assert!(matches!(events.recv().await, Some(SocketEvent::Sent(2))));
            assert!(matches!(events.recv().await, Some(SocketEvent::Text(text)) if text == "é"));
            send(SocketCommand::Binary(Bytes::from_static(&[1, 2])));
            assert!(matches!(events.recv().await, Some(SocketEvent::Sent(2))));
            assert!(matches!(events.recv().await, Some(SocketEvent::Binary(data)) if data == [1, 2][..]));
            send(SocketCommand::Text("bye".to_string()));
            assert!(matches!(events.recv().await, Some(SocketEvent::Sent(3))));
            let closed = events.recv().await;
            assert!(
                matches!(&closed, Some(SocketEvent::Closed { code: 4001, reason, was_clean: true }) if reason == "enough"),
                "{closed:?}"
            );
            assert!(events.recv().await.is_none());

            let (send, mut events) = open(&[]);
            assert!(matches!(events.recv().await, Some(SocketEvent::Opened { .. })));
            send(SocketCommand::Close(Some((3000, "done".to_string()))));
            let closed = events.recv().await;
            assert!(
                matches!(closed, Some(SocketEvent::Closed { code: 3000, was_clean: true, .. })),
                "{closed:?}"
            );

            // The server doesn't know this protocol.
            let (_send, mut events) = open(&["c"]);
            assert!(matches!(events.recv().await, Some(SocketEvent::Failed(_))));
            let closed = events.recv().await;
            assert!(matches!(closed, Some(SocketEvent::Closed { code: 1006, was_clean: false, .. })));
        });
    }
}
