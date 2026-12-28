//! Scoped element selector queries and descendant collections.

use crate::dom::collections::{Query, live_list};
use crate::dom::{dom_ctx, this_node_id};
use crate::dom::{node_wrapper, to_rust_string};
use boa_engine::{Context, JsResult, JsValue};

// === Scoped selector queries ===

/// A `DOMException` for an unparseable selector, per the spec for
/// `querySelector`/`matches`/`closest` and friends
fn invalid_selector_error(context: &mut Context, selector: &str) -> boa_engine::JsError {
    crate::dom::dom_exception(
        context,
        "SyntaxError",
        &format!("{selector:?} is not a valid selector"),
    )
}

pub(super) fn query_selector(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;

    let result = ctx
        .doc
        .borrow_mut()
        .up_to_date_form_states()
        .query_selector_in(node_id, &selector);
    let result = match result {
        Ok(result) => result,
        Err(_) => return Err(invalid_selector_error(context, &selector)),
    };
    Ok(crate::dom::node_or_null(&ctx, result, context))
}

pub(super) fn query_selector_all(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;

    let matches = ctx
        .doc
        .borrow_mut()
        .up_to_date_form_states()
        .query_selector_all_in(node_id, &selector);
    let matches = match matches {
        Ok(matches) => matches,
        Err(_) => return Err(invalid_selector_error(context, &selector)),
    };
    let wrappers: Vec<JsValue> = matches
        .into_iter()
        .map(|match_id| node_wrapper(&ctx, match_id, context).into())
        .collect();
    Ok(crate::dom::dom_list(wrappers, context))
}

pub(super) fn matches(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;

    match ctx
        .doc
        .borrow_mut()
        .up_to_date_form_states()
        .matches_selector(node_id, &selector)
    {
        Ok(matches) => Ok(JsValue::from(matches)),
        Err(_) => Err(invalid_selector_error(context, &selector)),
    }
}

pub(super) fn closest(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;

    let result = ctx.doc.borrow().closest(node_id, &selector);
    match result {
        Ok(result) => Ok(crate::dom::node_or_null(&ctx, result, context)),
        Err(_) => Err(invalid_selector_error(context, &selector)),
    }
}

pub(super) fn get_elements_by_tag_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let name = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    live_list(this, Query::TagName(name), context)
}

pub(super) fn get_elements_by_class_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let names = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let names = names.split_ascii_whitespace().map(str::to_string).collect();
    live_list(this, Query::ClassNames(names), context)
}
