//! What `bootstrap/forms.js` needs from the document

use blitz_dom::NodeId;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsResult, JsValue};

use super::{NativeFnPtr, dom_ctx, node_wrapper, this_node_id};

pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    options,
    selected_options,
    set_selected_index,
    option_selected,
    set_option_selected,
    gauge,
    submit,
    reset,
    show_validity,
];

/// `(form)`: what is wrong with its controls is shown from now on.
fn show_validity(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let form = this_node_id(args.get_or_undefined(0))?;
    ctx.doc.borrow_mut().show_validity_of_form(form);
    Ok(JsValue::undefined())
}

fn nodes(ids: Vec<NodeId>, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let wrappers: Vec<JsValue> = ids
        .into_iter()
        .map(|id| node_wrapper(&ctx, id, context).into())
        .collect();
    Ok(JsArray::from_iter(wrappers, context).into())
}

fn options(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let select = this_node_id(args.get_or_undefined(0))?;
    let options = ctx.doc.borrow().select_options(select);
    nodes(options, context)
}

fn selected_options(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let select = this_node_id(args.get_or_undefined(0))?;
    let options = ctx.doc.borrow().selected_options(select);
    nodes(options, context)
}

fn set_selected_index(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let select = this_node_id(args.get_or_undefined(0))?;
    let index = args.get_or_undefined(1).to_i32(context)?;
    let mut doc = ctx.doc.borrow_mut();
    let option = usize::try_from(index)
        .ok()
        .and_then(|index| doc.select_options(select).get(index).copied());
    doc.set_selected_option(select, option);
    Ok(JsValue::undefined())
}

fn option_selected(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let option = this_node_id(args.get_or_undefined(0))?;
    let is_selected = ctx.doc.borrow().option_selected(option);
    Ok(is_selected.into())
}

fn set_option_selected(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let option = this_node_id(args.get_or_undefined(0))?;
    let selected = args.get_or_undefined(1).to_boolean();
    ctx.doc.borrow_mut().set_option_selected(option, selected);
    Ok(JsValue::undefined())
}

/// The numbers of a `<progress>` (value or `null`, max) or `<meter>` (min, max, low, high, optimum,
/// value)
fn gauge(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let numbers = {
        let doc = ctx.doc.borrow();
        let Some(element) = doc.get_node(node_id).and_then(|node| node.element_data()) else {
            return Ok(JsValue::undefined());
        };
        if element.name.local == blitz_dom::local_name!("progress") {
            let value = element.progress_value();
            vec![
                value.map_or(JsValue::null(), JsValue::from),
                element.progress_max().into(),
            ]
        } else {
            let meter = element.meter_values();
            [
                meter.min,
                meter.max,
                meter.low,
                meter.high,
                meter.optimum,
                meter.value,
            ]
            .map(JsValue::from)
            .to_vec()
        }
    };
    Ok(JsArray::from_iter(numbers, context).into())
}

fn submit(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let form = this_node_id(args.get_or_undefined(0))?;
    let submitter = this_node_id(args.get_or_undefined(1)).unwrap_or(form);
    ctx.doc.borrow().submit_form(form, submitter);
    Ok(JsValue::undefined())
}

fn reset(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let form = this_node_id(args.get_or_undefined(0))?;
    ctx.doc.borrow_mut().reset_form(form);
    Ok(JsValue::undefined())
}
