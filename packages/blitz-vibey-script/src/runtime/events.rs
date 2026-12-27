//! Event dispatch, window listeners, and uncaught exception reporting.

use blitz_dom::NodeId;
use blitz_traits::events::{DomEvent, EventState};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, js_string};

use super::ScriptRuntime;
use crate::dom::event::{EventRef, create_event, create_event_for_dom_event};
use crate::dom::{dom_ctx, js_str, node_wrapper};
use crate::state::{DomCtx, Listener};

/// Report an unhandled JavaScript error: record it in the runtime state for the
/// embedder to collect via
/// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors),
/// then fire an `error` event at the window (the HTML "report an exception"
/// steps) so that `window.onerror` / `addEventListener("error")` handlers
/// observe it.
pub(crate) fn report_js_error(ctx: &DomCtx, context: &mut Context, what: &str, error: &JsError) {
    #[cfg(feature = "tracing")]
    tracing::error!("Uncaught JS error in {what}: {error}");
    let already_dispatching = {
        let mut state = ctx.state.borrow_mut();
        state.record_error(format!("Uncaught JS error in {what}: {error}"));
        std::mem::replace(&mut state.dispatching_error_event, true)
    };
    if already_dispatching {
        return;
    }
    dispatch_error_event(ctx, context, error);
    ctx.state.borrow_mut().dispatching_error_event = false;
}

/// Fire an `ErrorEvent`-shaped `error` event at the window for an uncaught
/// exception. Exceptions thrown by the handlers themselves are recorded (via
/// [`report_js_error`]) but do not fire further `error` events.
fn dispatch_error_event(ctx: &DomCtx, context: &mut Context, error: &JsError) {
    let listeners: Vec<Listener> = {
        let mut state = ctx.state.borrow_mut();
        match state.window_listeners.get_mut("error") {
            Some(listeners) => {
                let cloned = listeners.clone();
                listeners.retain(|l| !l.once);
                cloned
            }
            None => Vec::new(),
        }
    };
    let onerror = context
        .global_object()
        .get(js_string!("onerror"), context)
        .ok()
        .and_then(|handler| handler.as_object().filter(|h| h.is_callable()));
    if listeners.is_empty() && onerror.is_none() {
        return;
    }

    let global: JsValue = context.global_object().into();
    let event_obj = create_event(ctx, "error", false, true, &global, context);
    crate::dom::define_value(&event_obj, "currentTarget", global.clone(), context);
    let error_value = error
        .clone()
        .into_opaque(context)
        .unwrap_or_else(|_| js_str(&error.to_string()));
    let message = error_value
        .as_object()
        .and_then(|obj| obj.get(js_string!("message"), context).ok())
        .filter(|message| message.is_string())
        .unwrap_or_else(|| js_str(&error.to_string()));
    crate::dom::define_value(&event_obj, "message", message.clone(), context);
    crate::dom::define_value(&event_obj, "filename", js_str(""), context);
    crate::dom::define_value(&event_obj, "lineno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "colno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "error", error_value.clone(), context);

    for listener in listeners {
        if let Err(error) = listener
            .callback
            .call(&global, &[event_obj.clone().into()], context)
        {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
    // `window.onerror(message, source, lineno, colno, error)`
    if let Some(handler) = onerror {
        let args = [
            message,
            js_str(""),
            JsValue::from(0),
            JsValue::from(0),
            error_value,
        ];
        if let Err(error) = handler.call(&global, &args, context) {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
}

impl ScriptRuntime {
    /// Install the `<body onload="...">` attribute (if any) as the window's
    /// `load` event handler, per the HTML spec (event handler attributes on
    /// `<body>` apply to the window). Handlers assigned to `window.onload` by
    /// scripts take precedence.
    pub fn install_body_onload_attribute(&mut self) {
        let code: Option<String> = {
            let doc = self.ctx.doc.borrow();
            let mut stack = vec![doc.root_node().id];
            let mut code = None;
            while let Some(node_id) = stack.pop() {
                let Some(node) = doc.get_node(node_id) else {
                    continue;
                };
                if let Some(element) = node.element_data() {
                    if element.name.local == blitz_dom::local_name!("body") {
                        code = element
                            .attr(blitz_dom::local_name!("onload"))
                            .map(str::to_string);
                        break;
                    }
                }
                stack.extend(node.children.iter().rev().copied());
            }
            code
        };
        let Some(code) = code else { return };

        // Don't override a handler assigned via `window.onload = ...`
        let already_set = self
            .context
            .global_object()
            .get(js_string!("onload"), &mut self.context)
            .ok()
            .and_then(|value| value.as_object())
            .is_some_and(|obj| obj.is_callable());
        if already_set {
            return;
        }

        let script = format!("window.onload = function (event) {{\n{code}\n}};");
        self.eval_internal(&script, "<body onload attribute>");
    }

    /// Dispatch a Blitz DOM event to JavaScript event listeners registered on
    /// the nodes in `chain` (which is ordered target-first).
    ///
    /// Returns `true` if any listener was invoked.
    pub fn dispatch_dom_event(
        &mut self,
        chain: &[NodeId],
        event: &DomEvent,
        event_state: &mut EventState,
    ) -> bool {
        let name = event.name().to_string();
        let any_called = self.dispatch_event_inner(
            chain,
            &name,
            event.bubbles,
            |ctx, target, context| create_event_for_dom_event(ctx, event, target, context),
            event_state,
        );

        if any_called {
            self.run_jobs("event microtasks");
        }

        any_called
    }

    /// Dispatch an event named `name` along `chain`, using `make_event` to lazily
    /// construct the JS event object. Returns `true` if any listener was invoked.
    fn dispatch_event_inner(
        &mut self,
        chain: &[NodeId],
        name: &str,
        bubbles: bool,
        make_event: impl FnOnce(&DomCtx, &JsValue, &mut Context) -> JsObject,
        event_state: &mut EventState,
    ) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;
        // Fast path: bail if no listener of this type could possibly be registered
        let may_have_listeners = {
            let state = ctx.state.borrow();
            let registry_hit = chain.iter().any(|node_id| {
                state
                    .node_listeners
                    .get(node_id)
                    .and_then(|map| map.get(name))
                    .is_some_and(|listeners| !listeners.is_empty())
            }) || state
                .window_listeners
                .get(name)
                .is_some_and(|listeners| !listeners.is_empty());
            // `on<event>` handlers can only exist on nodes that script has touched
            // (i.e. nodes with a cached wrapper)
            let wrapper_hit = chain
                .iter()
                .any(|node_id| state.node_wrappers.contains_key(node_id));
            registry_hit || wrapper_hit
        } || context
            .global_object()
            .get(JsString::from(format!("on{name}")), context)
            .is_ok_and(|handler| handler.is_object());
        if !may_have_listeners {
            return false;
        }

        let target: JsValue = node_wrapper(&ctx, chain[0], context).into();
        let event_obj = make_event(&ctx, &target, context);

        let any_called = dispatch(&ctx, context, chain, true, &event_obj, name, bubbles);

        // Feed `preventDefault` / `stopPropagation` back into Blitz
        if let Some(event) = event_obj.downcast_ref::<EventRef>() {
            if event.prevented.get() {
                event_state.prevent_default();
            }
            if event.stopped.get() {
                event_state.stop_propagation();
            }
        }
        if any_called {
            event_state.request_redraw();
        }

        any_called
    }

    /// Dispatch a simple event (e.g. `DOMContentLoaded`) targeting the document node
    pub fn dispatch_document_event(&mut self, name: &str) -> bool {
        let root_id = self.ctx.doc.borrow().root_node().id;
        let mut event_state = EventState::default();
        let ran = self.dispatch_event_inner(
            &[root_id],
            name,
            true,
            |ctx, target, context| create_event(ctx, name, true, false, target, context),
            &mut event_state,
        );
        if ran {
            self.run_jobs("event microtasks");
        }
        ran
    }

    /// Dispatch the `load` or `error` event of a `<script>`
    pub fn dispatch_script_event(&mut self, node: NodeId, name: &str) {
        let mut event_state = EventState::default();
        let ran = self.dispatch_event_inner(
            &[node],
            name,
            false,
            |ctx, target, context| create_event(ctx, name, false, false, target, context),
            &mut event_state,
        );
        if ran {
            self.run_jobs("event microtasks");
        }
    }

    /// Dispatch a simple event (e.g. `load`) targeting the window
    pub fn dispatch_window_event(&mut self, name: &str) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;

        let global: JsValue = context.global_object().into();
        let event_obj = create_event(&ctx, name, false, false, &global, context);
        let any_called = dispatch(&ctx, context, &[], true, &event_obj, name, false);
        if any_called {
            self.run_jobs("event microtasks");
        }
        any_called
    }
}

pub(super) fn window_add_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if let Some((event_type, listener)) = Listener::from_args(args, context)? {
        let mut state = ctx.state.borrow_mut();
        let listeners = state.window_listeners.entry(event_type).or_default();
        listener.add_to(listeners);
    }
    Ok(JsValue::undefined())
}

pub(super) fn window_remove_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if let Some((event_type, listener)) = Listener::from_args(args, context)? {
        let mut state = ctx.state.borrow_mut();
        if let Some(listeners) = state.window_listeners.get_mut(&event_type) {
            listeners.retain(|other| !other.is_same(&listener));
        }
    }
    Ok(JsValue::undefined())
}

/// Whose listeners are called in a step of a dispatch
#[derive(Clone, Copy, PartialEq)]
enum EventTarget {
    Node(NodeId),
    Window,
}

/// Dispatch an event to `chain`, which starts with the target, and to the window if
/// `with_window` is set. The window is the target itself if `chain` is empty. Returns whether any
/// listener was called.
///
/// See <https://dom.spec.whatwg.org/#concept-event-dispatch>
pub(crate) fn dispatch(
    ctx: &DomCtx,
    context: &mut Context,
    chain: &[NodeId],
    with_window: bool,
    event: &JsObject,
    name: &str,
    bubbles: bool,
) -> bool {
    let mut path: Vec<EventTarget> = chain.iter().copied().map(EventTarget::Node).collect();
    if with_window {
        path.push(EventTarget::Window);
    }

    // `window.event`: the event being dispatched is readable from the global object for the
    // duration of the dispatch, for listeners written against the old IE-style API
    // (`window.event.keyCode`) rather than the argument.
    let window = context.global_object();
    let previous_event = window
        .get(js_string!("event"), context)
        .unwrap_or(JsValue::undefined());
    crate::dom::define_value(&window, "event", event.clone().into(), context);
    set_flag(event, |event| event.dispatching.set(true));

    let mut any_called = false;
    let capturing = path
        .iter()
        .enumerate()
        .rev()
        .map(|(depth, target)| (depth, target, true));
    let bubbling = path
        .iter()
        .enumerate()
        .filter(|(depth, _)| bubbles || *depth == 0)
        .map(|(depth, target)| (depth, target, false));
    for (depth, &target, is_capturing) in capturing.chain(bubbling) {
        if has_flag(event, |event| event.stopped.get()) {
            break;
        }
        let phase = match (depth, is_capturing) {
            (0, _) => 2,
            (_, true) => 1,
            (_, false) => 3,
        };
        any_called |= call_listeners(ctx, context, target, is_capturing, phase, event, name);
    }

    crate::dom::define_value(event, "currentTarget", JsValue::null(), context);
    crate::dom::define_value(event, "eventPhase", JsValue::from(0), context);
    set_flag(event, |event| event.dispatching.set(false));
    crate::dom::define_value(&window, "event", previous_event, context);
    any_called
}

fn has_flag(event: &JsObject, flag: impl FnOnce(&EventRef) -> bool) -> bool {
    event
        .downcast_ref::<EventRef>()
        .is_some_and(|event| flag(&event))
}

fn set_flag(event: &JsObject, set: impl FnOnce(&EventRef)) {
    if let Some(event) = event.downcast_ref::<EventRef>() {
        set(&event);
    }
}

/// Call the listeners of `target`, and its `on<event>` handler.
fn call_listeners(
    ctx: &DomCtx,
    context: &mut Context,
    target: EventTarget,
    is_capturing: bool,
    phase: i32,
    event: &JsObject,
    name: &str,
) -> bool {
    /// The listeners for `name` that are registered on `target` at the moment
    fn with_listeners<T>(
        ctx: &DomCtx,
        target: EventTarget,
        name: &str,
        f: impl FnOnce(&mut Vec<Listener>) -> T,
    ) -> Option<T> {
        let mut state = ctx.state.borrow_mut();
        let map = match target {
            EventTarget::Node(node_id) => state.node_listeners.get_mut(&node_id)?,
            EventTarget::Window => &mut state.window_listeners,
        };
        map.get_mut(name).map(f)
    }

    let listeners: Vec<Listener> = with_listeners(ctx, target, name, |listeners| {
        let listeners = listeners.iter().filter(|l| l.capture == is_capturing);
        listeners.cloned().collect()
    })
    .unwrap_or_default();

    let object = match target {
        // Nodes that scripts haven't seen can't have handlers.
        EventTarget::Node(node_id) => ctx.state.borrow().node_wrappers.get(&node_id).cloned(),
        EventTarget::Window => Some(context.global_object()),
    };
    let handler = object
        .filter(|_| !is_capturing)
        // This has other arguments, see `dispatch_error_event`.
        .filter(|_| target != EventTarget::Window || name != "error")
        .and_then(|object| {
            let handler = object.get(JsString::from(format!("on{name}")), context);
            handler.ok()?.as_object().filter(|h| h.is_callable())
        });
    if listeners.is_empty() && handler.is_none() {
        return false;
    }

    let current_target: JsValue = match target {
        EventTarget::Node(node_id) => node_wrapper(ctx, node_id, context).into(),
        EventTarget::Window => context.global_object().into(),
    };
    crate::dom::define_value(event, "currentTarget", current_target.clone(), context);
    crate::dom::define_value(event, "eventPhase", JsValue::from(phase), context);

    let arg: JsValue = event.clone().into();
    let mut any_called = false;
    for listener in listeners {
        // Listeners can be removed by those that are called before them.
        let is_registered = with_listeners(ctx, target, name, |listeners| {
            let index = listeners.iter().position(|other| other.is_same(&listener));
            if let Some(index) = index.filter(|_| listener.once) {
                listeners.remove(index);
            }
            index.is_some()
        });
        if is_registered != Some(true) {
            continue;
        }
        any_called = true;
        let result = if listener.callback.is_callable() {
            listener
                .callback
                .call(&current_target, std::slice::from_ref(&arg), context)
        } else {
            let this = listener.callback.clone();
            this.get(js_string!("handleEvent"), context)
                .and_then(|method| match method.as_object() {
                    Some(method) => method.call(&this.into(), std::slice::from_ref(&arg), context),
                    None => Ok(JsValue::undefined()),
                })
        };
        if let Err(error) = result {
            report_js_error(ctx, context, "event listener", &error);
        }
        if has_flag(event, |event| event.stopped_immediate.get()) {
            return true;
        }
    }
    if let Some(handler) = handler {
        any_called = true;
        match handler.call(&current_target, &[arg], context) {
            Ok(result) => {
                if result.as_boolean() == Some(false) {
                    set_flag(event, EventRef::prevent_default);
                }
            }
            Err(error) => report_js_error(ctx, context, "event listener", &error),
        }
    }
    any_called
}

/// The nodes that an event dispatched to a node goes through, starting with the node itself, and
/// whether it reaches the window.
fn event_path(ctx: &DomCtx, target: NodeId) -> (Vec<NodeId>, bool) {
    let doc = ctx.doc.borrow();
    let mut chain = vec![target];
    while let Some(parent) = doc
        .get_node(chain[chain.len() - 1])
        .and_then(|node| node.parent)
    {
        chain.push(parent);
    }
    let reaches_window = chain.last() == Some(&doc.root_node().id);
    (chain, reaches_window)
}

/// `dispatchEvent()`, for nodes and for the window
pub(crate) fn dispatch_event(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event = args
        .first()
        .and_then(JsValue::as_object)
        .filter(|event| event.downcast_ref::<EventRef>().is_some())
        .ok_or_else(|| JsNativeError::typ().with_message("The argument is not an Event"))?;
    if has_flag(&event, |event| event.dispatching.get()) {
        let message = "The event is already being dispatched";
        return Err(crate::dom::dom_exception(
            context,
            "InvalidStateError",
            message,
        ));
    }

    let name = crate::dom::to_rust_string(&event.get(js_string!("type"), context)?, context)?;
    let bubbles = event.get(js_string!("bubbles"), context)?.to_boolean();
    let node_id = crate::dom::node_id_of_value(this);
    let (chain, reaches_window) = match node_id {
        Some(node_id) => event_path(&ctx, node_id),
        None => (Vec::new(), true),
    };
    let target: JsValue = match node_id {
        Some(node_id) => node_wrapper(&ctx, node_id, context).into(),
        None => context.global_object().into(),
    };
    crate::dom::define_value(&event, "target", target.clone(), context);
    crate::dom::define_value(&event, "srcElement", target, context);
    crate::dom::define_value(&event, "isTrusted", JsValue::from(false), context);

    // The `load` event of an element doesn't reach the window.
    let with_window = reaches_window && (name != "load" || chain.is_empty());
    dispatch(&ctx, context, &chain, with_window, &event, &name, bubbles);
    let prevented = has_flag(&event, |event| event.prevented.get());
    set_flag(&event, |event| {
        event.stopped.set(false);
        event.stopped_immediate.set(false);
    });

    // Clicks follow links, toggle checkboxes and so on, whoever they are from.
    let is_click = name == "click"
        && event
            .get(js_string!("button"), context)?
            .as_number()
            .is_some();
    if let Some(node_id) = node_id
        && is_click
        && !prevented
    {
        ctx.doc.borrow_mut().activate_by_script(node_id);
    }
    Ok(JsValue::from(!prevented))
}
