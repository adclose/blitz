//! Popovers and dialogs. The bootstrap script builds the public methods from these, as they
//! dispatch events to scripts first.

use crate::dom::{dom_ctx, js_str, node_id_of_value, this_node_id, to_rust_string};
use boa_engine::{Context, JsResult, JsValue};

/// `__setPopoverOpen(open, invoker)`
pub(super) fn set_popover_open(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let invoker = args.get(1).and_then(node_id_of_value);
    let mut doc = ctx.doc.borrow_mut();
    let timestamp = doc.frame_time();
    if args.first().is_some_and(JsValue::to_boolean) {
        doc.show_popover(node_id, invoker, timestamp);
    } else {
        doc.hide_popover(node_id, timestamp);
    }
    Ok(JsValue::undefined())
}

/// `__showDialog(modal)`
pub(super) fn show_dialog(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let is_modal = args.first().is_some_and(JsValue::to_boolean);
    let mut doc = ctx.doc.borrow_mut();
    let timestamp = doc.frame_time();
    doc.show_dialog(node_id, is_modal, timestamp);
    Ok(JsValue::undefined())
}

pub(super) fn close_dialog(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = match args.first() {
        Some(value) if !value.is_undefined() => Some(to_rust_string(value, context)?),
        _ => None,
    };
    let mut doc = ctx.doc.borrow_mut();
    let timestamp = doc.frame_time();
    let is_open = doc
        .get_node(node_id)
        .and_then(|node| node.element_data())
        .is_some_and(|element| element.has_attr(blitz_dom::local_name!("open")));
    if is_open && let Some(value) = value {
        doc.set_dialog_return_value(node_id, value);
    }
    doc.close_dialog(node_id, timestamp);
    Ok(JsValue::undefined())
}

pub(super) fn get_return_value(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(js_str(ctx.doc.borrow().dialog_return_value(node_id)))
}

pub(super) fn set_return_value(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    ctx.doc.borrow_mut().set_dialog_return_value(node_id, value);
    Ok(JsValue::undefined())
}
