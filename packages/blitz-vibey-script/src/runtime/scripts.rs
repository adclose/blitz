//! When the `<script>` elements of a document run, and loading what they need.
//!
//! Classic scripts in the markup run in order, before anything else. All other scripts are a
//! [`Job`] until they have been loaded, which may take a while: see [`Order`].
//! <https://html.spec.whatwg.org/#prepare-the-script-element>

use blitz_dom::csp::{Inline, InlineKind, Purpose, matches_integrity, nonce_of};
use blitz_dom::encoding::{Encoding, decode_text};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::task::Waker;
use std::time::Duration;

use blitz_dom::{BaseDocument, NodeId};
use blitz_traits::net::{
    Bytes, CredentialsMode, NetHandler, RedirectMode, Request, RequestMode, ScriptRequest,
};
use url::Url;

use super::modules::ModuleError;
use super::{ScriptRuntime, events::report_js_error};
use crate::fetch::{FetchError, ScriptFetcher, document_may_load, fetch_checked};
use crate::frames::Frame;
use crate::state::{DomCtx, ReadyState};

/// How long the page may be blocked if a module is missing that should have been loaded
const MAX_BLOCKING_TIME: Duration = Duration::from_secs(60);

/// The source of a script, or why it can't be loaded
pub(crate) type SourceResult = Result<String, String>;

/// How a request for a source has started
pub(crate) enum SourceRequest {
    Done(SourceResult),
    /// The result will be in [`Sources::take`] under this number.
    Pending(u64),
}

/// What has arrived for a request
struct Source {
    bytes: Bytes,
    content_type: Option<String>,
}

/// What requests share with the threads that they complete on
#[derive(Default)]
struct Shared {
    completed: Mutex<Vec<(u64, Result<Source, String>)>>,
    has_completed: Condvar,
    waker: Mutex<Arc<Mutex<Option<Waker>>>>,
}

impl Shared {
    fn complete(&self, id: u64, result: Result<Source, String>) {
        self.completed.lock().unwrap().push((id, result));
        self.has_completed.notify_all();
        if let Some(waker) = self.waker.lock().unwrap().lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }
}

struct SourceHandler {
    id: u64,
    shared: Arc<Shared>,
}

impl NetHandler for SourceHandler {
    fn bytes(self: Box<Self>, resolved_url: String, bytes: Bytes) {
        self.response(resolved_url, None, bytes);
    }

    fn response(
        self: Box<Self>,
        _resolved_url: String,
        content_type: Option<String>,
        bytes: Bytes,
    ) {
        let source = Source {
            bytes,
            content_type,
        };
        self.shared.complete(self.id, Ok(source));
    }

    fn error(self: Box<Self>, _url: String, error: String) {
        self.shared.complete(self.id, Err(error));
    }
}

/// Loads the sources of scripts, from the document's [`ScriptFetcher`] or else over the network.
pub(crate) struct Sources {
    doc: Rc<RefCell<BaseDocument>>,
    base_url: Option<Url>,
    origin: url::Origin,
    fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    shared: Arc<Shared>,
    next_id: Cell<u64>,
    arrived: RefCell<HashMap<u64, SourceResult>>,
    /// Those of the requests that aren't always for UTF-8
    encodings: RefCell<HashMap<u64, &'static Encoding>>,
    /// What has to match the responses
    integrities: RefCell<HashMap<u64, String>>,
}

impl Sources {
    pub fn new(frame: &Frame, fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>) -> Self {
        Self {
            doc: Rc::clone(&frame.doc),
            base_url: frame.base_url.clone(),
            origin: frame.origin.clone(),
            fetcher,
            shared: Arc::default(),
            next_id: Cell::new(0),
            arrived: RefCell::default(),
            encodings: RefCell::default(),
            integrities: RefCell::default(),
        }
    }

    /// `waker` wakes the event loop, so that it polls the document.
    pub fn set_waker(&self, waker: Arc<Mutex<Option<Waker>>>) {
        *self.shared.waker.lock().unwrap() = waker;
    }

    /// Start to load a script. Other origins have to allow it with CORS if `needs_cors` is set.
    /// Modules are always UTF-8, so that they have no `encoding`.
    pub fn request(
        &self,
        url: &Url,
        needs_cors: bool,
        encoding: Option<&'static Encoding>,
        purpose: &Purpose<'_>,
    ) -> SourceRequest {
        let blocked = || SourceRequest::Done(Err("the page doesn't allow this script".to_string()));
        let policies = Arc::clone(self.doc.borrow().policies());
        let mut url = url.clone();
        policies.upgrade(&mut url);
        let url = &url;
        if !policies.allows_url(url, purpose) {
            return blocked();
        }
        let result = if document_may_load(self.base_url.as_ref(), url) {
            let fallback = encoding.unwrap_or(encoding_rs::UTF_8);
            let fetcher = self.fetcher.borrow();
            fetch_checked(&**fetcher, url, fallback, purpose.integrity)
        } else {
            Err(FetchError::Forbidden(url.clone()))
        };
        if url.scheme() == "blob" {
            let blob = crate::blob::get(url, Some(&self.origin));
            let code = blob.map(|blob| String::from_utf8_lossy(&blob.bytes).into_owned());
            return SourceRequest::Done(code.ok_or("there is no such blob".to_string()));
        }
        let doc = self.doc.borrow();
        match result {
            Err(FetchError::UnsupportedScheme(_))
                if matches!(url.scheme(), "http" | "https") && !doc.net_provider.is_noop() => {}
            result => return SourceRequest::Done(result.map_err(|error| error.to_string())),
        }

        let id = self.next_id.get();
        self.next_id.set(id + 1);
        if let Some(encoding) = encoding {
            self.encodings.borrow_mut().insert(id, encoding);
        }
        if let Some(integrity) = purpose.integrity {
            let integrity = integrity.to_owned();
            self.integrities.borrow_mut().insert(id, integrity);
        }
        let mut request: Request = doc.build_request(url.clone());
        policies.limit_redirects(&mut request, purpose);
        let shared = Arc::clone(&self.shared);
        if needs_cors {
            let request = ScriptRequest {
                request,
                origin: self.origin.clone(),
                mode: RequestMode::Cors,
                credentials: CredentialsMode::SameOrigin,
                redirect: RedirectMode::Follow,
                may_use_cache: true,
                needs_preflight: false,
                body_sink: None,
            };
            let complete = move |response: Result<blitz_traits::net::ScriptResponse, String>| {
                let result = response.and_then(|response| match response.status {
                    200..=299 => Ok(Source {
                        content_type: response
                            .headers
                            .get("content-type")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned),
                        bytes: response.body,
                    }),
                    status => Err(format!("HTTP status {status}")),
                });
                shared.complete(id, result);
            };
            doc.net_provider
                .fetch_for_script(doc.id(), request, Box::new(complete));
        } else {
            let handler = Box::new(SourceHandler { id, shared });
            doc.net_provider.fetch(doc.id(), request, handler);
        }
        SourceRequest::Pending(id)
    }

    /// Load a script while everything else waits.
    pub fn load(&self, url: &Url, purpose: &Purpose<'_>) -> SourceResult {
        let id = match self.request(url, false, None, purpose) {
            SourceRequest::Done(result) => return result,
            SourceRequest::Pending(id) => id,
        };
        loop {
            if let Some(result) = self.take(id) {
                return result;
            }
            if !self.wait() {
                return Err("it took too long".to_string());
            }
        }
    }

    /// The result of a request, if it is there already
    pub fn take(&self, id: u64) -> Option<SourceResult> {
        let completed = std::mem::take(&mut *self.shared.completed.lock().unwrap());
        self.arrived
            .borrow_mut()
            .extend(completed.into_iter().map(|(id, result)| {
                let encoding = self.encodings.borrow_mut().remove(&id);
                let decode = |source: Source| {
                    let content_type = source
                        .content_type
                        .as_deref()
                        .filter(|_| encoding.is_some());
                    let fallback = encoding.unwrap_or(encoding_rs::UTF_8);
                    decode_text(&source.bytes, content_type, fallback).into_owned()
                };
                let integrity = self.integrities.borrow_mut().remove(&id);
                let result = result.and_then(|source| match integrity {
                    Some(it) if !matches_integrity(&it, &source.bytes) => {
                        Err("it doesn't match its integrity attribute".to_string())
                    }
                    _ => Ok(source),
                });
                (id, result.map(decode))
            }));
        self.arrived.borrow_mut().remove(&id)
    }

    /// Block until another request has completed. Returns `false` if that takes too long.
    pub fn wait(&self) -> bool {
        let completed = self.shared.completed.lock().unwrap();
        let (_completed, timeout) = self
            .shared
            .has_completed
            .wait_timeout_while(completed, MAX_BLOCKING_TIME, |completed| {
                completed.is_empty()
            })
            .unwrap();
        !timeout.timed_out()
    }
}

/// When a script runs that doesn't do so right away
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// Before anything else in the markup that follows it. In the document that is shown, the
    /// embedder loads these up front, so this is only for those in frames.
    Blocking,
    /// As soon as it has been loaded
    Async,
    /// After the scripts like this that were inserted before it
    Inserted,
    /// Once the document has been parsed, in order with the others like this
    Deferred,
}

pub(crate) enum JobSource {
    Loading(u64),
    Classic(SourceResult),
    /// A module at the URL of the job, which the module loader loads
    Module,
    /// A module in the document that hasn't been parsed yet
    InlineModule(String),
    /// A module in the document, whose imports the module loader loads
    ParsedModule(boa_engine::Module),
}

/// A `<script>` that will run once it has been loaded
pub(crate) struct Job {
    node: NodeId,
    url: Option<Url>,
    order: Order,
    source: JobSource,
}

/// How far loading the document has got
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The scripts in the markup that nothing may overtake haven't run yet.
    #[default]
    Parsing,
    /// `DOMContentLoaded` waits for deferred scripts.
    Deferred,
    /// `load` waits for all scripts.
    Loading,
    Complete,
}

/// The scripts of a document that have yet to run
#[derive(Default)]
pub(crate) struct ScriptQueue {
    jobs: Vec<Job>,
    phase: Phase,
}

/// What a `<script>` element says about itself
pub(crate) struct ScriptElement {
    pub node: NodeId,
    pub src: Option<String>,
    pub text: String,
    pub is_module: bool,
    pub is_async: bool,
    pub is_deferred: bool,
    pub needs_cors: bool,
    pub charset: Option<&'static Encoding>,
    nonce: Option<String>,
    /// See [`Purpose::policies`].
    policies: Option<usize>,
    pub integrity: Option<String>,
    /// Whether a script has inserted it, which policies can trust
    pub is_by_script: bool,
}

impl ScriptElement {
    pub fn purpose(&self) -> Purpose<'_> {
        Purpose {
            directive: "script-src-elem",
            nonce: self.nonce.as_deref(),
            is_by_script: self.is_by_script,
            element: Some(self.node),
            policies: self.policies,
            integrity: self.integrity.as_deref(),
        }
    }

    /// Whether code in the document itself may run
    pub fn allows_inline(&self, ctx: &DomCtx) -> bool {
        let doc = ctx.doc.borrow();
        let policies = doc.policies();
        policies.allows_code(&Inline {
            kind: InlineKind::Script,
            text: &self.text,
            nonce: self.nonce.as_deref(),
            element: Some(self.node),
            is_by_script: self.is_by_script,
        })
    }

    /// `None` if this isn't a script that could run
    pub fn new(doc: &BaseDocument, node: NodeId) -> Option<Self> {
        use blitz_dom::local_name;
        let element = doc.get_node(node)?.element_data()?;
        if element.name.local != local_name!("script") {
            return None;
        }
        let is_module =
            crate::script_type::script_kind(element)? == crate::script_type::ScriptKind::Module;
        let has = |name: &str| {
            let mut attrs = element.attrs().iter();
            attrs.any(|attr| &*attr.name.local == name)
        };
        // This is for browsers without modules.
        if !is_module && has("nomodule") {
            return None;
        }
        let src = element.attr(local_name!("src")).map(str::to_string);
        Some(Self {
            node,
            text: doc.get_node(node)?.text_content(),
            is_module,
            is_async: has("async") && (is_module || src.is_some()),
            is_deferred: is_module || (has("defer") && src.is_some()),
            needs_cors: is_module || has("crossorigin"),
            charset: element
                .attr(blitz_dom::LocalName::from("charset"))
                .and_then(|label| Encoding::for_label(label.trim().as_bytes())),
            nonce: nonce_of(element).map(str::to_owned),
            policies: doc.policies().earlier_policies(node),
            integrity: element.attr(local_name!("integrity")).map(str::to_owned),
            is_by_script: false,
            src,
        })
    }

    /// Whether the scripts after this one in the markup have to wait until it has run
    pub fn is_blocking(&self) -> bool {
        !self.is_async && !self.is_deferred
    }
}

impl ScriptQueue {
    /// Whether the document has been loaded, with all scripts that this waits for
    pub fn is_complete(&self) -> bool {
        self.phase == Phase::Complete
    }
}

impl DomCtx {
    pub fn sources(&self) -> Rc<Sources> {
        let state = self.state.borrow();
        Rc::clone(state.sources.as_ref().expect("not initialised"))
    }

    /// What URLs are relative to: the URL of the document, unless it has a `<base>` element
    pub(crate) fn base_url(&self) -> Option<Url> {
        self.frame.base_url.as_ref()?;
        Some(self.doc.borrow().base_url().clone())
    }

    pub(crate) fn resolve_url(&self, url: &str) -> Option<Url> {
        match self.base_url() {
            Some(base) => base.join(url).ok(),
            None => Url::parse(url).ok(),
        }
    }

    /// The URL of a script, which policies can make secure
    pub(crate) fn resolve_script_url(&self, src: &str) -> Option<Url> {
        let mut url = self.resolve_url(src)?;
        self.doc.borrow().policies().upgrade(&mut url);
        Some(url)
    }

    /// Load a script, and run it later.
    pub(crate) fn queue_script(&self, script: ScriptElement, order: Order) {
        let url = script.src.as_ref().map(|src| self.resolve_url(src));
        let encoding = script.charset.unwrap_or(self.doc.borrow().encoding());
        if script.is_module && script.nonce.is_some() {
            if let Some(loader) = &self.state.borrow().module_loader {
                loader.set_nonce(script.nonce.clone());
            }
        }
        let is_blocked = script.src.is_none() && !script.allows_inline(self);
        let source = match &url {
            None if is_blocked => JobSource::Classic(Ok(String::new())),
            None if !script.is_module => JobSource::Classic(Ok(script.text.clone())),
            None => JobSource::InlineModule(script.text.clone()),
            Some(None) => JobSource::Classic(Err("the URL is invalid".to_string())),
            Some(Some(url)) if script.is_module => {
                let policies = Arc::clone(self.doc.borrow().policies());
                match policies.allows_url(url, &script.purpose()) {
                    true => JobSource::Module,
                    false => JobSource::Classic(Err("the page doesn't allow it".to_string())),
                }
            }
            Some(Some(url)) => match self.sources().request(
                url,
                script.needs_cors,
                Some(encoding),
                &script.purpose(),
            ) {
                SourceRequest::Done(result) => JobSource::Classic(result),
                SourceRequest::Pending(id) => JobSource::Loading(id),
            },
        };
        let mut state = self.state.borrow_mut();
        state.scripts.jobs.push(Job {
            node: script.node,
            url: url.flatten(),
            order,
            source,
        });
        // There may be something to do right away.
        state.wake();
    }
}

impl ScriptRuntime {
    pub fn set_phase(&mut self, phase: Phase) {
        self.ctx.state.borrow_mut().scripts.phase = phase;
    }

    /// Run the scripts that have been loaded, and tell scripts how far the document is.
    /// Returns `true` if any JavaScript was run.
    pub fn run_loaded_scripts(&mut self) -> bool {
        let mut ran = false;
        loop {
            self.load_modules();
            let imports = self.module_loader.take_loaded_imports();
            if !imports.is_empty() {
                ran = true;
                for job in imports {
                    self.context.enqueue_job(job.into());
                }
                self.run_jobs("import()");
                continue;
            }
            self.report_module_errors();
            if let Some(job) = self.next_job() {
                ran = true;
                self.run_job(job);
                continue;
            }
            let (phase, is_waiting) = {
                let state = self.ctx.state.borrow();
                let mut jobs = state.scripts.jobs.iter();
                let is_waiting = match state.scripts.phase {
                    // Otherwise, `execute_scripts` ends this phase.
                    Phase::Parsing if self.ctx.frame.is_in_frame() => {
                        jobs.any(|job| job.order == Order::Blocking)
                    }
                    Phase::Deferred => jobs.any(|job| job.order == Order::Deferred),
                    Phase::Loading => jobs.next().is_some() || self.ctx.frame.has_loading_frames(),
                    Phase::Parsing | Phase::Complete => true,
                };
                (state.scripts.phase, is_waiting)
            };
            if is_waiting {
                return ran;
            }
            ran = true;
            if phase == Phase::Parsing {
                self.set_ready_state(ReadyState::Interactive);
                self.set_phase(Phase::Deferred);
            } else if phase == Phase::Deferred {
                self.set_phase(Phase::Loading);
                self.dispatch_document_event("DOMContentLoaded");
            } else {
                self.set_phase(Phase::Complete);
                self.set_ready_state(ReadyState::Complete);
                self.dispatch_window_event("load");
            }
        }
    }

    /// Whether a script waits only for its turn, not for the network
    pub fn has_loaded_scripts(&self) -> bool {
        if self.module_loader.has_loaded_imports() {
            return true;
        }
        let state = self.ctx.state.borrow();
        let mut jobs = state.scripts.jobs.iter();
        jobs.any(|job| match &job.source {
            JobSource::Loading(_) => false,
            JobSource::Classic(_) | JobSource::InlineModule(_) => true,
            JobSource::Module => job
                .url
                .as_ref()
                .is_none_or(|url| self.module_loader.is_new_or_loaded(url)),
            JobSource::ParsedModule(module) => self.module_loader.has_imports(module),
        })
    }

    /// Get on with the modules that jobs need.
    fn load_modules(&mut self) {
        self.module_loader.process_arrived(&mut self.context);
        loop {
            let mut state = self.ctx.state.borrow_mut();
            let mut jobs = state.scripts.jobs.iter_mut();
            let Some(job) = jobs.find(|job| matches!(job.source, JobSource::InlineModule(_)))
            else {
                break;
            };
            let JobSource::InlineModule(text) =
                std::mem::replace(&mut job.source, JobSource::Module)
            else {
                break;
            };
            let node = job.node;
            drop(state);
            // It resolves its imports against the document base URL.
            let base_url = self.ctx.base_url();
            let source = match self.parse_module(&text, base_url.as_ref()) {
                Ok(module) => {
                    self.module_loader.request_imports(&module);
                    JobSource::ParsedModule(module)
                }
                Err(error) => {
                    let ctx = self.ctx.clone();
                    let what = "<inline module>";
                    report_js_error(&ctx, &mut self.context, what, &error);
                    JobSource::Classic(Ok(String::new()))
                }
            };
            let mut state = self.ctx.state.borrow_mut();
            let mut jobs = state.scripts.jobs.iter_mut();
            if let Some(job) = jobs.find(|job| job.node == node) {
                job.source = source;
            }
        }
        let urls: Vec<Url> = {
            let state = self.ctx.state.borrow();
            let jobs = state.scripts.jobs.iter();
            jobs.filter(|job| matches!(job.source, JobSource::Module))
                .filter_map(|job| job.url.clone())
                .collect()
        };
        for url in urls {
            self.module_loader.request(&url);
        }
        self.module_loader.process_arrived(&mut self.context);
    }

    /// Take the next job out of the queue that can and may run now.
    fn next_job(&mut self) -> Option<Job> {
        let sources = self.ctx.sources();
        let mut state = self.ctx.state.borrow_mut();
        let queue = &mut state.scripts;
        let mut must_wait = [
            (Order::Blocking, false),
            (Order::Async, false),
            (Order::Inserted, false),
            (Order::Deferred, queue.phase == Phase::Parsing),
        ];
        let index = queue.jobs.iter_mut().position(|job| {
            if let JobSource::Loading(id) = job.source
                && let Some(result) = sources.take(id)
            {
                job.source = JobSource::Classic(result);
            }
            let is_ready = match &job.source {
                JobSource::Loading(_) | JobSource::InlineModule(_) => false,
                JobSource::Classic(_) => true,
                JobSource::Module => {
                    let url = job.url.as_ref();
                    url.is_none_or(|url| self.module_loader.is_loaded(url))
                }
                JobSource::ParsedModule(module) => self.module_loader.has_imports(module),
            };
            let (order, must_wait) = must_wait
                .iter_mut()
                .find(|(order, _)| *order == job.order)
                .expect("all are there");
            let may_run = is_ready && !*must_wait;
            *must_wait |= *order != Order::Async && !may_run;
            may_run
        })?;
        Some(queue.jobs.remove(index))
    }

    fn run_job(&mut self, job: Job) {
        let Job {
            node, url, source, ..
        } = job;
        let is_external = url.is_some();
        let kind = match source {
            JobSource::Classic(_) => "<inline script>",
            _ => "<inline module>",
        };
        let description = url.as_ref().map_or(kind, Url::as_str);
        let description = description.to_string();
        // HTML named element access: elements with ids are exposed as globals
        self.sync_named_element_globals();
        let error = match source {
            JobSource::Classic(Ok(code)) => {
                self.run_classic(node, &code, &description);
                None
            }
            JobSource::Classic(Err(error)) => Some(error),
            JobSource::ParsedModule(module) => match self.module_loader.import_error(&module) {
                Some(error) => Some(error),
                None => {
                    self.eval_module(&module, &description);
                    None
                }
            },
            JobSource::Module => match url.as_ref().and_then(|url| self.module_loader.get(url)) {
                Some(Ok(module)) => match self.module_loader.import_error(&module) {
                    Some(error) => Some(error),
                    None => {
                        self.eval_module(&module, &description);
                        None
                    }
                },
                Some(Err(ModuleError::Failed(error))) => Some(error),
                Some(Err(ModuleError::Thrown(error))) => {
                    let ctx = self.ctx.clone();
                    report_js_error(&ctx, &mut self.context, &description, &error);
                    None
                }
                None => Some("the module is missing".to_string()),
            },
            JobSource::Loading(_) | JobSource::InlineModule(_) => return,
        };
        if let Some(error) = &error {
            self.record_script_error(&description, error);
        }
        if error.is_some() || is_external {
            let name = if error.is_some() { "error" } else { "load" };
            self.dispatch_script_event(node, name);
        }
    }

    pub fn record_script_error(&mut self, script: &str, error: &str) {
        let message = format!("failed to fetch script {script}: {error}");
        #[cfg(feature = "tracing")]
        tracing::error!("blitz-vibey-script: {message}");
        self.ctx.state.borrow_mut().record_error(message);
    }

    /// Run a classic script as `document.currentScript`.
    pub fn run_classic(&mut self, node: NodeId, code: &str, description: &str) {
        let previous = self.ctx.set_current_script(node);
        self.eval_internal(code, description);
        self.ctx.state.borrow_mut().current_script = previous;
        self.run_jobs(description);
    }
}
