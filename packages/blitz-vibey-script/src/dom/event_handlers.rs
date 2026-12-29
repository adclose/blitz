//! Event handlers: the `on<event>` attributes and properties.
//!
//! <https://html.spec.whatwg.org/#event-handler-attributes>

use std::sync::Arc;

use blitz_dom::csp::InlineKind;
use blitz_dom::{BaseDocument, NodeId, local_name};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::{PropertyDescriptor, PropertyKey};
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source};

use super::frames::call_in_document;
use super::{ForeignNodes, dom_ctx, node_id_of_value, node_wrapper};
use crate::runtime::{EventTarget, report_js_error};
use crate::state::{DomCtx, Listener};

/// The events for which elements, documents and the window have a handler, in order
const GLOBAL_EVENTS: &[&str] = &[
    "abort",
    "animationcancel",
    "animationend",
    "animationiteration",
    "animationstart",
    "auxclick",
    "beforeinput",
    "beforematch",
    "beforetoggle",
    "blur",
    "cancel",
    "canplay",
    "canplaythrough",
    "change",
    "click",
    "close",
    "command",
    "contextlost",
    "contextmenu",
    "contextrestored",
    "copy",
    "cuechange",
    "cut",
    "dblclick",
    "drag",
    "dragend",
    "dragenter",
    "dragleave",
    "dragover",
    "dragstart",
    "drop",
    "durationchange",
    "emptied",
    "ended",
    "error",
    "focus",
    "formdata",
    "gotpointercapture",
    "input",
    "invalid",
    "keydown",
    "keypress",
    "keyup",
    "load",
    "loadeddata",
    "loadedmetadata",
    "loadstart",
    "lostpointercapture",
    "mousedown",
    "mouseenter",
    "mouseleave",
    "mousemove",
    "mouseout",
    "mouseover",
    "mouseup",
    "paste",
    "pause",
    "play",
    "playing",
    "pointercancel",
    "pointerdown",
    "pointerenter",
    "pointerleave",
    "pointermove",
    "pointerout",
    "pointerover",
    "pointerup",
    "progress",
    "ratechange",
    "reset",
    "resize",
    "scroll",
    "scrollend",
    "securitypolicyviolation",
    "seeked",
    "seeking",
    "select",
    "selectionchange",
    "selectstart",
    "slotchange",
    "stalled",
    "submit",
    "suspend",
    "timeupdate",
    "toggle",
    "transitioncancel",
    "transitionend",
    "transitionrun",
    "transitionstart",
    "volumechange",
    "waiting",
    "webkitAnimationEnd",
    "webkitAnimationIteration",
    "webkitAnimationStart",
    "webkitTransitionEnd",
    "wheel",
];

/// Those of the window, which `<body>` and `<frameset>` have too
const WINDOW_EVENTS: &[&str] = &[
    "afterprint",
    "beforeprint",
    "beforeunload",
    "hashchange",
    "languagechange",
    "message",
    "messageerror",
    "offline",
    "online",
    "pagehide",
    "pagereveal",
    "pageshow",
    "pageswap",
    "popstate",
    "rejectionhandled",
    "storage",
    "unhandledrejection",
    "unload",
];

/// The other events that `<body>` and `<frameset>` handle for the window
const BODY_EVENTS: &[&str] = &["blur", "error", "focus", "load", "resize", "scroll"];

/// Those of documents only
const DOCUMENT_EVENTS: &[&str] = &["readystatechange", "visibilitychange"];

/// Those of documents and of elements
const FULLSCREEN_EVENTS: &[&str] = &["fullscreenchange", "fullscreenerror"];

/// Pages take these for a sign of a touch screen.
const TOUCH_EVENTS: &[&str] = if cfg!(any(target_os = "android", target_os = "ios")) {
    &["touchcancel", "touchend", "touchmove", "touchstart"]
} else {
    &[]
};

/// An event that there are handlers for
pub(crate) type HandledEvent = &'static str;

/// `name`, if there are handlers for this event
pub(crate) fn handled_event(name: &str) -> Option<HandledEvent> {
    let lists = [
        GLOBAL_EVENTS,
        WINDOW_EVENTS,
        DOCUMENT_EVENTS,
        FULLSCREEN_EVENTS,
        TOUCH_EVENTS,
    ];
    lists.into_iter().find_map(|events| {
        let index = events.binary_search(&name).ok()?;
        Some(events[index])
    })
}

/// The same for the name of an attribute or a property
fn event_of_attribute(name: &str) -> Option<HandledEvent> {
    let name = name.strip_prefix("on")?;
    handled_event(name).or_else(|| {
        let mut prefixed = GLOBAL_EVENTS.iter().filter(|it| it.starts_with("webkit"));
        let event = prefixed.find(|it| it.to_ascii_lowercase() == name);
        event.copied()
    })
}

fn is_for_window(event: HandledEvent) -> bool {
    BODY_EVENTS.contains(&event) || WINDOW_EVENTS.contains(&event)
}

#[derive(Clone)]
enum Callback {
    None,
    /// An attribute, whose code hasn't been compiled so far
    Code(String),
    /// This isn't necessarily a function. Then it doesn't do anything.
    Object(JsObject),
}

/// What handles an event of a target. Its place among the listeners is that of a [`Listener`]
/// without a callback.
pub(crate) struct Handler {
    callback: Callback,
    /// The element whose attribute has been taken into account
    element: Option<NodeId>,
}

/// The code in an `on<event>` attribute of an element
fn attribute(doc: &BaseDocument, node_id: NodeId, event: HandledEvent) -> Option<&str> {
    let element = doc.get_node(node_id)?.element_data()?;
    let mut attributes = element.attrs().iter();
    let attribute = attributes.find(|it| {
        let name = it.name.local.strip_prefix("on");
        name.is_some_and(|name| name.eq_ignore_ascii_case(event))
    })?;
    Some(&attribute.value)
}

pub(crate) fn has_attribute(doc: &BaseDocument, node_id: NodeId, event: HandledEvent) -> bool {
    attribute(doc, node_id, event).is_some()
}

/// Set a handler, and give it a place among the listeners if there was none.
fn set_callback(
    ctx: &DomCtx,
    target: EventTarget,
    event: HandledEvent,
    callback: Callback,
    element: Option<NodeId>,
) {
    let mut state = ctx.state.borrow_mut();
    let is_active = !matches!(callback, Callback::None);
    let handlers = state.handlers.entry(target).or_default();
    let handler = handlers.entry(event).or_insert(Handler {
        callback: Callback::None,
        element: None,
    });
    handler.callback = callback;
    handler.element = element.or(handler.element);

    let listeners = match target {
        EventTarget::Node(node_id) => state.node_listeners.entry(node_id).or_default(),
        EventTarget::Window => &mut state.window_listeners,
    };
    if is_active {
        let listeners = listeners.entry(event.to_string()).or_default();
        Listener::of_handler().add_to(listeners);
    } else if let Some(listeners) = listeners.get_mut(event) {
        listeners.retain(|listener| listener.callback.is_some());
    }
}

/// Take the attribute of an element into account, which comes before the listeners that scripts
/// are going to add.
pub(crate) fn find_attribute(ctx: &DomCtx, target: EventTarget, event: HandledEvent) {
    let (element, code) = {
        let doc = ctx.doc.borrow();
        let state = ctx.state.borrow();
        let known = state.handlers.get(&target).and_then(|it| it.get(event));
        let element = match target {
            EventTarget::Node(_) if known.is_some() => return,
            EventTarget::Node(node_id) => node_id,
            EventTarget::Window if !is_for_window(event) => return,
            EventTarget::Window => {
                let root = doc.try_root_element();
                let body = root.into_iter().flat_map(|root| &root.children).find(|id| {
                    let node = doc.get_node(**id);
                    node.is_some_and(|node| is_body(&node.data))
                });
                match body {
                    Some(body) if known.is_none_or(|it| it.element != Some(*body)) => *body,
                    _ => return,
                }
            }
        };
        match attribute(&doc, element, event) {
            Some(code) => (element, code.to_string()),
            None => return,
        }
    };
    let callback = Callback::Code(code);
    set_callback(ctx, target, event, callback, Some(element));
}

fn is_body(data: &blitz_dom::NodeData) -> bool {
    data.is_element_with_tag_name(&local_name!("body"))
        || data.is_element_with_tag_name(&local_name!("frameset"))
}

/// Whose events the handlers of a node are for, if any
fn target_of(ctx: &DomCtx, node_id: NodeId, event: HandledEvent) -> Option<EventTarget> {
    if is_for_window(event) {
        let doc = ctx.doc.borrow();
        if is_body(&doc.get_node(node_id)?.data) {
            drop(doc);
            // Other documents don't have a window.
            return (!super::node::is_inert(ctx, node_id)).then_some(EventTarget::Window);
        }
    }
    Some(EventTarget::Node(node_id))
}

/// Scripts have changed or removed an attribute.
pub(crate) fn attribute_changed(ctx: &DomCtx, node_id: NodeId, name: &str, value: Option<&str>) {
    let Some(event) = event_of_attribute(name) else {
        return;
    };
    let callback = value.map_or(Callback::None, |code| Callback::Code(code.to_string()));
    if let Some(target) = target_of(ctx, node_id, event) {
        set_callback(ctx, target, event, callback, Some(node_id));
    }
}

/// Images have one too, which nothing else depends on.
fn form_owner(doc: &BaseDocument, node_id: NodeId) -> Option<NodeId> {
    let is_image = {
        let data = &doc.get_node(node_id)?.data;
        data.is_element_with_tag_name(&local_name!("img"))
    };
    if !is_image {
        return doc.form_owner(node_id);
    }
    let mut ancestor = doc.get_node(node_id)?.parent;
    while let Some(node) = ancestor.and_then(|id| doc.get_node(id)) {
        if node.data.is_element_with_tag_name(&local_name!("form")) {
            return Some(node.id);
        }
        ancestor = node.parent;
    }
    None
}

/// The current handler, unless scripts aren't allowed
pub(crate) fn current_handler(
    ctx: &DomCtx,
    context: &mut Context,
    target: EventTarget,
    event: HandledEvent,
) -> Option<JsObject> {
    find_attribute(ctx, target, event);
    let (code, element) = {
        let state = ctx.state.borrow();
        let handler = state.handlers.get(&target)?.get(event)?;
        match &handler.callback {
            Callback::None => return None,
            Callback::Object(object) => return Some(object.clone()),
            Callback::Code(code) => (code.clone(), handler.element?),
        }
    };
    if !ctx.frame.allows_scripts || super::node::is_inert(ctx, element) {
        return None;
    }

    let policies = Arc::clone(ctx.doc.borrow().policies());
    let kind = InlineKind::ScriptAttribute;
    if !policies.allows_inline(kind, &code, None, Some(element)) {
        // It keeps its place, as if it didn't work.
        let mut state = ctx.state.borrow_mut();
        let handlers = state.handlers.get_mut(&target)?;
        handlers.get_mut(event)?.callback = Callback::None;
        return None;
    }

    // The names of what is around the element can be used as they are.
    let name = event.to_ascii_lowercase();
    let parameters = match (target, event) {
        (EventTarget::Window, "error") => "event, source, lineno, colno, error",
        _ => "event",
    };
    // The name of the function isn't one that its code can use: `onload()` in `<body onload>` is
    // about a function of the page.
    let function = if code.contains(&format!("on{name}")) {
        format!("return {{ on{name}: function ({parameters}) {{\n{code}\n}} }}.on{name};")
    } else {
        format!("return function on{name}({parameters}) {{\n{code}\n}};")
    };
    let source = match target {
        EventTarget::Node(_) => format!(
            "(function (element, form) {{ with (document) {{ with (form ?? {{}}) {{ with (element) {{\n\
             {function}\n}} }} }} }})"
        ),
        EventTarget::Window => format!("(function () {{ {function} }})"),
    };
    let form = form_owner(&ctx.doc.borrow(), element);
    let form = super::node_or_null(ctx, form, context);
    let element: JsValue = node_wrapper(ctx, element, context).into();
    let function = context.eval(Source::from_bytes(&source)).and_then(|outer| {
        let outer = outer.as_object().ok_or_else(|| {
            JsNativeError::syntax().with_message("the attribute isn't a function body")
        })?;
        outer.call(&JsValue::undefined(), &[element, form], context)
    });
    let function = match function {
        Ok(function) => function.as_object(),
        Err(error) => {
            report_js_error(ctx, context, &format!("on{name} attribute"), &error);
            None
        }
    };
    // A handler that doesn't work keeps its place.
    let mut state = ctx.state.borrow_mut();
    if let Some(handlers) = state.handlers.get_mut(&target)
        && let Some(handler) = handlers.get_mut(event)
    {
        let callback = function.clone().map(Callback::Object);
        handler.callback = callback.unwrap_or(Callback::None);
    }
    function
}

/// Whose handler `on<event>` is about. This is `None` for prototypes and for `<body>` elements
/// without a window.
fn target_of_value(
    ctx: &DomCtx,
    this: &JsValue,
    event: HandledEvent,
    context: &Context,
) -> Option<EventTarget> {
    if let Some(node_id) = node_id_of_value(this) {
        return target_of(ctx, node_id, event);
    }
    let node_proto = ctx.state.borrow().protos().node.clone();
    let mut object = this
        .as_object()
        .filter(|this| !JsObject::equals(this, &context.global_object()));
    while let Some(current) = object {
        if JsObject::equals(&current, &node_proto) {
            return None;
        }
        object = current.prototype();
    }
    Some(EventTarget::Window)
}

/// The arguments end with the name of the event.
fn event_arg(args: &[JsValue]) -> Option<HandledEvent> {
    let name = args.last()?.as_string()?.to_std_string_lossy();
    handled_event(&name)
}

fn get_handler(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let handler = event_arg(args).and_then(|event| {
        let target = target_of_value(&ctx, this, event, context)?;
        current_handler(&ctx, context, target, event)
    });
    Ok(handler.map_or(JsValue::null(), JsValue::from))
}

fn set_handler(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if let Some(event) = event_arg(args)
        && let Some(target) = target_of_value(&ctx, this, event, context)
    {
        find_attribute(&ctx, target, event);
        let object = args[0].as_object();
        let callback = object.map_or(Callback::None, Callback::Object);
        set_callback(&ctx, target, event, callback, None);
    }
    Ok(JsValue::undefined())
}

/// Define `on<event>` properties for `events` on each of `objects`.
fn define(objects: &[&JsObject], events: &[HandledEvent], context: &mut Context) {
    let global = context.global_object();
    for &event in events {
        let name = format!("on{}", event.to_ascii_lowercase());
        let getter = NativeFunction::from_copy_closure(move |this, _, context| {
            let args = [JsString::from(event).into()];
            call_in_document(get_handler, this, &args, ForeignNodes::Hide, context)
        });
        let getter = FunctionObjectBuilder::new(context.realm(), getter)
            .name(JsString::from(format!("get {name}")))
            .length(0)
            .build();
        let setter = NativeFunction::from_copy_closure(move |this, args, context| {
            let value = args.first().cloned().unwrap_or_default();
            let args = [value, JsString::from(event).into()];
            call_in_document(set_handler, this, &args, ForeignNodes::Hide, context)
        });
        let setter = FunctionObjectBuilder::new(context.realm(), setter)
            .name(JsString::from(format!("set {name}")))
            .length(1)
            .build();
        for object in objects {
            let property = PropertyDescriptor::builder()
                .get(getter.clone())
                .set(setter.clone())
                .enumerable(JsObject::equals(object, &global))
                .configurable(true);
            let key = PropertyKey::from(JsString::from(name.as_str()));
            let result = object.define_property_or_throw(key, property.build(), context);
            result.expect("failed to define an event handler");
        }
    }
}

pub(crate) fn init(ctx: &DomCtx, context: &mut Context) {
    let window = context.global_object();
    let (document, shadow_root, interface) = {
        let state = ctx.state.borrow();
        let protos = state.protos();
        let all = protos.interfaces.all.to_vec();
        let interface = move |name: &str| {
            let interface = all.iter().find(|(other, ..)| *other == name);
            interface.map(|(_, proto, _)| proto.clone()).unwrap()
        };
        (
            protos.document.clone(),
            protos.shadow_root.clone(),
            interface,
        )
    };
    let [html, svg, math_ml] = ["HTMLElement", "SVGElement", "MathMLElement"].map(&interface);
    let [body, frameset] = ["HTMLBodyElement", "HTMLFrameSetElement"].map(&interface);
    let everything = [&window, &document, &html, &svg, &math_ml];
    define(&everything, GLOBAL_EVENTS, context);
    define(&everything, TOUCH_EVENTS, context);
    define(&[&window, &body, &frameset], WINDOW_EVENTS, context);
    define(&[&body, &frameset], BODY_EVENTS, context);
    define(&[&document], DOCUMENT_EVENTS, context);
    let element = interface("Element");
    define(&[&document, &element], FULLSCREEN_EVENTS, context);
    define(&[&shadow_root], &["slotchange"], context);
}

#[test]
fn events_are_sorted() {
    for events in [GLOBAL_EVENTS, WINDOW_EVENTS, DOCUMENT_EVENTS] {
        assert!(events.is_sorted());
    }
}
