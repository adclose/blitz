//! What `bootstrap/frames.js` and `messaging.js` are built on: access to other documents of the
//! page, moving nodes between them, and messages.
//!
//! Windows are identified by numbers. All checks of origins are here and in [`access`].

use std::rc::Rc;

use blitz_dom::node::NodeData;
use blitz_dom::{BaseDocument, NodeId};
use blitz_traits::navigation::{NavigationOptions, NavigationTarget};
use blitz_traits::net::RequestSource;
use boa_engine::object::builtins::JsArray;
use boa_engine::value::TryIntoJs;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue, js_string};
use boa_runtime::store::JsValueStore;
use url::Url;

use super::{
    ForeignNodes, NativeFnPtr, NodeRef, dom_ctx, dom_exception, js_str, node_id_of_value,
    node_wrapper, to_rust_string,
};
use crate::frames::{Frame, Page, TOP, WindowId, has_frame_realms};
use crate::runtime::{EventTarget, report_js_error};
use crate::state::DomCtx;

/// The functions that the bootstrap script gets, in this order
pub(crate) const FUNCTIONS: &[NativeFnPtr] = &[
    own_window,
    window_of,
    access,
    parent,
    children,
    own_element,
    navigate,
    set_url,
    resolve_url,
    post_message,
    set_message_callback,
    create_channel,
    post_to_port,
    start_port,
    close_port,
    dispatch_trusted,
    own_origin,
    referrer,
    report_load_again,
    document_of_node,
    open_window,
];

/// A message that has been sent but not received yet
pub(crate) struct Message {
    /// The port that it is for, unless it is for the window
    port: Option<u64>,
    data: JsValueStore,
    /// The origin and the window of the sender
    source: Option<(String, Option<WindowId>)>,
    /// The ports that come with it
    ports: Vec<u64>,
    /// Whether it is about an uncaught error in a worker
    is_error: bool,
}

impl Message {
    /// A message for what has the number `port`, but isn't one end of a channel
    pub fn to_port(port: u64, data: JsValueStore, origin: &str, is_error: bool) -> Self {
        Self {
            port: Some(port),
            data,
            source: Some((origin.to_string(), None)),
            ports: Vec::new(),
            is_error,
        }
    }
}

/// One end of a `MessageChannel`
pub(crate) struct Port {
    other: u64,
    /// The document that has it, or 0 while it is on the way to another one
    pub owner: usize,
    is_started: bool,
    /// What has arrived before it was started
    queue: Vec<Message>,
}

impl DomCtx {
    pub fn node_ref(&self, node_id: NodeId) -> NodeRef {
        NodeRef {
            node_id: node_id.into(),
            doc_id: self.frame.doc_id.into(),
        }
    }

    pub(crate) fn page(&self) -> JsResult<Rc<Page>> {
        self.frame
            .page
            .upgrade()
            .ok_or_else(|| JsNativeError::typ().with_message("the page is gone").into())
    }
}

fn document_of(value: &JsValue) -> Option<usize> {
    let object = value.as_object()?;
    let node = object.downcast_ref::<NodeRef>()?;
    Some(node.doc_id.get())
}

/// Call a native function. If `this` is a node of another document, or the first argument of a
/// function that isn't a method is one, then the function runs there. So `body` can rely on nodes
/// being in the document of the current realm.
pub(crate) fn call_in_document(
    body: NativeFnPtr,
    this: &JsValue,
    args: &[JsValue],
    foreign_nodes: ForeignNodes,
    context: &mut Context,
) -> JsResult<JsValue> {
    if !has_frame_realms() {
        return body(this, args, context);
    }
    let Some(ctx) = super::current_ctx(context) else {
        return body(this, args, context);
    };
    let own = ctx.frame.doc_id;
    let target = document_of(this).or_else(|| args.first().and_then(document_of));
    let target = target.unwrap_or(own);
    if target == own {
        return call_with_own_nodes(body, this, args, foreign_nodes, &ctx, context);
    }

    // This is of the same origin, as others don't get hold of each other's nodes.
    let frame = ctx.page()?.by_doc(target);
    let Some((realm, ctx)) = frame.and_then(|frame| frame.realm()) else {
        let message = "the document of the node is gone";
        return Err(JsNativeError::typ().with_message(message).into());
    };
    let outer = context.enter_realm(realm);
    let result = call_with_own_nodes(body, this, args, foreign_nodes, &ctx, context);
    super::mutation_observer::queue_notification(context);
    super::custom_elements::run_reactions(context);
    report_blank_frames(context);
    context.enter_realm(outer);
    result
}

/// Dispatch the `load` event of `<iframe>` elements that have just been added without anything to
/// load.
pub(crate) fn report_blank_frames(context: &mut Context) {
    for element in crate::frames::take_blank_frames(context) {
        if let Some(ctx) = super::current_ctx(context) {
            crate::runtime::dispatch_load(&ctx, element, context);
        }
    }
}

fn call_with_own_nodes(
    body: NativeFnPtr,
    this: &JsValue,
    args: &[JsValue],
    foreign_nodes: ForeignNodes,
    ctx: &DomCtx,
    context: &mut Context,
) -> JsResult<JsValue> {
    let own = ctx.frame.doc_id;
    let is_foreign = |value: &JsValue| document_of(value).is_some_and(|it| it != own);
    if !args.iter().any(is_foreign) {
        return body(this, args, context);
    }
    let mut args = args.to_vec();
    for arg in &mut args {
        if is_foreign(arg) {
            match foreign_nodes {
                ForeignNodes::Adopt => adopt(arg, ctx)?,
                ForeignNodes::Hide => *arg = JsValue::null(),
            }
        }
    }
    body(this, &args, context)
}

/// Move a node here from the document of another frame, with everything in it. The objects that
/// scripts have for these nodes stay the same.
fn adopt(value: &JsValue, ctx: &DomCtx) -> JsResult<()> {
    let error = || JsNativeError::typ().with_message("the node can't be adopted");
    let doc_id = document_of(value).ok_or_else(error)?;
    let root = node_id_of_value(value).ok_or_else(error)?;
    let source = ctx.page()?.by_doc(doc_id).ok_or_else(error)?;
    let (_, source_ctx) = source.realm().ok_or_else(error)?;

    let copies = {
        let from = source_ctx.doc.borrow();
        let is_movable = from.get_node(root).is_some_and(|node| {
            !matches!(
                node.data,
                NodeData::Document(_) | NodeData::ShadowRoot(_) | NodeData::AnonymousBlock(_)
            )
        });
        if !is_movable {
            return Err(error().into());
        }
        copy_subtree(&from, root, &mut ctx.doc.borrow_mut())
    };
    {
        let mut from = source_ctx.state.borrow_mut();
        let mut to = ctx.state.borrow_mut();
        from.live_lists.clear();
        for &(old, new) in &copies {
            if let Some(wrapper) = from.node_wrappers.remove(&old) {
                if let Some(node) = wrapper.downcast_ref::<NodeRef>() {
                    node.node_id.set(new);
                    node.doc_id.set(ctx.frame.doc_id);
                }
                to.node_wrappers.insert(new, wrapper);
            }
            if let Some(listeners) = from.node_listeners.remove(&old) {
                to.node_listeners.insert(new, listeners);
            }
            if let Some(handlers) = from.handlers.remove(&EventTarget::Node(old)) {
                to.handlers.insert(EventTarget::Node(new), handlers);
            }
            if from.started_scripts.remove(&old) {
                to.started_scripts.insert(new);
            }
            if from.ordered_scripts.remove(&old) {
                to.ordered_scripts.insert(new);
            }
        }
    }
    let mut from = source_ctx.doc.borrow_mut();
    from.mutate().remove_and_drop_node(root);
    source_ctx.state.borrow().wake();
    Ok(())
}

/// Returns the ids of the nodes and of their copies.
fn copy_subtree(from: &BaseDocument, root: NodeId, to: &mut BaseDocument) -> Vec<(NodeId, NodeId)> {
    let mut mutator = to.mutate();
    let mut copies = Vec::new();
    let mut stack = vec![(root, None)];
    while let Some((id, parent)) = stack.pop() {
        let Some(node) = from.get_node(id) else {
            continue;
        };
        let copy = match &node.data {
            NodeData::Element(element) => {
                let attributes = element.attrs().to_vec();
                mutator.create_element(element.name.clone(), attributes)
            }
            NodeData::Text(text) => mutator.create_text_node(&text.content),
            NodeData::Comment { contents } => mutator.create_comment_node(contents),
            NodeData::ProcessingInstruction(data) => {
                mutator.create_processing_instruction(&data.target, &data.contents)
            }
            NodeData::Doctype(data) => mutator.create_doctype((**data).clone()),
            _ => continue,
        };
        if let Some(parent) = parent {
            mutator.append_children(parent, &[copy]);
        }
        copies.push((id, copy));
        let children = node.children.iter().rev();
        stack.extend(children.map(|child| (*child, Some(copy))));
    }
    copies
}

fn window_arg(args: &[JsValue], context: &mut Context) -> JsResult<WindowId> {
    args.get_or_undefined(0).to_u32(context)
}

fn window_or_null(id: Option<WindowId>) -> JsValue {
    id.map_or(JsValue::null(), JsValue::from)
}

/// `()`: the window of this document
fn own_window(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(dom_ctx(context)?.frame.window))
}

/// `(iframe)`: its window, or `null`
fn window_of(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = node_id_of_value(args.get_or_undefined(0));
    let page = ctx.page()?;
    Ok(window_or_null(
        id.and_then(|id| page.window_of(ctx.frame.doc_id, id)),
    ))
}

/// `(event)`: dispatch an event at the window which doesn't come from the page
fn dispatch_trusted(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    crate::runtime::dispatch_event_with(&JsValue::undefined(), args, true, context)
}

/// `()`: the origin of this document
fn own_origin(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    Ok(js_str(
        &dom_ctx(context)?.frame.origin.ascii_serialization(),
    ))
}

/// `()`: what this document may know about the URL of the page around it
fn referrer(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = ctx.frame.parent().and_then(|parent| {
        let mut url = parent.base_url.clone()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        if parent.origin == ctx.frame.origin {
            url.set_fragment(None);
            return Some(url.to_string());
        }
        Some(format!("{}/", url.origin().ascii_serialization()))
    });
    Ok(js_str(&url.unwrap_or_default()))
}

/// `(node)`: identifies the document that shows it, or `null` if this isn't a node
fn document_of_node(_: &JsValue, args: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let id = document_of(args.get_or_undefined(0));
    Ok(id.map_or(JsValue::null(), |id| JsValue::from(id as f64)))
}

/// `()`: tell the `<iframe>` that this document has other contents now
fn report_load_again(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    dom_ctx(context)?.frame.report_load_again();
    Ok(JsValue::undefined())
}

/// `(window)`: the global object of a document, `false` if this one has no access to it, or `null`
/// if the window is closed
fn access(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(frame) = ctx.page()?.window(window_arg(args, context)?) else {
        return Ok(JsValue::null());
    };
    if frame.origin != ctx.frame.origin {
        return Ok(JsValue::from(false));
    }
    let (realm, _) = frame.need_realm(context)?;
    let outer = context.enter_realm(realm);
    let global = context.global_object();
    context.enter_realm(outer);
    Ok(global.into())
}

/// `(window)`: the window that it is in, or `null`
fn parent(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let frame = ctx.page()?.window(window_arg(args, context)?);
    let parent = frame.and_then(|frame| frame.parent());
    Ok(window_or_null(parent.map(|parent| parent.window)))
}

/// `(window)`: `[child, name, child, name, ...]` in the order of the document. The names are left
/// out if this document has no access to the other one.
fn children(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let page = ctx.page()?;
    let mut children = Vec::new();
    if let Some(frame) = page.window(window_arg(args, context)?) {
        let doc = frame.doc.borrow();
        if !doc.sub_document_node_ids().is_empty() {
            for id in blitz_dom::traversal::TreeTraverser::new(&doc) {
                let element = doc.get_node(id).and_then(|node| node.element_data());
                let Some(element) = element.filter(|it| it.sub_doc_data().is_some()) else {
                    continue;
                };
                let Some(window) = page.window_of(frame.doc_id, id) else {
                    continue;
                };
                let mut attributes = element.attrs().iter();
                let name = attributes.find(|attribute| &*attribute.name.local == "name");
                let name = name.filter(|_| frame.origin == ctx.frame.origin);
                children.push(JsValue::from(window));
                children.push(js_str(name.map_or("", |name| &name.value)));
            }
        }
    }
    Ok(JsArray::from_iter(children, context).into())
}

/// `()`: the `<iframe>` that this document is in, if it has access to that
fn own_element(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let parent = ctx.frame.parent();
    let parent = parent.filter(|parent| parent.origin == ctx.frame.origin);
    let (Some(parent), Some((_, element))) = (parent, &ctx.frame.parent) else {
        return Ok(JsValue::null());
    };
    let (realm, parent_ctx) = parent.need_realm(context)?;
    let outer = context.enter_realm(realm);
    let element = node_wrapper(&parent_ctx, *element, context);
    context.enter_realm(outer);
    Ok(element.into())
}

/// Whether a script may make a window show something else.
/// <https://html.spec.whatwg.org/#allowed-to-navigate>
fn may_navigate(from: &Rc<Frame>, target: &Rc<Frame>) -> bool {
    if target.is_within(from) {
        return true;
    }
    // Others may only do so if the user has just clicked on something, which isn't tracked.
    let is_allowed = target.origin == from.origin;
    is_allowed && (target.window != TOP || from.allows_top_navigation)
}

/// `(window, url)`: show another page in a window
fn navigate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = to_rust_string(args.get_or_undefined(1), context)?;
    let Some(url) = ctx.resolve_url(&url) else {
        let message = format!("{url:?} is not a valid URL");
        return Err(dom_exception(context, "SyntaxError", &message));
    };
    let Some(target) = ctx.page()?.window(window_arg(args, context)?) else {
        return Ok(JsValue::undefined());
    };
    if !may_navigate(&ctx.frame, &target) {
        let message = "The page can't be changed by this frame";
        return Err(dom_exception(context, "SecurityError", message));
    }
    if url.scheme() == "javascript" && target.doc_id == ctx.frame.doc_id {
        ctx.doc.borrow_mut().keep_script_url(url);
        ctx.state.borrow().wake();
        return Ok(JsValue::undefined());
    }
    let own_scheme = ctx.frame.base_url.as_ref().map(Url::scheme);
    let is_allowed = match url.scheme() {
        "http" | "https" => true,
        // Pages from the network can't open files.
        "file" => !matches!(own_scheme, Some("http" | "https")),
        "about" | "data" => target.window != TOP,
        _ => false,
    };
    if is_allowed {
        let source = RequestSource::Navigation(ctx.frame.origin.clone());
        let options = NavigationOptions::new(url, None, target.doc_id)
            .with_source(source)
            .with_replace(args.get_or_undefined(2).to_boolean());
        let provider = target.doc.borrow().navigation_provider.clone();
        provider.navigate_to(options);
    }
    Ok(JsValue::undefined())
}

/// `(url)`: open a page in a new window. Pages may only do so when the user does something.
fn open_window(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = to_rust_string(args.get_or_undefined(0), context)?;
    let url = ctx.resolve_url(&url);
    let is_allowed = ctx.state.borrow().has_user_activation;
    let url = url.filter(|url| is_allowed && matches!(url.scheme(), "http" | "https"));
    if let Some(url) = url {
        let source = RequestSource::Navigation(ctx.frame.origin.clone());
        let options = NavigationOptions::new(url, None, ctx.frame.doc_id)
            .with_source(source)
            .with_target(NavigationTarget::Blank);
        let provider = ctx.doc.borrow().navigation_provider.clone();
        provider.navigate_to(options);
    }
    Ok(JsValue::undefined())
}

/// `(url?)`: the URL of this document as scripts see it, which changes to `url` if that is given
fn set_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if let Some(url) = args.first() {
        let url = to_rust_string(url, context)?;
        if let Some(url) = ctx.resolve_url(&url) {
            ctx.state.borrow_mut().url = url.to_string();
            if ctx.frame.base_url.is_some() {
                ctx.doc.borrow_mut().set_document_url(url);
            }
        }
    }
    let url = ctx.state.borrow().url.clone();
    Ok(js_str(&url))
}

/// `(url)`: the absolute URL, or `null`
fn resolve_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let url = to_rust_string(args.get_or_undefined(0), context)?;
    let url = ctx.resolve_url(&url);
    Ok(url.map_or(JsValue::null(), |url| js_str(url.as_str())))
}

/// Take the ports in the list `value` away from this document, to send them somewhere else.
fn take_ports(ctx: &DomCtx, value: &JsValue, context: &mut Context) -> JsResult<Vec<u64>> {
    let Some(list) = value.as_object() else {
        return Ok(Vec::new());
    };
    let list = JsArray::from_object(list)?;
    let mut ids = Vec::new();
    for index in 0..list.length(context)? {
        let id = list.get(index, context)?.to_number(context)?;
        ids.push(id as u64);
    }
    let page = ctx.page()?;
    let mut ports = page.ports.borrow_mut();
    for id in &ids {
        if let Some(port) = ports.get_mut(id) {
            port.owner = 0;
            port.is_started = false;
        }
    }
    Ok(ids)
}

/// `(window, data, targetOrigin, ports)`. `targetOrigin` is `null` if anyone may read it.
fn post_message(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let data = JsValueStore::try_from_js(args.get_or_undefined(1), context, Vec::new())?;
    let wanted = args.get_or_undefined(2).clone();
    let wanted = match wanted.is_null() {
        true => None,
        false => Some(to_rust_string(&wanted, context)?),
    };
    let ports = take_ports(&ctx, args.get_or_undefined(3), context)?;
    let Some(target) = ctx.page()?.window(window_arg(args, context)?) else {
        return Ok(JsValue::undefined());
    };
    let is_wanted =
        |wanted: String| target.origin.is_tuple() && target.origin.ascii_serialization() == wanted;
    if !wanted.is_none_or(is_wanted) {
        return Ok(JsValue::undefined());
    }
    // Without scripts there is nobody who could listen.
    let realm = match target.may_listen() {
        true => Some(target.need_realm(context)?),
        false => target.realm(),
    };
    if let Some((_, target)) = realm {
        let origin = ctx.frame.origin.ascii_serialization();
        target.receive(Message {
            port: None,
            data,
            source: Some((origin, Some(ctx.frame.window))),
            ports,
            is_error: false,
        });
    }
    Ok(JsValue::undefined())
}

/// `(callback)`: calls `callback(port, data, origin, source, ports)` for messages
fn set_message_callback(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let callback = args.first().and_then(JsValue::as_object);
    ctx.state.borrow_mut().message_callback = callback;
    Ok(JsValue::undefined())
}

/// `()`: two ports that are connected
fn create_channel(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let page = ctx.page()?;
    let first = page.next_port.get();
    let second = first + 1;
    page.next_port.set(second + 1);
    let mut ports = page.ports.borrow_mut();
    for (id, other) in [(first, second), (second, first)] {
        let port = Port {
            other,
            owner: ctx.frame.doc_id,
            is_started: false,
            queue: Vec::new(),
        };
        ports.insert(id, port);
    }
    let ids = [first, second].map(|id| JsValue::from(id as f64));
    Ok(JsArray::from_iter(ids, context).into())
}

fn port_arg(args: &[JsValue], context: &mut Context) -> JsResult<u64> {
    Ok(args.get_or_undefined(0).to_number(context)? as u64)
}

/// `(port, data, ports)`
fn post_to_port(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = port_arg(args, context)?;
    let data = JsValueStore::try_from_js(args.get_or_undefined(1), context, Vec::new())?;
    let sent = take_ports(&ctx, args.get_or_undefined(2), context)?;
    let page = ctx.page()?;
    let mut ports = page.ports.borrow_mut();
    let other = ports.get(&id).map(|port| port.other);
    let Some((other, port)) = other.and_then(|id| Some((id, ports.get_mut(&id)?))) else {
        return Ok(JsValue::undefined());
    };
    let message = Message {
        port: Some(other),
        data,
        source: None,
        ports: sent,
        is_error: false,
    };
    if !port.is_started {
        port.queue.push(message);
        return Ok(JsValue::undefined());
    }
    let owner = port.owner;
    drop(ports);
    let owner = page.by_doc(owner).and_then(|frame| frame.realm());
    if let Some((_, owner)) = owner {
        owner.receive(message);
    }
    Ok(JsValue::undefined())
}

/// `(port)`: let it receive messages
fn start_port(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = port_arg(args, context)?;
    let page = ctx.page()?;
    let queue = match page.ports.borrow_mut().get_mut(&id) {
        Some(port) if !port.is_started => {
            port.is_started = true;
            port.owner = ctx.frame.doc_id;
            std::mem::take(&mut port.queue)
        }
        _ => Vec::new(),
    };
    for message in queue {
        ctx.receive(message);
    }
    Ok(JsValue::undefined())
}

/// `(port)`
fn close_port(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = port_arg(args, context)?;
    ctx.page()?.ports.borrow_mut().remove(&id);
    Ok(JsValue::undefined())
}

impl DomCtx {
    fn receive(&self, message: Message) {
        let mut state = self.state.borrow_mut();
        state.messages.push_back(message);
        state.wake();
    }

    /// Pass on the oldest message, if there is one.
    pub fn deliver_message(&self, context: &mut Context) {
        let (message, callback) = {
            let mut state = self.state.borrow_mut();
            (state.messages.pop_front(), state.message_callback.clone())
        };
        if let Some((message, callback)) = message.zip(callback)
            && let Err(error) = self.deliver(message, &callback, context)
        {
            report_js_error(self, context, "message", &error);
        }
    }

    fn deliver(
        &self,
        message: Message,
        callback: &boa_engine::JsObject,
        context: &mut Context,
    ) -> JsResult<()> {
        if let Some(id) = message.port
            && message.source.is_none()
            && !self.page()?.ports.borrow().contains_key(&id)
        {
            // It has been closed.
            return Ok(());
        }
        for id in &message.ports {
            if let Some(port) = self.page()?.ports.borrow_mut().get_mut(id) {
                port.owner = self.frame.doc_id;
            }
        }
        let data = message.data.try_into_js(context)?;
        let ports = message.ports.iter().map(|id| JsValue::from(*id as f64));
        let ports = JsArray::from_iter(ports.collect::<Vec<_>>(), context);
        let port = message
            .port
            .map_or(JsValue::null(), |id| (id as f64).into());
        let (origin, source) = match message.source {
            Some((origin, source)) => (
                js_str(&origin),
                source.map_or(JsValue::null(), JsValue::from),
            ),
            None => (js_string!("").into(), JsValue::null()),
        };
        let args = [
            port,
            data,
            origin,
            source,
            ports.into(),
            message.is_error.into(),
        ];
        callback.call(&JsValue::undefined(), &args, context)?;
        Ok(())
    }
}
