//! The geometry of SVG elements: see `runtime/bootstrap/svg.js`.

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsResult, JsValue};

use super::{NativeFnPtr, dom_ctx, this_node_id};

pub(crate) const FUNCTIONS: &[NativeFnPtr] =
    &[bounding_box, matrix, screen_matrix, length, point_at];

/// The numbers that some function computes for an element, once the layout is known
fn numbers<const N: usize>(
    args: &[JsValue],
    context: &mut Context,
    compute: impl FnOnce(&blitz_dom::BaseDocument, &blitz_dom::Node) -> Option<[f64; N]>,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(args.get_or_undefined(0))?;
    let result = {
        let mut doc = ctx.doc.borrow_mut();
        doc.resolve_at_frame_time();
        doc.get_node(node_id).and_then(|node| compute(&doc, node))
    };
    Ok(match result {
        Some(numbers) => JsArray::from_iter(numbers.map(JsValue::from), context).into(),
        None => JsValue::null(),
    })
}

fn bounding_box(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    numbers(args, context, |_, node| {
        let it = node.svg_bounding_box()?;
        Some([it.x0, it.y0, it.width(), it.height()])
    })
}

fn matrix(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    numbers(args, context, |_, node| {
        Some(node.svg_matrix(false)?.as_coeffs())
    })
}

fn screen_matrix(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    numbers(args, context, |doc, node| {
        Some(doc.svg_screen_matrix(node.id)?.as_coeffs())
    })
}

fn length(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    numbers(args, context, |_, node| Some([node.svg_total_length()?]))
}

fn point_at(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let distance = args.get_or_undefined(1).to_number(context)?;
    numbers(args, context, |_, node| {
        let point = node.svg_point_at_length(distance)?;
        Some([point.x, point.y])
    })
}
