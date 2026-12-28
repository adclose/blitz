//! Event dispatch, window listeners, and uncaught exception reporting.

use blitz_dom::{BaseDocument, NodeId};
use blitz_traits::events::{DomEvent, EventState};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, Source, js_string};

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
            // `on<event>` handlers can only exist on nodes that script has touched
            // (i.e. nodes with a cached wrapper)
            let wrapper_hit = chain
                .iter()
                .any(|node_id| state.node_wrappers.contains_key(node_id));
            let doc = ctx.doc.borrow();
            let has_attribute = chain
                .iter()
                .any(|node_id| handler_attribute(&doc, *node_id, name).is_some());
            registry_hit || wrapper_hit || may_be_elsewhere || has_attribute
        } || context
            .global_object()
            .get(JsString::from(format!("on{name}")), context)
            .is_ok_and(|handler| handler.is_object());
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
        any_called |= call_listeners(ctx, context, target, is_capturing, phase, event, name);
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
    // Attributes are there before scripts add listeners.
    let first_handler = match &handler {
        None if !is_capturing => attribute_handler(ctx, context, target, name),
        _ => None,
    };
    if listeners.is_empty() && handler.is_none() && first_handler.is_none() {
        return false;
    }

    let current_target: JsValue = match target {
        EventTarget::Node(node_id) => node_wrapper(ctx, node_id, context).into(),
        EventTarget::Window => context.global_object().into(),
    };
    crate::dom::define_value(event, "currentTarget", current_target.clone(), context);
    crate::dom::define_value(event, "eventPhase", JsValue::from(phase), context);

    let arg: JsValue = event.clone().into();
    let call_handler = |handler: JsObject, context: &mut Context| match handler.call(
        &current_target,
        std::slice::from_ref(&arg),
        context,
    ) {
        Ok(result) => {
            if result.as_boolean() == Some(false) {
                set_flag(event, EventRef::prevent_default);
            }
        }
        Err(error) => report_js_error(ctx, context, "event listener", &error),
    };
    let runs_jobs = has_flag(event, |event| event.runs_jobs.get());
    let mut any_called = false;
    if let Some(handler) = first_handler {
        any_called = true;
        call_handler(handler, context);
        if runs_jobs {
            super::run_jobs(ctx, context, "event microtasks");
        }
        if has_flag(event, |event| event.stopped_immediate.get()) {
            return true;
        }
    }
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
        if runs_jobs {
            super::run_jobs(ctx, context, "event microtasks");
        }
    }
    if let Some(handler) = handler {
        any_called = true;
        call_handler(handler, context);
        if runs_jobs {
            super::run_jobs(ctx, context, "event microtasks");
        }
    }
    any_called
}

/// The code in an `on<event>` attribute of an element
fn handler_attribute<'a>(doc: &'a BaseDocument, node_id: NodeId, name: &str) -> Option<&'a str> {
    let element = doc.get_node(node_id)?.element_data()?;
    let mut attributes = element.attrs().iter();
    let attribute = attributes.find(|it| it.name.local.strip_prefix("on") == Some(name))?;
    Some(&attribute.value)
}

/// The function that an `on<event>` attribute stands for, unless scripts aren't allowed. Handlers
/// that scripts have set take precedence.
/// <https://html.spec.whatwg.org/#event-handler-content-attributes>
fn attribute_handler(
    ctx: &DomCtx,
    context: &mut Context,
    target: EventTarget,
    name: &str,
) -> Option<JsObject> {
    if !ctx.frame.allows_scripts {
        return None;
    }
    let (node_id, code) = {
        let doc = ctx.doc.borrow();
        // Some attributes of `<body>` are about the window.
        let is_for_window = crate::dom::WINDOW_REFLECTING_BODY_EVENTS.contains(&name);
        let body = doc.find_body_node().map(|body| body.id);
        let node_id = match target {
            EventTarget::Node(id) if is_for_window && body == Some(id) => return None,
            EventTarget::Node(id) => id,
            // This has been turned into a property.
            EventTarget::Window if is_for_window && name != "load" => body?,
            EventTarget::Window => return None,
        };
        (node_id, handler_attribute(&doc, node_id, name)?.to_string())
    };
    let key = (node_id, name.to_string());
    if let Some((known, handler)) = ctx.state.borrow().attribute_handlers.get(&key)
        && *known == code
    {
        return handler.clone();
    }

    // The names of what is around the element can be used as they are.
    let source = format!(
        "(function (element, form) {{ with (document) {{ with (form ?? {{}}) {{ with (element) {{\n\
         return function on{name}(event) {{\n{code}\n}};\n}} }} }} }})"
    );
    let element: JsValue = node_wrapper(ctx, node_id, context).into();
    let handler = context.eval(Source::from_bytes(&source)).and_then(|outer| {
        let form = match element.as_object() {
            Some(element) if target != EventTarget::Window => {
                element.get(js_string!("form"), context)?
            }
            _ => JsValue::undefined(),
        };
        let outer = outer.as_object().ok_or_else(|| {
            JsNativeError::syntax().with_message("the attribute isn't a function body")
        })?;
        outer.call(&JsValue::undefined(), &[element, form], context)
    });
    let handler = match handler {
        Ok(handler) => handler.as_object(),
        Err(error) => {
            report_js_error(ctx, context, &format!("on{name} attribute"), &error);
            None
        }
    };
    let mut state = ctx.state.borrow_mut();
    let handlers = &mut state.attribute_handlers;
    handlers.insert(key, (code, handler.clone()));
    handler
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
    let click_state = clicked.and_then(|node_id| ctx.doc.borrow_mut().begin_click(node_id));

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
        let control = ctx
            .doc
            .borrow_mut()
            .activate_by_script(node_id, click_state);
        if let Some(control) = control {
            let control = node_wrapper(&ctx, control, context);
            let click = control.get(js_string!("click"), context)?;
            if let Some(click) = click.as_callable() {
                click.call(&control.into(), &[], context)?;
            }
        }
    }
    Ok(JsValue::from(!prevented))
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
