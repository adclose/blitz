//! What `bootstrap/range.js` is built on: boundary points that follow the changes of the DOM.

use std::cmp::Ordering;

use blitz_dom::node::NodeData;
use blitz_dom::{BoundaryPoint, BoundingRect, LiveNodePointer, LiveRange, NodeId};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, Finalize, JsArgs, JsData, JsNativeError, JsResult, JsValue, Trace};

use super::{dom_ctx, dom_exception, node_id_of_value, node_wrapper};

#[derive(Trace, Finalize, JsData)]
struct RangeRef {
    #[unsafe_ignore_trace]
    range: LiveRange,
}

/// The arguments `index` and `index + 1`: a node, and an offset that is checked
fn point_arg(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<BoundaryPoint> {
    let node_id = node_id_of_value(args.get_or_undefined(index))
        .ok_or_else(|| JsNativeError::typ().with_message("the argument is not a node"))?;
    let offset = args.get_or_undefined(index + 1).to_u32(context)? as usize;
    let length = {
        let ctx = dom_ctx(context)?;
        let doc = ctx.doc.borrow();
        match doc.character_data(node_id) {
            Some(text) => text.encode_utf16().count(),
            None => doc.get_node(node_id).map_or(0, |node| node.children.len()),
        }
    };
    if offset > length {
        let message = "the offset exceeds the length of the node";
        return Err(dom_exception(context, "IndexSizeError", message));
    }
    Ok((node_id, offset))
}

fn with_range<R>(value: &JsValue, f: impl FnOnce(&LiveRange) -> R) -> JsResult<R> {
    let object = value.as_object();
    let range = object.as_ref().and_then(|o| o.downcast_ref::<RangeRef>());
    let range = range.ok_or_else(|| JsNativeError::typ().with_message("not a range"))?;
    Ok(f(&range.range))
}

/// `__blitz_create_range(node, offset)`: a handle for the functions below
pub(crate) fn create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let point = point_arg(args, 0, context)?;
    let range = ctx.doc.borrow_mut().create_live_range(point);
    Ok(JsObject::from_proto_and_data(None, RangeRef { range }).into())
}

/// `__blitz_range_points(range)`: `[startContainer, startOffset, endContainer, endOffset]`
pub(crate) fn points(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let [start, end] = with_range(args.get_or_undefined(0), LiveRange::points)?;
    let values: [JsValue; 4] = [
        node_wrapper(&ctx, start.0, context).into(),
        JsValue::from(start.1),
        node_wrapper(&ctx, end.0, context).into(),
        JsValue::from(end.1),
    ];
    Ok(JsArray::from_iter(values, context).into())
}

/// `__blitz_set_range_start(range, node, offset)`. The end moves along if it would be before the
/// start, or in another tree.
pub(crate) fn set_start(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    set_point(args, 0, context)
}

/// `__blitz_set_range_end(range, node, offset)`
pub(crate) fn set_end(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    set_point(args, 1, context)
}

fn set_point(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let point = point_arg(args, 1, context)?;
    let doc = ctx.doc.borrow();
    with_range(args.get_or_undefined(0), |range| {
        let mut points = range.points();
        points[index] = point;
        let order = doc.compare_boundary_points(points[0], points[1]);
        if order.is_none_or(Ordering::is_gt) {
            points = [point; 2];
        }
        range.set_points(points);
    })?;
    Ok(JsValue::undefined())
}

/// `__blitz_compare_points(nodeA, offsetA, nodeB, offsetB)`: -1, 0 or 1, or `null` for different
/// trees
pub(crate) fn compare(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let a = point_arg(args, 0, context)?;
    let b = point_arg(args, 2, context)?;
    let order = ctx.doc.borrow().compare_boundary_points(a, b);
    Ok(order.map_or(JsValue::null(), |order| JsValue::from(order as i32)))
}

/// `__blitz_node_index(node)`
pub(crate) fn node_index(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = super::this_node_id(args.get_or_undefined(0))?;
    let index = ctx.doc.borrow().index_in_parent(node_id);
    Ok(JsValue::from(index.unwrap_or(0)))
}

/// `__blitz_range_rects(range)`: the boxes of the range, relative to the viewport
pub(crate) fn rects(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rects: Vec<JsValue> = layout_rects(args, context)?
        .into_iter()
        .map(|rect| rect_object(rect, context))
        .collect();
    Ok(JsArray::from_iter(rects, context).into())
}

/// `__blitz_range_bounds(range)`: a box around those that aren't empty, or else the first one
pub(crate) fn bounds(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rects = layout_rects(args, context)?;
    let first = rects.first().copied();
    let bounds = rects
        .into_iter()
        .filter(|rect| rect.width != 0.0 && rect.height != 0.0)
        .reduce(BoundingRect::union)
        .or(first)
        .unwrap_or(BoundingRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        });
    Ok(rect_object(bounds, context))
}

fn rect_object(rect: BoundingRect, context: &mut Context) -> JsValue {
    super::element::make_rect_object(context, rect.x, rect.y, rect.width, rect.height).into()
}

fn layout_rects(args: &[JsValue], context: &mut Context) -> JsResult<Vec<BoundingRect>> {
    let ctx = dom_ctx(context)?;
    let [start, end] = with_range(args.get_or_undefined(0), LiveRange::points)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    Ok(range_rects(&doc, start, end))
}

fn range_rects(
    doc: &blitz_dom::BaseDocument,
    start: BoundaryPoint,
    end: BoundaryPoint,
) -> Vec<BoundingRect> {
    let is_before = |a, b| {
        let order = doc.compare_boundary_points(a, b);
        order.is_some_and(Ordering::is_le)
    };
    let mut root = start.0;
    while !doc.is_inclusive_ancestor(root, end.0) {
        match doc.get_node(root).and_then(|node| node.parent) {
            Some(parent) => root = parent,
            None => return Vec::new(),
        }
    }

    let mut rects = Vec::new();
    // Whether an ancestor is included, whose box covers the elements in it
    let mut stack: Vec<(NodeId, bool)> = vec![(root, false)];
    while let Some((id, is_covered)) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        match &node.data {
            NodeData::Text(text) => {
                let length = text.content.encode_utf16().count();
                let from = if id == start.0 { start.1 } else { 0 };
                let to = if id == end.0 { end.1 } else { length };
                let is_empty = from >= to && start != end;
                if is_covered
                    || is_empty
                    || !is_before(start, (id, from))
                    || !is_before((id, to), end)
                {
                    continue;
                }
                rects.extend(super::selection::text_rects(doc, id, from, to));
            }
            NodeData::Element(_) => {
                let is_included = id != root
                    && doc.index_in_parent(id).is_some_and(|index| {
                        let parent = node.parent.unwrap_or(id);
                        is_before(start, (parent, index)) && is_before((parent, index + 1), end)
                    });
                if is_included && !is_covered && super::element::node_has_boxes(doc, id) {
                    rects.extend(doc.node_client_rects(id));
                }
                let children = node.children.iter().rev();
                stack.extend(children.map(|child| (*child, is_covered || is_included)));
            }
            _ => stack.extend(node.children.iter().rev().map(|child| (*child, is_covered))),
        }
    }
    rects
}

// === NodeIterator ===

#[derive(Trace, Finalize, JsData)]
struct PointerRef {
    #[unsafe_ignore_trace]
    pointer: LiveNodePointer,
}

fn node_arg(value: &JsValue) -> JsResult<NodeId> {
    node_id_of_value(value).ok_or_else(|| {
        JsNativeError::typ()
            .with_message("the argument is not a node")
            .into()
    })
}

fn with_pointer<R>(value: &JsValue, f: impl FnOnce(&LiveNodePointer) -> R) -> JsResult<R> {
    let object = value.as_object();
    let pointer = object.as_ref().and_then(|o| o.downcast_ref::<PointerRef>());
    let pointer = pointer.ok_or_else(|| JsNativeError::typ().with_message("not a pointer"))?;
    Ok(f(&pointer.pointer))
}

/// `__blitz_create_pointer(root)`: a handle for the functions below
pub(crate) fn create_pointer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root = node_arg(args.get_or_undefined(0))?;
    let pointer = ctx.doc.borrow_mut().create_live_node_pointer(root);
    Ok(JsObject::from_proto_and_data(None, PointerRef { pointer }).into())
}

/// `__blitz_get_pointer(pointer)`: `[node, isBefore]`
pub(crate) fn get_pointer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let (node_id, is_before) = with_pointer(args.get_or_undefined(0), LiveNodePointer::get)?;
    let values: [JsValue; 2] = [
        node_wrapper(&ctx, node_id, context).into(),
        is_before.into(),
    ];
    Ok(JsArray::from_iter(values, context).into())
}

/// `__blitz_set_pointer(pointer, node, isBefore)`
pub(crate) fn set_pointer(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let node_id = node_arg(args.get_or_undefined(1))?;
    let is_before = args.get_or_undefined(2).to_boolean();
    with_pointer(args.get_or_undefined(0), |pointer| {
        pointer.set(node_id, is_before)
    })?;
    Ok(JsValue::undefined())
}
