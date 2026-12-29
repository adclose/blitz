//! Methods of `Node` that compare nodes, and those of `CharacterData` and `Text`.

use std::cmp::Ordering;

use blitz_dom::node::NodeData;
use blitz_dom::{BaseDocument, NodeId};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue};

use super::{
    define_accessor, define_method, dom_ctx, dom_exception, node_id_of_value, node_wrapper,
    this_node_id, to_rust_string,
};

pub(super) fn init_node_methods(proto: &JsObject, context: &mut Context) {
    define_method(proto, "normalize", 0, normalize, context);
    define_method(proto, "isEqualNode", 1, is_equal_node, context);
    define_method(proto, "isSameNode", 1, is_same_node, context);
    define_method(proto, "getRootNode", 0, get_root_node, context);
    define_method(
        proto,
        "compareDocumentPosition",
        1,
        compare_document_position,
        context,
    );
}

pub(super) fn init_character_data_methods(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "length", Some(length), None, context);
    define_method(proto, "substringData", 2, substring_data, context);
    define_method(proto, "appendData", 1, append_data, context);
    define_method(proto, "insertData", 2, insert_data, context);
    define_method(proto, "deleteData", 2, delete_data, context);
    define_method(proto, "replaceData", 3, replace_data, context);
    define_method(proto, "splitText", 1, split_text, context);
}

// === Comparing nodes ===

fn normalize(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    ctx.doc.borrow_mut().mutate().normalize(node_id);
    Ok(JsValue::undefined())
}

fn is_same_node(this: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let node_id = this_node_id(this)?;
    Ok((node_id_of_value(args.get_or_undefined(0)) == Some(node_id)).into())
}

fn is_equal_node(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let Some(other_id) = node_id_of_value(args.get_or_undefined(0)) else {
        return Ok(false.into());
    };
    let doc = ctx.doc.borrow();
    Ok(are_equal(&doc, node_id, other_id).into())
}

fn are_equal(doc: &BaseDocument, a: NodeId, b: NodeId) -> bool {
    let mut pairs = vec![(a, b)];
    while let Some((a, b)) = pairs.pop() {
        if a == b {
            continue;
        }
        let (Some(a), Some(b)) = (doc.get_node(a), doc.get_node(b)) else {
            return false;
        };
        let is_equal = match (&a.data, &b.data) {
            (NodeData::Document(_), NodeData::Document(_)) => true,
            (NodeData::ShadowRoot(_), NodeData::ShadowRoot(_)) => true,
            (NodeData::Text(a), NodeData::Text(b)) => a.content == b.content,
            (NodeData::Comment { contents: a }, NodeData::Comment { contents: b }) => a == b,
            (NodeData::ProcessingInstruction(a), NodeData::ProcessingInstruction(b)) => a == b,
            (NodeData::Doctype(a), NodeData::Doctype(b)) => a == b,
            (NodeData::Element(a), NodeData::Element(b)) => {
                a.name == b.name
                    && a.attrs().len() == b.attrs().len()
                    && a.attrs().iter().all(|attr| {
                        b.attrs().iter().any(|other| {
                            attr.name.expanded() == other.name.expanded()
                                && attr.value == other.value
                        })
                    })
            }
            _ => false,
        };
        if !is_equal || a.children.len() != b.children.len() {
            return false;
        }
        pairs.extend(a.children.iter().copied().zip(b.children.iter().copied()));
    }
    true
}

fn get_root_node(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let is_composed = match args.get_or_undefined(0).as_object() {
        Some(options) => options
            .get(boa_engine::js_string!("composed"), context)?
            .to_boolean(),
        None => false,
    };
    let root_id = {
        let doc = ctx.doc.borrow();
        if is_composed {
            doc.composed_tree_root(node_id)
        } else {
            doc.tree_root(node_id)
        }
    };
    Ok(node_wrapper(&ctx, root_id, context).into())
}

fn compare_document_position(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    const DISCONNECTED: i32 = 1;
    const PRECEDING: i32 = 2;
    const FOLLOWING: i32 = 4;
    const CONTAINS: i32 = 8;
    const CONTAINED_BY: i32 = 16;
    const IMPLEMENTATION_SPECIFIC: i32 = 32;

    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let other_id = node_id_of_value(args.get_or_undefined(0))
        .ok_or_else(|| JsNativeError::typ().with_message("the argument is not a node"))?;
    let doc = ctx.doc.borrow();
    let position = if node_id == other_id {
        0
    } else if doc.is_inclusive_ancestor(other_id, node_id) {
        CONTAINS | PRECEDING
    } else if doc.is_inclusive_ancestor(node_id, other_id) {
        CONTAINED_BY | FOLLOWING
    } else {
        match doc.compare_boundary_points((other_id, 0), (node_id, 0)) {
            Some(Ordering::Less) => PRECEDING,
            Some(_) => FOLLOWING,
            // The order only has to be consistent.
            None => {
                let (root, other_root) = (doc.tree_root(node_id), doc.tree_root(other_id));
                let order = if other_root < root {
                    PRECEDING
                } else {
                    FOLLOWING
                };
                DISCONNECTED | IMPLEMENTATION_SPECIFIC | order
            }
        }
    };
    Ok(position.into())
}

// === CharacterData ===

fn code_units(this: &JsValue, context: &mut Context) -> JsResult<(NodeId, Vec<u16>)> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let text = doc.character_data(node_id).unwrap_or_default();
    Ok((node_id, text.encode_utf16().collect()))
}

fn length(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (_, text) = code_units(this, context)?;
    Ok(JsValue::from(text.len()))
}

/// The argument `index`, which must be an offset into the text of `this`
fn offset_arg(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<(NodeId, Vec<u16>, usize)> {
    let offset = args.get_or_undefined(0).to_u32(context)? as usize;
    let (node_id, text) = code_units(this, context)?;
    if offset > text.len() {
        let message = "the offset exceeds the length of the text";
        return Err(dom_exception(context, "IndexSizeError", message));
    }
    Ok((node_id, text, offset))
}

fn substring_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 2)?;
    let (_, text, offset) = offset_arg(this, args, context)?;
    let count = args.get_or_undefined(1).to_u32(context)? as usize;
    let end = offset.saturating_add(count).min(text.len());
    Ok(JsString::from(&text[offset..end]).into())
}

fn require_args(args: &[JsValue], count: usize) -> JsResult<()> {
    if args.len() < count {
        let message = format!("{count} arguments are required");
        return Err(JsNativeError::typ().with_message(message).into());
    }
    Ok(())
}

fn append_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 1)?;
    let data = to_rust_string(&args[0], context)?;
    let (node_id, text) = code_units(this, context)?;
    replace(node_id, text.len(), 0, &data, context)
}

fn insert_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 2)?;
    let (node_id, _, offset) = offset_arg(this, args, context)?;
    let data = to_rust_string(&args[1], context)?;
    replace(node_id, offset, 0, &data, context)
}

fn delete_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 2)?;
    let (node_id, _, offset) = offset_arg(this, args, context)?;
    let count = args[1].to_u32(context)? as usize;
    replace(node_id, offset, count, "", context)
}

fn replace_data(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 3)?;
    let (node_id, _, offset) = offset_arg(this, args, context)?;
    let count = args[1].to_u32(context)? as usize;
    let data = to_rust_string(&args[2], context)?;
    replace(node_id, offset, count, &data, context)
}

fn replace(
    node_id: NodeId,
    offset: usize,
    count: usize,
    data: &str,
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate()
        .replace_character_data(node_id, offset, count, data);
    Ok(JsValue::undefined())
}

fn split_text(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_args(args, 1)?;
    let ctx = dom_ctx(context)?;
    let (node_id, _, offset) = offset_arg(this, args, context)?;
    let is_text = {
        let doc = ctx.doc.borrow();
        let node = doc.get_node(node_id);
        node.is_some_and(|node| matches!(node.data, NodeData::Text(_)))
    };
    if !is_text {
        let error = JsNativeError::typ().with_message("`this` is not a text node");
        return Err(error.into());
    }
    let new_id = ctx.doc.borrow_mut().mutate().split_text(node_id, offset);
    Ok(node_wrapper(&ctx, new_id, context).into())
}
