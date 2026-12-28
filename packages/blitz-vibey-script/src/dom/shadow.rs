//! What `bootstrap/shadow.js` is built on.

use blitz_dom::node::NodeData;
use blitz_dom::{NodeId, ShadowRootOptions};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{dom_ctx, node_id_of_value, node_or_null, node_wrapper, to_rust_string};
use crate::state::DomCtx;

/// `__blitz_shadow`: an array of the functions below
pub(crate) const FUNCTIONS: &[super::NativeFnPtr] = &[
    attach,
    describe,
    claim,
    assigned_slot,
    assigned_nodes,
    assign,
    active_element,
    adopt,
    construct_sheet,
    replace_sheet,
    sheet_owners,
];

fn node_arg(args: &[JsValue], index: usize) -> JsResult<NodeId> {
    node_id_of_value(args.get_or_undefined(index)).ok_or_else(|| {
        JsNativeError::typ()
            .with_message("the argument is not a node")
            .into()
    })
}

fn nodes_to_js(ctx: &DomCtx, ids: Vec<NodeId>, context: &mut Context) -> JsValue {
    let nodes: Vec<JsValue> = ids
        .into_iter()
        .map(|id| node_wrapper(ctx, id, context).into())
        .collect();
    JsArray::from_iter(nodes, context).into()
}

fn nodes_arg(args: &[JsValue], index: usize, context: &mut Context) -> JsResult<Vec<NodeId>> {
    let nodes = JsArray::from_object(args.get_or_undefined(index).to_object(context)?)?;
    let nodes = (0..nodes.length(context)?).map(|i| node_arg(&[nodes.get(i, context)?], 0));
    nodes.collect()
}

/// The shadow root of a node that is an element
fn shadow_root_of(ctx: &DomCtx, node_id: NodeId) -> Option<NodeId> {
    let doc = ctx.doc.borrow();
    Some(doc.get_node(node_id)?.shadow_root()?.id)
}

/// `(host, isOpen, delegatesFocus, hasManualSlots)`: the new root, or `null` if the element can't
/// have one
fn attach(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let host = node_arg(args, 0)?;
    let flag = |index| args.get_or_undefined(index).to_boolean();
    let root = {
        let mut doc = ctx.doc.borrow_mut();
        let element = doc.get_node(host).and_then(|node| node.element_data());
        let can_have_root = element.is_some_and(|element| element.can_have_shadow_root());
        can_have_root.then(|| {
            let options = ShadowRootOptions {
                is_open: flag(1),
                delegates_focus: flag(2),
                has_manual_slots: flag(3),
            };
            doc.attach_shadow(host, options)
        })
    };
    Ok(node_or_null(&ctx, root, context))
}

/// `(element)`: `[root, isOpen, delegatesFocus, hasManualSlots, isDeclarative]`, or `null` if it has
/// no shadow root. For a shadow root, it is `[host, ...]`.
fn describe(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let (other, options, is_declarative) = {
        let doc = ctx.doc.borrow();
        let Some(node) = doc.get_node(node_id) else {
            return Ok(JsValue::null());
        };
        if let Some(data) = node.shadow_root_data() {
            (data.host, data.options, data.is_declarative)
        } else if let Some(root) = node.shadow_root()
            && let Some(data) = root.shadow_root_data()
        {
            (root.id, data.options, data.is_declarative)
        } else {
            return Ok(JsValue::null());
        }
    };
    let fields: [JsValue; 5] = [
        node_wrapper(&ctx, other, context).into(),
        options.is_open.into(),
        options.delegates_focus.into(),
        options.has_manual_slots.into(),
        is_declarative.into(),
    ];
    Ok(JsArray::from_iter(fields, context).into())
}

/// `(host)`: empty a shadow root that the parser has created, for a script that attaches it
fn claim(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(root) = shadow_root_of(&ctx, node_arg(args, 0)?) else {
        return Ok(JsValue::undefined());
    };
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().replace_all_children(root, |_| {});
    doc.set_shadow_root_is_declarative(root, false);
    Ok(JsValue::undefined())
}

/// `(node, openOnly)`
fn assigned_slot(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let slot = {
        let mut doc = ctx.doc.borrow_mut();
        doc.update_slots();
        let slot = doc.get_node(node_id).and_then(|node| node.assigned_slot());
        let is_open = |slot: &&blitz_dom::Node| {
            let root = slot.containing_shadow_root();
            let data = root.and_then(|root| root.shadow_root_data());
            data.is_some_and(|data| data.options.is_open)
        };
        slot.filter(is_open).map(|slot| slot.id)
    };
    Ok(node_or_null(&ctx, slot, context))
}

/// `(slot, flatten)`
fn assigned_nodes(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    fn flatten(doc: &blitz_dom::BaseDocument, slot: &blitz_dom::Node, out: &mut Vec<NodeId>) {
        for id in slot.flat_children() {
            let Some(node) = doc.get_node(*id) else {
                continue;
            };
            if node.is_slot() {
                flatten(doc, node, out);
            } else if node.is_element() || node.is_text_node() {
                out.push(*id);
            }
        }
    }
    let ctx = dom_ctx(context)?;
    let node_id = node_arg(args, 0)?;
    let nodes = {
        let mut doc = ctx.doc.borrow_mut();
        doc.update_slots();
        let mut nodes = Vec::new();
        if let Some(slot) = doc.get_node(node_id).filter(|node| node.is_slot()) {
            if args.get_or_undefined(1).to_boolean() {
                flatten(&doc, slot, &mut nodes);
            } else {
                nodes.extend_from_slice(slot.assigned_nodes());
            }
        }
        nodes
    };
    Ok(nodes_to_js(&ctx, nodes, context))
}

/// `(slot, nodes)`
fn assign(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let nodes = nodes_arg(args, 1, context)?;
    ctx.doc
        .borrow_mut()
        .assign_to_slot(node_arg(args, 0)?, nodes);
    Ok(JsValue::undefined())
}

/// `(root)`: the element in the tree that has the focus, or is the host of what has it
fn active_element(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root = node_arg(args, 0)?;
    let found = {
        let doc = ctx.doc.borrow();
        let focused = doc.get_focussed_node_id();
        focused
            .map(|focused| doc.retarget(focused, root))
            .filter(|id| doc.tree_root(*id) == root)
    };
    Ok(node_or_null(&ctx, found, context))
}

/// `(root, owners)`: `root` is `null` for the document
fn adopt(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let owners = nodes_arg(args, 1, context)?;
    let root = node_id_of_value(args.get_or_undefined(0));
    ctx.doc.borrow_mut().adopt_stylesheets(root, owners);
    Ok(JsValue::undefined())
}

/// `(css, media)`: an element that stands for the stylesheet
fn construct_sheet(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let css = to_rust_string(args.get_or_undefined(0), context)?;
    let media = to_rust_string(args.get_or_undefined(1), context)?;
    let owner = ctx.doc.borrow_mut().construct_stylesheet(&css, &media);
    Ok(node_wrapper(&ctx, owner, context).into())
}

/// `(owner, css)`
fn replace_sheet(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let css = to_rust_string(args.get_or_undefined(1), context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.replace_constructed_stylesheet(node_arg(args, 0)?, &css);
    Ok(JsValue::undefined())
}

/// `(root)`: the elements in a shadow root that have stylesheets
fn sheet_owners(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root = node_arg(args, 0)?;
    let owners = ctx.doc.borrow().stylesheet_owners_in_shadow_root(root);
    Ok(nodes_to_js(&ctx, owners, context))
}

pub(crate) fn is_shadow_root(doc: &blitz_dom::BaseDocument, node_id: NodeId) -> bool {
    let node = doc.get_node(node_id);
    node.is_some_and(|node| matches!(node.data, NodeData::ShadowRoot(_)))
}
