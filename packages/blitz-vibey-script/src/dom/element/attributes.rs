//! Element attributes and reflected HTML attributes.

use crate::dom::event_handlers::attribute_changed;
use crate::dom::{dom_ctx, dom_exception, this_node_id};
use crate::dom::{js_str, to_rust_string};
use crate::state::DomCtx;
use blitz_dom::{LocalName, Namespace, NodeId, Prefix, QualName};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

/// Construct a `QualName` for an attribute (no namespace)
pub(crate) fn attr_name(local: &str) -> QualName {
    QualName::new(None, markup5ever::ns!(), LocalName::from(local))
}

// === Attribute helpers ===

pub(crate) fn read_attr(ctx: &DomCtx, node_id: NodeId, name: &str) -> Option<String> {
    let doc = ctx.doc.borrow();
    let node = doc.get_node(node_id)?;
    let element = node.element_data()?;
    element
        .attrs()
        .iter()
        .find(|attr| &*attr.name.local == name)
        .map(|attr| attr.value.clone())
}

pub(crate) fn write_attr(ctx: &DomCtx, node_id: NodeId, name: &str, value: &str) {
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().set_attribute(node_id, attr_name(name), value);
}

pub(super) fn clear_attr(ctx: &DomCtx, node_id: NodeId, name: &str) {
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().clear_attribute(node_id, attr_name(name));
}

pub(super) fn attr_getter(name: &str, this: &JsValue, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(js_str(&read_attr(&ctx, node_id, name).unwrap_or_default()))
}

pub(super) fn attr_setter(
    name: &str,
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    write_attr(&ctx, node_id, name, &value);
    Ok(JsValue::undefined())
}

// === Attributes ===

/// The name of an attribute as scripts see it, like `xlink:href`
fn qualified_name(name: &QualName) -> String {
    match &name.prefix {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", name.local),
        _ => name.local.to_string(),
    }
}

/// The first argument as the name of an attribute, in lower case for HTML elements
fn name_arg(
    ctx: &DomCtx,
    node_id: NodeId,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<String> {
    let name = to_rust_string(args.get_or_undefined(0), context)?;
    let doc = ctx.doc.borrow();
    let element = doc.get_node(node_id).and_then(|node| node.element_data());
    let is_html = element.is_none_or(|element| element.name.ns == markup5ever::ns!(html));
    Ok(if is_html {
        name.to_ascii_lowercase()
    } else {
        name
    })
}

/// The first attribute that `matches`
fn find_attr(
    ctx: &DomCtx,
    node_id: NodeId,
    matches: impl Fn(&QualName) -> bool,
) -> Option<blitz_dom::Attribute> {
    let doc = ctx.doc.borrow();
    let attrs = doc.get_node(node_id)?.element_data()?.attrs();
    attrs.iter().find(|attr| matches(&attr.name)).cloned()
}

fn find_attr_by_name(ctx: &DomCtx, node_id: NodeId, name: &str) -> Option<blitz_dom::Attribute> {
    find_attr(ctx, node_id, |other| {
        // Without the allocation of `qualified_name`
        match &other.prefix {
            Some(prefix) if !prefix.is_empty() => name
                .strip_prefix(&**prefix)
                .and_then(|rest| rest.strip_prefix(':'))
                .is_some_and(|local| local == &*other.local),
            _ => &*other.local == name,
        }
    })
}

pub(super) fn get_attribute(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let name = name_arg(&ctx, node_id, args, context)?;
    let attr = find_attr_by_name(&ctx, node_id, &name);
    Ok(attr.map_or(JsValue::null(), |attr| js_str(&attr.value)))
}

// === Attributes with a namespace ===

/// The first two arguments: a namespace, which can be `null`, and a name
fn ns_args(args: &[JsValue], context: &mut Context) -> JsResult<(Namespace, String)> {
    let namespace = match args.get_or_undefined(0) {
        value if value.is_null_or_undefined() => String::new(),
        value => to_rust_string(value, context)?,
    };
    let name = to_rust_string(args.get_or_undefined(1), context)?;
    Ok((Namespace::from(namespace), name))
}

fn find_attr_ns(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<Option<blitz_dom::Attribute>> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let (namespace, local) = ns_args(args, context)?;
    Ok(find_attr(&ctx, node_id, |name| {
        name.ns == namespace && *name.local == *local
    }))
}

pub(super) fn get_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let attr = find_attr_ns(this, args, context)?;
    Ok(attr.map_or(JsValue::null(), |attr| js_str(&attr.value)))
}

pub(super) fn has_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    Ok(find_attr_ns(this, args, context)?.is_some().into())
}

pub(super) fn remove_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    if let Some(attr) = find_attr_ns(this, args, context)? {
        let name = attr.name.local.clone();
        ctx.doc
            .borrow_mut()
            .mutate()
            .clear_attribute(node_id, attr.name);
        attribute_changed(&ctx, node_id, &name, None);
    }
    Ok(JsValue::undefined())
}

pub(super) fn set_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let (namespace, name) = ns_args(args, context)?;
    let value = to_rust_string(args.get_or_undefined(2), context)?;

    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, &*name),
    };
    let is_invalid =
        |part: &str| part.is_empty() || part.contains(|c: char| " \t\n\x0C\r\0/=>".contains(c));
    if is_invalid(local) || prefix.is_some_and(is_invalid) {
        let message = format!("{name:?} is not a valid name");
        return Err(dom_exception(context, "InvalidCharacterError", &message));
    }
    let is_xmlns = prefix.unwrap_or(local) == "xmlns";
    if (prefix.is_some() && namespace.is_empty())
        || (prefix == Some("xml") && namespace != markup5ever::ns!(xml))
        || is_xmlns != (namespace == markup5ever::ns!(xmlns))
    {
        let message = "the name doesn't match the namespace";
        return Err(dom_exception(context, "NamespaceError", message));
    }

    // An existing attribute keeps its prefix.
    let existing = find_attr(&ctx, node_id, |other| {
        other.ns == namespace && *other.local == *local
    });
    let name = existing.map_or_else(
        || QualName::new(prefix.map(Prefix::from), namespace, LocalName::from(local)),
        |attr| attr.name,
    );
    let local = name.local.clone();
    ctx.doc
        .borrow_mut()
        .mutate()
        .set_attribute(node_id, name, &value);
    attribute_changed(&ctx, node_id, &local, Some(&value));
    Ok(JsValue::undefined())
}

pub(super) fn has_attributes(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(find_attr(&ctx, node_id, |_| true).is_some().into())
}

/// All attributes of the element as `(name, value)` pairs, in order.
fn read_attrs(ctx: &DomCtx, node_id: NodeId) -> Vec<(String, String)> {
    let doc = ctx.doc.borrow();
    doc.get_node(node_id)
        .and_then(|node| node.element_data())
        .map(|element| {
            element
                .attrs()
                .iter()
                .map(|attr| (qualified_name(&attr.name), attr.value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn get_attribute_names(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let names: Vec<JsValue> = read_attrs(&ctx, node_id)
        .into_iter()
        .map(|(name, _)| js_str(&name))
        .collect();
    Ok(boa_engine::object::builtins::JsArray::from_iter(names, context).into())
}

// === What `bootstrap/attributes.js` is built on ===

/// `__blitz_attributes(element)`: an array of `[namespace, prefix, localName, value]`
pub(crate) fn list(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    use boa_engine::object::builtins::JsArray;
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let attrs = {
        let doc = ctx.doc.borrow();
        let element = doc.get_node(node_id).and_then(|node| node.element_data());
        let element = element
            .ok_or_else(|| JsNativeError::typ().with_message("the argument is not an element"))?;
        element.attrs().to_vec()
    };
    let non_empty = |text: &str| match text {
        "" => JsValue::null(),
        text => js_str(text),
    };
    let attrs: Vec<JsValue> = attrs
        .into_iter()
        .map(|attr| {
            let fields = [
                non_empty(&attr.name.ns),
                non_empty(attr.name.prefix.as_deref().unwrap_or_default()),
                js_str(&attr.name.local),
                js_str(&attr.value),
            ];
            JsArray::from_iter(fields, context).into()
        })
        .collect();
    Ok(JsArray::from_iter(attrs, context).into())
}

/// `__blitz_set_attribute(element, namespace, prefix, localName, value)`, with names that are
/// known to be valid
pub(crate) fn set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let (namespace, prefix) = (
        optional_text(args.get_or_undefined(1), context)?,
        optional_text(args.get_or_undefined(2), context)?,
    );
    let local = LocalName::from(to_rust_string(args.get_or_undefined(3), context)?);
    let value = to_rust_string(args.get_or_undefined(4), context)?;
    let namespace = Namespace::from(namespace.unwrap_or_default());
    let existing = find_attr(&ctx, node_id, |name| {
        name.ns == namespace && name.local == local
    });
    let name = existing.map_or_else(
        || QualName::new(prefix.map(Prefix::from), namespace.clone(), local.clone()),
        |attr| attr.name,
    );
    ctx.doc
        .borrow_mut()
        .mutate()
        .set_attribute(node_id, name, &value);
    if *local == *"src" {
        // A script that had no content so far runs now.
        crate::dom::node::run_inserted_scripts(&ctx, &[node_id], context);
    }
    Ok(JsValue::undefined())
}

/// `__blitz_remove_attribute(element, namespace, localName)`
pub(crate) fn remove(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let namespace = optional_text(args.get_or_undefined(1), context)?.unwrap_or_default();
    let local = to_rust_string(args.get_or_undefined(2), context)?;
    let attr = find_attr(&ctx, node_id, |name| {
        *name.ns == *namespace && *name.local == *local
    });
    if let Some(attr) = attr {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().clear_attribute(node_id, attr.name);
    }
    Ok(JsValue::undefined())
}

fn optional_text(value: &JsValue, context: &mut Context) -> JsResult<Option<String>> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    to_rust_string(value, context).map(Some)
}

pub(super) fn set_attribute(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let name = name_arg(&ctx, node_id, args, context)?;
    let value = to_rust_string(args.get(1).unwrap_or(&JsValue::undefined()), context)?;
    let existing = find_attr_by_name(&ctx, node_id, &name);
    let qual_name = existing.map_or_else(|| attr_name(&name), |attr| attr.name);
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().set_attribute(node_id, qual_name, &value);
    drop(doc);
    attribute_changed(&ctx, node_id, &name, Some(&value));
    if matches!(&*name, "src" | "srcset") {
        crate::dom::node::load_detached_image(&ctx, node_id);
    }
    if name == "src" {
        // A script that had no content so far runs now.
        crate::dom::node::run_inserted_scripts(&ctx, &[node_id], context);
    }
    Ok(JsValue::undefined())
}

pub(super) fn remove_attribute(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let name = name_arg(&ctx, node_id, args, context)?;
    if let Some(attr) = find_attr_by_name(&ctx, node_id, &name) {
        ctx.doc
            .borrow_mut()
            .mutate()
            .clear_attribute(node_id, attr.name);
        attribute_changed(&ctx, node_id, &name, None);
    }
    Ok(JsValue::undefined())
}

pub(super) fn has_attribute(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let name = name_arg(&ctx, node_id, args, context)?;
    Ok(find_attr_by_name(&ctx, node_id, &name).is_some().into())
}

// === Reflected DOM properties ===

pub(super) fn get_media(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    attr_getter("media", this, context)
}

pub(super) fn set_media(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    attr_setter("media", this, args, context)
}

pub(super) fn get_id(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let _ = args;
    attr_getter("id", this, context)
}
pub(super) fn set_id(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    attr_setter("id", this, args, context)
}

pub(super) fn get_class_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let _ = args;
    attr_getter("class", this, context)
}
pub(super) fn set_class_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    attr_setter("class", this, args, context)
}

/// `HTMLStyleElement.disabled` / `HTMLLinkElement.disabled` control the
/// disabled flag of the element's associated stylesheet rather than (only) a
/// content attribute.
fn is_stylesheet_owner_tag(tag: &LocalName) -> bool {
    matches!(&**tag, "style" | "link")
}

pub(super) fn get_disabled(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    if element_local_name(&ctx, node_id).is_some_and(|tag| is_stylesheet_owner_tag(&tag)) {
        return Ok(JsValue::from(ctx.doc.borrow().stylesheet_disabled(node_id)));
    }
    Ok(JsValue::from(
        read_attr(&ctx, node_id, "disabled").is_some(),
    ))
}

pub(super) fn set_disabled(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let disabled = args.first().map(JsValue::to_boolean).unwrap_or(false);
    if let Some(tag) = element_local_name(&ctx, node_id) {
        if is_stylesheet_owner_tag(&tag) {
            ctx.doc
                .borrow_mut()
                .set_stylesheet_disabled(node_id, disabled);
            if &*tag == "style" {
                return Ok(JsValue::undefined());
            }
        }
    }
    if disabled {
        write_attr(&ctx, node_id, "disabled", "");
    } else {
        clear_attr(&ctx, node_id, "disabled");
    }
    Ok(JsValue::undefined())
}

pub(super) fn get_hidden(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(JsValue::from(read_attr(&ctx, node_id, "hidden").is_some()))
}

pub(super) fn set_hidden(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let hidden = args.first().map(JsValue::to_boolean).unwrap_or(false);
    if hidden {
        write_attr(&ctx, node_id, "hidden", "");
    } else {
        clear_attr(&ctx, node_id, "hidden");
    }
    Ok(JsValue::undefined())
}

// === `async`/`defer` (`HTMLScriptElement`'s boolean reflected content attributes) ===
//
// A script that was created by another one is `async` even without the attribute, until that is set to `false`.

fn boolean_attr(name: &str, this: &JsValue, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(JsValue::from(read_attr(&ctx, node_id, name).is_some()))
}

fn set_boolean_attr(
    name: &str,
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    if args.first().map(JsValue::to_boolean).unwrap_or(false) {
        write_attr(&ctx, node_id, name, "");
    } else {
        clear_attr(&ctx, node_id, name);
    }
    Ok(JsValue::undefined())
}

pub(super) fn get_async(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let is_script = {
        let doc = ctx.doc.borrow();
        let element = doc.get_node(node_id).and_then(|node| node.element_data());
        element.is_some_and(|element| element.name.local == blitz_dom::local_name!("script"))
    };
    let state = ctx.state.borrow();
    let is_forced = is_script
        && !state.started_scripts.contains(&node_id)
        && !state.ordered_scripts.contains(&node_id);
    Ok((is_forced || read_attr(&ctx, node_id, "async").is_some()).into())
}

pub(super) fn set_async(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    ctx.state.borrow_mut().ordered_scripts.insert(node_id);
    set_boolean_attr("async", this, args, context)
}

pub(super) fn get_cross_origin(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let value = read_attr(&ctx, this_node_id(this)?, "crossorigin");
    Ok(value.map_or(JsValue::null(), |value| {
        js_str(if value.eq_ignore_ascii_case("use-credentials") {
            "use-credentials"
        } else {
            "anonymous"
        })
    }))
}

pub(super) fn set_cross_origin(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    if args.first().is_none_or(JsValue::is_null_or_undefined) {
        let ctx = dom_ctx(context)?;
        clear_attr(&ctx, this_node_id(this)?, "crossorigin");
        return Ok(JsValue::undefined());
    }
    attr_setter("crossorigin", this, args, context)
}

pub(super) fn get_defer(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    boolean_attr("defer", this, context)
}

pub(super) fn set_defer(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    set_boolean_attr("defer", this, args, context)
}

// === `width`/`height` (`unsigned long` reflected content attributes) ===
//
// Only the elements whose `width`/`height` content attributes are reflected as
// numbers by their IDL interface (`HTMLCanvasElement`, `HTMLImageElement`, ...)
// get the reflected property. A canvas defaults to its 300x150 bitmap size.

fn element_local_name(ctx: &DomCtx, node_id: NodeId) -> Option<LocalName> {
    let doc = ctx.doc.borrow();
    let element = doc.get_node(node_id)?.element_data()?;
    Some(element.name.local.clone())
}

fn dimension_attr_default(tag: &LocalName, attr: &str) -> Option<u32> {
    match &**tag {
        "canvas" => Some(if attr == "width" { 300 } else { 150 }),
        "img" | "video" | "iframe" | "embed" | "object" => Some(0),
        _ => None,
    }
}

/// Parse a reflected `unsigned long` content attribute (HTML "rules for parsing
/// non-negative integers"), falling back to `default` on a missing/invalid value
fn parse_unsigned_long_attr(value: Option<String>, default: u32) -> u32 {
    value
        .as_deref()
        .map(str::trim)
        .and_then(|value| {
            let value = value.strip_prefix('+').unwrap_or(value);
            let digits: &str = value
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or("");
            digits.parse::<u32>().ok()
        })
        .filter(|value| *value <= 2147483647)
        .unwrap_or(default)
}

fn dimension_getter(attr: &str, this: &JsValue, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let Some(tag) = element_local_name(&ctx, node_id) else {
        return Ok(JsValue::undefined());
    };
    let Some(default) = dimension_attr_default(&tag, attr) else {
        return Ok(JsValue::undefined());
    };
    let value = parse_unsigned_long_attr(read_attr(&ctx, node_id, attr), default);
    Ok(JsValue::from(value))
}

fn dimension_setter(
    attr: &str,
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let Some(tag) = element_local_name(&ctx, node_id) else {
        return Ok(JsValue::undefined());
    };
    let Some(default) = dimension_attr_default(&tag, attr) else {
        // Not a reflected attribute on this element: behave like a plain
        // expando property so `div.width = x` still round-trips.
        if let Some(obj) = this.as_object() {
            obj.create_data_property_or_throw(
                boa_engine::JsString::from(attr),
                args.first().cloned().unwrap_or_default(),
                context,
            )?;
        }
        return Ok(JsValue::undefined());
    };
    // WebIDL `unsigned long` conversion: ToNumber, then modulo 2^32; values
    // outside the (0, 2^31) range fall back to the default
    let number = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_number(context)?;
    let value = if number.is_finite() {
        let value = number.trunc().rem_euclid(4294967296.0) as u32;
        if value > 2147483647 { default } else { value }
    } else {
        0
    };
    write_attr(&ctx, node_id, attr, &value.to_string());
    Ok(JsValue::undefined())
}

pub(super) fn get_width(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    dimension_getter("width", this, context)
}
pub(super) fn set_width(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    dimension_setter("width", this, args, context)
}
pub(super) fn get_height(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    dimension_getter("height", this, context)
}
pub(super) fn set_height(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    dimension_setter("height", this, args, context)
}
