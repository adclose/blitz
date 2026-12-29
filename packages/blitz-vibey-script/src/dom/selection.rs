//! The selection of text for scripts, and where it is on the page: see
//! `runtime/bootstrap/selection.js`.

use blitz_dom::node::{Affinity, NodeData, NodeKind};
use blitz_dom::{BaseDocument, NodeId, TextSelection};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{NativeFnPtr, dom_ctx, js_str, node_id_of_value, node_wrapper};

type Point = (NodeId, usize);

/// What the script engine last knew about the selection
#[derive(Default)]
pub(crate) struct KnownSelection {
    points: Option<[Point; 2]>,
    rendered: TextSelection,
}

pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    select,
    clear,
    read,
    text,
    position_at,
    caret_rect,
    set_editor,
];

fn point_of(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<Point> {
    let node = node_id_of_value(args.get_or_undefined(index))
        .ok_or_else(|| JsNativeError::typ().with_message("This isn't a Node"))?;
    let offset = args.get_or_undefined(index + 1).to_u32(context)?;
    Ok((node, offset as usize))
}

/// Show the selection between two points. The script has checked them.
fn select(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let points = [point_of(args, 0, context)?, point_of(args, 2, context)?];
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    apply_points(&mut doc, points);
    ctx.state.borrow_mut().selection = KnownSelection {
        points: Some(points),
        rendered: doc.text_selection().clone(),
    };
    Ok(JsValue::undefined())
}

fn clear(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    ctx.doc.borrow_mut().clear_text_selection();
    ctx.state.borrow_mut().selection = KnownSelection::default();
    Ok(JsValue::undefined())
}

/// Nothing if the user hasn't changed the selection, and otherwise a list with its two points,
/// or an empty one
fn read(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let points = {
        let doc = ctx.doc.borrow();
        let mut state = ctx.state.borrow_mut();
        if *doc.text_selection() == state.selection.rendered {
            return Ok(JsValue::undefined());
        }
        let points = doc.text_selection_points().and_then(|[anchor, focus]| {
            let is_forward = anchor.0 != focus.0 || anchor.1 <= focus.1;
            let (before, after) = (Affinity::Upstream, Affinity::Downstream);
            let (first, second) = match (anchor == focus, is_forward) {
                // A caret after a character belongs to its text.
                (true, _) => (before, before),
                (_, true) => (after, before),
                (_, false) => (before, after),
            };
            Some([
                source_point(&doc, anchor, first)?,
                source_point(&doc, focus, second)?,
            ])
        });
        state.selection = KnownSelection {
            points,
            rendered: doc.text_selection().clone(),
        };
        points
    };
    let mut values = Vec::new();
    for (node, offset) in points.into_iter().flatten() {
        values.push(node_wrapper(&ctx, node, context).into());
        values.push(JsValue::from(offset as u32));
    }
    Ok(JsArray::from_iter(values, context).into())
}

fn text(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    let mut state = ctx.state.borrow_mut();
    let known = &mut state.selection;
    // A pointer selection replaces a selection previously made by script.
    if *doc.text_selection() != known.rendered {
        known.points = None;
    }
    doc.resolve_at_frame_time();
    if let Some(points) = known.points {
        apply_points(&mut doc, points);
        known.rendered = doc.text_selection().clone();
    }
    Ok(js_str(&doc.get_selected_text().unwrap_or_default()))
}

/// The node and offset at some coordinates of the window
fn position_at(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let x = args.get_or_undefined(0).to_number(context)?;
    let y = args.get_or_undefined(1).to_number(context)?;
    let ctx = dom_ctx(context)?;
    let point = {
        let mut doc = ctx.doc.borrow_mut();
        doc.resolve_at_frame_time();
        let point = doc.find_text_position(x as f32, y as f32);
        point.and_then(|point| source_point(&doc, point, Affinity::Upstream))
    };
    let Some((node, offset)) = point else {
        return Ok(JsValue::null());
    };
    let node = node_wrapper(&ctx, node, context).into();
    Ok(JsArray::from_iter([node, JsValue::from(offset as u32)], context).into())
}

/// The left, top and height of the caret at a point
fn caret_rect(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let point = point_of(args, 0, context)?;
    let ctx = dom_ctx(context)?;
    let rect = {
        let mut doc = ctx.doc.borrow_mut();
        doc.resolve_at_frame_time();
        rendered_point(&doc, point).and_then(|(root, offset)| doc.caret_client_rect(root, offset))
    };
    Ok(match rect {
        Some(rect) => {
            let numbers = [rect.x, rect.y, rect.height].map(JsValue::from);
            JsArray::from_iter(numbers, context).into()
        }
        None => JsValue::null(),
    })
}

/// Set the function that edits content when the user presses keys in it.
fn set_editor(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    ctx.state.borrow_mut().editor = args.get_or_undefined(0).as_object();
    Ok(JsValue::undefined())
}

/// The point in the document of an offset into the text of an inline layout
fn source_point(doc: &BaseDocument, (root, offset): Point, affinity: Affinity) -> Option<Point> {
    let layout = doc
        .get_node(root)?
        .element_data()?
        .inline_layout_data
        .as_ref()?;
    let (node, source) = layout.offset_map.source_position(offset, affinity)?;
    let node = doc.get_node(NodeId::from_u64(node))?;
    if let NodeData::Text(text) = &node.data {
        let source = text.content.floor_char_boundary(source);
        return Some((node.id, text.content[..source].encode_utf16().count()));
    }
    // Before or after an element that is a unit
    let parent = doc.get_node(node.parent?)?;
    let index = parent.children.iter().position(|id| *id == node.id)?;
    Some((parent.id, index + usize::from(source > 0)))
}

fn apply_points(doc: &mut BaseDocument, points: [Point; 2]) {
    match (
        rendered_point(doc, points[0]),
        rendered_point(doc, points[1]),
    ) {
        (Some((anchor, start)), Some((focus, end))) => {
            doc.set_text_selection(anchor, start, focus, end)
        }
        _ => doc.clear_text_selection(),
    }
}

fn rendered_point(doc: &BaseDocument, point: Point) -> Option<Point> {
    own_point(doc, point).or_else(|| {
        // An element that renders nothing in an inline layout (e.g. an empty `<span>`) is
        // positioned by the content next to it.
        let node = doc.get_node(point.0)?;
        let root = inline_root(doc, node.id).filter(|&root| root != node.id)?;
        adjacent_point(doc, node.id, root)
    })
}

/// The rendered position of `point` from its own node and descendants.
fn own_point(doc: &BaseDocument, point: Point) -> Option<Point> {
    let node = doc.get_node(point.0)?;
    if !node.flags.is_in_document() {
        return None;
    }
    // A point in a comment renders where the comment sits in its parent.
    if node.data.kind() == NodeKind::Comment {
        let parent = doc.get_node(node.parent?)?;
        let index = parent.children.iter().position(|&id| id == node.id)?;
        return rendered_point(doc, (parent.id, index));
    }
    if let Some(root) = inline_root(doc, node.id) {
        let layout = doc
            .get_node(root)?
            .element_data()?
            .inline_layout_data
            .as_ref()?;
        let source = match &node.data {
            NodeData::Text(data) => Some(utf16_to_byte_offset(&data.content, point.1)),
            // Inline boxes and `<br>` map as one unit: before and after the element.
            NodeData::Element(_) if node.id != root => Some(usize::from(point.1 > 0)),
            _ => None,
        };
        if let Some(offset) =
            source.and_then(|source| layout.offset_map.layout_offset(node.id.as_u64(), source))
        {
            return Some((root, offset));
        }
    }

    // Block containers have no inline layout of their own. Use the adjacent text.
    let offset = point.1.min(node.children.len());
    node.children[offset..]
        .iter()
        .find_map(|&id| subtree_point(doc, id, false))
        .or_else(|| {
            node.children[..offset]
                .iter()
                .rev()
                .find_map(|&id| subtree_point(doc, id, true))
        })
}

/// The rendered position of the nearest content after `id` (or else before it) inside the
/// inline formatting context of `root`, or the start of `root` if it has none.
fn adjacent_point(doc: &BaseDocument, mut id: NodeId, root: NodeId) -> Option<Point> {
    while id != root {
        let parent = doc.get_node(doc.get_node(id)?.parent?)?;
        let index = parent.children.iter().position(|&child| child == id)?;
        let point = parent.children[index + 1..]
            .iter()
            .find_map(|&id| subtree_point(doc, id, false))
            .or_else(|| {
                parent.children[..index]
                    .iter()
                    .rev()
                    .find_map(|&id| subtree_point(doc, id, true))
            });
        if point.is_some() {
            return point;
        }
        id = parent.id;
    }
    Some((root, 0))
}

/// The boxes of a part of a text node, relative to the viewport. The offsets are in UTF-16.
pub(super) fn text_rects(
    doc: &BaseDocument,
    node_id: NodeId,
    start: usize,
    end: usize,
) -> Vec<blitz_dom::BoundingRect> {
    match (
        own_point(doc, (node_id, start)),
        own_point(doc, (node_id, end)),
    ) {
        (Some((root, start)), Some((end_root, end))) if root == end_root => {
            doc.text_client_rects(root, start, end)
        }
        _ => Vec::new(),
    }
}

fn inline_root(doc: &BaseDocument, mut id: NodeId) -> Option<NodeId> {
    loop {
        let node = doc.get_node(id)?;
        if node
            .element_data()
            .is_some_and(|element| element.inline_layout_data.is_some())
        {
            return Some(id);
        }
        id = node.layout_parent.get()?;
    }
}

fn subtree_point(doc: &BaseDocument, id: NodeId, end: bool) -> Option<Point> {
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let offset = match &node.data {
            _ if node.data.kind() == NodeKind::Comment => continue,
            NodeData::Text(data) if end => data.content.encode_utf16().count(),
            NodeData::Text(_) => 0,
            _ if node.children.is_empty() => usize::from(end),
            _ if end => {
                stack.extend(node.children.iter().copied());
                continue;
            }
            _ => {
                stack.extend(node.children.iter().rev().copied());
                continue;
            }
        };
        let point = own_point(doc, (id, offset));
        if point.is_some() {
            return point;
        }
    }
    None
}

fn utf16_to_byte_offset(text: &str, utf16_offset: usize) -> usize {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        if units >= utf16_offset {
            return index;
        }
        units += c.len_utf16();
    }
    text.len()
}
