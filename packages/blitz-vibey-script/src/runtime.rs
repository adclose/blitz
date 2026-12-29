//! Runtime construction, script evaluation, and microtask execution.
//!
//! API installation lives in `bootstrap`; event dispatch, timers, module
//! loading, and window/CSS/fetch bindings have separate implementations.

use std::rc::Rc;
use std::sync::Arc;

use boa_engine::context::HostHooks;
use boa_engine::object::builtins::JsPromise;
use boa_engine::realm::Realm;
use boa_engine::{Context, Finalize, JsNativeError, JsResult, JsString, Script, Source, Trace};
use boa_runtime::Console;
use boa_runtime::console::{ConsoleState, Logger};

use crate::frames::{Frame, Page};
use crate::state::{DomCtx, ReadyState};
use bootstrap::{BOOTSTRAP_JS, FRAMES_JS, GEOMETRY_JS};
pub(crate) use events::report_js_error;
pub(crate) use modules::BlitzModuleLoader;
use modules::PageModuleLoader;
use scripts::Sources;

mod bodies;
mod bootstrap;
mod css;
mod events;
pub(crate) use events::{
    EventTarget, dispatch_event, dispatch_event_with, dispatch_load, dispatch_slotchange,
    is_passive_by_default,
};
mod fetch;
pub(crate) use fetch::NetworkRequests;
mod media;
mod modules;
pub(crate) mod scripts;
pub(crate) mod sockets;
mod timers;
pub(crate) use timers::FRAME_INTERVAL;
mod window;

thread_local! {
    /// The scripts that set up a realm. Compiling them takes most of the time of that, so this
    /// happens only once.
    static BOOTSTRAP_SCRIPTS: Vec<Script> = boa_gc::without_collecting(|| {
        let mut context = Context::default();
        let scripts = [BOOTSTRAP_JS, GEOMETRY_JS, FRAMES_JS].map(|code| {
            let script = Script::parse(Source::from_bytes(code), None, &mut context)?;
            script.codeblock(&mut context)?;
            Ok(script)
        });
        let scripts: JsResult<Vec<Script>> = scripts.into_iter().collect();
        scripts.expect("the bootstrap scripts are valid")
    });
}

/// Console logger which routes all console output to the `log` crate at
/// `debug` level (target `js_console`), keeping stdout/stderr clean.
#[derive(Debug, Trace, Finalize)]
struct LogCrateLogger;

impl Logger for LogCrateLogger {
    fn log(&self, msg: String, _state: &ConsoleState, _context: &mut Context) -> JsResult<()> {
        log::debug!(target: "js_console", "{msg}");
        Ok(())
    }

    fn info(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }

    fn warn(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }

    fn error(&self, msg: String, state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        self.log(msg, state, context)
    }
}

/// The [`Context`] of a page. Only the document whose scripts are running has it.
#[derive(Default)]
pub(crate) struct ContextSlot(Option<Box<Context>>);

impl ContextSlot {
    /// Take the context that `other` has.
    pub fn take_from(&mut self, other: &mut Self) {
        self.0 = other.0.take();
    }
}

impl std::ops::Deref for ContextSlot {
    type Target = Context;

    fn deref(&self) -> &Context {
        self.0.as_ref().expect("another document is running")
    }
}

impl std::ops::DerefMut for ContextSlot {
    fn deref_mut(&mut self) -> &mut Context {
        self.0.as_mut().expect("another document is running")
    }
}

/// Asks the policies of a document whether it may run strings as code.
struct PolicyHooks;

impl HostHooks for PolicyHooks {
    fn ensure_can_compile_strings(
        &self,
        _: Realm,
        _: &[JsString],
        body: &JsString,
        _: bool,
        context: &mut Context,
    ) -> JsResult<()> {
        let is_allowed = match crate::dom::current_ctx(context) {
            Some(ctx) => {
                let policies = Arc::clone(ctx.doc.borrow().policies());
                policies.is_empty() || policies.allows_eval(&body.to_std_string_lossy())
            }
            None => true,
        };
        if is_allowed {
            return Ok(());
        }
        let message = "The page doesn't allow to run strings as code";
        Err(JsNativeError::eval().with_message(message).into())
    }
}

pub(crate) struct ScriptRuntime {
    pub context: ContextSlot,
    pub ctx: DomCtx,
    module_loader: Rc<BlitzModuleLoader>,
    /// The modules that haven't finished, and what they are called
    running_modules: Vec<(JsPromise, String)>,
}

impl ScriptRuntime {
    /// The runtime of a page, with a new context
    pub fn new(frame: Rc<Frame>, page: &Page) -> Self {
        // Almost nothing of what this creates is garbage.
        boa_gc::without_collecting(|| Self::with_new_context(frame, page))
    }

    fn with_new_context(frame: Rc<Frame>, page: &Page) -> Self {
        // Share the page's clock with boa so that `Date` observes the same
        // (possibly virtual) time as timers
        let clock = crate::clock::BoaClockAdapter::new(page.clock.clone());
        let mut context = Context::builder()
            .module_loader(Rc::new(PageModuleLoader))
            .clock(Rc::new(clock))
            .host_hooks(Rc::new(PolicyHooks))
            .build()
            .expect("failed to build JS context");
        // The same as `navigator.language`
        context.set_default_locale("en-US");
        let mut runtime = Self::in_realm(Rc::clone(&frame), page, &mut context);
        frame.set_realm(context.realm().clone(), runtime.ctx.clone());
        runtime.context = ContextSlot(Some(Box::new(context)));
        runtime
    }

    /// The runtime of a document, for which the current realm is set up. It doesn't have a
    /// context yet.
    pub fn in_realm(frame: Rc<Frame>, page: &Page, context: &mut Context) -> Self {
        boa_gc::without_collecting(|| Self::set_up(frame, page, context))
    }

    fn set_up(frame: Rc<Frame>, page: &Page, context: &mut Context) -> Self {
        let base_url = frame.base_url.clone();
        let sources = Rc::new(Sources::new(&frame, Rc::clone(&page.fetcher)));
        sources.set_waker(Arc::clone(&page.waker));
        let module_loader = Rc::new(BlitzModuleLoader::new(Rc::clone(&sources), base_url));
        let ctx = DomCtx::new(frame, page.clock.clone(), Arc::clone(&page.waker));
        {
            let mut state = ctx.state.borrow_mut();
            state.fetcher = Some(Rc::clone(&page.fetcher));
            state.sources = Some(sources);
            state.module_loader = Some(Rc::clone(&module_loader));
        }
        context.realm().host_defined_mut().insert(ctx.clone());

        Console::register_with_logger(LogCrateLogger, context).expect("failed to register console");

        // Register boa_runtime's web-API extensions: atob/btoa, TextEncoder/
        // TextDecoder, structuredClone, queueMicrotask, URL and WebAssembly.
        //
        // Deliberately NOT registered:
        // - TimeoutExtension: blitz-vibey-script has its own setTimeout/setInterval/
        //   requestAnimationFrame implementation integrated with the document's
        //   event loop and timer thread
        // - FetchExtension/AbortControllerExtension: fetch should go through
        //   the embedder's net provider, not an internal HTTP client
        boa_runtime::register_extensions(
            (
                boa_runtime::extensions::Base64Extension,
                boa_runtime::extensions::EncodingExtension,
                boa_runtime::extensions::StructuredCloneExtension,
                boa_runtime::extensions::MicrotaskExtension,
                boa_runtime::extensions::UrlExtension,
                boa_runtime::extensions::WebAssemblyExtension,
            ),
            None,
            context,
        )
        .expect("failed to register boa_runtime extensions");

        crate::dom::init_protos(&ctx, context);

        bootstrap::register_globals(&ctx, context);

        // Install JavaScript APIs after the native bindings.
        let scripts = BOOTSTRAP_SCRIPTS.with(Clone::clone);
        for script in scripts {
            let script = script.with_realm(context.realm().clone(), context);
            if let Err(error) = script.and_then(|script| script.evaluate(context)) {
                report_js_error(&ctx, context, "<blitz-bootstrap>", &error);
            }
        }

        Self {
            context: ContextSlot::default(),
            ctx,
            module_loader,
            running_modules: Vec::new(),
        }
    }

    /// Evaluate a script, logging (but not propagating) any uncaught errors,
    /// then drain the microtask queue.
    pub fn eval(&mut self, code: &str, description: &str) {
        self.eval_internal(code, description);
        self.run_jobs(description);
    }

    fn eval_internal(&mut self, code: &str, description: &str) {
        if let Err(error) = self.context.eval(Source::from_bytes(code)) {
            report_js_error(&self.ctx, &mut self.context, description, &error);
        }
    }

    /// Run pending promise jobs (microtasks), and notify mutation observers
    pub fn run_jobs(&mut self, description: &str) {
        run_jobs(&self.ctx, &mut self.context, description);
    }

    /// Set the value exposed as `document.readyState`
    pub fn set_ready_state(&mut self, ready_state: ReadyState) {
        self.ctx.state.borrow_mut().ready_state = ready_state;
    }
}

/// See [`ScriptRuntime::run_jobs`]. No script may be running.
pub(crate) fn run_jobs(ctx: &DomCtx, context: &mut Context, description: &str) {
    loop {
        if let Err(mut error) = context.run_jobs() {
            // All documents share the queue, so this can come from another one, and it can be
            // any object.
            if ctx.frame.is_with_other_origins() {
                let message = "Script error.";
                error = JsNativeError::error().with_message(message).into();
            }
            report_js_error(ctx, context, description, &error);
        }
        crate::dom::custom_elements::run_reactions(context);
        // Usually, a job has notified them.
        if crate::dom::mutation_observer::notify(ctx, context) {
            continue;
        }
        let callbacks = std::mem::take(&mut ctx.state.borrow_mut().after_jobs);
        if callbacks.is_empty() {
            return;
        }
        for callback in callbacks {
            if let Err(error) = callback.call(&boa_engine::JsValue::undefined(), &[], context) {
                report_js_error(ctx, context, description, &error);
            }
        }
    }
}
