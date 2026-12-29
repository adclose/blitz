//! JS `Event` objects dispatched to script event listeners.

use std::cell::{Cell, RefCell};

use blitz_dom::NodeId;
use blitz_traits::events::{
    BlitzDataTransferArc, BlitzKeyEvent, BlitzPointerEvent, BlitzWheelDelta, DomEvent, DomEventData,
};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArray;
use boa_engine::value::JsValue;
use boa_engine::{Context, Finalize, JsData, JsNativeError, JsResult, Trace};
use keyboard_types::Modifiers;

use super::{define_accessor, define_method, define_value, js_str, to_rust_string};
use crate::state::{DomCtx, rounded_millis};

/// Native data attached to JS `Event` objects. Tracks the flags set by
/// `preventDefault` / `stopPropagation` so they can be read back after dispatch.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct EventRef {
    #[unsafe_ignore_trace]
    cancelable: Cell<bool>,
    #[unsafe_ignore_trace]
    pub prevented: Cell<bool>,
    #[unsafe_ignore_trace]
    pub stopped: Cell<bool>,
    #[unsafe_ignore_trace]
    pub stopped_immediate: Cell<bool>,
    #[unsafe_ignore_trace]
    pub dispatching: Cell<bool>,
    /// Whether this comes from `createEvent()` and hasn't got a type so far
    #[unsafe_ignore_trace]
    pub is_uninitialized: Cell<bool>,
    /// Whether the listener that runs has promised not to prevent the default action
    #[unsafe_ignore_trace]
    pub is_in_passive_listener: Cell<bool>,
    /// Whether promise jobs run after each listener
    #[unsafe_ignore_trace]
    pub runs_jobs: Cell<bool>,
    /// The nodes that the event goes through while it is dispatched, and whether the window follows
    #[unsafe_ignore_trace]
    pub path: RefCell<(Vec<NodeId>, bool)>,
}

impl EventRef {
    pub(crate) fn prevent_default(&self) {
        if self.cancelable.get() && !self.is_in_passive_listener.get() {
            self.prevented.set(true);
        }
    }
}

pub(crate) fn init_event_proto(proto: &JsObject, context: &mut Context) {
    define_method(proto, "preventDefault", 0, prevent_default, context);
    define_method(proto, "stopPropagation", 0, stop_propagation, context);
    define_method(
        proto,
        "stopImmediatePropagation",
        0,
        stop_immediate_propagation,
        context,
    );
    define_accessor(
        proto,
        "defaultPrevented",
        Some(default_prevented),
        None,
        context,
    );
    define_accessor(
        proto,
        "cancelBubble",
        Some(cancel_bubble),
        Some(set_cancel_bubble),
        context,
    );
    // `Event.getModifierState(key)`. React's synthetic keyboard/mouse events
    // call `nativeEvent.getModifierState(...)`; without it, dispatching a
    // key/mouse event into React throws "not a callable function". Reads back
    // the event's own `ctrlKey`/`shiftKey`/`altKey`/`metaKey` fields.
    define_method(proto, "getModifierState", 1, get_modifier_state, context);
    define_method(proto, "composedPath", 0, composed_path, context);
}

/// The path of the event, without what is hidden in closed shadow trees from where it is now.
///
/// See <https://dom.spec.whatwg.org/#dom-event-composedpath>
fn composed_path(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = super::dom_ctx(context)?;
    let Some((path, reaches_window)) = event_ref(this, |event| event.path.borrow().clone()) else {
        return Ok(JsArray::new(context)?.into());
    };
    let current = match this.as_object() {
        Some(event) => event.get(boa_engine::js_string!("currentTarget"), context)?,
        None => JsValue::undefined(),
    };
    let current = super::node_id_of_value(&current);
    let visible: Vec<NodeId> = {
        let doc = ctx.doc.borrow();
        let current = current.unwrap_or_else(|| doc.root_node().id);
        let is_visible = |id: &NodeId| {
            let mut root = doc.tree_root(*id);
            loop {
                let node = doc.get_node(root);
                let Some(data) = node.and_then(|node| node.shadow_root_data()) else {
                    return true;
                };
                if !data.options.is_open && !doc.is_in_tree_of(root, current) {
                    return false;
                }
                root = doc.tree_root(data.host);
            }
        };
        path.into_iter().filter(is_visible).collect()
    };
    let mut targets: Vec<JsValue> = visible
        .into_iter()
        .map(|id| super::node_wrapper(&ctx, id, context).into())
        .collect();
    if reaches_window {
        targets.push(context.global_object().into());
    }
    Ok(JsArray::from_iter(targets, context).into())
}

/// Whether events that users cause go on from a shadow tree to its host
fn is_composed(name: &str) -> bool {
    matches!(
        name,
        "click"
            | "auxclick"
            | "dblclick"
            | "contextmenu"
            | "wheel"
            | "input"
            | "beforeinput"
            | "focus"
            | "blur"
            | "focusin"
            | "focusout"
            | "copy"
            | "cut"
            | "paste"
            | "drop"
            | "selectstart"
    ) || (["key", "mouse", "pointer", "touch", "drag", "composition"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        && !name.ends_with("enter")
        && !name.ends_with("leave"))
        || matches!(name, "dragenter" | "dragleave")
}

fn get_modifier_state(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let key = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let prop = match key.as_str() {
        "Control" => "ctrlKey",
        "Shift" => "shiftKey",
        "Alt" => "altKey",
        "Meta" => "metaKey",
        _ => return Ok(JsValue::from(false)),
    };
    let state = this
        .as_object()
        .and_then(|obj| obj.get(boa_engine::JsString::from(prop), context).ok())
        .map(|value| value.to_boolean())
        .unwrap_or(false);
    Ok(JsValue::from(state))
}

fn event_ref<T>(this: &JsValue, f: impl FnOnce(&EventRef) -> T) -> Option<T> {
    this.as_object()
        .and_then(|obj| obj.downcast_ref::<EventRef>().map(|event| f(&event)))
}

fn prevent_default(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    event_ref(this, EventRef::prevent_default);
    Ok(JsValue::undefined())
}

fn stop_propagation(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    event_ref(this, |event| event.stopped.set(true));
    Ok(JsValue::undefined())
}

fn stop_immediate_propagation(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    event_ref(this, |event| {
        event.stopped.set(true);
        event.stopped_immediate.set(true);
    });
    Ok(JsValue::undefined())
}

fn cancel_bubble(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let is_stopped = event_ref(this, |event| event.stopped.get());
    Ok(JsValue::from(is_stopped.unwrap_or(false)))
}

fn set_cancel_bubble(this: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    if args.first().is_some_and(JsValue::to_boolean) {
        event_ref(this, |event| event.stopped.set(true));
    }
    Ok(JsValue::undefined())
}

fn default_prevented(this: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(
        event_ref(this, |event| event.prevented.get()).unwrap_or(false),
    ))
}

/// Create a JS event object with the standard `Event` fields
pub(crate) fn create_event(
    ctx: &DomCtx,
    event_type: &str,
    bubbles: bool,
    cancelable: bool,
    target: &JsValue,
    context: &mut Context,
) -> JsObject {
    let time = ctx.state.borrow().script_time();
    create_event_at(ctx, event_type, bubbles, cancelable, target, time, context)
}

pub(crate) fn create_event_at(
    ctx: &DomCtx,
    event_type: &str,
    bubbles: bool,
    cancelable: bool,
    target: &JsValue,
    millis: f64,
    context: &mut Context,
) -> JsObject {
    let proto = ctx.state.borrow().protos().event.clone();
    let event = JsObject::from_proto_and_data(
        Some(proto),
        EventRef {
            cancelable: Cell::new(cancelable),
            prevented: Cell::default(),
            stopped: Cell::default(),
            stopped_immediate: Cell::default(),
            dispatching: Cell::default(),
            is_uninitialized: Cell::default(),
            is_in_passive_listener: Cell::default(),
            runs_jobs: Cell::default(),
            path: RefCell::default(),
        },
    );
    define_value(&event, "type", js_str(event_type), context);
    define_value(&event, "target", target.clone(), context);
    define_value(&event, "srcElement", target.clone(), context);
    define_value(&event, "currentTarget", JsValue::null(), context);
    define_value(&event, "bubbles", JsValue::from(bubbles), context);
    define_value(&event, "cancelable", JsValue::from(cancelable), context);
    define_value(&event, "composed", JsValue::from(false), context);
    define_value(&event, "isTrusted", JsValue::from(true), context);
    define_value(&event, "eventPhase", JsValue::from(2), context);
    define_value(&event, "timeStamp", JsValue::from(millis), context);
    event
}

/// `__blitz_create_event(type, bubbles, cancelable)`: an event for scripts to dispatch
pub(crate) fn create_script_event(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = super::dom_ctx(context)?;
    let event_type = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let flag = |index: usize| args.get(index).is_some_and(JsValue::to_boolean);
    let (bubbles, cancelable) = (flag(1), flag(2));
    let target = JsValue::null();
    let event = create_event(&ctx, &event_type, bubbles, cancelable, &target, context);
    define_value(&event, "isTrusted", JsValue::from(false), context);
    define_value(&event, "eventPhase", JsValue::from(0), context);
    Ok(event.into())
}

/// `__blitz_init_event(event, cancelable)`: reset the flags of an event for `initEvent()`
pub(crate) fn init_script_event(
    _: &JsValue,
    args: &[JsValue],
    _: &mut Context,
) -> JsResult<JsValue> {
    let cancelable = args.get(1).is_some_and(JsValue::to_boolean);
    let is_dispatching = event_ref(args.first().unwrap_or(&JsValue::undefined()), |event| {
        if !event.dispatching.get() {
            event.cancelable.set(cancelable);
            event.prevented.set(false);
            event.stopped.set(false);
            event.stopped_immediate.set(false);
            event.is_uninitialized.set(false);
        }
        event.dispatching.get()
    });
    Ok(JsValue::from(is_dispatching == Some(false)))
}

/// `__blitz_mark_event(event, isUninitialized)`: for `createEvent()`, and for the end of a
/// dispatch to targets that aren't nodes
pub(crate) fn mark_script_event(
    _: &JsValue,
    args: &[JsValue],
    _: &mut Context,
) -> JsResult<JsValue> {
    let is_uninitialized = args.get(1).is_some_and(JsValue::to_boolean);
    event_ref(args.first().unwrap_or(&JsValue::undefined()), |event| {
        event.is_uninitialized.set(is_uninitialized);
        event.stopped.set(false);
        event.stopped_immediate.set(false);
    });
    Ok(JsValue::undefined())
}

/// Make `event` an instance of the interface `name` (a global defined by the bootstrap
/// script).
pub(crate) fn set_event_interface(event: &JsObject, name: &str, context: &mut Context) {
    let Some(proto) = interface_prototype(name, context) else {
        return;
    };
    event.set_prototype(Some(proto));
}

fn interface_prototype(name: &str, context: &mut Context) -> Option<JsObject> {
    let interface = context
        .global_object()
        .get(boa_engine::JsString::from(name), context)
        .ok()?
        .as_object()?;
    interface
        .get(boa_engine::js_string!("prototype"), context)
        .ok()?
        .as_object()
}

#[derive(Trace, Finalize, JsData)]
struct DataTransferRef {
    #[unsafe_ignore_trace]
    store: BlitzDataTransferArc,
}

impl DataTransferRef {
    fn wrap(store: BlitzDataTransferArc, context: &mut Context) -> JsObject {
        let proto = interface_prototype("DataTransfer", context);
        let object = JsObject::from_proto_and_data(proto, Self { store });
        define_method(&object, "getData", 1, Self::get_data, context);
        define_method(&object, "setData", 2, Self::set_data, context);
        define_method(&object, "clearData", 0, Self::clear_data, context);
        define_accessor(&object, "types", Some(Self::types), None, context);
        object
    }

    fn store(this: &JsValue) -> JsResult<BlitzDataTransferArc> {
        this.as_object()
            .and_then(|obj| obj.downcast_ref::<Self>().map(|data| data.store.clone()))
            .ok_or_else(|| {
                JsNativeError::typ()
                    .with_message("Expected a DataTransfer")
                    .into()
            })
    }

    fn get_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let format = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
        let text = Self::store(this)?.borrow().get_data(&format);
        Ok(js_str(text.as_deref().unwrap_or_default()))
    }

    fn set_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let format = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
        let data = to_rust_string(args.get(1).unwrap_or(&JsValue::undefined()), context)?;
        let _ = Self::store(this)?.borrow_mut().set_data(&format, &data);
        Ok(JsValue::undefined())
    }

    fn clear_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let format = args
            .first()
            .map(|arg| to_rust_string(arg, context))
            .transpose()?;
        let _ = Self::store(this)?
            .borrow_mut()
            .clear_data(format.as_deref());
        Ok(JsValue::undefined())
    }

    fn types(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let types = Self::store(this)?.borrow().types();
        Ok(JsArray::from_iter(types.iter().map(|name| js_str(name)), context).into())
    }
}

fn add_modifiers(event: &JsObject, mods: Modifiers, context: &mut Context) {
    define_value(
        event,
        "ctrlKey",
        JsValue::from(mods.contains(Modifiers::CONTROL)),
        context,
    );
    define_value(
        event,
        "shiftKey",
        JsValue::from(mods.contains(Modifiers::SHIFT)),
        context,
    );
    define_value(
        event,
        "altKey",
        JsValue::from(mods.contains(Modifiers::ALT)),
        context,
    );
    define_value(
        event,
        "metaKey",
        JsValue::from(mods.contains(Modifiers::META)),
        context,
    );
}

fn add_pointer_fields(event: &JsObject, data: &BlitzPointerEvent, context: &mut Context) {
    define_value(
        event,
        "clientX",
        JsValue::from(data.client_x() as f64),
        context,
    );
    define_value(
        event,
        "clientY",
        JsValue::from(data.client_y() as f64),
        context,
    );
    define_value(event, "x", JsValue::from(data.client_x() as f64), context);
    define_value(event, "y", JsValue::from(data.client_y() as f64), context);
    define_value(event, "pageX", JsValue::from(data.page_x() as f64), context);
    define_value(event, "pageY", JsValue::from(data.page_y() as f64), context);
    define_value(
        event,
        "screenX",
        JsValue::from(data.screen_x() as f64),
        context,
    );
    define_value(
        event,
        "screenY",
        JsValue::from(data.screen_y() as f64),
        context,
    );
    define_value(
        event,
        "offsetX",
        JsValue::from(data.element_x() as f64),
        context,
    );
    define_value(
        event,
        "offsetY",
        JsValue::from(data.element_y() as f64),
        context,
    );
    define_value(event, "button", JsValue::from(data.button as u8), context);
    define_value(
        event,
        "buttons",
        JsValue::from(data.buttons.bits()),
        context,
    );
    define_value(event, "detail", JsValue::from(1), context);
    add_modifiers(event, data.mods, context);
}

/// How far the pointer has moved, and properties that only older pages use
fn add_legacy_pointer_fields(
    event: &JsObject,
    data: &BlitzPointerEvent,
    is_move: bool,
    context: &mut Context,
) {
    let position = (data.screen_x(), data.screen_y());
    let mut movement = (0.0, 0.0);
    if let Some(ctx) = super::current_ctx(context) {
        let mut state = ctx.state.borrow_mut();
        // A move causes several events, all of which have the same movement.
        let (before, last) = state.pointer_positions.unwrap_or((position, position));
        let before = if position == last { before } else { last };
        state.pointer_positions = Some((before, position));
        if is_move {
            movement = (position.0 - before.0, position.1 - before.1);
        }
    }
    let which = match is_move && data.buttons.is_empty() {
        true => 0,
        false => data.button as u8 + 1,
    };
    for (name, value) in [
        ("movementX", f64::from(movement.0)),
        ("movementY", f64::from(movement.1)),
        ("layerX", f64::from(data.element_x())),
        ("layerY", f64::from(data.element_y())),
        ("which", f64::from(which)),
    ] {
        define_value(event, name, JsValue::from(value), context);
    }
}

fn add_key_fields(
    event: &JsObject,
    data: &BlitzKeyEvent,
    is_keypress: bool,
    context: &mut Context,
) {
    // Legacy fields: `keypress` reports the character, `keydown`/`keyup` the key
    let char_code = if is_keypress { data.char_code() } else { 0 };
    let key_code = if is_keypress {
        char_code
    } else {
        data.key_code()
    };
    define_value(event, "charCode", JsValue::from(char_code), context);
    define_value(event, "keyCode", JsValue::from(key_code), context);
    define_value(event, "which", JsValue::from(key_code), context);
    define_value(event, "key", js_str(&data.key.to_string()), context);
    define_value(event, "code", js_str(&data.code.to_string()), context);
    define_value(
        event,
        "location",
        JsValue::from(data.location as u32),
        context,
    );
    define_value(
        event,
        "repeat",
        JsValue::from(data.is_auto_repeating),
        context,
    );
    define_value(
        event,
        "isComposing",
        JsValue::from(data.is_composing),
        context,
    );
    add_modifiers(event, data.modifiers, context);
}

/// Create a JS event object for a Blitz [`DomEventData`], populating
/// type-specific fields (mouse coordinates, key names, etc)
pub(crate) fn create_event_for_dom_event(
    ctx: &DomCtx,
    dom_event: &DomEvent,
    target: &JsValue,
    context: &mut Context,
) -> JsObject {
    let elapsed = dom_event.timestamp - ctx.doc.borrow().time_origin();
    let event = create_event_at(
        ctx,
        dom_event.name(),
        dom_event.bubbles,
        dom_event.cancelable,
        target,
        rounded_millis(elapsed),
        context,
    );
    if !dom_event.is_trusted() {
        define_value(&event, "isTrusted", JsValue::from(false), context);
    } else if is_composed(dom_event.name()) {
        define_value(&event, "composed", JsValue::from(true), context);
    }

    let interface = match dom_event.name() {
        "click" | "auxclick" | "contextmenu" => "PointerEvent",
        "dblclick" => "MouseEvent",
        "focus" | "blur" | "focusin" | "focusout" => "FocusEvent",
        "input" => "InputEvent",
        "wheel" => "WheelEvent",
        name if name.starts_with("mouse") => "MouseEvent",
        name if name.starts_with("pointer") => "PointerEvent",
        name if name.starts_with("touch") => "TouchEvent",
        name if name.starts_with("key") => "KeyboardEvent",
        name if name.starts_with("drag") || name == "drop" => "DragEvent",
        _ => "Event",
    };
    set_event_interface(&event, interface, context);

    match &dom_event.data {
        DomEventData::PointerMove(pointer)
        | DomEventData::PointerDown(pointer)
        | DomEventData::PointerUp(pointer)
        | DomEventData::PointerCancel(pointer)
        | DomEventData::PointerEnter(pointer)
        | DomEventData::PointerLeave(pointer)
        | DomEventData::PointerOver(pointer)
        | DomEventData::PointerOut(pointer)
        | DomEventData::MouseMove(pointer)
        | DomEventData::MouseDown(pointer)
        | DomEventData::MouseUp(pointer)
        | DomEventData::MouseEnter(pointer)
        | DomEventData::MouseLeave(pointer)
        | DomEventData::MouseOver(pointer)
        | DomEventData::MouseOut(pointer)
        | DomEventData::TouchStart(pointer)
        | DomEventData::TouchMove(pointer)
        | DomEventData::TouchEnd(pointer)
        | DomEventData::TouchCancel(pointer)
        | DomEventData::Click(pointer)
        | DomEventData::AuxClick(pointer)
        | DomEventData::ContextMenu(pointer)
        | DomEventData::DoubleClick(pointer) => {
            add_pointer_fields(&event, pointer, context);
            let is_move = matches!(
                dom_event.data,
                DomEventData::PointerMove(_) | DomEventData::MouseMove(_)
            );
            add_legacy_pointer_fields(&event, pointer, is_move, context);
        }

        DomEventData::KeyPress(key) => {
            add_key_fields(&event, key, true, context);
        }
        DomEventData::KeyDown(key) | DomEventData::KeyUp(key) => {
            add_key_fields(&event, key, false, context);
        }

        DomEventData::Wheel(wheel) => {
            let (delta_x, delta_y, delta_mode) = match wheel.delta {
                BlitzWheelDelta::Lines(x, y) => (x, y, 1),
                BlitzWheelDelta::Pixels(x, y) => (x, y, 0),
            };
            define_value(&event, "deltaX", JsValue::from(delta_x), context);
            define_value(&event, "deltaY", JsValue::from(delta_y), context);
            define_value(&event, "deltaZ", JsValue::from(0.0), context);
            define_value(&event, "deltaMode", JsValue::from(delta_mode), context);
            add_modifiers(&event, wheel.mods, context);
        }

        DomEventData::AnimationStart(animation)
        | DomEventData::AnimationIteration(animation)
        | DomEventData::AnimationEnd(animation)
        | DomEventData::AnimationCancel(animation) => {
            let name = js_str(&animation.animation_name);
            define_value(&event, "animationName", name, context);
            let elapsed = JsValue::from(animation.elapsed_time);
            define_value(&event, "elapsedTime", elapsed, context);
            let pseudo = js_str(&animation.pseudo_element);
            define_value(&event, "pseudoElement", pseudo, context);
            set_event_interface(&event, "AnimationEvent", context);
        }

        DomEventData::TransitionRun(transition)
        | DomEventData::TransitionStart(transition)
        | DomEventData::TransitionEnd(transition)
        | DomEventData::TransitionCancel(transition) => {
            let name = js_str(&transition.property_name);
            define_value(&event, "propertyName", name, context);
            let elapsed = JsValue::from(transition.elapsed_time);
            define_value(&event, "elapsedTime", elapsed, context);
            let pseudo = js_str(&transition.pseudo_element);
            define_value(&event, "pseudoElement", pseudo, context);
            set_event_interface(&event, "TransitionEvent", context);
        }

        DomEventData::Copy(clipboard)
        | DomEventData::Cut(clipboard)
        | DomEventData::Paste(clipboard) => {
            if dom_event.is_trusted() {
                define_value(&event, "composed", JsValue::from(true), context);
            }
            let data = DataTransferRef::wrap(clipboard.clipboard_data.clone(), context);
            define_value(&event, "clipboardData", data.into(), context);
            set_event_interface(&event, "ClipboardEvent", context);
        }

        DomEventData::CompositionStart(composition)
        | DomEventData::CompositionUpdate(composition)
        | DomEventData::CompositionEnd(composition) => {
            define_value(&event, "data", js_str(&composition.data), context);
            set_event_interface(&event, "CompositionEvent", context);
        }

        DomEventData::BeforeInput(before_input) => {
            let data = match &before_input.data {
                Some(data) => js_str(data),
                None => JsValue::null(),
            };
            define_value(&event, "data", data, context);
            define_value(
                &event,
                "inputType",
                js_str(before_input.input_type.as_str()),
                context,
            );
            define_value(
                &event,
                "isComposing",
                JsValue::from(before_input.is_composing),
                context,
            );
            define_value(&event, "dataTransfer", JsValue::null(), context);
            define_method(
                &event,
                "getTargetRanges",
                0,
                |_this, _args, context| {
                    Ok(boa_engine::object::builtins::JsArray::new(context)?.into())
                },
                context,
            );
            set_event_interface(&event, "InputEvent", context);
        }

        DomEventData::Input(input) => {
            define_value(&event, "data", js_str(&input.value), context);
            define_value(&event, "inputType", js_str("insertText"), context);
        }

        DomEventData::Submit(submit) => {
            let submitter = match submit.submitter {
                Some(node_id) => super::node_wrapper(ctx, node_id, context).into(),
                None => JsValue::null(),
            };
            define_value(&event, "submitter", submitter, context);
            set_event_interface(&event, "SubmitEvent", context);
        }

        DomEventData::BeforeToggle(toggle) | DomEventData::Toggle(toggle) => {
            let states = if toggle.is_open {
                ["closed", "open"]
            } else {
                ["open", "closed"]
            };
            define_value(&event, "oldState", js_str(states[0]), context);
            define_value(&event, "newState", js_str(states[1]), context);
            set_event_interface(&event, "ToggleEvent", context);
        }

        DomEventData::SelectionChange | DomEventData::Load | DomEventData::Error => {
            set_event_interface(&event, "Event", context)
        }

        _ => {}
    }

    event
}
