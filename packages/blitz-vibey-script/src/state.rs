//! Shared state accessible from both the Rust side (`ScriptDocument`) and the
//! JavaScript side (native functions registered with the Boa `Context`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use blitz_dom::{BaseDocument, NodeId};
use blitz_traits::events::BlitzResizeEvent;
use blitz_traits::time::Timestamp;
use boa_engine::object::JsObject;
use boa_engine::{Context, Finalize, JsData, JsResult, JsValue, Trace, js_string};

use crate::channels::ChannelInbox;
use crate::clock::ScriptClock;
use crate::databases::Client;
use crate::dom::event_handlers::{HandledEvent, Handler};
use crate::dom::frames::Message;
use crate::fetch::ScriptFetcher;
use crate::frames::Frame;
use crate::runtime::scripts::{ScriptQueue, Sources};
use crate::runtime::sockets::Sockets;
use crate::runtime::{BlitzModuleLoader, EventTarget, NetworkRequests};
use crate::storage::{StorageArea, StorageInbox};
use crate::timers::TimerQueue;
use crate::workers::{Parent, Workers};

/// Prototype objects for the DOM wrapper classes
pub(crate) struct DomProtos {
    pub node: JsObject,
    pub element: JsObject,
    pub interfaces: crate::dom::element::Interfaces,
    pub fragment: JsObject,
    pub shadow_root: JsObject,
    pub character_data: JsObject,
    pub text: JsObject,
    pub comment: JsObject,
    pub processing_instruction: JsObject,
    pub doctype: JsObject,
    pub document: JsObject,
    pub event: JsObject,
    pub style: JsObject,
    pub computed_style: JsObject,
}

/// The document's `readyState`
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReadyState {
    #[default]
    Loading,
    Interactive,
    Complete,
}

impl ReadyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Interactive => "interactive",
            Self::Complete => "complete",
        }
    }
}

/// An event listener registered via `addEventListener`
#[derive(Clone)]
pub(crate) struct Listener {
    /// This is `None` for the `on<event>` handler, whose place among the listeners it has.
    pub callback: Option<JsObject>,
    pub capture: bool,
    pub once: bool,
    /// Whether it can't prevent the default action. Without a choice, this depends on the target.
    pub passive: Option<bool>,
}

impl Listener {
    /// The event type and listener given to `addEventListener` or `removeEventListener`
    pub(crate) fn from_args(
        args: &[JsValue],
        context: &mut Context,
    ) -> JsResult<Option<(String, Self)>> {
        let event_type =
            crate::dom::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
        let mut listener = Self {
            callback: args.get(1).and_then(JsValue::as_object),
            capture: false,
            once: false,
            passive: None,
        };
        // Pages find out by getters which options there are, without a callback.
        match args.get(2).map(|options| (options, options.as_object())) {
            Some((_, Some(options))) => {
                listener.capture = options.get(js_string!("capture"), context)?.to_boolean();
                listener.once = options.get(js_string!("once"), context)?.to_boolean();
                let passive = options.get(js_string!("passive"), context)?;
                listener.passive = (!passive.is_undefined()).then(|| passive.to_boolean());
            }
            Some((options, None)) => listener.capture = options.to_boolean(),
            None => {}
        }
        let has_callback = listener.callback.is_some();
        Ok(has_callback.then_some((event_type, listener)))
    }

    pub(crate) fn of_handler() -> Self {
        Self {
            callback: None,
            capture: false,
            once: false,
            passive: Some(false),
        }
    }

    /// Whether this is the same registration as `other`, which can't exist twice.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let is_same_callback = match (&self.callback, &other.callback) {
            (Some(callback), Some(other)) => JsObject::equals(callback, other),
            (None, None) => true,
            _ => false,
        };
        is_same_callback && self.capture == other.capture
    }

    pub(crate) fn add_to(self, listeners: &mut Vec<Self>) {
        if !listeners.iter().any(|other| other.is_same(&self)) {
            listeners.push(self);
        }
    }
}

pub(crate) type ListenerMap = HashMap<String, Vec<Listener>>;

/// State owned by the script runtime but shared (via `Rc`) with the native
/// functions exposed to JavaScript.
///
/// Note: this struct stores Boa GC handles (`JsObject`s) in ordinary Rust
/// collections. That is sound because Boa GC handles held outside of the GC
/// heap act as roots (they keep their referents alive).
#[derive(Default)]
pub(crate) struct RuntimeState {
    /// Prototypes for DOM wrapper objects. Set once during runtime initialisation.
    pub protos: Option<DomProtos>,
    /// Cache of JS wrapper objects, keyed by node id.
    ///
    /// DOM wrappers must be cached so that a given DOM node is always represented
    /// by the *same* JS object: scripts rely on object identity (`===`) and on
    /// expando properties persisting across accesses.
    pub node_wrappers: HashMap<NodeId, JsObject>,
    /// The lists that scripts have asked for, by the node and what is in the list
    pub live_lists: HashMap<(NodeId, crate::dom::collections::Query), JsObject>,
    /// The document's single JS Selection wrapper.
    pub selection: crate::dom::selection::KnownSelection,
    /// The function that edits content when the user presses keys in it
    pub editor: Option<JsObject>,
    /// Event listeners registered on nodes, keyed by node id then event type.
    /// When the user last clicked or pressed a key, which allows the page to do more
    pub last_activation: Option<web_time::Instant>,
    /// How many dialogs the page has shown since then
    pub dialogs: u32,
    /// `NodeList.prototype`
    pub node_list_proto: Option<JsObject>,
    /// `HTMLCollection.prototype`
    pub collection_proto: Option<JsObject>,
    pub node_listeners: HashMap<NodeId, ListenerMap>,
    /// The `on<event>` handlers
    pub handlers: HashMap<EventTarget, HashMap<HandledEvent, Handler>>,
    /// Whether the user is doing something at the moment, so that pages may open others
    pub has_user_activation: bool,
    /// Event listeners registered on `window`.
    pub window_listeners: ListenerMap,
    /// Pending timers (`setTimeout`/`setInterval`/`requestAnimationFrame`)
    pub timers: TimerQueue,
    /// The clock driving timer deadlines and `Date`
    pub clock: ScriptClock,
    /// Messages sent from JavaScript to the embedder via the
    /// `__blitz_send_message` native function. Drained with
    /// [`ScriptDocument::take_messages`](crate::ScriptDocument::take_messages).
    pub outbound_messages: Vec<String>,
    /// Reports changed media query results to `MediaQueryList` listeners. Set only
    /// while a list has a listener.
    pub media_query_reporter: Option<JsObject>,
    /// The value exposed as `document.readyState`
    pub ready_state: ReadyState,
    /// Uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs). Drained with
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    pub uncaught_errors: Vec<String>,
    /// Set while a window `error` event is being dispatched for an uncaught
    /// exception, so that exceptions thrown by `error` handlers themselves are
    /// only recorded and not re-dispatched
    pub dispatching_error_event: bool,
    /// Fetcher backing `fetch()` (shared with `<script src>` and module loading)
    pub fetcher: Option<Rc<RefCell<Box<dyn ScriptFetcher>>>>,
    /// The requests that `fetch()` has made over the network
    pub network_requests: NetworkRequests,
    /// `<script>` elements that have run (or been claimed to run): the HTML spec's "already started" flag. A
    /// script inserted into the document by JS runs once, when it is first connected.
    pub started_scripts: HashSet<NodeId>,
    /// `<script>` elements for which a script has set `async` to `false`. Without that, those that
    /// scripts create are `async`.
    pub ordered_scripts: HashSet<NodeId>,
    /// Those that come from `document.write()`, which policies don't trust
    pub written_scripts: HashSet<NodeId>,
    /// `<script>` elements that will run once they have been loaded
    pub scripts: ScriptQueue,
    /// What loads scripts
    pub sources: Option<Rc<Sources>>,
    /// Handles what has happened to the animations of scripts
    pub animation_callback: Option<JsObject>,
    /// Notifies the resize observers
    pub resize_callback: Option<JsObject>,
    /// Notifies the intersection observers
    pub intersection_callback: Option<JsObject>,
    /// The new sizes of elements that scripts observe
    pub resized: Vec<(NodeId, BlitzResizeEvent)>,
    /// The time that `performance.now()` counts from
    pub time_origin: Timestamp,
    /// Notifies the mutation observer whose number it is called with
    pub mutation_callback: Option<JsObject>,
    /// Whether a microtask is going to notify the mutation observers
    pub is_mutation_notification_queued: bool,
    /// The functions of the bootstrap script that call the classes of custom elements
    pub custom_element_callbacks: Option<crate::dom::custom_elements::Callbacks>,
    /// The names of elements that `customElements` has definitions for
    pub custom_element_names: HashSet<String>,
    /// The contents of templates that scripts have seen, in which custom elements stay as they are
    pub template_contents: HashSet<NodeId>,
    /// The documents apart from the one that is shown, with their content types
    pub other_documents: HashMap<NodeId, String>,
    /// To which of these the nodes that they have created belong
    pub document_of_created: HashMap<NodeId, NodeId>,
    /// The value of `document.currentScript`
    pub current_script: Option<NodeId>,
    /// Wakes the event loop, so that it polls the document
    pub waker: Arc<Mutex<Option<Waker>>>,
    /// The URL of the document, which scripts can change to another one of the same origin
    pub url: String,
    pub module_loader: Option<Rc<BlitzModuleLoader>>,
    /// What the document stores, first for `sessionStorage`, once it has been used
    pub storage_areas: [Option<StorageArea>; 2],
    /// What the document does with `indexedDB`
    pub databases: Option<Rc<Client>>,
    /// The changes that other documents have made to it
    pub storage_inbox: Arc<StorageInbox>,
    /// What other documents have sent to its `BroadcastChannel`s
    pub channel_inbox: Arc<ChannelInbox>,
    /// The workers that it has started
    pub workers: Workers,
    /// Who has started it, if it is for a worker
    pub parent: Parent,
    /// Where the pointer was before the last move, and where it is now
    pub pointer_positions: Option<((f32, f32), (f32, f32))>,
    /// What scripts draw to
    pub canvases: crate::dom::canvas::Surfaces,
    /// The WebSocket connections
    pub sockets: Sockets,
    /// The session history, which that of the browser replaces for the page itself
    pub history: Option<Arc<dyn crate::history::SessionHistory>>,
    /// The entries of the history that the user or a script goes to
    pub history_inbox: Option<Arc<crate::history::HistoryInbox>>,
    pub history_callback: Option<JsObject>,
    pub is_subscribed_to_storage: bool,
    /// Functions to call once no promise jobs are left
    pub after_jobs: Vec<JsObject>,
    /// Whether the next event is dispatched without a script being involved. Then jobs run after
    /// each listener.
    pub is_native_dispatch: bool,
    /// Passes on such changes
    pub storage_callback: Option<JsObject>,
    /// What other documents and message ports have sent
    pub messages: VecDeque<Message>,
    /// Passes on such messages
    pub message_callback: Option<JsObject>,
}

/// Maximum number of errors stored in [`RuntimeState::uncaught_errors`] between
/// drains, so that memory use is bounded for embedders which never drain them
const MAX_STORED_ERRORS: usize = 256;

/// A precise clock helps attacks that measure how long something takes.
pub(crate) fn rounded_millis(elapsed: web_time::Duration) -> f64 {
    (elapsed.as_secs_f64() * 10_000.0).floor() / 10.0
}

impl RuntimeState {
    /// Record an error for the embedder to collect via
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    /// Errors beyond [`MAX_STORED_ERRORS`] are dropped (with a marker) until the
    /// stored errors are drained.
    pub fn record_error(&mut self, message: String) {
        use std::cmp::Ordering;
        match self.uncaught_errors.len().cmp(&MAX_STORED_ERRORS) {
            Ordering::Less => self.uncaught_errors.push(message),
            Ordering::Equal => self
                .uncaught_errors
                .push("(further errors suppressed)".to_string()),
            Ordering::Greater => {}
        }
    }

    /// The time in milliseconds that scripts see
    pub fn script_time(&self) -> f64 {
        rounded_millis(self.clock.now() - self.time_origin)
    }

    /// Make the event loop poll the document.
    pub fn wake(&self) {
        if let Some(waker) = self.waker.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }

    pub fn protos(&self) -> &DomProtos {
        self.protos
            .as_ref()
            .expect("DOM prototypes not initialised")
    }
}

/// Cloneable handle to the document and the runtime state. This is stored as
/// host-defined data on the Boa [`Context`](boa_engine::Context) so that native
/// functions can access the DOM.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct DomCtx {
    #[unsafe_ignore_trace]
    pub doc: Rc<RefCell<BaseDocument>>,
    #[unsafe_ignore_trace]
    pub state: Rc<RefCell<RuntimeState>>,
    #[unsafe_ignore_trace]
    pub frame: Rc<Frame>,
}

impl DomCtx {
    /// Set `document.currentScript`, which isn't available to scripts in shadow trees, and return
    /// what it was before.
    pub fn set_current_script(&self, node_id: NodeId) -> Option<NodeId> {
        let doc = self.doc.borrow();
        let is_in_shadow_tree = doc
            .get_node(node_id)
            .is_some_and(|node| node.containing_shadow_root().is_some());
        let script = (!is_in_shadow_tree).then_some(node_id);
        std::mem::replace(&mut self.state.borrow_mut().current_script, script)
    }

    pub fn new(frame: Rc<Frame>, clock: ScriptClock, waker: Arc<Mutex<Option<Waker>>>) -> Self {
        let inbox = Arc::new(crate::history::HistoryInbox::new(Arc::clone(&waker)));
        let history = crate::history::LocalHistory::default();
        crate::history::SessionHistory::connect(&history, Arc::clone(&inbox));
        let state = RuntimeState {
            history: Some(Arc::new(history)),
            history_inbox: Some(inbox),
            time_origin: clock.now(),
            clock,
            network_requests: NetworkRequests::new(Arc::clone(&waker)),
            storage_inbox: Arc::new(StorageInbox::new(Arc::clone(&waker))),
            channel_inbox: Arc::new(ChannelInbox::new(Arc::clone(&waker))),
            waker,
            url: frame.url.clone(),
            ..Default::default()
        };
        Self {
            doc: Rc::clone(&frame.doc),
            state: Rc::new(RefCell::new(state)),
            frame,
        }
    }
}
