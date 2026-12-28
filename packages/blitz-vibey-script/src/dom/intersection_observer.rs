//! What `bootstrap/intersection_observer.js` is built on. It identifies observers by numbers.

use blitz_dom::intersection::{Intersection, IntersectionOptions, Margin, Margins};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{dom_ctx, node_id_of_value, node_wrapper};
use crate::state::DomCtx;

fn numbers(value: &JsValue, context: &mut Context) -> JsResult<Vec<f64>> {
    let array = JsArray::from_object(value.to_object(context)?)?;
    (0..array.length(context)?)
        .map(|index| array.get(index, context)?.to_number(context))
        .collect()
}

/// From a list of numbers, each followed by whether it is a percentage
fn margins(numbers: &[f64]) -> Margins {
    let mut margins = Margins::default();
    for (margin, value) in margins.iter_mut().zip(numbers.chunks(2)) {
        *margin = match value {
            [number, 0.0] => Margin::Px(*number),
            [number, _] => Margin::Percent(*number),
            _ => Margin::Zero,
        };
    }
    margins
}

/// `__blitz_observe_intersection(id, element, root, rootMargins, scrollMargins, thresholds)`
pub(crate) fn observe(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = args.get_or_undefined(0).to_number(context)? as u64;
    let node_id = node_id_of_value(args.get_or_undefined(1))
        .ok_or_else(|| JsNativeError::typ().with_message("the target must be a node"))?;
    let options = IntersectionOptions {
        root: node_id_of_value(args.get_or_undefined(2)),
        root_margins: margins(&numbers(args.get_or_undefined(3), context)?),
        scroll_margins: margins(&numbers(args.get_or_undefined(4), context)?),
        thresholds: numbers(args.get_or_undefined(5), context)?,
    };
    let mut doc = ctx.doc.borrow_mut();
    let observers = doc.intersection_observers_mut();
    observers.observe(id, || options, node_id);
    doc.shell_provider.request_redraw();
    Ok(JsValue::undefined())
}

/// `__blitz_unobserve_intersection(id, element)`
pub(crate) fn unobserve(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = args.get_or_undefined(0).to_number(context)? as u64;
    if let Some(node_id) = node_id_of_value(args.get_or_undefined(1)) {
        let mut doc = ctx.doc.borrow_mut();
        doc.intersection_observers_mut().unobserve(id, node_id);
    }
    Ok(JsValue::undefined())
}

/// `[id, element, isIntersecting, ratio, ...targetRect, ...visibleRect, ...rootRect]` for each change
pub(crate) fn describe(
    ctx: &DomCtx,
    changes: Vec<(u64, Intersection)>,
    context: &mut Context,
) -> JsValue {
    let mut result = Vec::with_capacity(changes.len());
    for (id, change) in changes {
        let mut values = vec![
            JsValue::from(id as f64),
            JsValue::from(node_wrapper(ctx, change.target, context)),
            JsValue::from(change.is_intersecting),
            JsValue::from(change.ratio),
        ];
        for rect in [change.target_rect, change.visible_rect, change.root_rect] {
            let sides = [rect.x0, rect.y0, rect.width(), rect.height()];
            values.extend(sides.map(JsValue::from));
        }
        result.push(JsValue::from(JsArray::from_iter(values, context)));
    }
    JsArray::from_iter(result, context).into()
}
