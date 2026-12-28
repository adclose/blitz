//! The documents of a page: the one that is shown, and those in its `<iframe>` elements
//!
//! All of them share one JavaScript [`Context`], because documents of the same origin can use each
//! other's objects. Each has a [`Realm`] of its own, with a global object and everything that is
//! built in. Documents of different origins never get hold of an object of each other: what they
//! have access to goes through [`crate::dom::frames`], which checks the origins each time.
//!
//! A document only gets a realm once it needs one, which is when it has scripts, or when a script
//! of another document looks into it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::task::Waker;

use blitz_dom::{
    BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, DocumentMutator, EventDriver,
    HtmlParserProvider, NodeId, NoopEventHandler,
};
use blitz_html::DocumentHtmlParser;
use blitz_traits::events::UiEvent;
use boa_engine::realm::Realm;
use boa_engine::{Context, JsResult};
use url::{Origin, Url};

use crate::blob::BlobProvider;
use crate::clock::ScriptClock;
use crate::cookies::{CookieProvider, MemoryCookieProvider};
use crate::document::ScriptDocument;
use crate::dom::frames::Port;
use crate::fetch::{DefaultScriptFetcher, ScriptFetcher};
use crate::state::DomCtx;
use crate::storage::Storage;

/// Identifies an `<iframe>`, whichever document it shows. The page itself is [`TOP`].
pub(crate) type WindowId = u32;

pub(crate) const TOP: WindowId = 0;

thread_local! {
    /// Whether [`Page::blank`] has something
    static HAS_BLANK_FRAMES: Cell<bool> = const { Cell::new(false) };

    /// How many documents in frames have a realm. As long as there are none, objects can't come
    /// from another document.
    static FRAME_REALMS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn has_frame_realms() -> bool {
    FRAME_REALMS.get() > 0
}

/// What the documents of a page share
pub(crate) struct Page {
    /// All documents, including those that have been replaced until they are cleaned up
    frames: RefCell<Vec<Rc<Frame>>>,
    /// The windows that `<iframe>` elements have, by their document and node
    windows: RefCell<HashMap<(usize, NodeId), WindowId>>,
    pub clock: ScriptClock,
    pub waker: Arc<Mutex<Option<Waker>>>,
    pub fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    pub cookies: RefCell<Box<dyn CookieProvider>>,
    pub local_storage: RefCell<Storage>,
    pub session_storage: RefCell<Storage>,
    /// Empty documents that a script has just made, which count as loaded right away
    blank: RefCell<Vec<Rc<Frame>>>,
    pub ports: RefCell<HashMap<u64, Port>>,
    pub next_port: Cell<u64>,
}

/// A document
pub(crate) struct Frame {
    pub window: WindowId,
    pub page: Weak<Page>,
    /// The document that it is in, and the `<iframe>`
    pub parent: Option<(Weak<Frame>, NodeId)>,
    pub doc: Rc<RefCell<BaseDocument>>,
    pub doc_id: usize,
    pub origin: Origin,
    /// The URL that others are relative to, unless there is none
    pub base_url: Option<Url>,
    /// The URL that scripts see
    pub url: String,
    pub allows_scripts: bool,
    /// Whether scripts may read files, if the document itself is one
    pub may_read_files: bool,
    pub allows_top_navigation: bool,
    /// Whether this is there only until something else has been loaded
    is_initial: bool,
    is_closed: Cell<bool>,
    is_started: Cell<bool>,
    /// Whether the `<iframe>` has been told that it has been loaded
    is_load_reported: Cell<bool>,
    /// What the user has done in it. While the document around it handles this, no script may run.
    events: RefCell<VecDeque<UiEvent>>,
    realm: RefCell<Option<(Realm, DomCtx)>>,
    /// What runs its scripts, if it has a realm and this isn't running at the moment
    script: RefCell<Option<Box<ScriptDocument>>>,
}

impl Page {
    pub fn new(clock: ScriptClock) -> Rc<Self> {
        Rc::new(Self {
            frames: RefCell::default(),
            windows: RefCell::default(),
            clock,
            waker: Arc::default(),
            fetcher: Rc::new(RefCell::new(Box::new(DefaultScriptFetcher))),
            cookies: RefCell::new(Box::new(MemoryCookieProvider::default())),
            local_storage: RefCell::default(),
            session_storage: RefCell::default(),
            blank: RefCell::default(),
            ports: RefCell::default(),
            next_port: Cell::new(1),
        })
    }

    /// Add a document. `parent` is `None` for the page itself.
    pub fn add(
        self: &Rc<Self>,
        doc: Rc<RefCell<BaseDocument>>,
        parent: Option<&Rc<Frame>>,
    ) -> Rc<Frame> {
        let inner = doc.borrow();
        let config = inner.frame().filter(|_| parent.is_some());
        // The default base url (set when `DocumentConfig.base_url` is `None`) is a
        // meaningless data url. Treat it as "no base url".
        let base_url = Some(inner.document_url().clone()).filter(|url| url.scheme() != "data");
        let url = match config {
            Some(config) => match config.url {
                Some(url) => url.to_string(),
                None => inner.document_url().to_string(),
            },
            None => base_url
                .as_ref()
                .map_or("about:blank", Url::as_str)
                .to_string(),
        };
        let parent = parent.zip(config);
        let window = parent.map_or(TOP, |(parent, config)| {
            let mut windows = self.windows.borrow_mut();
            let next = windows.values().max().map_or(TOP, |id| *id) + 1;
            *windows
                .entry((parent.doc_id, config.element))
                .or_insert(next)
        });
        let sandbox = config.map(|config| config.sandbox);
        let may_read_files = parent.is_none_or(|(parent, config)| {
            config.sandbox.allows_same_origin && (config.url.is_none() || parent.may_read_files)
        });
        let frame = Rc::new(Frame {
            window,
            page: Rc::downgrade(self),
            parent: parent.map(|(parent, config)| (Rc::downgrade(parent), config.element)),
            doc_id: inner.id(),
            origin: inner.security_origin().clone(),
            base_url,
            url,
            may_read_files,
            allows_scripts: sandbox.is_none_or(|it| it.allows_scripts),
            allows_top_navigation: sandbox.is_none_or(|it| it.allows_top_navigation),
            is_initial: config.is_some_and(|config| config.is_initial),
            is_closed: Cell::new(false),
            is_started: Cell::new(false),
            is_load_reported: Cell::new(false),
            events: RefCell::default(),
            realm: RefCell::default(),
            script: RefCell::default(),
            doc: Rc::clone(&doc),
        });
        self.frames.borrow_mut().push(Rc::clone(&frame));
        if frame.is_in_frame() && frame.url == "about:blank" && !frame.is_initial {
            self.blank.borrow_mut().push(Rc::clone(&frame));
            HAS_BLANK_FRAMES.set(true);
        }
        let provider = inner.html_parser_provider();
        drop(inner);
        if !frame.is_in_frame() {
            // Those in frames get it from this one.
            let mut doc = doc.borrow_mut();
            doc.net_provider = Arc::new(BlobProvider(Arc::clone(&doc.net_provider)));
        }
        // Documents stay in the thread that they have been created in.
        #[allow(clippy::arc_with_non_send_sync)]
        let parser = Arc::new(FrameParser {
            page: Rc::downgrade(self),
            parent: Rc::downgrade(&frame),
            provider,
        });
        doc.borrow_mut().replace_html_parser_provider(parser);
        frame
    }

    /// The documents that are in use, each after the one that it is in
    pub fn frames(&self) -> Vec<Rc<Frame>> {
        let frames = self.frames.borrow();
        frames
            .iter()
            .filter(|it| !it.is_closed())
            .cloned()
            .collect()
    }

    /// The document that a window shows
    pub fn window(&self, id: WindowId) -> Option<Rc<Frame>> {
        let frames = self.frames.borrow();
        let mut frames = frames.iter().rev();
        frames
            .find(|frame| frame.window == id && !frame.is_closed())
            .cloned()
    }

    pub fn by_doc(&self, doc_id: usize) -> Option<Rc<Frame>> {
        let frames = self.frames.borrow();
        frames.iter().find(|frame| frame.doc_id == doc_id).cloned()
    }

    /// The window of the `<iframe>` at `element` in a document
    pub fn window_of(&self, doc_id: usize, element: NodeId) -> Option<WindowId> {
        let id = *self.windows.borrow().get(&(doc_id, element))?;
        self.window(id).map(|_| id)
    }

    /// Let go of the documents that have been replaced or removed.
    fn clean_up(&self, context: &mut Context) {
        // Those in frames of these are closed as soon as the outer one is gone.
        loop {
            let closed: Vec<_> = {
                let mut frames = self.frames.borrow_mut();
                frames.extract_if(.., |it| it.is_closed()).collect()
            };
            if closed.is_empty() {
                return;
            }
            for frame in &closed {
                frame.discard(Some(context));
                let mut windows = self.windows.borrow_mut();
                windows.retain(|(doc_id, _), _| *doc_id != frame.doc_id);
            }
        }
    }

    /// Break the cycles of all documents when the page is closed.
    pub fn close(&self) {
        let frames = std::mem::take(&mut *self.frames.borrow_mut());
        for frame in frames {
            frame.discard(None);
        }
        self.ports.borrow_mut().clear();
        self.blank.borrow_mut().clear();
    }

    pub fn wake(&self) {
        if let Some(waker) = self.waker.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }
}

/// The `<iframe>` elements in the current document that a script has just added without giving them
/// anything to load. They are told right away that they have been loaded.
pub(crate) fn take_blank_frames(context: &Context) -> Vec<NodeId> {
    if !HAS_BLANK_FRAMES.get() {
        return Vec::new();
    }
    let ctx = crate::dom::current_ctx(context);
    let Some((ctx, page)) = ctx.and_then(|ctx| Some((ctx.clone(), ctx.frame.page.upgrade()?)))
    else {
        return Vec::new();
    };
    let mut blank = page.blank.borrow_mut();
    let own = blank.extract_if(.., |frame| {
        let parent = frame.parent.as_ref().map(|(parent, _)| parent.as_ptr());
        parent == Some(Rc::as_ptr(&ctx.frame))
    });
    let own: Vec<Rc<Frame>> = own.collect();
    HAS_BLANK_FRAMES.set(!blank.is_empty());
    let own = own.into_iter().filter(|frame| !frame.is_closed());
    own.filter(|frame| !frame.is_load_reported.replace(true))
        .filter_map(|frame| frame.parent.as_ref().map(|(_, element)| *element))
        .collect()
}

impl Frame {
    /// Whether it isn't shown any more, because its `<iframe>` has another document or is gone
    pub fn is_closed(&self) -> bool {
        self.is_closed.get()
            || self.parent.as_ref().is_some_and(|(parent, _)| {
                let parent = parent.upgrade();
                parent.is_none_or(|parent| parent.is_closed())
            })
    }

    pub fn is_in_frame(&self) -> bool {
        self.parent.is_some()
    }

    pub fn parent(&self) -> Option<Rc<Frame>> {
        self.parent.as_ref()?.0.upgrade()
    }

    /// Whether this is `other`, or in a frame of it at any depth
    pub fn is_within(self: &Rc<Self>, other: &Rc<Frame>) -> bool {
        let mut frames = std::iter::successors(Some(Rc::clone(self)), |frame| frame.parent());
        frames.any(|frame| Rc::ptr_eq(&frame, other))
    }

    /// Its realm, if it has one already
    pub fn realm(&self) -> Option<(Realm, DomCtx)> {
        self.realm.borrow().clone()
    }

    /// Its realm, which is created if there is none yet
    pub fn need_realm(self: &Rc<Self>, context: &mut Context) -> JsResult<(Realm, DomCtx)> {
        if let Some(realm) = self.realm() {
            return Ok(realm);
        }
        // Its size comes from the layout of the document around it.
        if let Some(parent) = self.parent()
            && let Ok(mut doc) = parent.doc.try_borrow_mut()
        {
            doc.resolve_at_frame_time();
        }
        let realm = context.create_realm()?;
        let outer = context.enter_realm(realm.clone());
        let script = ScriptDocument::in_frame(Rc::clone(self), context);
        context.enter_realm(outer);
        let ctx = script.ctx().clone();
        self.set_realm(realm.clone(), ctx.clone());
        *self.script.borrow_mut() = Some(Box::new(script));
        FRAME_REALMS.set(FRAME_REALMS.get() + 1);
        Ok((realm, ctx))
    }

    pub fn set_realm(&self, realm: Realm, ctx: DomCtx) {
        *self.realm.borrow_mut() = Some((realm, ctx));
    }

    /// Whether there is anything in it that a script engine is needed for
    fn has_scripts(&self) -> bool {
        self.allows_scripts && {
            let doc = self.doc.borrow();
            let mut nodes = blitz_dom::traversal::TreeTraverser::new(&doc);
            nodes.any(|id| {
                let element = doc.get_node(id).and_then(|node| node.element_data());
                element.is_some_and(|element| {
                    let mut attributes = element.attrs().iter();
                    element.name.local == blitz_dom::local_name!("script")
                        || attributes.any(|attribute| attribute.name.local.starts_with("on"))
                })
            })
        }
    }

    /// Whether a script in it could receive a message
    pub fn may_listen(&self) -> bool {
        self.realm.borrow().is_some() || self.has_scripts()
    }

    /// Whether a frame in it hasn't got its document yet, or hasn't been told so
    pub fn has_loading_frames(self: &Rc<Self>) -> bool {
        let doc = self.doc.borrow();
        if doc.has_loading_iframes() && !doc.net_provider.is_noop() {
            return true;
        }
        let Some(page) = self.page.upgrade() else {
            return false;
        };
        let frames = page.frames.borrow();
        frames.iter().any(|frame| {
            let parent = frame.parent.as_ref().map(|(parent, _)| parent.as_ptr());
            parent == Some(Rc::as_ptr(self))
                && !frame.is_closed.get()
                && !frame.is_initial
                && !frame.is_load_reported.get()
        })
    }

    /// Whether scripts of another origin run on the same page
    pub fn is_with_other_origins(&self) -> bool {
        has_frame_realms()
            && self.page.upgrade().is_some_and(|page| {
                let frames = page.frames.borrow();
                let mut others = frames.iter().filter(|it| it.realm.borrow().is_some());
                others.any(|frame| frame.origin != self.origin)
            })
    }

    pub fn report_load_again(&self) {
        self.is_load_reported.set(false);
    }

    fn is_loaded(self: &Rc<Self>) -> bool {
        if self.is_initial || !self.is_started.get() {
            return false;
        }
        match self.realm() {
            Some((_, ctx)) => ctx.state.borrow().scripts.is_complete(),
            None => !self.has_loading_frames(),
        }
    }

    /// Break the cycles between its realm and what that refers to. Objects of it that others still
    /// have don't do anything any more.
    fn discard(&self, context: Option<&mut Context>) {
        self.is_closed.set(true);
        crate::blob::remove_all_of(self.doc_id);
        let realm = self.realm.borrow_mut().take();
        let script = self.script.borrow_mut().take();
        if let Some((realm, ctx)) = realm {
            if self.window != TOP {
                FRAME_REALMS.set(FRAME_REALMS.get() - 1);
            }
            realm.host_defined_mut().remove::<DomCtx>();
            // Dropping objects can call back into it.
            let state = std::mem::take(&mut *ctx.state.borrow_mut());
            drop(state);
            if let Some(page) = self.page.upgrade() {
                let mut ports = page.ports.borrow_mut();
                ports.retain(|_, port| port.owner != self.doc_id);
            }
        }
        drop(script);
        if let Some(context) = context {
            context.clear_kept_objects();
        }
    }
}

/// Parses the documents of frames, so that they become part of the page.
struct FrameParser {
    page: Weak<Page>,
    parent: Weak<Frame>,
    provider: Arc<dyn HtmlParserProvider>,
}

impl HtmlParserProvider for FrameParser {
    fn parse_inner_html<'m, 'doc>(
        &self,
        mutr: &'m mut DocumentMutator<'doc>,
        element_id: NodeId,
        html: &str,
    ) {
        self.provider.parse_inner_html(mutr, element_id, html);
    }

    fn needs_blank_documents(&self) -> bool {
        true
    }

    fn parse_document(&self, html: &str, mut config: DocumentConfig) -> Box<dyn Document> {
        config.html_parser_provider = Some(Arc::clone(&self.provider));
        let (Some(page), Some(parent)) = (self.page.upgrade(), self.parent.upgrade()) else {
            return self.provider.parse_document(html, config);
        };
        let mut doc = BaseDocument::new(config);
        doc.attributes_set_control_state = false;
        doc.keep_clicked_fragments();
        {
            let mut mutator = doc.mutate();
            DocumentHtmlParser::parse_markup_into_mutator(&mut mutator, html);
        }
        let frame = page.add(Rc::new(RefCell::new(doc)), Some(&parent));
        page.wake();
        Box::new(FrameDocument(frame))
    }
}

/// What the document around it has in place of a [`Frame`]. The frame is closed when this is
/// dropped.
struct FrameDocument(Rc<Frame>);

impl Drop for FrameDocument {
    fn drop(&mut self) {
        self.0.is_closed.set(true);
    }
}

impl Document for FrameDocument {
    fn inner(&self) -> DocGuard<'_> {
        DocGuard::RefCell(self.0.doc.borrow())
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        DocGuardMut::RefCell(self.0.doc.borrow_mut())
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        if self.0.realm.borrow().is_some() {
            self.0.events.borrow_mut().push_back(event);
        } else {
            let mut doc = Rc::clone(&self.0.doc);
            EventDriver::new(&mut doc, NoopEventHandler).handle_ui_event(event);
        }
    }
}

/// Running the documents in frames, which only the page itself does
impl ScriptDocument {
    /// Run something in the realm of `frame`, unless it doesn't have one.
    fn with_frame<T>(
        &mut self,
        frame: &Rc<Frame>,
        run: impl FnOnce(&mut ScriptDocument) -> T,
    ) -> Option<T> {
        if frame.window == TOP {
            return Some(run(self));
        }
        let (realm, _) = frame.realm()?;
        let mut script = frame.script.borrow_mut().take()?;
        script.borrow_context_of(self);
        let outer = script.context().enter_realm(realm);
        let result = run(&mut script);
        // Its jobs must not run on behalf of another document.
        script.run_jobs();
        script.context().enter_realm(outer);
        self.borrow_context_of(&mut script);
        *frame.script.borrow_mut() = Some(script);
        Some(result)
    }

    /// Let the documents in frames get on with what they have to do. Returns whether a script has
    /// run.
    pub(crate) fn poll_frames(&mut self) -> bool {
        let page = Rc::clone(self.page());
        let mut ran = false;
        if has_frame_realms() {
            self.run_jobs();
        }
        // Reporting that a frame has been loaded can add another one.
        for _ in 0..16 {
            for frame in page.frames().into_iter().skip(1) {
                if frame.is_closed() {
                    continue;
                }
                if !frame.is_started.get() && frame.has_scripts() {
                    ran |= frame.need_realm(self.context()).is_ok();
                }
                frame.is_started.set(true);
                ran |= self.with_frame(&frame, |it| it.poll_document()) == Some(true);
            }
            ran |= self.handle_frame_events();
            if !self.report_loaded_frames() {
                break;
            }
            ran = true;
        }
        page.blank.borrow_mut().clear();
        page.clean_up(self.context());
        ran
    }

    /// Pass on what the user has done in frames.
    pub(crate) fn handle_frame_events(&mut self) -> bool {
        let page = Rc::clone(self.page());
        let mut ran = false;
        loop {
            let frames = page.frames();
            let next = frames.iter().skip(1).find_map(|frame| {
                let event = frame.events.borrow_mut().pop_front()?;
                Some((Rc::clone(frame), event))
            });
            let Some((frame, event)) = next else {
                return ran;
            };
            ran = true;
            self.with_frame(&frame, |it| it.handle_event_in_document(event));
        }
    }

    /// Tell `<iframe>` elements that their documents have been loaded. Returns whether there was
    /// one.
    fn report_loaded_frames(&mut self) -> bool {
        let page = Rc::clone(self.page());
        let mut any = false;
        // The innermost first, because the others wait for these
        for frame in page.frames().into_iter().skip(1).rev() {
            if frame.is_load_reported.get() || frame.is_closed() || !frame.is_loaded() {
                continue;
            }
            frame.is_load_reported.set(true);
            any = true;
            let Some((parent, element)) = &frame.parent else {
                continue;
            };
            if let Some(parent) = parent.upgrade() {
                self.with_frame(&parent, |it| it.report_loaded_frame(*element));
            }
        }
        any
    }

    /// Whether a document in a frame has something to do right away
    pub(crate) fn has_frame_work(&self) -> bool {
        let page = self.page();
        page.frames().iter().skip(1).any(|frame| {
            !frame.is_started.get()
                || !frame.events.borrow().is_empty()
                || (!frame.is_load_reported.get() && frame.is_loaded())
        })
    }

    /// The results of `get` for all documents in frames that have scripts
    pub(crate) fn in_frames<T>(&self, get: impl Fn(&ScriptDocument) -> Option<T>) -> Vec<T> {
        let frames = self.page().frames();
        let frames = frames.iter().skip(1);
        frames
            .filter_map(|frame| get(frame.script.borrow().as_ref()?))
            .collect()
    }
}
