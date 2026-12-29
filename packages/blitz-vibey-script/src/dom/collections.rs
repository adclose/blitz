//! `NodeList` and `HTMLCollection`, for lists that follow the document.
//!
//! See `bootstrap/collections.js` for their interfaces.

use std::cell::RefCell;

use blitz_dom::{BaseDocument, NodeId, local_name};
use boa_engine::object::builtins::JsArray;
use boa_engine::object::{
    FunctionObjectBuilder, HostProperties, HostProperty, InternalObjectMethods, JsData, JsObject,
};
use boa_engine::property::{PropertyDescriptor, PropertyKey};
use boa_engine::{
    Context, Finalize, JsArgs, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Trace,
    js_string,
};

use super::{NativeFnPtr, NodeRef, current_ctx, dom_ctx, node_id_of_value, node_wrapper};
use crate::state::DomCtx;

pub(crate) const FUNCTIONS: &[NativeFnPtr] =
    &[set_prototypes, create, length, refresh, owner, to_array];

/// What the nodes in a list are, in relation to its root
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Query {
    ChildNodes,
    Children,
    TagName(String),
    ClassNames(Vec<String>),
    /// A function answers with an array of nodes.
    Script,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    /// It is a list without names.
    None,
    /// The `id` and `name` attributes are names.
    Attributes,
    /// The `namedItem()` method knows the names.
    Method,
}

/// The nodes that were in a list when the document had a version
#[derive(Default)]
struct Cache {
    /// The document and its version
    version: Option<(usize, u64)>,
    nodes: Vec<NodeId>,
}

#[derive(Trace, Finalize)]
pub(crate) struct List {
    root: JsObject,
    script: Option<JsObject>,
    /// Called to assign to an index
    setter: Option<JsObject>,
    #[unsafe_ignore_trace]
    query: Query,
    #[unsafe_ignore_trace]
    names: Names,
    #[unsafe_ignore_trace]
    cache: RefCell<Cache>,
}

impl JsData for List {
    fn internal_methods(&self) -> &'static InternalObjectMethods {
        static METHODS: InternalObjectMethods =
            InternalObjectMethods::with_host_properties::<List>();
        &METHODS
    }
}

/// The document that a list is about. Scripts in other frames can have it, too.
fn list_ctx(root: &JsObject, context: &mut Context) -> JsResult<(DomCtx, NodeId)> {
    let (node_id, doc_id) = {
        let node = root
            .downcast_ref::<NodeRef>()
            .ok_or_else(|| JsNativeError::typ().with_message("the root isn't a node"))?;
        (node.node_id.get(), node.doc_id.get())
    };
    let ctx = current_ctx(context).filter(|ctx| ctx.frame.doc_id == doc_id);
    let ctx = match ctx {
        Some(ctx) => ctx,
        None => {
            let frame = dom_ctx(context)?.page()?.by_doc(doc_id);
            let gone = || JsNativeError::typ().with_message("the document of the list is gone");
            frame.and_then(|frame| frame.realm()).ok_or_else(gone)?.1
        }
    };
    Ok((ctx, node_id))
}

fn find_nodes(query: &Query, doc: &BaseDocument, root: NodeId) -> Vec<NodeId> {
    let Some(node) = doc.get_node(root) else {
        return Vec::new();
    };
    match query {
        Query::ChildNodes => node.children.to_vec(),
        Query::Children => node
            .children
            .iter()
            .copied()
            .filter(|&id| doc.get_node(id).is_some_and(|child| child.is_element()))
            .collect(),
        Query::TagName(name) => {
            let is_any = name == "*";
            let lower = name.to_ascii_lowercase();
            // The name includes the prefix.
            let matches = |element: &markup5ever::QualName, name: &str| match &element.prefix {
                Some(prefix) if !prefix.is_empty() => name
                    .strip_prefix(&**prefix)
                    .and_then(|rest| rest.strip_prefix(':'))
                    .is_some_and(|local| local == &*element.local),
                _ => *element.local == *name,
            };
            super::collect_matching_descendants(doc, root, |element| {
                let is_html = element.name.ns == markup5ever::ns!(html);
                is_any || matches(&element.name, if is_html { &lower } else { name })
            })
        }
        Query::ClassNames(names) if names.is_empty() => Vec::new(),
        Query::ClassNames(names) => {
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            super::collect_matching_descendants(doc, root, |element| {
                super::matches_class_names(element, &names, doc.is_quirky)
            })
        }
        Query::Script => Vec::new(),
    }
}

/// Call `read` with the nodes that are in a list now.
fn with_nodes<T>(
    list: &JsObject,
    context: &mut Context,
    read: impl FnOnce(&DomCtx, &[NodeId]) -> T,
) -> JsResult<T> {
    let not_a_list = || JsNativeError::typ().with_message("`this` is not a list of nodes");
    let (root, script) = {
        let list = list.downcast_ref::<List>().ok_or_else(not_a_list)?;
        (list.root.clone(), list.script.clone())
    };
    let (ctx, root_id) = list_ctx(&root, context)?;
    let version = (ctx.frame.doc_id, ctx.doc.borrow().tree_version());
    {
        let list = list.downcast_ref::<List>().ok_or_else(not_a_list)?;
        let cache = list.cache.borrow();
        if cache.version == Some(version) {
            return Ok(read(&ctx, &cache.nodes));
        }
    }

    let nodes = match script {
        Some(script) => {
            let found = script.call(&root.into(), &[], context)?;
            let found = found.as_object().ok_or_else(not_a_list)?;
            let length = found
                .get(js_string!("length"), context)?
                .to_length(context)?;
            let mut nodes = Vec::new();
            for index in 0..length {
                nodes.extend(node_id_of_value(&found.get(index, context)?));
            }
            nodes
        }
        None => {
            let list = list.downcast_ref::<List>().ok_or_else(not_a_list)?;
            find_nodes(&list.query, &ctx.doc.borrow(), root_id)
        }
    };
    let list = list.downcast_ref::<List>().ok_or_else(not_a_list)?;
    let mut cache = list.cache.borrow_mut();
    *cache = Cache {
        version: Some(version),
        nodes,
    };
    Ok(read(&ctx, &cache.nodes))
}

/// The names of an element in collections
fn element_names(doc: &BaseDocument, node_id: NodeId) -> impl Iterator<Item = String> {
    let element = doc.get_node(node_id).and_then(|node| node.element_data());
    let id = element.and_then(|element| element.attr(local_name!("id")));
    let name = element
        .filter(|element| element.name.ns == markup5ever::ns!(html))
        .and_then(|element| element.attr(local_name!("name")));
    let names = [id, name].map(|name| name.filter(|name| !name.is_empty()).map(str::to_string));
    names.into_iter().flatten()
}

impl HostProperties for List {
    fn get(
        object: &JsObject,
        key: &PropertyKey,
        context: &mut Context,
    ) -> JsResult<Option<HostProperty>> {
        let (value, enumerable) = match key {
            PropertyKey::Index(index) => {
                let index = index.get() as usize;
                let found = with_nodes(object, context, |ctx, nodes| {
                    let node = *nodes.get(index)?;
                    Some((ctx.clone(), node))
                })?;
                let Some((ctx, node)) = found else {
                    return Ok(None);
                };
                (node_wrapper(&ctx, node, context).into(), true)
            }
            PropertyKey::String(name) => {
                let names = object
                    .downcast_ref::<Self>()
                    .map_or(Names::None, |list| list.names);
                let value = match names {
                    Names::None => return Ok(None),
                    Names::Attributes => {
                        let name = name.to_std_string_lossy();
                        let found = with_nodes(object, context, |ctx, nodes| {
                            let doc = ctx.doc.borrow();
                            let is_named =
                                |&id: &NodeId| element_names(&doc, id).any(|it| it == name);
                            Some((ctx.clone(), nodes.iter().copied().find(is_named)?))
                        })?;
                        let Some((ctx, node)) = found else {
                            return Ok(None);
                        };
                        node_wrapper(&ctx, node, context).into()
                    }
                    Names::Method => {
                        let method = object.get(js_string!("namedItem"), context)?;
                        let Some(method) = method.as_callable() else {
                            return Ok(None);
                        };
                        let this = object.clone().into();
                        let value = method.call(&this, &[name.clone().into()], context)?;
                        if value.is_null_or_undefined() {
                            return Ok(None);
                        }
                        value
                    }
                };
                (value, false)
            }
            PropertyKey::Symbol(_) => return Ok(None),
        };
        Ok(Some(HostProperty {
            value,
            writable: false,
            enumerable,
        }))
    }

    fn set(
        object: &JsObject,
        key: &PropertyKey,
        value: &JsValue,
        context: &mut Context,
    ) -> JsResult<Option<bool>> {
        let PropertyKey::Index(index) = key else {
            return Ok(None);
        };
        let (setter, root) = match object.downcast_ref::<Self>() {
            Some(list) => (list.setter.clone(), list.root.clone()),
            None => return Ok(None),
        };
        let Some(setter) = setter else {
            return Ok(Some(false));
        };
        setter.call(&root.into(), &[index.get().into(), value.clone()], context)?;
        Ok(Some(true))
    }

    fn keys(object: &JsObject, context: &mut Context) -> JsResult<Vec<PropertyKey>> {
        let has_names = object
            .downcast_ref::<Self>()
            .is_some_and(|list| list.names != Names::None);
        with_nodes(object, context, |ctx, nodes| {
            let mut keys: Vec<PropertyKey> =
                (0..nodes.len() as u32).map(PropertyKey::from).collect();
            if has_names {
                let doc = ctx.doc.borrow();
                for name in nodes.iter().flat_map(|&id| element_names(&doc, id)) {
                    let key = PropertyKey::from(JsString::from(name.as_str()));
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            keys
        })
    }
}

fn new_list(proto: Option<JsObject>, root: JsObject, query: Query, names: Names) -> JsObject {
    let list = List {
        root,
        script: None,
        setter: None,
        query,
        names,
        cache: RefCell::default(),
    };
    JsObject::from_proto_and_data(proto, list)
}

/// The list for a query about the node `this`: the same one as the last time, if that isn't long
/// ago
pub(crate) fn live_list(this: &JsValue, query: Query, context: &mut Context) -> JsResult<JsValue> {
    const MAX_LISTS: usize = 256;
    let ctx = dom_ctx(context)?;
    let not_a_node = || JsNativeError::typ().with_message("`this` is not a DOM node");
    let root = this.as_object().ok_or_else(not_a_node)?;
    let node_id = node_id_of_value(this).ok_or_else(not_a_node)?;
    let mut state = ctx.state.borrow_mut();
    let key = (node_id, query);
    if let Some(list) = state.live_lists.get(&key) {
        return Ok(list.clone().into());
    }
    let query = key.1.clone();
    let (proto, names) = if query == Query::ChildNodes {
        (state.node_list_proto.clone(), Names::None)
    } else {
        (state.collection_proto.clone(), Names::Attributes)
    };
    let list = new_list(proto, root, query, names);
    if state.live_lists.len() >= MAX_LISTS {
        state.live_lists.clear();
    }
    state.live_lists.insert(key, list.clone());
    Ok(list.into())
}

/// Set `NodeList.prototype` and `HTMLCollection.prototype`.
fn set_prototypes(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    for proto in args.iter().filter_map(JsValue::as_object) {
        // Loops call this a lot, and it can't change anything that the page has to hear of.
        let function = NativeFunction::from_fn_ptr(length);
        let getter = FunctionObjectBuilder::new(context.realm(), function)
            .name(js_string!("get length"))
            .build();
        let length = PropertyDescriptor::builder()
            .get(getter)
            .enumerable(true)
            .configurable(true);
        proto.define_property_or_throw(js_string!("length"), length, context)?;
    }
    let mut state = ctx.state.borrow_mut();
    state.node_list_proto = args.get_or_undefined(0).as_object();
    state.collection_proto = args.get_or_undefined(1).as_object();
    Ok(JsValue::undefined())
}

/// Make a list: `(prototype, root, query, namedByMethod, setter)`.
fn create(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let proto = args.get_or_undefined(0).as_object();
    let root = args
        .get_or_undefined(1)
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("a list needs a root"))?;
    let names = match args.get_or_undefined(3) {
        names if names.is_undefined() => Names::None,
        names if names.to_boolean() => Names::Method,
        _ => Names::Attributes,
    };
    let list = List {
        root,
        script: args.get_or_undefined(2).as_object(),
        setter: args.get_or_undefined(4).as_object(),
        query: Query::Script,
        names,
        cache: RefCell::default(),
    };
    Ok(JsObject::from_proto_and_data(proto, list).into())
}

fn this_list(value: &JsValue) -> JsResult<JsObject> {
    let list = value.as_object().filter(|list| list.is::<List>());
    list.ok_or_else(|| {
        JsNativeError::typ()
            .with_message("`this` is not a list of nodes")
            .into()
    })
}

/// The `length` getter
fn length(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let list = this_list(this)?;
    let length = with_nodes(&list, context, |_, nodes| nodes.len())?;
    Ok(JsValue::from(length as u32))
}

/// Make a list look for its nodes again, because something other than the document has changed.
fn refresh(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let list = this_list(args.get_or_undefined(0))?;
    if let Some(list) = list.downcast_ref::<List>() {
        list.cache.borrow_mut().version = None;
    }
    Ok(JsValue::undefined())
}

fn owner(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let list = this_list(args.get_or_undefined(0))?;
    let root = list.downcast_ref::<List>().map(|list| list.root.clone());
    Ok(root.map_or(JsValue::undefined(), JsValue::from))
}

fn to_array(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let list = this_list(args.get_or_undefined(0))?;
    let (ctx, nodes) = with_nodes(&list, context, |ctx, nodes| (ctx.clone(), nodes.to_vec()))?;
    let nodes: Vec<JsValue> = nodes
        .into_iter()
        .map(|id| node_wrapper(&ctx, id, context).into())
        .collect();
    Ok(JsArray::from_iter(nodes, context).into())
}
