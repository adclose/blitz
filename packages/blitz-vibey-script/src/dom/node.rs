//! The `Node` (and `CharacterData`) prototypes: tree structure, tree mutation,
//! text content and event listener registration.

use blitz_dom::NodeId;
use blitz_dom::node::{DoctypeData, NodeData, NodeKind, ProcessingInstructionData};
use boa_engine::object::JsObject;
use boa_engine::value::JsValue;
use boa_engine::{Context, JsNativeError, JsResult};

use super::collections::{Query, live_list};
use super::{
    define_accessor, define_method, dom_ctx, event_handlers, js_str, node_id_of_value,
    node_or_null, node_wrapper, this_node_id, to_rust_string,
};
use crate::runtime::EventTarget;
use crate::state::Listener;

pub(crate) fn init_node_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "nodeType", Some(node_type), None, context);
    define_accessor(proto, "nodeName", Some(node_name), None, context);
    define_accessor(proto, "parentNode", Some(parent_node), None, context);
    define_accessor(proto, "parentElement", Some(parent_element), None, context);
    define_accessor(proto, "childNodes", Some(child_nodes), None, context);
    define_accessor(proto, "firstChild", Some(first_child), None, context);
    define_accessor(proto, "lastChild", Some(last_child), None, context);
    define_accessor(
        proto,
        "previousSibling",
        Some(previous_sibling),
        None,
        context,
    );
    define_accessor(proto, "nextSibling", Some(next_sibling), None, context);
    define_accessor(proto, "isConnected", Some(is_connected), None, context);
    define_accessor(proto, "ownerDocument", Some(owner_document), None, context);
    define_accessor(
        proto,
        "baseURI",
        Some(super::document::base_uri),
        None,
        context,
    );
    define_accessor(
        proto,
        "textContent",
        Some(text_content),
        Some(set_text_content),
        context,
    );
    define_accessor(
        proto,
        "nodeValue",
        Some(node_value),
        Some(set_node_value),
        context,
    );

    super::tree::init_node_methods(proto, context);
    define_method(proto, "appendChild", 1, append_child, context);
    define_method(proto, "insertBefore", 2, insert_before, context);
    define_method(proto, "removeChild", 1, remove_child, context);
    define_method(proto, "replaceChild", 2, replace_child, context);
    define_method(proto, "hasChildNodes", 0, has_child_nodes, context);
    define_method(proto, "contains", 1, contains, context);
    define_method(proto, "cloneNode", 1, clone_node, context);
    define_method(proto, "addEventListener", 2, add_event_listener, context);
    define_method(
        proto,
        "dispatchEvent",
        1,
        crate::runtime::dispatch_event,
        context,
    );
    define_method(
        proto,
        "removeEventListener",
        2,
        remove_event_listener,
        context,
    );
}

/// The `ChildNode` mixin
pub(crate) fn init_child_methods(proto: &JsObject, context: &mut Context) {
    define_method(proto, "remove", 0, remove, context);
    define_method(proto, "before", 1, before, context);
    define_method(proto, "after", 1, after, context);
    define_method(proto, "replaceWith", 1, replace_with, context);
}

/// `name`, `publicId` and `systemId`
pub(crate) fn init_doctype_proto(proto: &JsObject, context: &mut Context) {
    fn field(
        this: &JsValue,
        context: &mut Context,
        get: fn(&DoctypeData) -> &str,
    ) -> JsResult<JsValue> {
        let ctx = dom_ctx(context)?;
        let node_id = this_node_id(this)?;
        let doc = ctx.doc.borrow();
        match doc.get_node(node_id).map(|node| &node.data) {
            Some(NodeData::Doctype(data)) => Ok(js_str(get(data))),
            _ => Err(JsNativeError::typ()
                .with_message("this isn't a DocumentType")
                .into()),
        }
    }
    let name: super::NativeFnPtr = |this, _, context| field(this, context, |data| &data.name);
    let public: super::NativeFnPtr =
        |this, _, context| field(this, context, |data| &data.public_id);
    let system: super::NativeFnPtr =
        |this, _, context| field(this, context, |data| &data.system_id);
    define_accessor(proto, "name", Some(name), None, context);
    define_accessor(proto, "publicId", Some(public), None, context);
    define_accessor(proto, "systemId", Some(system), None, context);
    init_child_methods(proto, context);
}

pub(crate) fn init_character_data_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(
        proto,
        "data",
        Some(node_value),
        Some(set_node_value),
        context,
    );
    super::tree::init_character_data_methods(proto, context);
    init_child_methods(proto, context);
}

/// The first argument as a string, with an empty one for `null`
pub(crate) fn text_arg(args: &[JsValue], context: &mut Context) -> JsResult<String> {
    match args.first() {
        Some(value) if value.is_null() => Ok(String::new()),
        value => to_rust_string(value.unwrap_or(&JsValue::undefined()), context),
    }
}

// === Read-only tree structure ===

fn node_type(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let node_type = match doc.get_node(node_id).map(|node| &node.data) {
        Some(NodeData::Document(_)) => 9,
        Some(NodeData::Element(_)) if is_fragment(&doc, node_id) => 11,
        Some(NodeData::ShadowRoot(_)) => 11,
        Some(NodeData::Element(_)) | Some(NodeData::AnonymousBlock(_)) => 1,
        Some(NodeData::Text(_)) => 3,
        Some(NodeData::Comment { .. }) => 8,
        Some(NodeData::ProcessingInstruction(_)) => 7,
        Some(NodeData::Doctype(_)) => 10,
        None => 0,
    };
    Ok(JsValue::from(node_type))
}

fn node_name(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let name = match doc.get_node(node_id).map(|node| &node.data) {
        Some(NodeData::Document(_)) => "#document".to_string(),
        // Fragments' special `#document-fragment` name is not uppercased
        Some(NodeData::Element(data)) if is_fragment(&doc, node_id) => data.name.local.to_string(),
        Some(NodeData::Element(data)) | Some(NodeData::AnonymousBlock(data)) => {
            tag_name(&ctx, &doc, node_id, data)
        }
        Some(NodeData::ShadowRoot(_)) => "#document-fragment".to_string(),
        Some(NodeData::Text(_)) => "#text".to_string(),
        Some(NodeData::Comment { .. }) => "#comment".to_string(),
        Some(NodeData::ProcessingInstruction(data)) => data.target.clone(),
        Some(NodeData::Doctype(data)) => data.name.clone(),
        None => String::new(),
    };
    Ok(js_str(&name))
}

/// The name of an element as in `tagName`, which is in upper case only for HTML elements in HTML
/// documents
pub(crate) fn tag_name(
    ctx: &crate::state::DomCtx,
    doc: &blitz_dom::BaseDocument,
    node_id: NodeId,
    element: &blitz_dom::ElementData,
) -> String {
    let is_in_xml = || {
        let others = &ctx.state.borrow().other_documents;
        !others.is_empty()
            && others
                .get(&doc.composed_tree_root(node_id))
                .is_some_and(|content_type| content_type != "text/html")
    };
    let local = &element.name.local;
    let name = match &element.name.prefix {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}:{local}"),
        _ => local.to_string(),
    };
    if element.name.ns == markup5ever::ns!(html) && !is_in_xml() {
        name.to_ascii_uppercase()
    } else {
        name
    }
}

fn parent_node(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let parent_id = ctx
        .doc
        .borrow()
        .get_node(node_id)
        .and_then(|node| node.parent);
    Ok(node_or_null(&ctx, parent_id, context))
}

fn parent_element(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let parent_id = {
        let doc = ctx.doc.borrow();
        let parent_id = doc.get_node(node_id).and_then(|node| node.parent);
        parent_id.filter(|id| {
            doc.get_node(*id).is_some_and(|node| node.is_element()) && !is_fragment(&doc, *id)
        })
    };
    Ok(node_or_null(&ctx, parent_id, context))
}

fn child_nodes(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    live_list(this, Query::ChildNodes, context)
}

fn first_child(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let child_id = ctx
        .doc
        .borrow()
        .get_node(node_id)
        .and_then(|node| node.children.first().copied());
    Ok(node_or_null(&ctx, child_id, context))
}

fn last_child(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let child_id = ctx
        .doc
        .borrow()
        .get_node(node_id)
        .and_then(|node| node.children.last().copied());
    Ok(node_or_null(&ctx, child_id, context))
}

fn sibling(ctx: &crate::state::DomCtx, node_id: NodeId, offset: isize) -> Option<NodeId> {
    let doc = ctx.doc.borrow();
    let node = doc.get_node(node_id)?;
    let parent = doc.get_node(node.parent?)?;
    let index = parent.index_of_child(node_id)?;
    let sibling_index = index.checked_add_signed(offset)?;
    parent.children.get(sibling_index).copied()
}

fn previous_sibling(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let sibling_id = sibling(&ctx, node_id, -1);
    Ok(node_or_null(&ctx, sibling_id, context))
}

fn next_sibling(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let sibling_id = sibling(&ctx, node_id, 1);
    Ok(node_or_null(&ctx, sibling_id, context))
}

fn is_connected(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let connected = ctx.doc.borrow().get_node(node_id).is_some_and(|node| {
        node.flags.is_in_document()
            || is_other_document(&ctx, ctx.doc.borrow().composed_tree_root(node_id))
    });
    Ok(JsValue::from(connected))
}

/// Whether the node is a document, but not the one that is shown
fn is_other_document(ctx: &crate::state::DomCtx, node_id: NodeId) -> bool {
    ctx.state.borrow().other_documents.contains_key(&node_id)
}

/// Load an image that a script has made but not added to the document.
pub(crate) fn load_detached_image(ctx: &crate::state::DomCtx, node_id: NodeId) {
    if !is_inert(ctx, node_id) {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().load_detached_image(node_id);
    }
}

/// Whether custom elements in the same tree as `node_id` stay as they are
pub(crate) fn is_inert(ctx: &crate::state::DomCtx, node_id: NodeId) -> bool {
    let root_id = ctx.doc.borrow().composed_tree_root(node_id);
    let state = ctx.state.borrow();
    state.template_contents.contains(&root_id)
        || state.other_documents.contains_key(&root_id)
        || state.document_of_created.contains_key(&root_id)
}

fn owner_document(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let (main_id, root_id) = {
        let doc = ctx.doc.borrow();
        (doc.root_node().id, doc.composed_tree_root(node_id))
    };
    // That of a document is `null`.
    if root_id == node_id && (node_id == main_id || is_other_document(&ctx, node_id)) {
        return Ok(JsValue::null());
    }
    let document_id = {
        let state = ctx.state.borrow();
        if state.other_documents.contains_key(&root_id) {
            root_id
        } else {
            let created = state.document_of_created.get(&root_id);
            created.copied().unwrap_or(main_id)
        }
    };
    Ok(node_or_null(&ctx, Some(document_id), context))
}

// === Text content ===

pub(crate) fn text_content(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let text = doc
        .get_node(node_id)
        .map(|node| node.text_content())
        .unwrap_or_default();
    Ok(js_str(&text))
}

pub(crate) fn set_text_content(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    // `innerText` and `script.text` share this, for which `undefined` hardly ever is on purpose.
    let text = match args.first() {
        Some(value) if !value.is_undefined() => text_arg(args, context)?,
        _ => String::new(),
    };

    let is_text_like = {
        let doc = ctx.doc.borrow();
        let node = doc.get_node(node_id);
        if node.is_some_and(|node| matches!(node.data, NodeData::Doctype(_))) {
            return Ok(JsValue::undefined());
        }
        doc.character_data(node_id).is_some()
    };

    let mut doc = ctx.doc.borrow_mut();
    let mut mutr = doc.mutate();
    if is_text_like {
        mutr.set_node_text(node_id, &text);
    } else {
        // Detach (rather than drop) any existing children so that JS wrappers
        // referencing them remain valid.
        mutr.replace_all_children(node_id, |mutr| {
            if !text.is_empty() {
                let text_id = mutr.create_text_node(&text);
                mutr.append_children(node_id, &[text_id]);
            }
        });
    }
    drop(mutr);
    drop(doc);
    // A script that had no content so far runs now.
    run_inserted_scripts(&ctx, &[node_id], context);
    Ok(JsValue::undefined())
}

fn node_value(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    Ok(doc.character_data(node_id).map_or(JsValue::null(), js_str))
}

fn set_node_value(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let text = text_arg(args, context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.mutate().set_node_text(node_id, &text);
    Ok(JsValue::undefined())
}

// === Tree mutation ===

pub(super) fn arg_node_id(args: &[JsValue], index: usize) -> JsResult<NodeId> {
    args.get(index).and_then(node_id_of_value).ok_or_else(|| {
        JsNativeError::typ()
            .with_message("argument is not a DOM node")
            .into()
    })
}

/// Run the `<script>` elements in the subtrees at `roots` that inserting them connected to the document and that
/// have not run before, in tree order: a script inserted by JS runs when it is first connected (the HTML
/// spec's "prepare the script element"), or once it has been loaded if it is external or a module. Scripts inside `<template>` contents are never connected, so never run.
/// `innerHTML` marks its scripts started (`mark_scripts_started`), so they never run, even when moved later.
pub(crate) fn run_inserted_scripts(
    ctx: &crate::state::DomCtx,
    roots: &[NodeId],
    context: &mut Context,
) {
    use crate::runtime::scripts::{Order, ScriptElement};
    use boa_engine::Source;
    // The scripts in the inserted subtrees, in tree order. Each is prepared in turn (below): an earlier one can
    // remove or change a later one before its turn, as in a browser.
    let candidates: Vec<NodeId> = {
        let doc = ctx.doc.borrow();
        let mut found = Vec::new();
        for &root in roots {
            let mut stack = vec![root];
            // A visited set: a node appended into its own descendant leaves a cycle in the tree.
            let mut seen = std::collections::HashSet::new();
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                let Some(node) = doc.get_node(id) else {
                    continue;
                };
                if node
                    .element_data()
                    .is_some_and(|element| element.name.local == blitz_dom::local_name!("script"))
                {
                    found.push(id);
                    continue;
                }
                stack.extend(node.children.iter().rev().copied());
                stack.extend(node.shadow_root().map(|root| root.id));
            }
        }
        found
    };
    for id in candidates {
        // "Prepare the script element": only a connected classic script that hasn't started runs, with the
        // attributes and text it has now.
        let script = {
            let doc = ctx.doc.borrow();
            let node = doc.get_node(id);
            let connected = node.is_some_and(|node| node.flags.is_in_document());
            ScriptElement::new(&doc, id).filter(|_| connected)
        };
        let Some(mut script) = script else { continue };
        script.is_by_script = !ctx.state.borrow().written_scripts.contains(&id);
        // Without any content, it still waits for some.
        if script.src.is_none() && script.text.is_empty() {
            continue;
        }
        let order = {
            let mut state = ctx.state.borrow_mut();
            if !state.started_scripts.insert(id) {
                continue;
            }
            if script.is_async || !state.ordered_scripts.remove(&id) {
                Order::Async
            } else {
                Order::Inserted
            }
        };
        if script.src.is_some() || script.is_module {
            ctx.queue_script(script, order);
            continue;
        }
        if !script.allows_inline(ctx) {
            continue;
        }
        let previous = ctx.set_current_script(id);
        let result = context.eval(Source::from_bytes(&script.text));
        ctx.state.borrow_mut().current_script = previous;
        if let Err(error) = result {
            crate::runtime::report_js_error(ctx, context, "<inserted script>", &error);
        }
    }
}

/// `__blitz_mark_written(script)`: this comes from `document.write()`.
pub(crate) fn mark_script_written(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = arg_node_id(args, 0)?;
    ctx.state.borrow_mut().written_scripts.insert(node_id);
    Ok(JsValue::undefined())
}

/// Marks every `<script>` under `root` as started, so it never runs: HTML's fragment parsing algorithm (`innerHTML`,
/// `outerHTML`) marks the scripts it creates "already started".
pub(crate) fn mark_scripts_started(ctx: &crate::state::DomCtx, root: NodeId) {
    let doc = ctx.doc.borrow();
    let mut state = ctx.state.borrow_mut();
    let mut stack = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        if node
            .element_data()
            .is_some_and(|element| element.name.local == blitz_dom::local_name!("script"))
        {
            state.started_scripts.insert(id);
        }
        stack.extend(
            node.element_data()
                .and_then(|element| element.template_contents),
        );
        stack.extend(node.children.iter().copied());
    }
}

/// Nodes can't be inserted into themselves or their descendants, nor into text.
/// Whether `node_id` contains `other_id` or is the same node. This doesn't look for ancestors if there
/// is nothing in the node, so that scripts can nest elements deeply in a short time.
fn could_contain(doc: &blitz_dom::BaseDocument, node_id: NodeId, other_id: NodeId) -> bool {
    let is_empty = doc.get_node(node_id).is_some_and(|node| {
        let element = node.element_data();
        let has_contents = element.is_some_and(|element| element.template_contents.is_some());
        node.children.is_empty() && node.shadow_root().is_none() && !has_contents
    });
    node_id == other_id || (!is_empty && doc.is_inclusive_ancestor(node_id, other_id))
}

pub(super) fn check_insertion(
    ctx: &crate::state::DomCtx,
    parent_id: NodeId,
    node_id: NodeId,
    context: &mut Context,
) -> JsResult<()> {
    let is_valid = {
        let doc = ctx.doc.borrow();
        let is_document = |id| {
            let node = doc.get_node(id);
            node.is_some_and(|node| matches!(node.data, NodeData::Document(_)))
        };
        doc.get_node(parent_id)
            .is_some_and(|node| !matches!(node.data.kind(), NodeKind::Comment | NodeKind::Text))
            && !is_document(node_id)
            && !super::shadow::is_shadow_root(&doc, node_id)
            && !could_contain(&doc, node_id, parent_id)
    };
    if is_valid {
        return Ok(());
    }
    let message = "the node can't be inserted here";
    Err(super::dom_exception(
        context,
        "HierarchyRequestError",
        message,
    ))
}

/// Where nodes are about to be inserted into their parent
#[derive(Clone, Copy)]
pub(super) enum Place {
    /// Before a child, or at the end
    Before(Option<NodeId>),
    After(NodeId),
    /// Instead of a child
    Replacing(NodeId),
    /// Instead of all children
    ReplacingAll,
}

/// Documents can have a doctype followed by an element, but no text and not more than one of each.
/// Nothing else can have a doctype.
/// <https://dom.spec.whatwg.org/#concept-node-ensure-pre-insertion-validity>
pub(super) fn check_structure(
    ctx: &crate::state::DomCtx,
    parent_id: NodeId,
    node_ids: &[NodeId],
    place: Place,
    context: &mut Context,
) -> JsResult<()> {
    let is_valid = {
        let doc = ctx.doc.borrow();
        let kind_of = |id: &NodeId| match doc.get_node(*id).map(|node| &node.data) {
            Some(NodeData::Element(_)) => 'e',
            Some(NodeData::Text(_)) => 't',
            Some(NodeData::Doctype(_)) => 'd',
            _ => '-',
        };
        let parent = doc.get_node(parent_id);
        let parent = parent.filter(|parent| matches!(parent.data, NodeData::Document(_)));
        let new = |kind| node_ids.iter().filter(|id| kind_of(id) == kind).count();
        if let Some(parent) = parent {
            let children = &parent.children;
            let index_of = |id| children.iter().position(|child| *child == id);
            // Those that stay before and after the new nodes
            let (before, after) = match place {
                Place::Before(None) => (children.len(), children.len()),
                Place::Before(Some(id)) => {
                    let index = index_of(id).unwrap_or(children.len());
                    (index, index)
                }
                Place::After(id) => {
                    let index = index_of(id).map_or(children.len(), |index| index + 1);
                    (index, index)
                }
                Place::Replacing(id) => {
                    let index = index_of(id).unwrap_or(children.len());
                    (index, (index + 1).min(children.len()))
                }
                Place::ReplacingAll => (0, children.len()),
            };
            let has = |children: &[NodeId], kind| children.iter().any(|id| kind_of(id) == kind);
            let (before, after) = (&children[..before], &children[after..]);
            let (elements, doctypes) = (new('e'), new('d'));
            new('t') == 0
                && match elements {
                    0 => true,
                    1 => !has(before, 'e') && !has(after, 'e') && !has(after, 'd'),
                    _ => false,
                }
                && match doctypes {
                    0 => true,
                    1 => !has(before, 'd') && !has(after, 'd') && !has(before, 'e'),
                    _ => false,
                }
        } else {
            new('d') == 0
        }
    };
    if is_valid {
        return Ok(());
    }
    let message = "a document can't have this node here";
    Err(super::dom_exception(
        context,
        "HierarchyRequestError",
        message,
    ))
}

fn check_is_child(
    ctx: &crate::state::DomCtx,
    parent_id: NodeId,
    node_id: NodeId,
    context: &mut Context,
) -> JsResult<()> {
    let actual_parent = ctx.doc.borrow().get_node(node_id).and_then(|n| n.parent);
    if actual_parent == Some(parent_id) {
        return Ok(());
    }
    let message = "the node is not a child of this node";
    Err(super::dom_exception(context, "NotFoundError", message))
}

fn append_child(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let child_id = arg_node_id(args, 0)?;
    check_insertion(&ctx, parent_id, child_id, context)?;
    // Inserting a DocumentFragment moves its children
    let node_ids = insertable_node_ids(&ctx, child_id);
    check_structure(&ctx, parent_id, &node_ids, Place::Before(None), context)?;

    let mut doc = ctx.doc.borrow_mut();
    let mut mutr = doc.mutate();
    // Detach from any current parent first. This also makes "move to end of
    // same parent" operations behave correctly.
    detach_all(&mut mutr, &node_ids);
    mutr.append_children(parent_id, &node_ids);
    drop(mutr);
    drop(doc);
    run_inserted_scripts(&ctx, &node_ids, context);

    Ok(args[0].clone())
}

fn insert_before(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let new_id = arg_node_id(args, 0)?;

    // A null/undefined reference node means "append"
    let ref_arg = args.get(1).cloned().unwrap_or_default();
    let ref_id = if ref_arg.is_null_or_undefined() {
        None
    } else {
        Some(arg_node_id(args, 1)?)
    };

    check_insertion(&ctx, parent_id, new_id, context)?;
    if let Some(ref_id) = ref_id {
        check_is_child(&ctx, parent_id, ref_id, context)?;
    }
    // Inserting a DocumentFragment moves its children
    let node_ids = insertable_node_ids(&ctx, new_id);
    check_structure(&ctx, parent_id, &node_ids, Place::Before(ref_id), context)?;
    // Inserting a node before itself is a no-op
    if ref_id == Some(new_id) {
        return Ok(args[0].clone());
    }

    {
        let mut doc = ctx.doc.borrow_mut();
        let mut mutr = doc.mutate();
        detach_all(&mut mutr, &node_ids);
        match ref_id {
            Some(ref_id) if mutr.node_has_parent(ref_id) => {
                mutr.insert_nodes_before(ref_id, &node_ids);
            }
            _ => mutr.append_children(parent_id, &node_ids),
        }
    }
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(args[0].clone())
}

fn remove_child(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let child_id = arg_node_id(args, 0)?;
    check_is_child(&ctx, parent_id, child_id, context)?;

    let mut doc = ctx.doc.borrow_mut();
    // Note: the node is detached rather than dropped so that JS wrappers
    // referencing it (or its descendants) remain valid.
    doc.mutate().remove_node(child_id);
    Ok(args[0].clone())
}

fn replace_child(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let new_id = arg_node_id(args, 0)?;
    let old_id = arg_node_id(args, 1)?;

    check_insertion(&ctx, parent_id, new_id, context)?;
    check_is_child(&ctx, parent_id, old_id, context)?;
    let new_ids = insertable_node_ids(&ctx, new_id);
    check_structure(&ctx, parent_id, &new_ids, Place::Replacing(old_id), context)?;

    if new_id == old_id {
        let next_id = sibling(&ctx, old_id, 1);
        let mut doc = ctx.doc.borrow_mut();
        let mut mutr = doc.mutate();
        mutr.remove_node(old_id);
        match next_id {
            Some(next_id) => mutr.insert_nodes_before(next_id, &[old_id]),
            None => mutr.append_children(parent_id, &[old_id]),
        }
    } else {
        let node_ids = new_ids;
        {
            let mut doc = ctx.doc.borrow_mut();
            let mut mutr = doc.mutate();
            detach_all(&mut mutr, &node_ids);
            mutr.replace_node_with(old_id, &node_ids);
        }
        run_inserted_scripts(&ctx, &node_ids, context);
    }
    Ok(args[1].clone())
}

fn remove(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut doc = ctx.doc.borrow_mut();
    let mut mutr = doc.mutate();
    if mutr.node_has_parent(node_id) {
        mutr.remove_node(node_id);
    }
    Ok(JsValue::undefined())
}

// === DocumentFragment support ===

/// Is the node a DocumentFragment (e.g. a `<template>`'s contents, or created
/// with `document.createDocumentFragment()`)? Fragments are represented as
/// detached elements with the special name `#document-fragment`.
pub(crate) fn is_fragment(doc: &blitz_dom::BaseDocument, node_id: NodeId) -> bool {
    doc.get_node(node_id)
        .and_then(|node| node.element_data())
        .is_some_and(|element| &*element.name.local == "#document-fragment")
}

/// Resolve a node argument for insertion, per the DOM spec's "insert a node"
/// steps: DocumentFragments are expanded into (and their children detached
/// from) their children; other nodes insert as themselves.
pub(super) fn insertable_node_ids(ctx: &crate::state::DomCtx, node_id: NodeId) -> Vec<NodeId> {
    let mut doc = ctx.doc.borrow_mut();
    if !is_fragment(&doc, node_id) {
        return vec![node_id];
    }
    let child_ids: Vec<NodeId> = doc
        .get_node(node_id)
        .map(|node| node.children.to_vec())
        .unwrap_or_default();
    let mut mutr = doc.mutate();
    for child_id in &child_ids {
        mutr.remove_node(*child_id);
    }
    child_ids
}

// === ParentNode / ChildNode mixin mutation helpers ===
//
// These accept any number of arguments, each either a node or a string
// (strings are converted to text nodes).

/// Convert the arguments of a ParentNode/ChildNode mutation method into node
/// ids that can be inserted into `parent_id`, creating (detached) text nodes for string arguments and expanding
/// DocumentFragments into their children
fn arg_node_ids(
    ctx: &crate::state::DomCtx,
    parent_id: Option<NodeId>,
    place: Place,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<Vec<NodeId>> {
    let mut node_ids = Vec::with_capacity(args.len());
    for arg in args {
        match node_id_of_value(arg) {
            Some(node_id) => {
                if let Some(parent_id) = parent_id {
                    check_insertion(ctx, parent_id, node_id, context)?;
                }
                node_ids.extend(insertable_node_ids(ctx, node_id))
            }
            None => {
                let text = to_rust_string(arg, context)?;
                node_ids.push(ctx.doc.borrow_mut().mutate().create_text_node(&text));
            }
        };
    }
    if let Some(parent_id) = parent_id {
        check_structure(ctx, parent_id, &node_ids, place, context)?;
    }
    Ok(node_ids)
}

/// Detach (rather than drop) any already-parented nodes so that JS wrappers
/// referencing them remain valid
fn detach_all(mutr: &mut blitz_dom::DocumentMutator<'_>, node_ids: &[NodeId]) {
    for node_id in node_ids {
        if mutr.node_has_parent(*node_id) {
            mutr.remove_node(*node_id);
        }
    }
}

pub(crate) fn append(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let node_ids = arg_node_ids(&ctx, Some(parent_id), Place::Before(None), args, context)?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .append_children(parent_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

pub(crate) fn prepend(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let first = ctx
        .doc
        .borrow()
        .get_node(parent_id)
        .and_then(|node| node.children.first().copied());
    let place = Place::Before(first);
    let node_ids = arg_node_ids(&ctx, Some(parent_id), place, args, context)?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .prepend_nodes(parent_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

pub(crate) fn replace_children(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent_id = this_node_id(this)?;
    let node_ids = arg_node_ids(&ctx, Some(parent_id), Place::ReplacingAll, args, context)?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .replace_children(parent_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

fn before(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let anchor_id = this_node_id(this)?;
    let parent_id = ctx.doc.borrow().get_node(anchor_id).and_then(|n| n.parent);
    let node_ids = arg_node_ids(
        &ctx,
        parent_id,
        Place::Before(Some(anchor_id)),
        args,
        context,
    )?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .before_node(anchor_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

fn after(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let anchor_id = this_node_id(this)?;
    let parent_id = ctx.doc.borrow().get_node(anchor_id).and_then(|n| n.parent);
    let node_ids = arg_node_ids(&ctx, parent_id, Place::After(anchor_id), args, context)?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .after_node(anchor_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

fn replace_with(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let anchor_id = this_node_id(this)?;
    let parent_id = ctx.doc.borrow().get_node(anchor_id).and_then(|n| n.parent);
    let node_ids = arg_node_ids(&ctx, parent_id, Place::Replacing(anchor_id), args, context)?;
    ctx.doc
        .borrow_mut()
        .mutate()
        .replace_with_nodes(anchor_id, &node_ids);
    run_inserted_scripts(&ctx, &node_ids, context);
    Ok(JsValue::undefined())
}

fn has_child_nodes(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let has_children = ctx
        .doc
        .borrow()
        .get_node(node_id)
        .is_some_and(|node| !node.children.is_empty());
    Ok(JsValue::from(has_children))
}

fn contains(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let Some(mut current) = args.first().and_then(node_id_of_value) else {
        return Ok(JsValue::from(false));
    };

    let doc = ctx.doc.borrow();
    loop {
        if current == node_id {
            return Ok(JsValue::from(true));
        }
        match doc.get_node(current).and_then(|node| node.parent) {
            Some(parent_id) => current = parent_id,
            None => return Ok(JsValue::from(false)),
        }
    }
}

fn clone_node(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let deep = args.first().map(JsValue::to_boolean).unwrap_or(false);
    let is_shadow_root = super::shadow::is_shadow_root(&ctx.doc.borrow(), node_id);
    if is_shadow_root {
        let message = "a shadow root can't be cloned";
        return Err(super::dom_exception(context, "NotSupportedError", message));
    }

    enum CloneSrc {
        Element(blitz_dom::QualName, Vec<blitz_dom::Attribute>),
        Text(String),
        Comment(String),
        ProcessingInstruction(ProcessingInstructionData),
        Doctype(DoctypeData),
    }

    let new_node_id = {
        let mut doc = ctx.doc.borrow_mut();
        if deep {
            doc.mutate().deep_clone_node(node_id)
        } else {
            let src = match doc.get_node(node_id).map(|node| &node.data) {
                Some(NodeData::Element(data)) => {
                    CloneSrc::Element(data.name.clone(), data.attrs().to_vec())
                }
                Some(NodeData::Text(data)) => CloneSrc::Text(data.content.clone()),
                Some(NodeData::Comment { contents }) => CloneSrc::Comment(contents.clone()),
                Some(NodeData::ProcessingInstruction(data)) => {
                    CloneSrc::ProcessingInstruction((**data).clone())
                }
                Some(NodeData::Doctype(data)) => CloneSrc::Doctype((**data).clone()),
                _ => CloneSrc::Comment(String::new()),
            };
            let mut mutr = doc.mutate();
            let copy_id = match src {
                CloneSrc::Element(name, attrs) => mutr.create_element(name, attrs),
                CloneSrc::Text(content) => mutr.create_text_node(&content),
                CloneSrc::Comment(content) => mutr.create_comment_node(&content),
                CloneSrc::ProcessingInstruction(data) => {
                    mutr.create_processing_instruction(&data.target, &data.contents)
                }
                CloneSrc::Doctype(data) => mutr.create_doctype(data),
            };
            drop(mutr);
            doc.copy_custom_element_is(node_id, copy_id);
            doc.copy_control_state(node_id, copy_id);
            copy_id
        }
    };

    // A clone of a script that has started is started too (HTML's "cloning steps" copy the flag), so a copy of
    // a script that already ran never runs again.
    {
        let doc = ctx.doc.borrow();
        let mut state = ctx.state.borrow_mut();
        let mut pairs = vec![(node_id, new_node_id)];
        while let Some((source, copy)) = pairs.pop() {
            if state.started_scripts.contains(&source) {
                state.started_scripts.insert(copy);
            }
            if !deep {
                continue;
            }
            let (Some(source), Some(copy)) = (doc.get_node(source), doc.get_node(copy)) else {
                continue;
            };
            let contents = |node: &blitz_dom::Node| node.element_data()?.template_contents;
            pairs.extend(contents(source).zip(contents(copy)));
            let children = source.children.iter().copied();
            pairs.extend(children.zip(copy.children.iter().copied()));
        }
    }

    if !is_inert(&ctx, node_id) {
        ctx.doc.borrow_mut().upgrade_custom_elements(new_node_id);
    }
    Ok(node_wrapper(&ctx, new_node_id, context).into())
}

// === Event listeners ===

fn add_event_listener(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    if let Some((event_type, mut listener)) = Listener::from_args(args, context)? {
        if let Some(event) = event_handlers::handled_event(&event_type) {
            event_handlers::find_attribute(&ctx, EventTarget::Node(node_id), event);
        }
        let is_passive = || {
            crate::runtime::is_passive_by_default(&event_type) && {
                let doc = ctx.doc.borrow();
                node_id == doc.root_node().id
                    || doc
                        .try_root_element()
                        .is_some_and(|root| root.id == node_id)
                    || doc.find_body_node().is_some_and(|body| body.id == node_id)
            }
        };
        listener.passive.get_or_insert_with(is_passive);
        let mut state = ctx.state.borrow_mut();
        let listeners = state.node_listeners.entry(node_id).or_default();
        listener.add_to(listeners.entry(event_type).or_default());
    }
    Ok(JsValue::undefined())
}

fn remove_event_listener(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    if let Some((event_type, listener)) = Listener::from_args(args, context)? {
        let mut state = ctx.state.borrow_mut();
        if let Some(listeners) = state
            .node_listeners
            .get_mut(&node_id)
            .and_then(|map| map.get_mut(&event_type))
        {
            listeners.retain(|other| !other.is_same(&listener));
        }
    }
    Ok(JsValue::undefined())
}
