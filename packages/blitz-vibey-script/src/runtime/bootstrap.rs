//! Global registration and the ordered JavaScript bootstrap.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::{
    Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source, js_string,
};

use super::{bodies, css, events, fetch, media, timers, window};
use crate::dom::node_wrapper;
use crate::state::DomCtx;

pub(super) const FRAMES_JS: &str = concat!(
    "(function () {\n    const document = globalThis.document;\n",
    include_str!("bootstrap/frames.js"),
    "\n",
    include_str!("bootstrap/messaging.js"),
    "\n",
    include_str!("bootstrap/document_write.js"),
    "\n",
    include_str!("bootstrap/storage.js"),
    "})();\n",
);

/// Scripts that only run once something needs them. The bootstrap script knows them by their index.
const LAZY_JS: &[&str] = &[
    include_str!("bootstrap/streams.js"),
    include_str!("bootstrap/sockets.js"),
    include_str!("bootstrap/canvas.js"),
    include_str!("bootstrap/indexed_db.js"),
    include_str!("bootstrap/intl.js"),
    include_str!("bootstrap/svg.js"),
    include_str!("bootstrap/xpath.js"),
    include_str!("bootstrap/selection.js"),
];

/// `__blitz_lazy(index)`: the result of one of [`LAZY_JS`]
fn run_lazy_script(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let index = args.get_or_undefined(0).to_u32(context)? as usize;
    context.eval(Source::from_bytes(LAZY_JS[index]))
}

/// What `bootstrap/canvas.js` gets
fn canvas_functions(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    use crate::dom::canvas;
    let new_function = |name: &str, length: usize, function, context: &mut Context| {
        // These don't change the document, and are called often.
        let function: crate::dom::NativeFnPtr = function;
        let function = NativeFunction::from_copy_closure(move |this, args, context| {
            if args.len() < length {
                let message = format!("{length} arguments are required, not {}", args.len());
                return Err(JsNativeError::typ().with_message(message).into());
            }
            function(this, args, context)
        });
        FunctionObjectBuilder::new(context.realm(), function)
            .name(JsString::from(name))
            .length(length)
            .build()
            .into()
    };
    let observed = |name: &str, length: usize, function, context: &mut Context| {
        let function = crate::dom::observed_function(function);
        FunctionObjectBuilder::new(context.realm(), function)
            .name(JsString::from(name))
            .length(length)
            .build()
            .into()
    };
    let functions: Vec<JsValue> = canvas::FUNCTIONS
        .iter()
        .map(|function| observed("", 0, *function, context))
        .collect();
    let functions = JsArray::from_iter(functions, context);
    type Make = dyn Fn(&str, usize, crate::dom::NativeFnPtr, &mut Context) -> JsValue;
    let methods =
        |list: &[(&str, usize, crate::dom::NativeFnPtr)], make: &Make, context: &mut Context| {
            let mut items: Vec<JsValue> = Vec::new();
            for (name, length, function) in list {
                items.push(JsString::from(*name).into());
                items.push((*length).into());
                items.push(make(name, *length, *function, context));
            }
            JsArray::from_iter(items, context)
        };
    let own = methods(canvas::METHODS, &new_function, context);
    let path_methods = methods(canvas::PATH_METHODS, &new_function, context);
    let helpers = methods(canvas::HELPERS, &observed, context);
    let mut attributes: Vec<JsValue> = Vec::new();
    for (name, get, set) in canvas::ATTRIBUTES {
        attributes.push(JsString::from(*name).into());
        attributes.push(new_function(&format!("get {name}"), 0, *get, context));
        attributes.push(new_function(&format!("set {name}"), 1, *set, context));
    }
    let attributes = JsArray::from_iter(attributes, context);
    let all = Attribute::all();
    let functions = ObjectInitializer::new(context)
        .property(js_string!("functions"), functions, all)
        .property(js_string!("methods"), own, all)
        .property(js_string!("pathMethods"), path_methods, all)
        .property(js_string!("helpers"), helpers, all)
        .property(js_string!("attributes"), attributes, all)
        .build();
    Ok(functions.into())
}

pub(super) const GEOMETRY_JS: &str = include_str!("../geometry.js");

// Concatenate into one IIFE to preserve shared lexical bindings, installation
// order, and short-circuiting on errors. Geometry remains a separate evaluation.
pub(super) const BOOTSTRAP_JS: &str = concat!(
    // Workers don't have it as a global.
    "\n(function () {\n    const document = globalThis.document;\n",
    include_str!("bootstrap/lazy.js"),
    "\n",
    include_str!("bootstrap/url_search_params.js"),
    "\n",
    include_str!("bootstrap/window.js"),
    "\n",
    include_str!("bootstrap/encoding.js"),
    "\n",
    include_str!("bootstrap/blob.js"),
    "\n",
    include_str!("bootstrap/fetch.js"),
    "\n",
    include_str!("bootstrap/dom_exception.js"),
    "\n",
    include_str!("bootstrap/style.js"),
    "\n",
    include_str!("bootstrap/interfaces.js"),
    "\n",
    include_str!("bootstrap/custom_elements.js"),
    "\n",
    include_str!("bootstrap/collections.js"),
    "\n",
    include_str!("bootstrap/reflect.js"),
    "\n",
    include_str!("bootstrap/tables.js"),
    "\n",
    include_str!("bootstrap/forms.js"),
    "\n",
    include_str!("bootstrap/document.js"),
    "\n",
    include_str!("bootstrap/attributes.js"),
    "\n",
    include_str!("bootstrap/events.js"),
    "\n",
    include_str!("bootstrap/media.js"),
    "\n",
    include_str!("bootstrap/file_reader.js"),
    "\n",
    include_str!("bootstrap/mutation_observer.js"),
    "\n",
    include_str!("bootstrap/resize_observer.js"),
    "\n",
    include_str!("bootstrap/intersection_observer.js"),
    "\n",
    include_str!("bootstrap/animation.js"),
    "\n",
    include_str!("bootstrap/xhr.js"),
    "\n",
    include_str!("bootstrap/implementation.js"),
    "\n",
    include_str!("bootstrap/range.js"),
    "\n",
    include_str!("bootstrap/css.js"),
    "\n",
    include_str!("bootstrap/stylesheets.js"),
    "\n",
    include_str!("bootstrap/shadow.js"),
    "\n",
    include_str!("bootstrap/fonts.js"),
    "\n",
    include_str!("bootstrap/node_constants.js"),
    "\n",
    include_str!("bootstrap/media_query_list.js"),
    "\n",
    include_str!("bootstrap/navigator.js"),
    "})();\n",
);

pub(super) fn register_globals(ctx: &DomCtx, context: &mut Context) {
    register_global_fn(
        context,
        "__blitz_parse_search_params",
        1,
        parse_search_params,
    );
    // `document`
    let root_id = ctx.doc.borrow().root_node().id;
    let document_wrapper = node_wrapper(ctx, root_id, context);
    register_global(context, "document", document_wrapper.into());

    // `window` and friends (aliases for the global object)
    let global: JsValue = context.global_object().into();
    register_global(context, "window", global.clone());
    register_global(context, "self", global);
    // Other windows and `location` are defined in `bootstrap/frames.js`.
    register_global(context, "opener", JsValue::null());

    // Timers and window event listeners
    register_global_fn(context, "setTimeout", 2, timers::set_timeout);
    register_global_fn(context, "clearTimeout", 1, timers::clear_timer);
    register_global_fn(context, "setInterval", 2, timers::set_interval);
    register_global_fn(context, "clearInterval", 1, timers::clear_timer);
    register_global_fn(
        context,
        "requestAnimationFrame",
        1,
        timers::request_animation_frame,
    );
    register_global_fn(context, "cancelAnimationFrame", 1, timers::clear_timer);
    register_global_fn(
        context,
        "addEventListener",
        2,
        events::window_add_event_listener,
    );
    register_global_fn(
        context,
        "removeEventListener",
        2,
        events::window_remove_event_listener,
    );
    register_global_fn(context, "dispatchEvent", 1, events::dispatch_event);
    register_global_fn(
        context,
        "__blitz_create_event",
        3,
        crate::dom::event::create_script_event,
    );
    register_global_fn(
        context,
        "__blitz_init_event",
        2,
        crate::dom::event::init_script_event,
    );
    register_global_fn(
        context,
        "__blitz_mark_event",
        2,
        crate::dom::event::mark_script_event,
    );

    // Embedder message channel (see `ScriptDocument::take_messages`)
    register_global_fn(context, "__blitz_send_message", 1, window::send_message);

    // Resource fetch backing the bootstrap's `fetch()`
    register_global_fn(context, "__blitz_fetch", 6, fetch::fetch);
    register_global_fn(context, "__blitz_decode", 2, fetch::decode);
    register_global_fn(context, "__blitz_read_body", 3, bodies::read);
    register_global_fn(context, "__blitz_cancel_body", 1, bodies::cancel);
    register_global_fn(context, "__blitz_lazy", 1, run_lazy_script);

    // `Range`
    use crate::dom::range;
    register_global_fn(context, "__blitz_create_range", 2, range::create);
    register_global_fn(context, "__blitz_range_points", 1, range::points);
    register_global_fn(context, "__blitz_set_range_start", 3, range::set_start);
    register_global_fn(context, "__blitz_set_range_end", 3, range::set_end);
    register_global_fn(context, "__blitz_compare_points", 4, range::compare);
    register_global_fn(context, "__blitz_node_index", 1, range::node_index);
    register_global_fn(context, "__blitz_range_rects", 1, range::rects);
    register_global_fn(context, "__blitz_range_bounds", 1, range::bounds);
    register_global_fn(
        context,
        "__blitz_parse_fragment",
        2,
        crate::dom::element::parse_fragment_with_scripts,
    );

    register_global_fn(
        context,
        "__blitz_mark_written",
        1,
        crate::dom::node::mark_script_written,
    );

    register_global_fn(
        context,
        "__blitz_take_mode",
        1,
        crate::dom::document::take_mode,
    );

    // Attributes as nodes
    use crate::dom::element;
    register_global_fn(context, "__blitz_attributes", 1, element::list_attributes);
    register_global_fn(context, "__blitz_set_attribute", 5, element::set_attribute);
    register_global_fn(
        context,
        "__blitz_remove_attribute",
        3,
        element::remove_attribute,
    );

    // `NodeIterator`
    register_global_fn(context, "__blitz_create_pointer", 1, range::create_pointer);
    register_global_fn(context, "__blitz_get_pointer", 1, range::get_pointer);
    register_global_fn(context, "__blitz_set_pointer", 3, range::set_pointer);

    // Element interfaces, custom elements, and other documents
    let interfaces = interfaces(ctx, context);
    register_global(context, "__blitz_interfaces", interfaces);
    for (name, functions) in [
        (
            "__blitz_custom_elements",
            crate::dom::custom_elements::FUNCTIONS,
        ),
        ("__blitz_collections", crate::dom::collections::FUNCTIONS),
        ("__blitz_encoding", crate::dom::encoding::FUNCTIONS),
        ("__blitz_environment", crate::dom::environment::FUNCTIONS),
        ("__blitz_forms", crate::dom::forms::FUNCTIONS),
        ("__blitz_shadow", crate::dom::shadow::FUNCTIONS),
        ("__blitz_frames", crate::dom::frames::FUNCTIONS),
        ("__blitz_history", crate::dom::history::FUNCTIONS),
        ("__blitz_sockets", super::sockets::FUNCTIONS),
        ("__blitz_channels", crate::channels::FUNCTIONS),
        ("__blitz_workers", crate::workers::FUNCTIONS),
        ("__blitz_storage", crate::dom::storage::FUNCTIONS),
        ("__blitz_blob", crate::dom::storage::BLOB_FUNCTIONS),
        ("__blitz_databases", crate::dom::databases::FUNCTIONS),
        ("__blitz_svg", crate::dom::svg::FUNCTIONS),
        ("__blitz_selection", crate::dom::selection::FUNCTIONS),
    ] {
        let functions: Vec<JsValue> = functions
            .iter()
            .map(|function| {
                let function = crate::dom::observed_function(*function);
                FunctionObjectBuilder::new(context.realm(), function)
                    .build()
                    .into()
            })
            .collect();
        let functions = JsArray::from_iter(functions, context);
        register_global(context, name, functions.into());
    }
    register_global_fn(context, "__blitz_canvas", 0, canvas_functions);
    register_global_fn(
        context,
        "__blitz_elements_from_point",
        3,
        crate::dom::document::elements_from_point_in,
    );
    use crate::dom::document;
    register_global_fn(context, "__blitz_parse_document", 2, document::parse);
    register_global_fn(context, "__blitz_create_document", 1, document::create);

    register_global_fn(context, "__blitz_now", 0, timers::now);

    // Animations by scripts
    register_global_fn(
        context,
        "__blitz_animation",
        1,
        crate::dom::animation::operate,
    );
    register_global_fn(
        context,
        "__blitz_set_animation_callback",
        1,
        |_, args, context| {
            let ctx = crate::dom::dom_ctx(context)?;
            ctx.state.borrow_mut().animation_callback = args.first().and_then(JsValue::as_object);
            Ok(JsValue::undefined())
        },
    );

    register_global_fn(
        context,
        "__blitz_set_storage_callback",
        1,
        |_, args, context| {
            let ctx = crate::dom::dom_ctx(context)?;
            ctx.state.borrow_mut().storage_callback = args.first().and_then(JsValue::as_object);
            Ok(JsValue::undefined())
        },
    );

    // `ResizeObserver`
    use crate::dom::resize_observer;
    register_global_fn(context, "__blitz_observe_size", 2, resize_observer::observe);
    register_global_fn(
        context,
        "__blitz_set_resize_callback",
        1,
        |_, args, context| {
            let ctx = crate::dom::dom_ctx(context)?;
            ctx.state.borrow_mut().resize_callback = args.first().and_then(JsValue::as_object);
            Ok(JsValue::undefined())
        },
    );

    // `IntersectionObserver`
    use crate::dom::intersection_observer;
    register_global_fn(
        context,
        "__blitz_observe_intersection",
        6,
        intersection_observer::observe,
    );
    register_global_fn(
        context,
        "__blitz_unobserve_intersection",
        2,
        intersection_observer::unobserve,
    );
    register_global_fn(
        context,
        "__blitz_set_intersection_callback",
        1,
        |_, args, context| {
            let ctx = crate::dom::dom_ctx(context)?;
            let callback = args.first().and_then(JsValue::as_object);
            ctx.state.borrow_mut().intersection_callback = callback;
            Ok(JsValue::undefined())
        },
    );

    // `MutationObserver`
    use crate::dom::mutation_observer;
    register_global_fn(
        context,
        "__blitz_observe_mutations",
        4,
        mutation_observer::observe,
    );
    register_global_fn(
        context,
        "__blitz_disconnect_mutation_observer",
        1,
        mutation_observer::disconnect,
    );
    register_global_fn(
        context,
        "__blitz_take_mutation_records",
        2,
        mutation_observer::take_records,
    );
    register_global_fn(
        context,
        "__blitz_set_mutation_callback",
        1,
        |_, args, context| {
            let ctx = crate::dom::dom_ctx(context)?;
            ctx.state.borrow_mut().mutation_callback = args.first().and_then(JsValue::as_object);
            Ok(JsValue::undefined())
        },
    );

    // Media queries, used by the bootstrap's `matchMedia()`
    register_global_fn(context, "__blitz_parse_media_query", 1, media::parse_query);
    register_global_fn(context, "__blitz_media_query_text", 1, media::query_text);
    register_global_fn(
        context,
        "__blitz_media_query_matches",
        1,
        media::query_matches,
    );
    register_global_fn(
        context,
        "__blitz_set_media_query_reporter",
        1,
        media::set_reporter,
    );
    register_global_fn(
        context,
        "__blitz_report_exception",
        1,
        media::report_exception,
    );

    // CSS property support check, used by the style Proxy's `has` trap
    register_global_fn(
        context,
        "__blitz_css_property_names",
        0,
        css::css_property_names,
    );
    register_global_fn(
        context,
        "__blitz_css_property_supported",
        1,
        css::css_property_supported,
    );

    // `getComputedStyle`
    register_global_fn(context, "getComputedStyle", 1, css::get_computed_style);
    register_global_fn(context, "__blitz_parse_transform", 1, css::parse_transform);

    // CSSOM stylesheet natives (`__blitz_sheet_*`), used by the bootstrap's
    // `CSSStyleSheet` / `CSSRule` implementation
    crate::dom::stylesheet::register(context);

    // Viewport dimensions
    register_global_accessor(context, "innerWidth", window::inner_width);
    register_global_accessor(context, "innerHeight", window::inner_height);
    register_global_accessor(context, "outerWidth", window::inner_width);
    register_global_accessor(context, "outerHeight", window::inner_height);
    register_global_accessor(context, "devicePixelRatio", window::device_pixel_ratio);

    // Viewport scrolling
    register_global_accessor(context, "scrollX", window::scroll_x);
    register_global_accessor(context, "scrollY", window::scroll_y);
    register_global_accessor(context, "pageXOffset", window::scroll_x);
    register_global_accessor(context, "pageYOffset", window::scroll_y);
    register_global_fn(context, "scroll", 2, window::window_scroll_to);
    register_global_fn(context, "scrollTo", 2, window::window_scroll_to);
    register_global_fn(context, "scrollBy", 2, window::window_scroll_by);

    // The `CSS` namespace object. `CSS.escape` is defined in the JS bootstrap.
    let css_namespace = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(css::css_supports),
            js_string!("supports"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(css::css_register_property),
            js_string!("registerProperty"),
            1,
        )
        .build();
    register_global(context, "CSS", css_namespace.into());
}

/// `[name, prototype, parentName]` of each interface that nodes have, except `Node` and `Document`
fn interfaces(ctx: &DomCtx, context: &mut Context) -> JsValue {
    let state = ctx.state.borrow();
    let protos = state.protos();
    let fragments = [
        ("DocumentFragment", protos.fragment.clone(), "Node"),
        ("ShadowRoot", protos.shadow_root.clone(), "DocumentFragment"),
        ("CharacterData", protos.character_data.clone(), "Node"),
        ("Text", protos.text.clone(), "CharacterData"),
        ("Comment", protos.comment.clone(), "CharacterData"),
        (
            "ProcessingInstruction",
            protos.processing_instruction.clone(),
            "CharacterData",
        ),
        ("DocumentType", protos.doctype.clone(), "Node"),
    ];
    let interfaces: Vec<JsValue> = protos
        .interfaces
        .all
        .iter()
        .cloned()
        .chain(fragments)
        .map(|(name, proto, parent)| {
            let fields: [JsValue; 3] = [
                JsString::from(name).into(),
                proto.into(),
                JsString::from(parent).into(),
            ];
            JsArray::from_iter(fields, context).into()
        })
        .collect();
    JsArray::from_iter(interfaces, context).into()
}

fn parse_search_params(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let input = args[0].to_string(context)?.to_std_string_lossy();
    let pairs = url::form_urlencoded::parse(input.as_bytes())
        .map(|(name, value)| {
            JsArray::from_iter(
                [
                    JsValue::from(JsString::from(name.as_ref())),
                    JsValue::from(JsString::from(value.as_ref())),
                ],
                context,
            )
            .into()
        })
        .collect::<Vec<JsValue>>();
    Ok(JsArray::from_iter(pairs, context).into())
}

fn register_global(context: &mut Context, name: &str, value: JsValue) {
    context
        .register_global_property(
            JsString::from(name),
            value,
            Attribute::WRITABLE.union(Attribute::CONFIGURABLE),
        )
        .expect("failed to register global");
}

fn register_global_accessor(
    context: &mut Context,
    name: &str,
    getter: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
) {
    use boa_engine::property::{PropertyDescriptor, PropertyKey};

    let getter_fn =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(getter))
            .name(JsString::from(format!("get {name}")))
            .length(0)
            .build();
    context
        .global_object()
        .define_property_or_throw(
            PropertyKey::from(JsString::from(name)),
            PropertyDescriptor::builder()
                .get(getter_fn)
                .enumerable(false)
                .configurable(true)
                .build(),
            context,
        )
        .expect("failed to register global accessor");
}

fn register_global_fn(
    context: &mut Context,
    name: &str,
    length: usize,
    body: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
) {
    context
        .register_global_callable(
            JsString::from(name),
            length,
            crate::dom::observed_function(body),
        )
        .expect("failed to register global function");
}
