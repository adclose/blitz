//! What `bootstrap/resize_observer.js` is built on. The document measures the elements.

use blitz_dom::NodeId;
use blitz_traits::events::BlitzResizeEvent;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{dom_ctx, node_id_of_value, node_wrapper};
use crate::state::DomCtx;

/// `__blitz_observe_size(element, isObserved)`
pub(crate) fn observe(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_id_of_value(args.get_or_undefined(0))
        .ok_or_else(|| JsNativeError::typ().with_message("the first argument must be a node"))?;
    let mut doc = ctx.doc.borrow_mut();
    if args.get_or_undefined(1).to_boolean() {
        doc.observe_resize(node_id);
        doc.report_size(node_id);
        // Something has to measure it.
        doc.shell_provider.request_redraw();
    } else {
        doc.unobserve_resize(node_id);
    }
    Ok(JsValue::undefined())
}

/// `[element, borderWidth, borderHeight, contentWidth, contentHeight, paddingLeft, paddingTop]` for
/// each of the elements
pub(crate) fn describe(
    ctx: &DomCtx,
    sizes: Vec<(NodeId, BlitzResizeEvent)>,
    context: &mut Context,
) -> JsValue {
    let mut result = Vec::with_capacity(sizes.len());
    for (node_id, size) in sizes {
        let padding = {
            let doc = ctx.doc.borrow();
            doc.get_node(node_id).map(|it| it.final_layout().padding)
        };
        let Some(padding) = padding else { continue };
        let numbers = [
            size.border_box_width,
            size.border_box_height,
            size.content_box_width,
            size.content_box_height,
            padding.left,
            padding.top,
        ];
        let mut values = vec![JsValue::from(node_wrapper(ctx, node_id, context))];
        values.extend(numbers.map(|number| JsValue::from(f64::from(number))));
        result.push(JsValue::from(JsArray::from_iter(values, context)));
    }
    JsArray::from_iter(result, context).into()
}
