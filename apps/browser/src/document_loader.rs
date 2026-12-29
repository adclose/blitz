use std::sync::{Arc, Mutex};

use blitz_dom::{DocumentConfig, FontContext, StyleThreading};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_traits::{
    net::{AbortController, AbortSignal, Request, Url},
    shell::{ShellProvider, Viewport},
};
use dioxus_native::{SubDocumentAttr, prelude::*};
use linebender_resource_handle::Blob;

use crate::StdNetProvider;
use crate::favicon::favicon_candidate;
#[cfg(feature = "javascript")]
use crate::history::PageHistory;
use crate::history::{
    BrowserNavProvider, History, HistoryNav as _, LoadId, NewTabRequests, SyncStore,
};

pub enum DocumentLoaderStatus {
    Loading,
    Idle,
}

#[derive(Clone)]
pub struct LoadedDocument {
    pub document: SubDocumentAttr,
    pub html_source: String,
    pub title: String,
    // The favicon URL we'd probe for this page, computed without I/O. The
    // actual fetch+decode runs in the background after the tab applies the
    // load, so it doesn't block document swap-in. None means we couldn't even
    // form a candidate (e.g. an error page with no base URL).
    pub favicon_candidate: Option<Url>,
    // True for synthesized error/404 pages. Callers use this to gate side
    // effects that should only fire on real loads (e.g. recording history).
    pub is_error: bool,
}

pub struct DocumentLoader {
    pub font_ctx: FontContext,
    pub net_provider: Arc<StdNetProvider>,
    pub status: Signal<DocumentLoaderStatus>,
    pub history: SyncStore<History>,
    pub reload_generation: Signal<u64>,
    current_abort: Mutex<Option<AbortController>>,
    #[cfg(feature = "javascript")]
    tab_storage: TabStorage,
    /// The history as the scripts of the current page see it
    #[cfg(feature = "javascript")]
    page_history: Mutex<Option<Arc<PageHistory>>>,
}

/// The `sessionStorage` of the tab
#[cfg(feature = "javascript")]
#[derive(Clone, Default)]
struct TabStorage {
    session: blitz_vibey_script::Storage,
}

pub fn make_doc_config(
    base_url: Option<String>,
    net_provider: Arc<StdNetProvider>,
    history: SyncStore<History>,
    font_ctx: FontContext,
    abort_signal: Option<AbortSignal>,
    viewport: Option<Viewport>,
) -> DocumentConfig {
    DocumentConfig {
        viewport,
        base_url,
        net_provider: Some(net_provider as _),
        navigation_provider: Some(Arc::new(BrowserNavProvider {
            history,
            new_tab_requests: consume_context::<NewTabRequests>(),
        })),
        shell_provider: Some(consume_context::<Arc<dyn ShellProvider>>()),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        font_ctx: Some(font_ctx),
        media_type: None,
        abort_signal,
        style_threading: StyleThreading::Parallel,
        ..Default::default()
    }
}

impl DocumentLoader {
    pub fn new(net_provider: Arc<StdNetProvider>, history: SyncStore<History>) -> Self {
        let mut font_ctx = FontContext::default();
        blitz_dom::text::use_browser_default_fonts(&mut font_ctx);
        font_ctx
            .collection
            .register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);

        Self {
            font_ctx,
            net_provider,
            status: Signal::new(DocumentLoaderStatus::Idle),
            history,
            reload_generation: Signal::new(0),
            current_abort: Mutex::new(None),
            #[cfg(feature = "javascript")]
            tab_storage: TabStorage::default(),
            #[cfg(feature = "javascript")]
            page_history: Mutex::default(),
        }
    }

    pub fn reload(&self) {
        self.abort_current();
        let mut reload_generation = self.reload_generation;
        *reload_generation.write() += 1;
    }

    pub fn reload_generation(&self) -> u64 {
        *self.reload_generation.read()
    }

    /// The current entry of the history is another one. If it is of the same document, this shows
    /// it there.
    pub fn show_history_entry(&self) {
        #[cfg(feature = "javascript")]
        if let Some(history) = &*self.page_history.lock().unwrap() {
            history.show_current();
        }
    }

    pub fn abort_current(&self) {
        if let Some(controller) = self.current_abort.lock().unwrap().take() {
            controller.abort();
        }
    }

    /// `page_viewport` is called once the page has been received. The scripts of the page run
    /// before it is shown, and need to know its size.
    pub async fn load_document(
        &self,
        req: Request,
        load: LoadId,
        page_viewport: impl Fn() -> Option<Viewport>,
    ) -> LoadedDocument {
        let net_provider = Arc::clone(&self.net_provider);
        let font_ctx = self.font_ctx.clone();
        let history = self.history;

        let controller = AbortController::default();
        let signal = controller.signal.clone();
        {
            let mut slot = self.current_abort.lock().unwrap();
            if let Some(prev) = slot.take() {
                prev.abort();
            }
            *slot = Some(controller);
        }

        let req = req.signal(signal.clone());

        let response = net_provider.fetch_page(req).await;

        match response {
            Ok(page) => {
                let resolved_url = page.url;
                tracing::info!("Loaded {}", resolved_url);
                let base_url = resolved_url.clone();
                // The page may be somewhere else after redirects. Forms don't show it either.
                if let Ok(url) = Url::parse(&resolved_url) {
                    history.set_url(load, &url);
                }
                let (body_text, encoding) = blitz_dom::encoding::page_of_response(
                    &resolved_url,
                    &page.bytes,
                    page.content_type.as_deref(),
                    None,
                );
                let mut config = make_doc_config(
                    Some(resolved_url),
                    Arc::clone(&net_provider),
                    history,
                    font_ctx,
                    Some(signal.clone()),
                    page_viewport(),
                );

                config.encoding = Some(encoding);
                config.has_quirks_mode = true;
                if let Ok(url) = Url::parse(&base_url) {
                    let headers = blitz_dom::csp::policy_headers(&page.headers);
                    let policies = blitz_dom::csp::DocumentPolicies::new(&headers, &url);
                    config.policies = Arc::new(policies);
                }
                let (html, is_error) = if page.bytes.is_empty() {
                    (include_str!("../assets/404.html"), true)
                } else {
                    (&*body_text, false)
                };

                let (document, parsed_title, favicon_url) =
                    self.build_page_document(html, config, &signal, load).await;
                let favicon_candidate =
                    favicon_candidate(base_url.as_str(), favicon_url.as_deref());
                LoadedDocument {
                    document,
                    html_source: html.to_string(),
                    title: parsed_title,
                    favicon_candidate,
                    is_error,
                }
            }
            Err(err) => {
                tracing::error!("Error loading document: {:?}", err);

                let error_msg = format!("{err:?}");
                let config = make_doc_config(
                    None,
                    net_provider,
                    history,
                    font_ctx,
                    Some(signal.clone()),
                    page_viewport(),
                );

                let error_html = include_str!("../assets/error.html");
                let mut document = HtmlDocument::from_html(error_html, config).into_inner();
                if let Some(text_node) = document
                    .get_element_by_id("error")
                    .and_then(|el| document.get_node(el))
                    .and_then(|node| node.children.first().copied())
                {
                    document.mutate().set_node_text(text_node, &error_msg);
                }
                let parsed_title = document
                    .find_title_node()
                    .map(|n| n.text_content())
                    .unwrap_or_default();
                LoadedDocument {
                    document: SubDocumentAttr::new(document),
                    html_source: error_html.to_string(),
                    title: parsed_title,
                    favicon_candidate: None,
                    is_error: true,
                }
            }
        }
    }
}

impl Drop for DocumentLoader {
    fn drop(&mut self) {
        self.abort_current();
    }
}

impl DocumentLoader {
    /// Build the document for a loaded page (without JavaScript support), returning
    /// the document, its title, and its favicon URL (if any).
    #[cfg(not(feature = "javascript"))]
    async fn build_page_document(
        &self,
        html: &str,
        config: DocumentConfig,
        _signal: &AbortSignal,
        _load: LoadId,
    ) -> (SubDocumentAttr, String, Option<String>) {
        let document = HtmlDocument::from_markup(html, config).into_inner();
        let title = document
            .find_title_node()
            .map(|n| n.text_content())
            .unwrap_or_default();
        let favicon_url = document.favicon_url();
        (SubDocumentAttr::new(document), title, favicon_url)
    }

    /// Build the document for a loaded page with JavaScript enabled: parse the page
    /// into a `ScriptDocument`, prefetch external script sources through the
    /// browser's net provider (so caching/cookies apply), then execute the
    /// document's scripts.
    #[cfg(feature = "javascript")]
    async fn build_page_document(
        &self,
        html: &str,
        config: DocumentConfig,
        signal: &AbortSignal,
        load: LoadId,
    ) -> (SubDocumentAttr, String, Option<String>) {
        use blitz_dom::Document as _;
        use blitz_vibey_script::ScriptDocument;

        let net_provider = &self.net_provider;
        let mut document = ScriptDocument::from_markup(html, config);
        // These run once they are there, which the page doesn't wait for.
        document.preload_scripts();

        // The `ScriptFetcher` API is synchronous, so prefetch external script
        // sources asynchronously and serve them from memory.
        let requests = {
            let inner = document.inner();
            let urls = document.external_script_urls();
            urls.into_iter()
                .map(|url| inner.build_request(url).signal(signal.clone()))
                .collect()
        };
        let scripts = fetch_scripts(requests, net_provider).await;

        let document = document.with_fetcher(PrefetchedScriptFetcher { scripts });
        #[cfg(feature = "cookies")]
        let document =
            document.with_cookie_provider(PageCookies(Arc::clone(net_provider.cookies())));
        let local_storage = crate::saved_storage::SavedStorage::get().storage();
        let document = document.with_storage(local_storage, self.tab_storage.session.clone());
        let history = Arc::new(PageHistory::new(self.history, load));
        *self.page_history.lock().unwrap() = Some(Arc::clone(&history));
        let mut document = document.with_history(history);
        document.execute_scripts();
        for error in document.take_js_errors() {
            tracing::error!("blitz-vibey-script: {error}");
        }

        let inner = document.inner();
        let title = inner
            .find_title_node()
            .map(|n| n.text_content())
            .unwrap_or_default();
        let favicon_url = inner.favicon_url();
        drop(inner);

        (SubDocumentAttr::new(document), title, favicon_url)
    }
}

/// Fetch scripts, all at the same time. The document still runs them in order.
#[cfg(feature = "javascript")]
async fn fetch_scripts(
    requests: Vec<Request>,
    net_provider: &StdNetProvider,
) -> std::collections::HashMap<Url, blitz_net::Page> {
    let mut responses = std::collections::HashMap::new();
    for request in requests {
        responses.entry(request.url.clone()).or_insert_with(|| {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let callback = Box::new(move |result| drop(sender.send(result)));
            net_provider.fetch_page_with_callback(request, callback);
            receiver
        });
    }

    let mut scripts = std::collections::HashMap::new();
    for (url, response) in responses {
        match response.await {
            Ok(Ok(page)) => {
                scripts.insert(url, page);
            }
            Ok(Err(err)) => tracing::error!("Failed to fetch script {url}: {err:?}"),
            Err(_) => tracing::error!("Failed to fetch script {url}"),
        }
    }
    scripts
}

/// Gives scripts access to the cookies that requests are sent with, except for those which are
/// `HttpOnly`.
#[cfg(all(feature = "javascript", feature = "cookies"))]
struct PageCookies(Arc<blitz_net::CookieJar>);

#[cfg(all(feature = "javascript", feature = "cookies"))]
impl blitz_vibey_script::CookieProvider for PageCookies {
    fn cookies(&self, url: &Url) -> String {
        self.0.script_cookies(url)
    }

    fn set_cookie(&mut self, url: &Url, cookie: &str) {
        self.0.set_script_cookie(url, cookie);
    }
}

/// A [`blitz_vibey_script::ScriptFetcher`] which serves prefetched script sources from
/// memory, falling back to the default fetcher (`file:` and `data:` URLs)
#[cfg(feature = "javascript")]
use blitz_dom::encoding::{Encoding, decode_text};

#[cfg(feature = "javascript")]
struct PrefetchedScriptFetcher {
    scripts: std::collections::HashMap<Url, blitz_net::Page>,
}

#[cfg(feature = "javascript")]
impl blitz_vibey_script::ScriptFetcher for PrefetchedScriptFetcher {
    fn fetch(&self, url: &Url) -> Result<String, blitz_vibey_script::FetchError> {
        self.fetch_text(url, blitz_dom::encoding::UTF_8)
    }

    fn fetch_text(
        &self,
        url: &Url,
        fallback: &'static Encoding,
    ) -> Result<String, blitz_vibey_script::FetchError> {
        if let Some(page) = self.scripts.get(url) {
            let content_type = page.content_type.as_deref();
            return Ok(decode_text(&page.bytes, content_type, fallback).into_owned());
        }
        blitz_vibey_script::DefaultScriptFetcher.fetch_text(url, fallback)
    }

    fn bytes_of_text(&self, url: &Url) -> Option<Vec<u8>> {
        Some(self.scripts.get(url)?.bytes.to_vec())
    }

    fn fetch_bytes(&self, url: &Url) -> Result<Vec<u8>, blitz_vibey_script::FetchError> {
        // `fetch()` gets scripts over the network, along with their headers.
        blitz_vibey_script::DefaultScriptFetcher.fetch_bytes(url)
    }
}

#[cfg(all(test, feature = "javascript"))]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    #[test]
    fn scripts_are_fetched_at_the_same_time() {
        const COUNT: usize = 4;
        #[cfg(feature = "graviola")]
        let _ = rustls_graviola::default_provider().install_default();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base: Url = format!("http://{}/", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        // This only responds once it has got all requests.
        let server = std::thread::spawn(move || {
            let requests: Vec<_> = (0..COUNT)
                .map(|_| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = [0; 4096];
                    let len = stream.read(&mut request).unwrap();
                    let request = String::from_utf8_lossy(&request[..len]).into_owned();
                    let path = request.split(' ').nth(1).unwrap().to_string();
                    (stream, path)
                })
                .collect();
            for (mut stream, path) in requests {
                let status = if path == "/0" {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let len = path.len();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{path}"
                )
                .unwrap();
            }
        });

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let scripts = runtime.block_on(async {
            // One of them twice
            let urls = (0..COUNT).chain([1]);
            let requests = urls
                .map(|i| Request::get(base.join(&i.to_string()).unwrap()))
                .collect();
            let provider = StdNetProvider::new(None);
            let fetch = fetch_scripts(requests, &provider);
            let timeout = std::time::Duration::from_secs(10);
            tokio::time::timeout(timeout, fetch).await.unwrap()
        });
        server.join().unwrap();
        assert_eq!(scripts.len(), COUNT - 1);
        assert_eq!(&*scripts[&base.join("3").unwrap()].bytes, b"/3");
    }
}
