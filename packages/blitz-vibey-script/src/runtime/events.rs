//! Event dispatch, window listeners, and uncaught exception reporting.

use blitz_dom::{ClickEffect, ClickSource, NodeId};
use blitz_traits::events::{DomEvent, EventState};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, js_string};

use super::ScriptRuntime;
use crate::dom::event::{EventRef, create_event, create_event_for_dom_event};
use crate::dom::event_handlers as handlers;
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
    let handler = handlers::handled_event("error");
    if let Some(event) = handler {
        handlers::find_attribute(ctx, EventTarget::Window, event);
    }
    let has_listeners = {
        let state = ctx.state.borrow();
        let listeners = state.window_listeners.get("error");
        listeners.is_some_and(|listeners| !listeners.is_empty())
    };
    if !has_listeners {
        return;
    }

    let global: JsValue = context.global_object().into();
    let event_obj = create_event(ctx, "error", false, true, &global, context);
    let error_value = error
        .clone()
        .into_opaque(context)
        .unwrap_or_else(|_| js_str(&error.to_string()));
    let message = error_value
        .as_object()
        .and_then(|obj| obj.get(js_string!("message"), context).ok())
        .filter(|message| message.is_string())
        .unwrap_or_else(|| js_str(&error.to_string()));
    crate::dom::define_value(&event_obj, "message", message, context);
    crate::dom::define_value(&event_obj, "filename", js_str(""), context);
    crate::dom::define_value(&event_obj, "lineno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "colno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "error", error_value, context);

    let path = EventPath::only(&[]);
    dispatch(ctx, context, &path, true, &event_obj, "error", false);
}

impl ScriptRuntime {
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

    /// Keys and the clipboard edit the content of an element with `contenteditable`. Returns
    /// whether that was what the event was for.
    pub fn edit(&mut self, event: &DomEvent) -> bool {
        use blitz_traits::events::DomEventData as Data;

        let (kind, key, modifiers) = match &event.data {
            Data::KeyDown(key) => ("keydown", key.key.to_string(), Some(key.modifiers)),
            Data::KeyPress(key) => ("keypress", key.key.to_string(), Some(key.modifiers)),
            Data::Cut(_) => ("cut", String::new(), None),
            Data::Paste(paste) => {
                let text = paste.clipboard_data().get_data("text/plain");
                ("paste", text.unwrap_or_default().to_string(), None)
            }
            _ => return false,
        };
        let ctx = self.ctx.clone();
        let Some(focused) = ctx.doc.borrow().focused_editable() else {
            return false;
        };
        let Some(editor) = ctx.state.borrow().editor.clone() else {
            return false;
        };
        if kind == "cut"
            && let Some(text) = ctx.doc.borrow().get_selected_text()
        {
            let _ = ctx.doc.borrow().shell_provider.set_clipboard_text(text);
        }
        let flags = modifiers.map_or(0, |modifiers| {
            use keyboard_types::Modifiers;
            i32::from(modifiers.contains(Modifiers::SHIFT))
                | i32::from(modifiers.intersects(Modifiers::CONTROL | Modifiers::META)) << 1
                | i32::from(modifiers.contains(Modifiers::ALT)) << 2
        });
        let context = &mut self.context;
        let target = node_wrapper(&ctx, focused, context).into();
        let args = [target, js_str(kind), js_str(&key), JsValue::from(flags)];
        let result = editor.call(&JsValue::undefined(), &args, context);
        let is_done = match result {
            Ok(value) => value.to_boolean(),
            Err(error) => {
                report_js_error(&ctx, context, "editing", &error);
                false
            }
        };
        if is_done {
            ctx.doc.borrow().shell_provider.request_redraw();
            self.run_jobs("editing");
        }
        is_done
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
            // The chain only has the elements on the path.
            let may_be_elsewhere = ctx.doc.borrow().has_shadow_roots();
            let doc = ctx.doc.borrow();
            let has_attribute = handlers::handled_event(name).is_some_and(|event| {
                let mut chain = chain.iter();
                chain.any(|node_id| handlers::has_attribute(&doc, *node_id, event))
            });
            registry_hit || may_be_elsewhere || has_attribute || legacy_event_name(name).is_some()
        };
        if !may_have_listeners {
            return false;
        }

        let target: JsValue = node_wrapper(&ctx, chain[0], context).into();
        let event_obj = make_event(&ctx, &target, context);

        let has_shadow_roots = ctx.doc.borrow().has_shadow_roots();
        let path = if has_shadow_roots {
            let is_composed = event_obj
                .get(js_string!("composed"), context)
                .is_ok_and(|composed| composed.to_boolean());
            EventPath::new(&ctx, chain[0], None, is_composed)
        } else {
            EventPath::only(chain)
        };
        let with_window = path.reaches_window;
        ctx.state.borrow_mut().is_native_dispatch = true;
        let any_called = dispatch(&ctx, context, &path, with_window, &event_obj, name, bubbles);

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

    /// Tell the page what its policies have blocked. Returns whether there was anything.
    /// <https://www.w3.org/TR/CSP3/#report-violation>
    pub fn report_violations(&mut self) -> bool {
        let violations = {
            let doc = self.ctx.doc.borrow();
            match doc.policies().has_violations() {
                true => doc.policies().take_violations(),
                false => return false,
            }
        };
        let ctx = self.ctx.clone();
        for violation in violations {
            #[cfg(feature = "tracing")]
            tracing::warn!("{} blocks {}", violation.directive, violation.blocked);
            let (target, url) = {
                let doc = ctx.doc.borrow();
                let is_there = |id: &NodeId| {
                    let node = doc.get_node(*id);
                    node.is_some_and(|node| node.flags.is_in_document())
                };
                let element = violation.element.filter(is_there);
                let mut url = doc.document_url().clone();
                url.set_fragment(None);
                (element.unwrap_or(doc.root_node().id), url.to_string())
            };
            let disposition = match violation.is_report_only {
                true => "report",
                false => "enforce",
            };
            let context = &mut self.context;
            let target_object: JsValue = node_wrapper(&ctx, target, context).into();
            let name = "securitypolicyviolation";
            let event = create_event(&ctx, name, true, false, &target_object, context);
            crate::dom::event::set_event_interface(&event, "SecurityPolicyViolationEvent", context);
            for (name, value) in [
                ("documentURI", js_str(&url)),
                ("referrer", js_str("")),
                ("blockedURI", js_str(&violation.blocked)),
                ("violatedDirective", js_str(violation.directive)),
                ("effectiveDirective", js_str(violation.directive)),
                ("originalPolicy", js_str(&violation.policy)),
                ("sourceFile", js_str("")),
                ("sample", js_str(&violation.sample)),
                ("disposition", js_str(disposition)),
                ("statusCode", JsValue::from(200)),
                ("lineNumber", JsValue::from(0)),
                ("columnNumber", JsValue::from(0)),
                ("composed", JsValue::from(true)),
            ] {
                crate::dom::define_value(&event, name, value, context);
            }
            let path = EventPath::new(&ctx, target, None, true);
            let with_window = path.reaches_window;
            ctx.state.borrow_mut().is_native_dispatch = true;
            dispatch(&ctx, context, &path, with_window, &event, name, true);
            self.run_jobs("policy violation");
        }
        true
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
        let path = EventPath::only(&[]);
        ctx.state.borrow_mut().is_native_dispatch = true;
        let any_called = dispatch(&ctx, context, &path, true, &event_obj, name, false);
        if any_called {
            self.run_jobs("event microtasks");
        }
        any_called
    }
}

/// Whether listeners for the whole page don't keep it from scrolling, unless they say that they do.
/// <https://dom.spec.whatwg.org/#default-passive-value>
pub(crate) fn is_passive_by_default(event_type: &str) -> bool {
    matches!(
        event_type,
        "touchstart" | "touchmove" | "wheel" | "mousewheel"
    )
}

pub(super) fn window_add_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if let Some((event_type, mut listener)) = Listener::from_args(args, context)? {
        if let Some(event) = handlers::handled_event(&event_type) {
            handlers::find_attribute(&ctx, EventTarget::Window, event);
        }
        let is_passive = || is_passive_by_default(&event_type);
        listener.passive.get_or_insert_with(is_passive);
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
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum EventTarget {
    Node(NodeId),
    Window,
}

/// What an event goes through, starting with its target
#[derive(Default)]
pub(crate) struct EventPath {
    nodes: Vec<PathNode>,
    reaches_window: bool,
    /// Whether there are shadow trees on it, so that the event has different targets
    has_shadow_trees: bool,
}

struct PathNode {
    id: NodeId,
    /// What listeners there see as the target, and as the related target: nodes in shadow trees
    /// that they are not in are replaced by the hosts of these.
    target: NodeId,
    related_target: Option<NodeId>,
}

impl EventPath {
    /// The path of an event that is about a node but doesn't go anywhere else
    fn only(ids: &[NodeId]) -> Self {
        let target = ids.first().copied();
        let nodes = ids.iter().map(|&id| PathNode {
            id,
            target: target.unwrap_or(id),
            related_target: None,
        });
        Self {
            nodes: nodes.collect(),
            reaches_window: true,
            has_shadow_trees: false,
        }
    }

    /// See <https://dom.spec.whatwg.org/#concept-event-dispatch>
    fn new(
        ctx: &DomCtx,
        target: NodeId,
        related_target: Option<NodeId>,
        is_composed: bool,
    ) -> Self {
        let has_shadow_trees = ctx.doc.borrow().has_shadow_roots();
        if !has_shadow_trees {
            let doc = ctx.doc.borrow();
            let mut chain = vec![target];
            while let Some(parent) = doc
                .get_node(chain[chain.len() - 1])
                .and_then(|node| node.parent)
            {
                chain.push(parent);
            }
            let mut path = Self::only(&chain);
            path.reaches_window = chain.last() == Some(&doc.root_node().id);
            for node in &mut path.nodes {
                node.related_target = related_target;
            }
            return path;
        }

        let mut doc = ctx.doc.borrow_mut();
        doc.update_slots();
        let target_root = doc.tree_root(target);
        let mut nodes: Vec<PathNode> = Vec::new();
        let mut current = Some(target);
        while let Some(id) = current {
            let adjusted = doc.retarget(target, id);
            let related = related_target.map(|related| doc.retarget(related, id));
            // Moving within a shadow tree doesn't concern anything outside of it.
            let is_new_target = nodes.last().is_none_or(|last| last.target != adjusted);
            if is_new_target && related == Some(adjusted) && related_target != Some(target) {
                break;
            }
            nodes.push(PathNode {
                id,
                target: adjusted,
                related_target: related,
            });
            if id == target_root && !is_composed {
                let node = doc.get_node(id);
                if node.is_some_and(|node| node.shadow_root_data().is_some()) {
                    break;
                }
            }
            current = doc.get_node(id).and_then(|node| node.event_parent());
        }
        let last = nodes.last().map(|node| node.id);
        Self {
            nodes,
            reaches_window: last == Some(doc.root_node().id),
            has_shadow_trees,
        }
    }
}

/// <https://dom.spec.whatwg.org/#concept-event-listener-invoke>
fn legacy_event_name(name: &str) -> Option<&'static str> {
    match name {
        "animationstart" => Some("webkitAnimationStart"),
        "animationend" => Some("webkitAnimationEnd"),
        "animationiteration" => Some("webkitAnimationIteration"),
        "transitionend" => Some("webkitTransitionEnd"),
        _ => None,
    }
}

/// Dispatch an event along `path`, and to the window if `with_window` is set. The window is the
/// target itself if the path is empty. Returns whether any listener was called.
///
/// See <https://dom.spec.whatwg.org/#concept-event-dispatch>
pub(crate) fn dispatch(
    ctx: &DomCtx,
    context: &mut Context,
    path: &EventPath,
    with_window: bool,
    event: &JsObject,
    name: &str,
    bubbles: bool,
) -> bool {
    let mut steps: Vec<EventTarget> = path
        .nodes
        .iter()
        .map(|node| EventTarget::Node(node.id))
        .collect();
    if with_window {
        steps.push(EventTarget::Window);
    }

    // `window.event`: the event being dispatched is readable from the global object for the
    // duration of the dispatch, for listeners written against the old IE-style API
    // (`window.event.keyCode`) rather than the argument.
    let window = context.global_object();
    let previous_event = window
        .get(js_string!("event"), context)
        .unwrap_or(JsValue::undefined());
    crate::dom::define_value(&window, "event", event.clone().into(), context);
    let runs_jobs = std::mem::take(&mut ctx.state.borrow_mut().is_native_dispatch);
    set_flag(event, |event| {
        event.dispatching.set(true);
        event.runs_jobs.set(runs_jobs);
        let nodes = path.nodes.iter().map(|node| node.id).collect();
        *event.path.borrow_mut() = (nodes, with_window);
    });

    // Hosts are targets too, for what is outside of their shadow trees.
    let is_target = |depth: usize| match path.nodes.get(depth) {
        Some(node) => node.id == node.target,
        None => depth == 0,
    };
    let mut any_called = false;
    let capturing = steps
        .iter()
        .enumerate()
        .rev()
        .map(|(depth, target)| (depth, target, true));
    let bubbling = steps
        .iter()
        .enumerate()
        .filter(|(depth, _)| bubbles || is_target(*depth))
        .map(|(depth, target)| (depth, target, false));
    let mut seen_targets = None;
    let name_of_event = name;
    let is_trusted = event.get(js_string!("isTrusted"), context);
    let is_trusted = is_trusted.is_ok_and(|is_trusted| is_trusted.to_boolean());
    let legacy_name = legacy_event_name(name).filter(|_| is_trusted);
    for (depth, &target, is_capturing) in capturing.chain(bubbling) {
        if has_flag(event, |event| event.stopped.get()) {
            break;
        }
        let phase = match (is_target(depth), is_capturing) {
            (true, _) => 2,
            (_, true) => 1,
            (_, false) => 3,
        };
        if path.has_shadow_trees {
            // The window sees what the document does.
            let node = path.nodes.get(depth).or(path.nodes.last());
            let targets = node.map(|node| (node.target, node.related_target));
            if targets != seen_targets {
                seen_targets = targets;
                if let Some((target, related_target)) = targets {
                    set_targets(ctx, context, event, Some(target), related_target);
                }
            }
        }
        let is_called = call_listeners(ctx, context, target, is_capturing, phase, event, name);
        any_called |= is_called;
        // Old pages listen for what these events were called before.
        if let Some(legacy_name) = legacy_name.filter(|_| !is_called) {
            crate::dom::define_value(event, "type", js_str(legacy_name), context);
            let name = legacy_name;
            any_called |= call_listeners(ctx, context, target, is_capturing, phase, event, name);
            crate::dom::define_value(event, "type", js_str(name_of_event), context);
        }
    }

    if path.has_shadow_trees && !path.nodes.is_empty() {
        // Afterwards, nothing in a shadow tree is exposed.
        let last = path.nodes.last().filter(|node| {
            let doc = ctx.doc.borrow();
            let root = doc.tree_root(node.target);
            !crate::dom::shadow::is_shadow_root(&doc, root)
        });
        let related_target = last.and_then(|node| node.related_target);
        set_targets(
            ctx,
            context,
            event,
            last.map(|node| node.target),
            related_target,
        );
    }
    crate::dom::define_value(event, "currentTarget", JsValue::null(), context);
    crate::dom::define_value(event, "eventPhase", JsValue::from(0), context);
    set_flag(event, |event| {
        event.dispatching.set(false);
        event.path.take();
    });
    crate::dom::define_value(&window, "event", previous_event, context);
    any_called
}

fn set_targets(
    ctx: &DomCtx,
    context: &mut Context,
    event: &JsObject,
    target: Option<NodeId>,
    related_target: Option<NodeId>,
) {
    let target = crate::dom::node_or_null(ctx, target, context);
    crate::dom::define_value(event, "target", target.clone(), context);
    crate::dom::define_value(event, "srcElement", target, context);
    if related_target.is_some() {
        let related_target = crate::dom::node_or_null(ctx, related_target, context);
        crate::dom::define_value(event, "relatedTarget", related_target, context);
    }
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

/// Call the listeners of `target`, one of which can be its `on<event>` handler.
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

    let handled_event = handlers::handled_event(name);
    if let Some(event) = handled_event {
        handlers::find_attribute(ctx, target, event);
    }
    let listeners: Vec<Listener> = with_listeners(ctx, target, name, |listeners| {
        let listeners = listeners.iter().filter(|l| l.capture == is_capturing);
        listeners.cloned().collect()
    })
    .unwrap_or_default();
    if listeners.is_empty() {
        return false;
    }

    let current_target: JsValue = match target {
        EventTarget::Node(node_id) => node_wrapper(ctx, node_id, context).into(),
        EventTarget::Window => context.global_object().into(),
    };
    crate::dom::define_value(event, "currentTarget", current_target.clone(), context);
    crate::dom::define_value(event, "eventPhase", JsValue::from(phase), context);

    let arg: JsValue = event.clone().into();
    let runs_jobs = has_flag(event, |event| event.runs_jobs.get());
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
        let is_passive = listener.passive == Some(true);
        set_flag(event, |event| event.is_in_passive_listener.set(is_passive));
        let result = if let Some(callback) = &listener.callback {
            any_called = true;
            if callback.is_callable() {
                callback.call(&current_target, std::slice::from_ref(&arg), context)
            } else {
                callback
                    .get(js_string!("handleEvent"), context)
                    .and_then(|method| match method.as_callable() {
                        Some(method) => {
                            let this = callback.clone().into();
                            method.call(&this, std::slice::from_ref(&arg), context)
                        }
                        None => Err(JsNativeError::typ()
                            .with_message("handleEvent isn't a function")
                            .into()),
                    })
            }
        } else {
            let handler = handled_event
                .and_then(|event| handlers::current_handler(ctx, context, target, event))
                .filter(|handler| handler.is_callable());
            let Some(handler) = handler else { continue };
            any_called = true;
            call_handler(&handler, &current_target, event, name, context)
        };
        set_flag(event, |event| event.is_in_passive_listener.set(false));
        if let Err(error) = result {
            report_js_error(ctx, context, "event listener", &error);
        }
        if has_flag(event, |event| event.stopped_immediate.get()) {
            return true;
        }
        if runs_jobs {
            super::run_jobs(ctx, context, "event microtasks");
        }
    }
    any_called
}

/// Call an `on<event>` handler, which prevents the default action by what it returns.
/// <https://html.spec.whatwg.org/#the-event-handler-processing-algorithm>
fn call_handler(
    handler: &JsObject,
    current_target: &JsValue,
    event: &JsObject,
    name: &str,
    context: &mut Context,
) -> JsResult<JsValue> {
    let is_window = |value: &JsValue, context: &Context| {
        let object = value.as_object();
        object.is_some_and(|object| JsObject::equals(&object, &context.global_object()))
    };
    if name == "error" && is_window(current_target, context) {
        let mut args = Vec::new();
        for name in ["message", "filename", "lineno", "colno", "error"] {
            args.push(event.get(JsString::from(name), context)?);
        }
        // Other events than `ErrorEvent`s don't have these.
        if !args[2].is_undefined() {
            let result = handler.call(current_target, &args, context)?;
            if result.as_boolean() == Some(true) {
                set_flag(event, EventRef::prevent_default);
            }
            return Ok(result);
        }
    }
    let result = handler.call(current_target, &[event.clone().into()], context)?;
    let is_prevented = match name {
        "beforeunload" => !result.is_null_or_undefined(),
        _ => result.as_boolean() == Some(false),
    };
    if is_prevented {
        set_flag(event, EventRef::prevent_default);
    }
    Ok(result)
}

/// `dispatchEvent()`, for nodes and for the window
pub(crate) fn dispatch_event(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    dispatch_event_with(this, args, false, context)
}

pub(crate) fn dispatch_event_with(
    this: &JsValue,
    args: &[JsValue],
    is_trusted: bool,
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event = args
        .first()
        .and_then(JsValue::as_object)
        .filter(|event| event.downcast_ref::<EventRef>().is_some())
        .ok_or_else(|| JsNativeError::typ().with_message("The argument is not an Event"))?;
    if has_flag(&event, |event| {
        event.dispatching.get() || event.is_uninitialized.get()
    }) {
        let message = "The event is already being dispatched, or has no type";
        return Err(crate::dom::dom_exception(
            context,
            "InvalidStateError",
            message,
        ));
    }

    let name = crate::dom::to_rust_string(&event.get(js_string!("type"), context)?, context)?;
    let bubbles = event.get(js_string!("bubbles"), context)?.to_boolean();
    let node_id = crate::dom::node_id_of_value(this);
    let is_composed = event.get(js_string!("composed"), context)?.to_boolean();
    let related_target = event.get(js_string!("relatedTarget"), context)?;
    let related_target = crate::dom::node_id_of_value(&related_target);
    let path = match node_id {
        Some(node_id) => EventPath::new(&ctx, node_id, related_target, is_composed),
        None => EventPath::only(&[]),
    };
    let target: JsValue = match node_id {
        Some(node_id) => node_wrapper(&ctx, node_id, context).into(),
        None => context.global_object().into(),
    };
    crate::dom::define_value(&event, "target", target.clone(), context);
    crate::dom::define_value(&event, "srcElement", target, context);
    crate::dom::define_value(&event, "isTrusted", JsValue::from(is_trusted), context);

    // Clicks follow links, toggle checkboxes and so on, whoever they are from.
    let is_click = name == "click"
        && event
            .get(js_string!("button"), context)?
            .as_number()
            .is_some();
    let clicked = node_id.filter(|_| is_click);
    let source = ClickSource::Script { bubbles };
    let click_state = clicked.and_then(|node_id| ctx.doc.borrow_mut().begin_click(node_id, source));

    // The `load` event of an element doesn't reach the window.
    let with_window = path.reaches_window && (name != "load" || path.nodes.is_empty());
    dispatch(&ctx, context, &path, with_window, &event, &name, bubbles);
    let prevented = has_flag(&event, |event| event.prevented.get());
    set_flag(&event, |event| {
        event.stopped.set(false);
        event.stopped_immediate.set(false);
    });

    if prevented {
        if let Some(state) = click_state {
            ctx.doc.borrow_mut().cancel_click(state);
        }
    } else if let Some(node_id) = clicked {
        let effect = ctx
            .doc
            .borrow_mut()
            .activate_by_script(node_id, bubbles, click_state);
        if let Some(effect) = effect {
            finish_click(&ctx, effect, context)?;
        }
    }
    Ok(JsValue::from(!prevented))
}

/// Do what a click by a script leads to.
fn finish_click(ctx: &DomCtx, effect: ClickEffect, context: &mut Context) -> JsResult<()> {
    // Not what the page has defined on the element, or the control of a form with this name
    let call =
        |node: NodeId, interface: &str, name: &str, args: &[JsValue], context: &mut Context| {
            let proto = {
                let state = ctx.state.borrow();
                let interfaces = &state.protos().interfaces.all;
                let interface = interfaces.iter().find(|(other, ..)| *other == interface);
                interface.map(|(_, proto, _)| proto.clone())
            };
            let Some(proto) = proto else { return Ok(()) };
            let method = proto.get(JsString::from(name), context)?;
            if let Some(method) = method.as_callable() {
                let this = node_wrapper(ctx, node, context).into();
                method.call(&this, args, context)?;
            }
            Ok(())
        };
    match effect {
        ClickEffect::Label(control) => call(control, "HTMLElement", "click", &[], context),
        ClickEffect::Submit { form, submitter } => {
            let submitter = node_wrapper(ctx, submitter, context).into();
            let args = [submitter];
            call(form, "HTMLFormElement", "requestSubmit", &args, context)
        }
        ClickEffect::Reset { form } => call(form, "HTMLFormElement", "reset", &[], context),
        ClickEffect::Changed(control) => {
            for (name, is_composed) in [("input", true), ("change", false)] {
                let path = EventPath::new(ctx, control, None, is_composed);
                let target: JsValue = node_wrapper(ctx, control, context).into();
                let event = create_event(ctx, name, true, false, &target, context);
                crate::dom::define_value(&event, "composed", is_composed.into(), context);
                let with_window = path.reaches_window;
                dispatch(ctx, context, &path, with_window, &event, name, true);
            }
            Ok(())
        }
    }
}

/// Tell an element that what it shows has been loaded.
pub(crate) fn dispatch_load(ctx: &DomCtx, element: NodeId, context: &mut Context) {
    let path = EventPath::new(ctx, element, None, false);
    let target: JsValue = node_wrapper(ctx, element, context).into();
    let event = create_event(ctx, "load", false, false, &target, context);
    dispatch(ctx, context, &path, false, &event, "load", false);
}

/// Tell slots that their nodes have changed.
pub(crate) fn dispatch_slotchange(ctx: &DomCtx, context: &mut Context) -> bool {
    let slots = ctx.doc.borrow_mut().take_changed_slots();
    let any = !slots.is_empty();
    for slot in slots {
        let path = EventPath::new(ctx, slot, None, false);
        let target: JsValue = node_wrapper(ctx, slot, context).into();
        let event = create_event(ctx, "slotchange", true, false, &target, context);
        let with_window = path.reaches_window;
        dispatch(ctx, context, &path, with_window, &event, "slotchange", true);
    }
    any
}
