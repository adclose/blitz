//! What `bootstrap/custom_elements.js` is built on, and calling the classes of custom elements.

use blitz_dom::{CustomElementReaction, LocalName, NodeId, is_valid_custom_element_name};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArray;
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
    let Some(ctx) = context.get_data::<DomCtx>() else {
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
];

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

/// `(name, localName, observedAttributes)`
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
    doc.define_custom_element(name, local_name, observed);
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
