//! [`ScriptDocument`]: a [`Document`] implementation with JavaScript support

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Waker};

use blitz_dom::{
    BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, EventDriver, NodeId,
};
use blitz_html::{DocumentHtmlParser, HtmlProvider};
use blitz_traits::events::{DomEvent, UiEvent, UiEventData};
use blitz_traits::time::Timestamp;
use boa_engine::Context;
use url::Url;
use web_time::Instant;

use crate::clock::ScriptClock;
use crate::cookies::CookieProvider;
use crate::event_handler::ScriptEventHandler;
use crate::fetch::{FetchError, ScriptFetcher, document_may_load, fetch_checked};
use crate::frames::{Frame, Page};
use crate::history::SessionHistory;
use crate::runtime::scripts::{Order, Phase, ScriptElement};
use crate::runtime::{FRAME_INTERVAL, ScriptRuntime};
use crate::state::DomCtx;
use crate::storage::Storage;

/// A [`Document`] which executes the JavaScript contained in the document's
/// `<script>` tags, exposing DOM APIs backed by `blitz-dom` to the scripts.
///
/// Construct with [`ScriptDocument::from_html`], then call
/// [`execute_scripts`](ScriptDocument::execute_scripts) (this also happens
/// automatically on the first [`poll`](Document::poll)). UI events pushed via
/// [`handle_ui_event`](Document::handle_ui_event) are dispatched to JavaScript
/// event listeners before Blitz's default actions run.
///
/// Scripts in the `<iframe>` elements of the document run too, as long as it is polled.
pub struct ScriptDocument {
    inner: Rc<RefCell<BaseDocument>>,
    runtime: ScriptRuntime,
    /// Has the documents in `<iframe>` elements too
    page: Rc<Page>,
    frame: Rc<Frame>,
    scripts_executed: bool,
    /// The scripts in the markup that run in order before all others, once they have been found
    blocking_scripts: Option<Vec<ScriptElement>>,

    // Timer wakeups: a background thread which wakes the event loop (via the
    // `Waker` passed to `poll`) when the next JS timer is due.
    timer_thread: Option<Sender<Instant>>,
    timer_thread_enabled: bool,
}

impl ScriptDocument {
    /// Parse HTML into a [`ScriptDocument`], without sniffing for XML/XHTML.
    ///
    /// Note: this does *not* execute any scripts yet. Call
    /// [`execute_scripts`](Self::execute_scripts) to do so (or rely on the
    /// first `poll` doing it automatically).
    pub fn from_html(html: &str, config: DocumentConfig) -> Self {
        Self::parse_with(html, config, DocumentHtmlParser::parse_into_mutator)
    }

    /// Parse HTML or XML (XHTML) into a [`ScriptDocument`], sniffing the content to
    /// decide between HTML and XML parsing.
    ///
    /// Note: this does *not* execute any scripts yet. Call
    /// [`execute_scripts`](Self::execute_scripts) to do so (or rely on the
    /// first `poll` doing it automatically).
    pub fn from_markup(markup: &str, config: DocumentConfig) -> Self {
        Self::parse_with(
            markup,
            config,
            DocumentHtmlParser::parse_markup_into_mutator,
        )
    }

    fn parse_with(
        content: &str,
        mut config: DocumentConfig,
        parse: impl for<'a, 'd> Fn(&'a mut blitz_dom::DocumentMutator<'d>, &str),
    ) -> Self {
        if config.html_parser_provider.is_none() {
            config.html_parser_provider = Some(Arc::new(HtmlProvider));
        }

        let mut doc = BaseDocument::new(config);
        doc.attributes_set_control_state = false;
        doc.keep_clicked_fragments();
        let mut mutr = doc.mutate();
        parse(&mut mutr, content);
        drop(mutr);

        Self::from_base_document(doc)
    }

    /// Wrap an already-parsed [`BaseDocument`] in a [`ScriptDocument`] without
    /// reparsing the HTML.
    ///
    /// The base URL for resolving external script sources is taken from the
    /// document ([`BaseDocument::base_url`]).
    ///
    /// Note: for `innerHTML` support the document must have been created with
    /// an HTML parser provider (e.g. `blitz_html::HtmlProvider`) set in its
    /// [`DocumentConfig`].
    pub fn from_base_document(doc: BaseDocument) -> Self {
        // Start the script clock at the document's frame time, so that timers and `Date`
        // run on the same timeline as the document's animations
        let page = Page::new(ScriptClock::new(doc.frame_time()));
        let inner = Rc::new(RefCell::new(doc));
        let frame = page.add(Rc::clone(&inner), None);
        let runtime = ScriptRuntime::new(Rc::clone(&frame), &page);
        Self::with_runtime(page, frame, runtime)
    }

    /// The scripts of a document in an `<iframe>`, for which the current realm is set up. It only
    /// has a JavaScript context while it is running.
    pub(crate) fn in_frame(frame: Rc<Frame>, context: &mut Context) -> Self {
        let page = frame.page.upgrade().expect("it is part of a page");
        let runtime = ScriptRuntime::in_realm(Rc::clone(&frame), &page, context);
        Self::with_runtime(page, frame, runtime).without_timer_thread()
    }

    fn with_runtime(page: Rc<Page>, frame: Rc<Frame>, runtime: ScriptRuntime) -> Self {
        Self {
            inner: Rc::clone(&frame.doc),
            runtime,
            page,
            frame,
            scripts_executed: false,
            blocking_scripts: None,
            timer_thread: None,
            timer_thread_enabled: true,
        }
    }

    pub(crate) fn page(&self) -> &Rc<Page> {
        &self.page
    }

    pub(crate) fn ctx(&self) -> &DomCtx {
        &self.runtime.ctx
    }

    pub(crate) fn run_jobs(&mut self) {
        self.runtime.run_jobs("microtasks");
    }

    pub(crate) fn context(&mut self) -> &mut Context {
        &mut self.runtime.context
    }

    pub(crate) fn borrow_context_of(&mut self, other: &mut Self) {
        self.runtime.context.take_from(&mut other.runtime.context);
    }

    /// Tell the `<iframe>` at `element` that its document has been loaded.
    pub(crate) fn report_loaded_frame(&mut self, element: NodeId) {
        self.runtime.dispatch_script_event(element, "load");
        // The document may have waited for this.
        self.runtime.run_loaded_scripts();
    }

    /// Disable the background timer thread which wakes the event loop (via the
    /// `Waker` passed to `poll`) when the next JS timer is due.
    ///
    /// Useful for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll), and therefore don't need wakeups.
    pub fn without_timer_thread(mut self) -> Self {
        self.timer_thread_enabled = false;
        self
    }

    /// Switch the document's clock (which drives JS timer deadlines and
    /// `Date`) to virtual time: time stops at the document's current frame time
    /// and only advances via
    /// [`advance_clock_to`](Self::advance_clock_to).
    ///
    /// Intended for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll): instead of sleeping until the
    /// next deadline they can jump the clock straight to it, preserving timer
    /// ordering without wall-clock waiting. Should be combined with
    /// [`without_timer_thread`](Self::without_timer_thread) (the timer thread
    /// sleeps in real time).
    pub fn with_virtual_time(self) -> Self {
        let now = self.inner().frame_time();
        self.runtime.ctx.state.borrow().clock.make_virtual(now);
        self
    }

    /// The current time according to the document's clock (virtual or real)
    pub fn clock_now(&self) -> Timestamp {
        self.runtime.ctx.state.borrow().clock.now()
    }

    /// Advance a virtual clock to `deadline` (never backwards). Does nothing
    /// unless [`with_virtual_time`](Self::with_virtual_time) was used.
    pub fn advance_clock_to(&mut self, deadline: Timestamp) {
        self.runtime.ctx.state.borrow().clock.advance_to(deadline);
    }

    /// Override the [`ScriptFetcher`] used to load external (`src="..."`) scripts
    /// and ES module imports. The default fetcher supports `file:` and `data:` URLs.
    pub fn with_fetcher(self, fetcher: impl ScriptFetcher) -> Self {
        *self.page.fetcher.borrow_mut() = Box::new(fetcher);
        self
    }

    /// Start to load the `<script>` elements that don't block others: those with `async` or `defer`,
    /// and modules. They run at the earliest after [`execute_scripts`](Self::execute_scripts) has
    /// been called, which does this itself if it hasn't been done.
    ///
    /// Embedders that prefetch the [other scripts](Self::external_script_urls) can call this
    /// before, so that all of them are loaded at the same time. This only makes sense if the
    /// document has a network provider.
    pub fn preload_scripts(&mut self) {
        if self.blocking_scripts.is_some() {
            return;
        }
        let scripts = self.collect_scripts();
        let ctx = &self.runtime.ctx;
        // Claimed up front, so a parser-inserted script that a script moves is not run again when reinserted
        let nodes = scripts.iter().map(|script| script.node);
        ctx.state.borrow_mut().started_scripts.extend(nodes);

        let (blocking, others) = scripts.into_iter().partition(|script| script.is_blocking());
        self.blocking_scripts = Some(blocking);
        for script in others {
            let order = if script.is_async {
                Order::Async
            } else {
                Order::Deferred
            };
            ctx.queue_script(script, order);
        }
    }

    /// Override the [`CookieProvider`] behind `document.cookie`. The default keeps
    /// cookies in memory for this document only.
    pub fn with_cookie_provider(self, provider: impl CookieProvider) -> Self {
        *self.page.cookies.borrow_mut() = Box::new(provider);
        self
    }

    /// Use these for `localStorage` and `sessionStorage`. By default, both only last as long as this
    /// document, and nothing else shares them.
    pub fn with_storage(self, local: Storage, session: Storage) -> Self {
        *self.page.local_storage.borrow_mut() = local;
        *self.page.session_storage.borrow_mut() = session;
        self
    }

    /// Use the session history of a browser for the page. By default, documents only know the
    /// entries that they have added themselves.
    pub fn with_history(self, history: Arc<dyn SessionHistory>) -> Self {
        {
            let mut state = self.runtime.ctx.state.borrow_mut();
            if let Some(inbox) = &state.history_inbox {
                history.connect(Arc::clone(inbox));
            }
            state.history = Some(history);
        }
        self
    }

    /// Execute the document's `<script>` elements, then fire the `DOMContentLoaded` and `load`
    /// events.
    ///
    /// Scripts that the network provider still loads, and the events which have to wait for
    /// them, follow when the document is [polled](Document::poll).
    ///
    /// Does nothing if scripts have already been executed.
    pub fn execute_scripts(&mut self) {
        if self.scripts_executed {
            return;
        }
        self.scripts_executed = true;

        self.preload_scripts();
        for script in self.blocking_scripts.take().unwrap_or_default() {
            // HTML named element access: elements with ids are exposed as globals
            self.runtime.sync_named_element_globals();
            let Some(src) = &script.src else {
                if !script.allows_inline(&self.runtime.ctx) {
                    continue;
                }
                self.runtime
                    .run_classic(script.node, &script.text, "<inline script>");
                continue;
            };
            let policies = Arc::clone(self.inner.borrow().policies());
            let (description, result) = match self.runtime.ctx.resolve_script_url(src) {
                None => (src.clone(), Err("the URL is invalid".to_string())),
                Some(url) if !policies.allows_url(&url, &script.purpose()) => {
                    let error = "the page doesn't allow this script";
                    (url.to_string(), Err(error.to_string()))
                }
                Some(url) => {
                    // Embedders load the scripts of a page ahead, but nobody does for a worker.
                    let is_own = url.scheme() == "blob" || self.runtime.ctx.is_in_worker();
                    let result = if is_own {
                        self.runtime.ctx.sources().load(&url, &script.purpose())
                    } else if document_may_load(self.frame.base_url.as_ref(), &url) {
                        let encoding = script.charset.unwrap_or(self.inner.borrow().encoding());
                        let fetcher = self.page.fetcher.borrow();
                        let integrity = script.integrity.as_deref();
                        let result = fetch_checked(&**fetcher, &url, encoding, integrity);
                        result.map_err(|error| error.to_string())
                    } else {
                        Err(FetchError::Forbidden(url.clone()).to_string())
                    };
                    (url.to_string(), result)
                }
            };
            let event = match result {
                Ok(code) => {
                    self.runtime.run_classic(script.node, &code, &description);
                    "load"
                }
                Err(error) => {
                    self.runtime.record_script_error(&description, &error);
                    "error"
                }
            };
            self.runtime.dispatch_script_event(script.node, event);
        }

        self.runtime
            .set_ready_state(crate::state::ReadyState::Interactive);
        self.runtime.set_phase(Phase::Deferred);
        self.runtime.run_loaded_scripts();
        self.poll_frames();
        self.runtime.ctx.show_canvases();

        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Start to load the scripts of a document in a frame. Nothing waits for these, unlike for
    /// those of the page itself.
    fn start_scripts_in_frame(&mut self) {
        self.scripts_executed = true;
        if !self.frame.allows_scripts {
            return;
        }
        let ctx = &self.runtime.ctx;
        for script in self.collect_scripts() {
            if !ctx.state.borrow_mut().started_scripts.insert(script.node) {
                continue;
            }
            let order = match () {
                _ if script.is_async => Order::Async,
                _ if script.is_deferred => Order::Deferred,
                _ => Order::Blocking,
            };
            ctx.queue_script(script, order);
        }
    }

    /// The resolved URLs of the external (`<script src="...">`) scripts that
    /// [`execute_scripts`](Self::execute_scripts) needs, in document order, omitting those the
    /// document may not load (see [`document_may_load`]). With a network provider, these are only
    /// the ones that block others.
    ///
    /// The [`ScriptFetcher`] API is synchronous, so embedders with asynchronous
    /// networking can use this to prefetch script sources before calling
    /// [`execute_scripts`](Self::execute_scripts), and then serve them from memory
    /// via a custom fetcher (see [`with_fetcher`](Self::with_fetcher)).
    pub fn external_script_urls(&self) -> Vec<Url> {
        let has_network = !self.inner.borrow().net_provider.is_noop();
        let scripts = match &self.blocking_scripts {
            Some(scripts) => scripts,
            None => &self.collect_scripts(),
        };
        scripts
            .iter()
            .filter(|script| script.is_blocking() || !has_network)
            .filter_map(|script| {
                let url = self
                    .runtime
                    .ctx
                    .resolve_script_url(script.src.as_deref()?)?;
                let doc = self.inner.borrow();
                let is_allowed = doc.policies().would_allow_url(&url, &script.purpose());
                is_allowed.then_some(url)
            })
            .filter(|url| document_may_load(self.frame.base_url.as_ref(), url))
            .collect()
    }

    /// Evaluate arbitrary JavaScript code in the document's script context
    pub fn eval(&mut self, code: &str) {
        self.runtime.sync_named_element_globals();
        self.runtime.eval(code, "<eval>");
        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Drain messages sent from JavaScript via the global
    /// `__blitz_send_message(message)` native function.
    ///
    /// This provides a simple JS -> embedder communication channel (used, for
    /// example, by the WPT runner to collect testharness.js results).
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().outbound_messages)
    }

    /// Drain uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs).
    ///
    /// Errors are captured rather than printed: it is up to the embedder to
    /// drain them and decide how to surface them (log, record as test
    /// failures, ...). At most 256 errors are retained between drains. When the
    /// `tracing` feature is enabled errors are additionally logged via
    /// `tracing::error!`.
    pub fn take_js_errors(&mut self) -> Vec<String> {
        let take = |document: &Self| {
            let mut state = document.runtime.ctx.state.borrow_mut();
            std::mem::take(&mut state.uncaught_errors)
        };
        let mut errors = take(self);
        errors.extend(self.in_frames(|it| Some(take(it))).into_iter().flatten());
        errors
    }

    /// Boa's runtime limits for this document's JavaScript: loop iterations,
    /// recursion depth and VM stack size.
    ///
    /// Embedders that run untrusted pages can bound a synchronous infinite
    /// loop such as `while (true) {}` with
    /// [`set_loop_iteration_limit`](boa_engine::vm::RuntimeLimits::set_loop_iteration_limit).
    /// Exceeding a limit throws an error that JavaScript cannot catch. The
    /// script stops, and the error is reported through
    /// [`take_js_errors`](Self::take_js_errors).
    pub fn runtime_limits_mut(&mut self) -> &mut boa_engine::vm::RuntimeLimits {
        self.runtime.context.runtime_limits_mut()
    }

    /// The deadline of the soonest pending JS timer (if any).
    ///
    /// Embedders which drive the document manually (rather than through an
    /// event loop `Waker`) can sleep until this deadline and then call
    /// [`poll`](Document::poll) to run due timers.
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        let next = |document: &Self| {
            let state = document.runtime.ctx.state.borrow();
            let has_nothing = state.messages.is_empty()
                && state.storage_inbox.is_empty()
                && state.channel_inbox.is_empty()
                && state.history_inbox.as_ref().is_none_or(|it| it.is_empty());
            match has_nothing {
                true => state.timers.next_deadline(),
                false => Some(state.clock.now()),
            }
        };
        let in_frames = self.in_frames(next).into_iter();
        next(self).into_iter().chain(in_frames).min()
    }

    /// When the document next needs a frame (a [`poll`](Document::poll) and a style
    /// resolve) for something other than a timer, if it does: now if it has queued events
    /// to dispatch or scripts to run, and a frame interval from now if it is animating.
    pub fn next_frame_deadline(&self) -> Option<Timestamp> {
        if self.has_frame_work() {
            return Some(self.clock_now());
        }
        let in_frames = self.in_frames(Self::next_frame_in_document).into_iter();
        let own = self.next_frame_in_document().into_iter();
        own.chain(in_frames).min()
    }

    fn next_frame_in_document(&self) -> Option<Timestamp> {
        let inner = self.inner.borrow();
        if inner.has_pending_events()
            || self.runtime.has_frame_reports()
            || self.runtime.has_loaded_scripts()
        {
            Some(self.clock_now())
        } else if inner.is_animating() {
            Some(self.clock_now() + FRAME_INTERVAL)
        } else {
            None
        }
    }

    /// When the document next has work to do: the sooner of
    /// [`next_timer_deadline`](Self::next_timer_deadline) and
    /// [`next_frame_deadline`](Self::next_frame_deadline).
    pub fn next_deadline(&self) -> Option<Timestamp> {
        match (self.next_timer_deadline(), self.next_frame_deadline()) {
            (Some(timer), Some(frame)) => Some(timer.min(frame)),
            (timer, frame) => timer.or(frame),
        }
    }

    fn flush_pending_dom_events(&mut self) -> bool {
        if !self.inner.borrow().has_pending_events() {
            return false;
        }
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        EventDriver::new(&mut self.inner, handler).flush_pending_events();
        true
    }

    /// Dispatch a synthetic DOM event (e.g. a click created with
    /// [`Node::synthetic_click_event`](blitz_dom::Node::synthetic_click_event))
    /// through the document's event driver. The event is exposed to JavaScript
    /// event listeners, and Blitz's default actions run unless prevented.
    pub fn dispatch_dom_event(&mut self, event: DomEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let mut driver = EventDriver::new(&mut self.inner, handler);
        driver.handle_dom_event(event);
        self.handle_frame_events();

        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Find `<script>` elements in document order
    fn collect_scripts(&self) -> Vec<ScriptElement> {
        let doc = self.inner.borrow();
        let mut scripts = Vec::new();
        let mut stack = vec![doc.root_node().id];

        while let Some(node_id) = stack.pop() {
            let Some(node) = doc.get_node(node_id) else {
                continue;
            };
            scripts.extend(ScriptElement::new(&doc, node_id));
            stack.extend(node.children.iter().rev().copied());
            stack.extend(node.shadow_root().map(|root| root.id));
        }

        scripts
    }

    /// Handle an event in this document only, not in those of frames.
    pub(crate) fn handle_event_in_document(&mut self, event: UiEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let state = Rc::clone(&handler.runtime.ctx.state);
        let is_activation = matches!(
            event.data,
            UiEventData::PointerDown(_) | UiEventData::PointerUp(_) | UiEventData::KeyDown(_)
        );
        {
            let mut state = state.borrow_mut();
            state.has_user_activation = is_activation;
            if is_activation {
                state.last_activation = Some(Instant::now());
                state.dialogs = 0;
            }
        }
        EventDriver::new(&mut self.inner, handler).handle_ui_event(event);
        state.borrow_mut().has_user_activation = false;
        self.runtime.go_to_clicked_fragments();
    }

    /// Do what this document has to do, without those of frames.
    pub(crate) fn poll_document(&mut self) -> bool {
        let mut ran = false;
        if !self.scripts_executed {
            // They haven't been run explicitly.
            match self.frame.is_in_frame() {
                true => self.start_scripts_in_frame(),
                false => self.execute_scripts(),
            }
            ran = true;
        }

        ran |= self.flush_pending_dom_events();
        ran |= self.runtime.report_frame();
        let has_changed = {
            let doc = self.inner.borrow();
            doc.has_pending_mutation_observers()
                || doc.has_custom_element_reactions()
                || doc.has_slot_changes()
        };
        if has_changed {
            // No script has made the change.
            self.runtime.run_jobs("mutation observers");
            ran = true;
        }
        if self.runtime.report_media_query_changes() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        if self.runtime.run_due_timers() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        if self.runtime.run_loaded_scripts() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        if self.runtime.report_violations() {
            ran = true;
        }
        if self.runtime.deliver_responses() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        self.runtime.ctx.subscribe_to_storage();
        if self.runtime.report_storage_changes() {
            ran = true;
        }
        if self.runtime.report_history() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        self.runtime.go_to_clicked_fragments();
        if self.runtime.deliver_messages() {
            ran = true;
            ran |= self.flush_pending_dom_events();
        }
        self.runtime.ctx.show_canvases();
        ran
    }

    fn request_redraw(&self) {
        self.inner.borrow().shell_provider.request_redraw();
    }

    /// Ensure the timer thread is armed to wake the event loop when the next
    /// JS timer is due.
    fn arm_timer_thread(&mut self) {
        if !self.timer_thread_enabled {
            return;
        }
        let Some(deadline) = self.next_timer_deadline() else {
            return;
        };
        let deadline = Instant::now() + (deadline - self.clock_now());

        let sender = self.timer_thread.get_or_insert_with(|| {
            let (tx, rx) = channel::<Instant>();
            let waker = Arc::clone(&self.page.waker);
            std::thread::Builder::new()
                .name("blitz-vibey-script-timers".to_string())
                .spawn(move || timer_thread_main(rx, waker))
                .expect("failed to spawn timer thread");
            tx
        });

        // If the thread has exited (channel disconnected) drop the sender so a
        // new thread is spawned next time.
        if sender.send(deadline).is_err() {
            self.timer_thread = None;
        }
    }
}

/// Background thread which wakes the event loop when JS timers are due
fn timer_thread_main(rx: Receiver<Instant>, waker: Arc<Mutex<Option<Waker>>>) {
    let mut deadline: Option<Instant> = None;

    loop {
        match deadline {
            None => match rx.recv() {
                Ok(new_deadline) => deadline = Some(new_deadline),
                Err(_) => return,
            },
            Some(current) => {
                let now = Instant::now();
                if current <= now {
                    if let Some(waker) = waker.lock().unwrap().as_ref() {
                        waker.wake_by_ref();
                    }
                    deadline = None;
                    continue;
                }
                match rx.recv_timeout(current - now) {
                    Ok(new_deadline) => deadline = Some(new_deadline.min(current)),
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(waker) = waker.lock().unwrap().as_ref() {
                            waker.wake_by_ref();
                        }
                        deadline = None;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }
}

impl Drop for ScriptDocument {
    fn drop(&mut self) {
        // Nothing refers to the page itself any more. Those in frames are dropped by it.
        if !self.frame.is_in_frame() {
            self.page.close();
        }
    }
}

impl Document for ScriptDocument {
    fn inner(&self) -> DocGuard<'_> {
        DocGuard::RefCell(self.inner.borrow())
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        DocGuardMut::RefCell(self.inner.borrow_mut())
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        self.handle_event_in_document(event);
        self.handle_frame_events();

        // JS may have mutated the DOM or scheduled timers
        self.request_redraw();
        self.arm_timer_thread();
    }

    fn poll(&mut self, task_context: Option<TaskContext>) -> bool {
        // Store the waker so the timer thread can wake the event loop
        if let Some(cx) = &task_context {
            let mut waker = self.page.waker.lock().unwrap();
            let stale = waker
                .as_ref()
                .map(|old| !old.will_wake(cx.waker()))
                .unwrap_or(true);
            if stale {
                *waker = Some(cx.waker().clone());
            }
        }

        let mut ran = self.poll_document();
        ran |= self.poll_frames();
        self.arm_timer_thread();
        ran
    }
}
