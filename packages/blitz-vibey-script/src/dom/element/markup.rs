//! Element text, HTML serialization, template content, and style access.

use crate::dom::node::{
    Place, check_insertion, check_structure, insertable_node_ids, is_fragment,
    run_inserted_scripts, text_arg,
};
use crate::dom::{dom_ctx, dom_exception, node_id_of_value, qual_name, this_node_id};
use crate::dom::{js_str, node_wrapper, to_rust_string};
use crate::state::DomCtx;
use blitz_dom::node::NodeData;
use blitz_dom::{DocumentMutator, NodeId};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

pub(super) fn get_inner_text(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    let text = doc
        .get_node(node_id)
        .map(crate::inner_text::inner_text)
        .unwrap_or_default();
    Ok(js_str(&text))
}

// === Style ===

pub(super) fn get_style(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let proto = ctx.state.borrow().protos().style.clone();
    let obj = JsObject::from_proto_and_data(Some(proto), ctx.node_ref(node_id));
    Ok(crate::dom::wrap_style_object(obj, context))
}

/// `HTMLStyleElement.sheet` / `HTMLLinkElement.sheet`: the `CSSStyleSheet`
/// object (built by the JS bootstrap) for the element's stylesheet, or `null`
pub(super) fn get_sheet(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    this_node_id(this)?;
    let sheet = crate::dom::call_js_helper(
        "__blitz_sheet_for_node",
        std::slice::from_ref(this),
        context,
    )?;
    Ok(if sheet.is_undefined() {
        JsValue::null()
    } else {
        sheet
    })
}

// === innerHTML / outerHTML ===

pub(super) fn get_inner_html(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let contents = doc
        .get_node(node_id)
        .and_then(|node| node.element_data()?.template_contents);
    let node_id = contents.unwrap_or(node_id);
    let mut html = String::new();
    if let Some(node) = doc.get_node(node_id) {
        for child_id in &node.children {
            if let Some(child) = doc.get_node(*child_id) {
                child.write_outer_html(&mut html);
            }
        }
    }
    Ok(js_str(&html))
}

pub(super) fn set_inner_html(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let html = text_arg(args, context)?;

    if is_template(&ctx, node_id) {
        let new_ids = parse_fragment(&ctx, Some(node_id), &html, true);
        let mut doc = ctx.doc.borrow_mut();
        let mut mutr = doc.mutate();
        let contents_id = mutr.template_contents(node_id);
        mutr.replace_children(contents_id, &new_ids);
        return Ok(JsValue::undefined());
    }

    let host = {
        let doc = ctx.doc.borrow();
        let root = doc.get_node(node_id).and_then(|n| n.shadow_root_data());
        root.map(|root| root.host)
    };
    if let Some(host) = host {
        let new_ids = parse_fragment(&ctx, Some(host), &html, true);
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate()
            .replace_all_children(node_id, |mutr| mutr.append_children(node_id, &new_ids));
        return Ok(JsValue::undefined());
    }

    let mut doc = ctx.doc.borrow_mut();
    let mut mutr = doc.mutate();
    // Detach (rather than drop) any existing children so that JS wrappers
    // referencing them remain valid.
    mutr.replace_all_children(node_id, |mutr| mutr.set_inner_html(node_id, &html));
    drop(mutr);
    drop(doc);
    crate::dom::node::mark_scripts_started(&ctx, node_id);
    Ok(JsValue::undefined())
}

fn is_template(ctx: &DomCtx, node_id: NodeId) -> bool {
    let doc = ctx.doc.borrow();
    let element = doc.get_node(node_id).and_then(|node| node.element_data());
    element.is_some_and(|element| element.name.expanded() == blitz_dom::nsname!(html:"template"))
}

/// `HTMLTemplateElement.content`: the template's inert contents fragment.
/// Returns `undefined` for non-template elements.
pub(super) fn get_content(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;

    if !is_template(&ctx, node_id) {
        return Ok(JsValue::undefined());
    }

    // Lazily create the contents fragment for templates created by script
    let contents_id = ctx.doc.borrow_mut().mutate().template_contents(node_id);
    ctx.state.borrow_mut().template_contents.insert(contents_id);
    Ok(node_wrapper(&ctx, contents_id, context).into())
}

pub(super) fn get_outer_html(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let html = doc
        .get_node(node_id)
        .map(|node| node.outer_html())
        .unwrap_or_default();
    Ok(js_str(&html))
}

pub(super) fn set_outer_html(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let html = text_arg(args, context)?;
    let Some(parent_id) = parent_of(&ctx, node_id) else {
        return Ok(JsValue::undefined());
    };
    if is_document(&ctx, parent_id) {
        let message = "the root element can't be replaced";
        return Err(dom_exception(
            context,
            "NoModificationAllowedError",
            message,
        ));
    }
    let node_ids = parse_fragment(&ctx, Some(parent_id), &html, true);
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().replace_node_with(node_id, &node_ids);
    Ok(JsValue::undefined())
}

fn parent_of(ctx: &DomCtx, node_id: NodeId) -> Option<NodeId> {
    ctx.doc.borrow().get_node(node_id)?.parent
}

fn is_document(ctx: &DomCtx, node_id: NodeId) -> bool {
    let doc = ctx.doc.borrow();
    let node = doc.get_node(node_id);
    node.is_some_and(|node| matches!(node.data, NodeData::Document(_)))
}

/// Parse `html` as if it was in the element `context_id`, or else in the body. The nodes have no
/// parent yet. Scripts among them don't run when they are inserted if `is_inert`.
fn parse_fragment(
    ctx: &DomCtx,
    context_id: Option<NodeId>,
    html: &str,
    is_inert: bool,
) -> Vec<NodeId> {
    let node_ids = {
        let mut doc = ctx.doc.borrow_mut();
        let name = context_id
            .filter(|id| !is_fragment(&doc, *id))
            .and_then(|id| doc.get_node(id)?.element_data())
            .map(|element| element.name.clone())
            .filter(|name| name.ns != markup5ever::ns!(html) || &*name.local != "html")
            .unwrap_or_else(|| qual_name("body"));
        let mut mutr = doc.mutate();
        let parent_id = mutr.create_element(name, Vec::new());
        mutr.set_inner_html(parent_id, html);
        let node_ids = mutr.child_ids(parent_id).to_vec();
        for node_id in &node_ids {
            mutr.remove_node(*node_id);
        }
        mutr.remove_and_drop_node(parent_id);
        node_ids
    };
    if is_inert {
        for node_id in &node_ids {
            crate::dom::node::mark_scripts_started(ctx, *node_id);
        }
    }
    node_ids
}

/// `__blitz_parse_fragment(context, html)`: a `DocumentFragment` whose scripts can run
pub(crate) fn parse_fragment_with_scripts(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let context_id = args.first().and_then(node_id_of_value);
    let html = to_rust_string(args.get_or_undefined(1), context)?;
    let node_ids = parse_fragment(&ctx, context_id, &html, false);
    let fragment_id = {
        let mut doc = ctx.doc.borrow_mut();
        let mut mutr = doc.mutate();
        let fragment_id = mutr.create_element(qual_name("#document-fragment"), Vec::new());
        mutr.append_children(fragment_id, &node_ids);
        fragment_id
    };
    Ok(node_wrapper(&ctx, fragment_id, context).into())
}

// === insertAdjacent* ===

#[derive(Clone, Copy, PartialEq)]
enum Position {
    BeforeBegin,
    AfterBegin,
    BeforeEnd,
    AfterEnd,
}

impl Position {
    fn from_arg(args: &[JsValue], context: &mut Context) -> JsResult<Self> {
        let name = to_rust_string(args.get_or_undefined(0), context)?;
        match name.to_ascii_lowercase().as_str() {
            "beforebegin" => Ok(Self::BeforeBegin),
            "afterbegin" => Ok(Self::AfterBegin),
            "beforeend" => Ok(Self::BeforeEnd),
            "afterend" => Ok(Self::AfterEnd),
            _ => {
                let message = format!("{name:?} is not a position");
                Err(dom_exception(context, "SyntaxError", &message))
            }
        }
    }

    fn is_outside(self) -> bool {
        matches!(self, Self::BeforeBegin | Self::AfterEnd)
    }

    fn insert(self, mutr: &mut DocumentMutator<'_>, node_id: NodeId, new_ids: &[NodeId]) {
        match self {
            Self::BeforeBegin => mutr.before_node(node_id, new_ids),
            Self::AfterBegin => mutr.prepend_nodes(node_id, new_ids),
            Self::BeforeEnd => mutr.append_children(node_id, new_ids),
            Self::AfterEnd => mutr.after_node(node_id, new_ids),
        }
    }
}

pub(super) fn insert_adjacent_html(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let position = Position::from_arg(args, context)?;
    let html = to_rust_string(args.get_or_undefined(1), context)?;
    let context_id = if position.is_outside() {
        let parent_id = parent_of(&ctx, node_id).filter(|id| !is_document(&ctx, *id));
        if parent_id.is_none() {
            let message = "the element has no parent element";
            return Err(dom_exception(
                context,
                "NoModificationAllowedError",
                message,
            ));
        }
        parent_id
    } else {
        Some(node_id)
    };
    let new_ids = parse_fragment(&ctx, context_id, &html, true);
    let mut doc = ctx.doc.borrow_mut();
    position.insert(&mut doc.mutate(), node_id, &new_ids);
    Ok(JsValue::undefined())
}

pub(super) fn insert_adjacent_element(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let position = Position::from_arg(args, context)?;
    let new_id = node_id_of_value(args.get_or_undefined(1))
        .filter(|id| {
            let doc = ctx.doc.borrow();
            doc.get_node(*id).is_some_and(|node| node.is_element())
        })
        .ok_or_else(|| JsNativeError::typ().with_message("the argument is not an element"))?;
    let is_inserted = insert_adjacent(&ctx, node_id, position, new_id, context)?;
    Ok(if is_inserted {
        args[1].clone()
    } else {
        JsValue::null()
    })
}

pub(super) fn insert_adjacent_text(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let position = Position::from_arg(args, context)?;
    let text = to_rust_string(args.get_or_undefined(1), context)?;
    let new_id = ctx.doc.borrow_mut().mutate().create_text_node(&text);
    insert_adjacent(&ctx, node_id, position, new_id, context)?;
    Ok(JsValue::undefined())
}

/// Returns whether there is a place for the node.
fn insert_adjacent(
    ctx: &DomCtx,
    node_id: NodeId,
    position: Position,
    new_id: NodeId,
    context: &mut Context,
) -> JsResult<bool> {
    let parent_id = if position.is_outside() {
        parent_of(ctx, node_id)
    } else {
        Some(node_id)
    };
    let Some(parent_id) = parent_id else {
        return Ok(false);
    };
    check_insertion(ctx, parent_id, new_id, context)?;
    let new_ids = insertable_node_ids(ctx, new_id);
    if position.is_outside() {
        let place = match position {
            Position::BeforeBegin => Place::Before(Some(node_id)),
            _ => Place::After(node_id),
        };
        check_structure(ctx, parent_id, &new_ids, place, context)?;
    }
    {
        let mut doc = ctx.doc.borrow_mut();
        position.insert(&mut doc.mutate(), node_id, &new_ids);
    }
    run_inserted_scripts(ctx, &new_ids, context);
    Ok(true)
}
