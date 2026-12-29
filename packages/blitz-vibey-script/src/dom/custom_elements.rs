//! What `bootstrap/custom_elements.js` is built on, and calling the classes of custom elements.

use blitz_dom::{CustomElementReaction, LocalName, NodeId, is_valid_custom_element_name};
use blitz_traits::net::EntryValue;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsUint8Array};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{dom_ctx, js_str, node_id_of_value, node_wrapper, qual_name, to_rust_string};
use crate::runtime::report_js_error;
use crate::state::DomCtx;

/// Functions of the bootstrap script
#[derive(Clone)]
pub(crate) struct Callbacks {
    /// `(definitionName)`: a new element
    construct: JsObject,
    /// `(element, reaction, ...details)`
    react: JsObject,
}

/// Tell the classes of custom elements what has happened to these since the last time.
pub(crate) fn run_reactions(context: &mut Context) {
    // This runs after every call into the DOM, so it doesn't clone the `DomCtx`.
    let Some(ctx) = super::current_ctx(context) else {
        return;
    };
    // The document may be in use if a script runs while the engine changes it. The reactions
    // aren't lost then: `ScriptRuntime::run_jobs` looks for them.
    if !matches!(ctx.doc.try_borrow(), Ok(doc) if doc.has_custom_element_reactions()) {
        return;
    }
    let ctx = ctx.clone();
    let Some(callbacks) = ctx.state.borrow().custom_element_callbacks.clone() else {
        return;
    };
    let queue = ctx.doc.borrow_mut().take_custom_element_queue();
    for node_id in queue {
        loop {
            // Not in the condition, which would keep the document borrowed
            let reaction = ctx.doc.borrow_mut().next_custom_element_reaction(node_id);
            let Some(reaction) = reaction else { break };
            let element = node_wrapper(&ctx, node_id, context).into();
            let text = |text: Option<String>| text.map_or(JsValue::null(), |text| js_str(&text));
            let args = match reaction {
                CustomElementReaction::Upgrade => vec![element, js_str("upgrade")],
                CustomElementReaction::Connected => vec![element, js_str("connectedCallback")],
                CustomElementReaction::Disconnected => {
                    vec![element, js_str("disconnectedCallback")]
                }
                CustomElementReaction::AttributeChanged {
                    name,
                    old_value,
                    new_value,
                } => vec![
                    element,
                    js_str("attributeChangedCallback"),
                    js_str(&name.local),
                    text(old_value),
                    text(new_value),
                    text((!name.ns.is_empty()).then(|| name.ns.to_string())),
                ],
                CustomElementReaction::FormAssociated(form) => {
                    let form = form.map(|form| node_wrapper(&ctx, form, context).into());
                    let form = form.unwrap_or(JsValue::null());
                    vec![element, js_str("formAssociatedCallback"), form]
                }
                CustomElementReaction::FormDisabled(is_disabled) => {
                    vec![element, js_str("formDisabledCallback"), is_disabled.into()]
                }
                CustomElementReaction::FormReset => vec![element, js_str("formResetCallback")],
            };
            let result = callbacks.react.call(&JsValue::undefined(), &args, context);
            if let Err(error) = result {
                report_js_error(&ctx, context, "custom element", &error);
            }
        }
    }
}

/// The element for `createElement` if the name is defined, which its class creates
pub(super) fn construct(
    ctx: &DomCtx,
    definition: &str,
    context: &mut Context,
) -> JsResult<Option<JsValue>> {
    let callbacks = {
        let state = ctx.state.borrow();
        if !state.custom_element_names.contains(definition) {
            return Ok(None);
        }
        state.custom_element_callbacks.clone()
    };
    let Some(callbacks) = callbacks else {
        return Ok(None);
    };
    let args = [js_str(definition)];
    let element = callbacks
        .construct
        .call(&JsValue::undefined(), &args, context)?;
    Ok(Some(element))
}

fn name_arg(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<LocalName> {
    Ok(LocalName::from(to_rust_string(
        args.get_or_undefined(index),
        context,
    )?))
}

fn node_arg(args: &[JsValue], index: usize) -> JsResult<NodeId> {
    node_id_of_value(args.get_or_undefined(index)).ok_or_else(|| {
        JsNativeError::typ()
            .with_message("the argument is not a node")
            .into()
    })
}

/// `__blitz_custom_elements`: an array of the functions below
pub(crate) const FUNCTIONS: &[super::NativeFnPtr] = &[
    set_callbacks,
    is_valid_name,
    prototype_for_name,
    define,
    create,
    start_upgrade,
    finish,
    fail,
    upgrade,
    set_form_value,
    set_validity,
    set_states,
    form_owner,
    super::element::form_controls::get_validity,
    super::element::form_controls::get_will_validate,
    super::element::form_controls::get_validation_message,
    report_validity,
    parsed_form_owner,
    has_parsed_controls,
];

/// `(element, entries)`: each is `[name, value, type, bytes]`. The name is `null` for that of the
/// element. The value is the name of a file if there are bytes.
fn set_form_value(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let list = JsArray::from_object(args.get_or_undefined(1).to_object(context)?)?;
    let mut entries = Vec::new();
    for index in 0..list.length(context)? {
        let entry = list.get(index, context)?.to_object(context)?;
        let [name, value] = [entry.get(0, context)?, entry.get(1, context)?];
        let name = match name.is_null() {
            true => None,
            false => Some(to_rust_string(&name, context)?),
        };
        let value = to_rust_string(&value, context)?;
        let bytes = entry.get(3, context)?;
        let value = match bytes.as_object() {
            Some(bytes) => EntryValue::Blob {
                name: value,
                content_type: to_rust_string(&entry.get(2, context)?, context)?,
                bytes: JsUint8Array::from_object(bytes)?
                    .iter(context)
                    .collect::<Vec<u8>>()
                    .into(),
            },
            None => EntryValue::String(value),
        };
        entries.push((name, value));
    }
    ctx.doc.borrow_mut().set_form_entries(node_id, entries);
    Ok(JsValue::undefined())
}

/// `(element, flags, message)`, with the flags in the order of `ValidityState`
fn set_validity(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let flags = args.get_or_undefined(1).to_object(context)?;
    let mut values = [false; 10];
    for (index, value) in values.iter_mut().enumerate() {
        *value = flags.get(index, context)?.to_boolean();
    }
    let [
        value_missing,
        type_mismatch,
        pattern_mismatch,
        too_long,
        too_short,
        range_underflow,
        range_overflow,
        step_mismatch,
        bad_input,
        custom_error,
    ] = values;
    let validity = blitz_dom::ValidityState {
        value_missing,
        type_mismatch,
        pattern_mismatch,
        too_long,
        too_short,
        range_underflow,
        range_overflow,
        step_mismatch,
        bad_input,
        custom_error,
    };
    let message = to_rust_string(args.get_or_undefined(2), context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.set_custom_element_validity(node_id, validity, message);
    Ok(JsValue::undefined())
}

/// `(element, names)`
fn set_states(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let list = JsArray::from_object(args.get_or_undefined(1).to_object(context)?)?;
    let names = (0..list.length(context)?)
        .map(|index| {
            let name = list.get(index, context)?;
            to_rust_string(&name, context)
        })
        .collect::<JsResult<_>>()?;
    ctx.doc.borrow_mut().set_custom_states(node_id, names);
    Ok(JsValue::undefined())
}

/// `(element)`
fn form_owner(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let form = ctx.doc.borrow().form_owner(node_arg(args, 0)?);
    Ok(super::node_or_null(&ctx, form, context))
}

/// `(element)`: the form that the parser has associated a control with
fn parsed_form_owner(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let form = ctx.doc.borrow().parsed_form_owner(node_arg(args, 0)?);
    Ok(super::node_or_null(&ctx, form, context))
}

/// `(form)`: whether there are controls outside of the form that the parser has put there
fn has_parsed_controls(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let has_controls = ctx.doc.borrow().has_parsed_controls(node_arg(args, 0)?);
    Ok(has_controls.into())
}

/// `(element)`: show what is wrong with a control
fn report_validity(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.show_validation_message(node_arg(args, 0)?);
    Ok(JsValue::undefined())
}

/// `(construct, react)`
fn set_callbacks(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let functions = (
        args.get_or_undefined(0).as_object(),
        args.get_or_undefined(1).as_object(),
    );
    if let (Some(construct), Some(react)) = functions {
        let callbacks = Callbacks { construct, react };
        ctx.state.borrow_mut().custom_element_callbacks = Some(callbacks);
    }
    Ok(JsValue::undefined())
}

/// `(name)`
fn is_valid_name(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = to_rust_string(args.get_or_undefined(0), context)?;
    Ok(is_valid_custom_element_name(&name).into())
}

/// `(localName)`: the prototype that HTML elements with the name have
fn prototype_for_name(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let name = name_arg(args, 0, context)?;
    let state = ctx.state.borrow();
    Ok(state
        .protos()
        .interfaces
        .for_html_name(&name)
        .clone()
        .into())
}

/// `(name, localName, observedAttributes, isFormAssociated)`
fn define(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let name = name_arg(args, 0, context)?;
    let local_name = name_arg(args, 1, context)?;
    let observed = JsArray::from_object(args.get_or_undefined(2).to_object(context)?)?;
    let observed: Vec<LocalName> = (0..observed.length(context)?)
        .map(|index| {
            let name = observed.get(index, context)?;
            Ok(LocalName::from(to_rust_string(&name, context)?))
        })
        .collect::<JsResult<_>>()?;
    if name == local_name {
        let mut state = ctx.state.borrow_mut();
        state.custom_element_names.insert(name.to_string());
    }
    let mut doc = ctx.doc.borrow_mut();
    let is_form_associated = args.get_or_undefined(3).to_boolean();
    doc.define_custom_element(name, local_name, observed, is_form_associated);
    Ok(JsValue::undefined())
}

/// `(localName, definitionName)`: a new element. It is custom already if it has a definition.
fn create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let local_name = to_rust_string(args.get_or_undefined(0), context)?;
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate()
            .create_element(qual_name(&local_name), Vec::new())
    };
    if !args.get_or_undefined(1).is_undefined() {
        let definition = name_arg(args, 1, context)?;
        let mut doc = ctx.doc.borrow_mut();
        if *definition != *local_name {
            doc.set_custom_element_is(node_id, definition.clone());
        }
        doc.finish_custom_element(node_id, definition);
    }
    Ok(node_wrapper(&ctx, node_id, context).into())
}

/// `(element)`: the name of the definition, or `null` if there is nothing to do
fn start_upgrade(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let name = ctx.doc.borrow_mut().start_custom_element_upgrade(node_id);
    Ok(name.map_or(JsValue::null(), |name| js_str(&name)))
}

/// `(element, definitionName)`
fn finish(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let definition = name_arg(args, 1, context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.finish_custom_element(node_arg(args, 0)?, definition);
    Ok(JsValue::undefined())
}

/// `(element, definitionName)`
fn fail(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let definition = name_arg(args, 1, context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.fail_custom_element(node_arg(args, 0)?, definition);
    Ok(JsValue::undefined())
}

/// `(root)`
fn upgrade(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.upgrade_custom_elements(node_arg(args, 0)?);
    Ok(JsValue::undefined())
}
