//! `Worker`: scripts that run on a thread of their own
//!
//! A worker has an empty document, from which it gets its timers, requests and so on. Its scripts
//! can't see that. Messages go to the [`ChannelInbox`] of the other side.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context as TaskContext, Wake, Waker};
use std::time::Duration;

use blitz_dom::csp::{DocumentPolicies, Purpose};
use blitz_dom::{Document as _, DocumentConfig};
use blitz_traits::net::NetProvider;
use boa_engine::object::JsObject;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, Source};
use boa_runtime::store::JsValueStore;

use crate::channels::ChannelInbox;
use crate::dom::{NativeFnPtr, dom_ctx, dom_exception, js_str, to_rust_string};
use crate::fetch::ScriptFetcher;
use crate::state::DomCtx;
use crate::{ScriptDocument, Storage};

/// The functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    create,
    post,
    terminate,
    set_enter_callback,
    post_to_parent,
    close,
    import_script,
];

/// More workers of a document than this can't run at the same time.
const MAX_WORKERS: usize = 64;
/// Scripts can call themselves about as deeply as on the main thread.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// Wakes the thread of a worker.
#[derive(Default)]
struct Signal {
    is_set: Mutex<bool>,
    changed: Condvar,
    is_terminated: AtomicBool,
}

impl Signal {
    fn set(&self) {
        *self.is_set.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    fn wait(&self, timeout: Option<Duration>) {
        let is_set = self.is_set.lock().unwrap_or_else(PoisonError::into_inner);
        // Without a timer, this only makes up for wakeups that got lost.
        let timeout = timeout.unwrap_or(Duration::from_secs(60));
        let waited = self
            .changed
            .wait_timeout_while(is_set, timeout, |is_set| !*is_set);
        let (mut is_set, _) = waited.unwrap_or_else(PoisonError::into_inner);
        *is_set = false;
    }
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.set();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.set();
    }
}

/// What the document that has started a worker has of it
pub(crate) struct Worker {
    inbox: Arc<ChannelInbox>,
    signal: Arc<Signal>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.signal.is_terminated.store(true, Ordering::SeqCst);
        self.signal.set();
    }
}

/// The workers of a document by their port, which end when this is dropped
#[derive(Default)]
pub(crate) struct Workers(HashMap<u64, Worker>);

/// What a worker has of the document that has started it
#[derive(Default)]
pub(crate) struct Parent {
    link: Option<Link>,
    is_closed: bool,
    /// Turns the globals of a document into those of a worker
    enter_callback: Option<JsObject>,
}

#[derive(Clone)]
struct Link {
    inbox: Arc<ChannelInbox>,
    port: u64,
    origin: Arc<str>,
}

/// What a worker is started with
struct Setup {
    html: String,
    base_url: String,
    name: String,
    net_provider: Arc<dyn NetProvider>,
    policies: DocumentPolicies,
    fetcher: Option<Box<dyn ScriptFetcher + Send>>,
    storage: Storage,
    inbox: Arc<ChannelInbox>,
    signal: Arc<Signal>,
    link: Link,
}

/// `(url, isModule, name)`: the number of the port of the new worker
fn create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let input = to_rust_string(args.get_or_undefined(0), context)?;
    let is_module = args.get_or_undefined(1).to_boolean();
    let name = to_rust_string(args.get_or_undefined(2), context)?;
    let Some(url) = ctx.resolve_url(&input) else {
        let message = format!("\"{input}\" is not a valid URL");
        return Err(dom_exception(context, "SyntaxError", &message));
    };
    let frame = &ctx.frame;
    let is_allowed = match url.scheme() {
        "data" => true,
        "file" => frame.may_read_files,
        _ => frame.origin.is_tuple() && url.origin() == frame.origin,
    };
    if !is_allowed {
        let message = "A worker can't run a script of another origin";
        return Err(dom_exception(context, "SecurityError", message));
    }
    let purpose = Purpose {
        is_by_script: true,
        ..Purpose::new("worker-src")
    };
    let policies = Arc::clone(ctx.doc.borrow().policies());
    if !policies.allows_url(&url, &purpose) {
        return Ok(JsValue::null());
    }
    let page = ctx.page()?;
    let port = page.next_port.get();
    page.next_port.set(port + 1);
    if ctx.state.borrow().workers.0.len() >= MAX_WORKERS {
        return Err(JsNativeError::error()
            .with_message("There are too many workers")
            .into());
    }

    let signal = Arc::new(Signal::default());
    let waker = Waker::from(Arc::clone(&signal));
    let inbox = Arc::new(ChannelInbox::new(Arc::new(Mutex::new(Some(waker)))));
    // The document of the worker has the origin of the page, as blobs do.
    let base_url = match url.scheme() {
        "data" | "blob" => ctx.base_url().map(String::from),
        _ => Some(url.to_string()),
    };
    let source = html_escape(url.as_str());
    let kind = if is_module { "type=module " } else { "" };
    let setup = Setup {
        html: format!("<script {kind}src=\"{source}\"></script>"),
        base_url: base_url.unwrap_or_else(|| "about:blank".to_string()),
        name,
        net_provider: Arc::clone(&ctx.doc.borrow().net_provider),
        // The other workers have those of their own.
        policies: match url.scheme() {
            "data" | "blob" => policies.inherit(),
            _ => DocumentPolicies::default(),
        },
        fetcher: page.fetcher.borrow().for_worker(),
        storage: page.local_storage.borrow().clone(),
        inbox: Arc::clone(&inbox),
        signal: Arc::clone(&signal),
        link: Link {
            inbox: Arc::clone(&ctx.state.borrow().channel_inbox),
            port,
            origin: frame.origin.ascii_serialization().into(),
        },
    };
    std::thread::Builder::new()
        .name("blitz-worker".to_string())
        .stack_size(STACK_SIZE)
        .spawn(move || run(setup))
        .map_err(|error| {
            JsNativeError::error().with_message(format!("The worker can't be started: {error}"))
        })?;
    let worker = Worker { inbox, signal };
    ctx.state.borrow_mut().workers.0.insert(port, worker);
    Ok(JsValue::from(port as f64))
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;")
}

/// The port that messages of the parent are for, on the side of the worker
const OWN_PORT: u64 = 0;

/// The thread of a worker
fn run(setup: Setup) {
    let Setup {
        html,
        base_url,
        name,
        net_provider,
        policies,
        fetcher,
        storage,
        inbox,
        signal,
        link,
    } = setup;
    let config = DocumentConfig {
        base_url: Some(base_url),
        net_provider: Some(net_provider),
        policies: Arc::new(policies),
        ..DocumentConfig::default()
    };
    let document = ScriptDocument::from_html(&html, config).without_timer_thread();
    let mut document = document.with_storage(storage, Storage::new());
    if let Some(fetcher) = fetcher {
        *document.page().fetcher.borrow_mut() = fetcher;
    }
    let ctx = document.ctx().clone();
    let enter = {
        let mut state = ctx.state.borrow_mut();
        state.channel_inbox = inbox;
        state.parent.link = Some(link.clone());
        state.parent.enter_callback.take()
    };
    if let Some(enter) = enter {
        let context = document.context();
        let args = [js_str(&name)];
        if let Err(error) = enter.call(&JsValue::undefined(), &args, context) {
            crate::runtime::report_js_error(&ctx, context, "<blitz-worker>", &error);
        }
    }

    let waker = Waker::from(Arc::clone(&signal));
    let is_over =
        || signal.is_terminated.load(Ordering::SeqCst) || ctx.state.borrow().parent.is_closed;
    while !is_over() {
        document.poll(Some(TaskContext::from_waker(&waker)));
        for error in document.take_js_errors() {
            link.report_error(&error, document.context());
        }
        if is_over() {
            break;
        }
        let now = document.clock_now();
        let timeout = document.next_timer_deadline();
        let timeout = timeout.map(|deadline| deadline - now);
        if timeout != Some(Duration::ZERO) {
            signal.wait(timeout);
        }
    }
}

impl Link {
    fn report_error(&self, error: &str, context: &mut Context) {
        let message = JsValue::from(JsString::from(error));
        if let Ok(message) = JsValueStore::try_from_js(&message, context, Vec::new()) {
            self.inbox
                .add(self.port, message, Arc::clone(&self.origin), true);
        }
    }
}

/// `(worker, data)`
fn post(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let port = args.get_or_undefined(0).to_number(context)? as u64;
    let data = JsValueStore::try_from_js(args.get_or_undefined(1), context, Vec::new())?;
    if let Some(worker) = ctx.state.borrow().workers.0.get(&port) {
        worker.inbox.add(OWN_PORT, data, "".into(), false);
    }
    Ok(JsValue::undefined())
}

/// `(worker)`
fn terminate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let port = args.get_or_undefined(0).to_number(context)? as u64;
    ctx.state.borrow_mut().workers.0.remove(&port);
    Ok(JsValue::undefined())
}

/// `(callback)`: `callback(name)` is called if this turns out to be a worker.
fn set_enter_callback(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let callback = args.first().and_then(JsValue::as_object);
    ctx.state.borrow_mut().parent.enter_callback = callback;
    Ok(JsValue::undefined())
}

/// `(data)`: from a worker to the document that has started it
fn post_to_parent(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let data = JsValueStore::try_from_js(args.get_or_undefined(0), context, Vec::new())?;
    let state = ctx.state.borrow();
    if let Some(link) = &state.parent.link
        && !state.parent.is_closed
    {
        link.inbox.add(link.port, data, "".into(), false);
    }
    Ok(JsValue::undefined())
}

/// `()`: the worker ends once the script that is running has ended.
fn close(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    dom_ctx(context)?.state.borrow_mut().parent.is_closed = true;
    Ok(JsValue::undefined())
}

/// `(url)`: load a script and run it, for `importScripts()`
fn import_script(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let input = to_rust_string(args.get_or_undefined(0), context)?;
    let Some(url) = ctx.resolve_url(&input) else {
        let message = format!("\"{input}\" is not a valid URL");
        return Err(dom_exception(context, "SyntaxError", &message));
    };
    let purpose = Purpose {
        is_by_script: true,
        ..Purpose::new("script-src-elem")
    };
    let code = ctx.sources().load(&url, &purpose);
    let code = match code {
        Ok(code) => code,
        Err(error) => {
            let message = format!("{url} can't be loaded: {error}");
            return Err(dom_exception(context, "NetworkError", &message));
        }
    };
    context.eval(Source::from_bytes(&code))?;
    Ok(JsValue::undefined())
}

impl DomCtx {
    /// Whether the document is only there for a worker
    pub fn is_in_worker(&self) -> bool {
        self.state.borrow().parent.link.is_some()
    }
}
