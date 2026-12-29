//! The `Document` prototype: node creation and lookup.

use blitz_dom::{BaseDocument, DoctypeData, NodeId};
use blitz_html::DocumentHtmlParser;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::JsArray;
use boa_engine::value::JsValue;
use boa_engine::{Context, JsArgs, JsError, JsResult};
use markup5ever::interface::QuirksMode;
use markup5ever::{Prefix, QualName};

use super::collections::{Query, live_list};
use super::{
    define_accessor, define_method, dom_ctx, node_or_null, node_wrapper, qual_name, qual_name_ns,
    this_node_id, to_rust_string,
};
use crate::state::DomCtx;

/// `document.styleSheets`: the `StyleSheetList` (built by the JS bootstrap)
/// of the document's author stylesheets
fn style_sheets(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return Ok(super::dom_list(Vec::new(), context));
    }
    super::call_js_helper("__blitz_style_sheets", &[], context)
}

/// `this` if it is a document, but not the one that is shown
fn other_document(doc: &BaseDocument, this: &JsValue) -> JsResult<Option<NodeId>> {
    let node_id = this_node_id(this)?;
    Ok((node_id != doc.root_node().id).then_some(node_id))
}

/// The first child of the `<html>` element with one of the names, in another document
fn child_of_html(doc: &BaseDocument, document_id: NodeId, names: &[&str]) -> Option<NodeId> {
    let is_html = |id: NodeId, names: &[&str]| {
        let element = doc.get_node(id).and_then(|node| node.element_data());
        element.is_some_and(|element| {
            element.name.ns == markup5ever::ns!(html) && names.contains(&&*element.name.local)
        })
    };
    let root_ids = super::element::element_child_ids(doc, document_id);
    let html_id = *root_ids.first().filter(|id| is_html(**id, &["html"]))?;
    let child_ids = super::element::element_child_ids(doc, html_id);
    child_ids.into_iter().find(|id| is_html(*id, names))
}

/// Remember the document that has created a node, unless it is the one that is shown.
fn created(
    ctx: &DomCtx,
    this: &JsValue,
    node_id: NodeId,
    context: &mut Context,
) -> JsResult<JsValue> {
    let document_id = other_document(&ctx.doc.borrow(), this)?;
    if let Some(document_id) = document_id {
        let mut state = ctx.state.borrow_mut();
        state.document_of_created.insert(node_id, document_id);
    }
    Ok(node_wrapper(ctx, node_id, context).into())
}

/// `__blitz_create_document(contentType)`: an empty document
pub(crate) fn create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let content_type = to_rust_string(args.get_or_undefined(0), context)?;
    let document_id = ctx.doc.borrow_mut().create_detached_document();
    let mut state = ctx.state.borrow_mut();
    state.other_documents.insert(document_id, content_type);
    drop(state);
    Ok(node_wrapper(&ctx, document_id, context).into())
}

/// `__blitz_parse_document(markup, contentType)`: a document whose scripts never run
pub(crate) fn parse(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let markup = to_rust_string(args.get_or_undefined(0), context)?;
    let document = create(this, &args[1..2], context)?;
    let ctx = dom_ctx(context)?;
    let document_id = this_node_id(&document)?;
    let is_html = args[1].to_string(context)? == boa_engine::js_string!("text/html");
    {
        let mut doc = ctx.doc.borrow_mut();
        let mut mutr = doc.mutate();
        if is_html {
            DocumentHtmlParser::parse_into_document(&mut mutr, document_id, &markup, false);
        } else {
            let errors =
                DocumentHtmlParser::parse_into_document(&mut mutr, document_id, &markup, true);
            if let Some(error) = errors.first() {
                for child_id in mutr.child_ids(document_id) {
                    mutr.remove_and_drop_node(child_id);
                }
                let namespace = "http://www.mozilla.org/newlayout/xml/parsererror.xml";
                let name = qual_name_ns("parsererror", namespace);
                let element_id = mutr.create_element(name, Vec::new());
                let text_id = mutr.create_text_node(error);
                mutr.append_children(element_id, &[text_id]);
                mutr.append_children(document_id, &[element_id]);
            }
        }
    }
    let has_active_scripts = args.get_or_undefined(2).to_boolean();
    if !has_active_scripts {
        super::node::mark_scripts_started(&ctx, document_id);
    }
    Ok(document)
}

fn content_type(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let state = ctx.state.borrow();
    let content_type = state.other_documents.get(&node_id);
    Ok(super::js_str(
        content_type.map_or("text/html", String::as_str),
    ))
}

/// The URL of a document that a script has created is that of the one that is shown.
pub(super) fn url(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let _ = this_node_id(this)?;
    let state = ctx.state.borrow();
    Ok(super::js_str(&state.url))
}

fn character_set(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let doc = ctx.doc.borrow();
    // Those that scripts have made aren't decoded from anything.
    let is_shown = this_node_id(this).is_ok_and(|id| id == doc.root_node().id);
    let name = if is_shown {
        doc.encoding().name()
    } else {
        "UTF-8"
    };
    Ok(super::js_str(name))
}

fn compat_mode(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let doc = ctx.doc.borrow();
    let is_quirky = match this_node_id(this) {
        Ok(id) if id != doc.root_node().id => {
            doc.other_quirks_modes.get(&id) == Some(&QuirksMode::Quirks)
        }
        _ => doc.is_quirky,
    };
    let mode = if is_quirky {
        "BackCompat"
    } else {
        "CSS1Compat"
    };
    Ok(super::js_str(mode))
}

/// `__blitz_take_mode(document)`: the content of this other document replaces that of the shown one.
pub(crate) fn take_mode(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let other = super::node::arg_node_id(args, 0)?;
    let mut doc = ctx.doc.borrow_mut();
    let mode = doc.other_quirks_modes.remove(&other);
    doc.set_quirks_mode(mode.unwrap_or(QuirksMode::NoQuirks));
    Ok(JsValue::undefined())
}

/// `(name, publicId, systemId)`, with the document as `this`
pub(crate) fn create_doctype(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let doctype = DoctypeData {
        name: to_rust_string(args.get_or_undefined(0), context)?,
        public_id: to_rust_string(args.get_or_undefined(1), context)?,
        system_id: to_rust_string(args.get_or_undefined(2), context)?,
    };
    let node_id = ctx.doc.borrow_mut().mutate().create_doctype(doctype);
    created(&ctx, this, node_id, context)
}

/// `(target, data)`, with the document as `this`. The arguments have been checked.
pub(crate) fn create_processing_instruction(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let target = to_rust_string(args.get_or_undefined(0), context)?;
    let data = to_rust_string(args.get_or_undefined(1), context)?;
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().create_processing_instruction(&target, &data)
    };
    created(&ctx, this, node_id, context)
}

pub(crate) fn base_uri(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    match dom_ctx(context)?.base_url() {
        Some(url) => Ok(super::js_str(url.as_str())),
        None => url(this, args, context),
    }
}

pub(crate) fn init_document_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(
        proto,
        "documentElement",
        Some(document_element),
        None,
        context,
    );
    define_accessor(proto, "URL", Some(url), None, context);
    define_accessor(proto, "documentURI", Some(url), None, context);
    define_accessor(proto, "contentType", Some(content_type), None, context);
    define_accessor(proto, "characterSet", Some(character_set), None, context);
    define_accessor(proto, "charset", Some(character_set), None, context);
    define_accessor(proto, "inputEncoding", Some(character_set), None, context);
    define_accessor(proto, "compatMode", Some(compat_mode), None, context);
    define_accessor(proto, "body", Some(body), None, context);
    define_accessor(
        proto,
        "scrollingElement",
        Some(scrolling_element),
        None,
        context,
    );
    define_accessor(proto, "head", Some(head), None, context);
    define_accessor(proto, "activeElement", Some(active_element), None, context);
    define_accessor(proto, "defaultView", Some(default_view), None, context);
    define_accessor(proto, "title", Some(title), None, context);
    define_accessor(proto, "cookie", Some(cookie), Some(set_cookie), context);
    define_accessor(proto, "readyState", Some(ready_state), None, context);
    define_accessor(proto, "currentScript", Some(current_script), None, context);
    define_accessor(proto, "styleSheets", Some(style_sheets), None, context);
    define_accessor(
        proto,
        "children",
        Some(super::element::children),
        None,
        context,
    );
    define_accessor(
        proto,
        "childElementCount",
        Some(super::element::child_element_count),
        None,
        context,
    );
    define_accessor(
        proto,
        "firstElementChild",
        Some(super::element::first_element_child),
        None,
        context,
    );
    define_accessor(
        proto,
        "lastElementChild",
        Some(super::element::last_element_child),
        None,
        context,
    );

    define_method(proto, "createElement", 1, create_element, context);
    define_method(proto, "createElementNS", 2, create_element_ns, context);
    define_method(proto, "createTextNode", 1, create_text_node, context);
    define_method(proto, "createComment", 1, create_comment, context);
    define_method(
        proto,
        "createDocumentFragment",
        0,
        create_document_fragment,
        context,
    );
    define_method(proto, "getElementById", 1, get_element_by_id, context);
    define_method(
        proto,
        "getElementsByTagName",
        1,
        get_elements_by_tag_name,
        context,
    );
    define_method(
        proto,
        "getElementsByClassName",
        1,
        get_elements_by_class_name,
        context,
    );
    define_method(proto, "querySelector", 1, query_selector, context);
    define_method(proto, "querySelectorAll", 1, query_selector_all, context);
    define_method(proto, "elementFromPoint", 2, element_from_point, context);
    define_method(proto, "elementsFromPoint", 2, elements_from_point, context);

    // ParentNode mixin mutation helpers
    define_method(proto, "append", 1, super::node::append, context);
    define_method(proto, "prepend", 1, super::node::prepend, context);
    define_method(
        proto,
        "replaceChildren",
        1,
        super::node::replace_children,
        context,
    );
}

fn document_element(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root_id = {
        let doc = ctx.doc.borrow();
        match other_document(&doc, this)? {
            Some(id) => super::element::element_child_ids(&doc, id).first().copied(),
            None => doc.try_root_element().map(|root| root.id),
        }
    };
    Ok(node_or_null(&ctx, root_id, context))
}

/// `document.scrollingElement`: blitz documents are always in no-quirks mode,
/// where the scrolling element is the document element.
fn scrolling_element(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    document_element(this, args, context)
}

fn body(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let body_id = {
        let doc = ctx.doc.borrow();
        match other_document(&doc, this)? {
            Some(id) => child_of_html(&doc, id, &["body", "frameset"]),
            None => child_of_html(&doc, doc.root_node().id, &["body", "frameset"]),
        }
    };
    Ok(node_or_null(&ctx, body_id, context))
}

fn head(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let head_id = {
        let doc = ctx.doc.borrow();
        match other_document(&doc, this)? {
            Some(id) => child_of_html(&doc, id, &["head"]),
            None => doc.find_head_node().map(|node| node.id),
        }
    };
    Ok(node_or_null(&ctx, head_id, context))
}

fn active_element(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return body(this, &[], context);
    }
    let focus_id = {
        let doc = ctx.doc.borrow();
        let focused = doc.get_focussed_node_id();
        // The root element stands for no focus at all.
        let focused = focused.filter(|id| *id != doc.root_element().id);
        focused.map(|id| doc.retarget(id, doc.root_node().id))
    };
    match focus_id {
        Some(_) => Ok(node_or_null(&ctx, focus_id, context)),
        None => body(this, &[], context),
    }
}

fn default_view(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return Ok(JsValue::null());
    }
    Ok(context.global_object().into())
}

fn title(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let title = {
        let doc = ctx.doc.borrow();
        let node = match other_document(&doc, this)? {
            Some(id) => super::collect_matching_descendants(&doc, id, |element| {
                element.name.local == blitz_dom::local_name!("title")
            })
            .first()
            .and_then(|id| doc.get_node(*id)),
            None => doc.find_title_node(),
        };
        node.map(|node| node.text_content()).unwrap_or_default()
    };
    Ok(super::js_str(&title))
}

/// Sandboxed documents may not even ask for cookies.
fn check_cookie_access(ctx: &DomCtx, context: &mut Context) -> JsResult<()> {
    let url = ctx.frame.base_url.as_ref();
    let has_site = url.is_some_and(|url| matches!(url.scheme(), "http" | "https"));
    if has_site && !ctx.frame.origin.is_tuple() {
        let message = "The document is sandboxed";
        return Err(super::dom_exception(context, "SecurityError", message));
    }
    Ok(())
}

/// The URL whose cookies the document can access. Documents that were not loaded
/// over HTTP(S) are "cookie-averse": they read an empty string and ignore writes. So are those with
/// an origin of their own, and those in frames of other sites, which could be used to track users.
fn cookie_url(ctx: &DomCtx) -> Option<url::Url> {
    let url = ctx.frame.base_url.clone()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let is_own = super::storage::is_same_site(&ctx.frame.origin, &url.origin());
    (is_own && ctx.is_first_party()).then_some(url)
}

fn cookie(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return Ok(super::js_str(""));
    }
    check_cookie_access(&ctx, context)?;
    let cookies = cookie_url(&ctx).and_then(|url| {
        let page = ctx.frame.page.upgrade()?;
        let cookies = page.cookies.borrow().cookies(&url);
        Some(cookies)
    });
    Ok(super::js_str(&cookies.unwrap_or_default()))
}

fn set_cookie(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return Ok(JsValue::undefined());
    }
    let cookie = super::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    check_cookie_access(&ctx, context)?;
    if let Some(url) = cookie_url(&ctx)
        && let Some(page) = ctx.frame.page.upgrade()
    {
        page.cookies.borrow_mut().set_cookie(&url, &cookie);
    }
    Ok(JsValue::undefined())
}

fn ready_state(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    if other_document(&ctx.doc.borrow(), this)?.is_some() {
        return Ok(super::js_str("complete"));
    }
    let ready_state = ctx.state.borrow().ready_state;
    Ok(super::js_str(ready_state.as_str()))
}

fn current_script(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let is_main = other_document(&ctx.doc.borrow(), this)?.is_none();
    let current_script = ctx.state.borrow().current_script.filter(|_| is_main);
    Ok(current_script.map_or(JsValue::null(), |node_id| {
        super::node_wrapper(&ctx, node_id, context).into()
    }))
}

// === Node creation ===

fn create_element(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut tag = to_rust_string(args.get_or_undefined(0), context)?;
    if !is_valid_element_name(&tag) {
        return Err(invalid_name(&tag, context));
    }
    let other = other_document(&ctx.doc.borrow(), this)?;
    let is_main = other.is_none();
    let content_type = other.and_then(|id| ctx.state.borrow().other_documents.get(&id).cloned());
    let mut name = None;
    match content_type.as_deref() {
        None | Some("text/html") => tag.make_ascii_lowercase(),
        Some("application/xhtml+xml") => {}
        Some(_) => name = Some(qual_name_ns(&tag, "")),
    }
    let options = args.get(1).and_then(JsValue::as_object);
    let is = match options.filter(|_| is_main) {
        Some(options) => options.get(boa_engine::js_string!("is"), context)?,
        None => JsValue::undefined(),
    };
    if is_main
        && is.is_undefined()
        && let Some(element) = super::custom_elements::construct(&ctx, &tag, context)?
    {
        return Ok(element);
    }
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        let name = name.unwrap_or_else(|| qual_name(&tag));
        doc.mutate().create_element(name, Vec::new())
    };
    if !is.is_undefined() {
        let is = to_rust_string(&is, context)?;
        let mut doc = ctx.doc.borrow_mut();
        doc.set_custom_element_is(node_id, is.into());
        doc.upgrade_custom_elements(node_id);
    }
    created(&ctx, this, node_id, context)
}

/// <https://dom.spec.whatwg.org/#valid-element-local-name>
fn is_valid_element_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {
            !chars.any(|c| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' ' | '\0' | '/' | '>'))
        }
        Some(first) if matches!(first, ':' | '_') || !first.is_ascii() => chars.all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_') || !c.is_ascii()
        }),
        _ => false,
    }
}

fn invalid_name(name: &str, context: &mut Context) -> JsError {
    let message = format!("{name:?} is not a valid name");
    super::dom_exception(context, "InvalidCharacterError", &message)
}

/// The name of an element from a namespace and a qualified name.
/// <https://dom.spec.whatwg.org/#validate-and-extract>
fn element_name(namespace: &str, qualified: &str, context: &mut Context) -> JsResult<QualName> {
    let (prefix, local) = match qualified.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, qualified),
    };
    let is_valid_prefix = prefix.is_none_or(|prefix| {
        let is_bad = |c| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' ' | '\0' | '/' | '>');
        !prefix.is_empty() && !prefix.contains(is_bad)
    });
    if !is_valid_prefix || !is_valid_element_name(local) {
        return Err(invalid_name(qualified, context));
    }
    let is_xmlns = prefix == Some("xmlns") || qualified == "xmlns";
    if (prefix.is_some() && namespace.is_empty())
        || (prefix == Some("xml") && namespace != &*markup5ever::ns!(xml))
        || is_xmlns != (namespace == &*markup5ever::ns!(xmlns))
    {
        let message = "the prefix doesn't fit the namespace";
        return Err(super::dom_exception(context, "NamespaceError", message));
    }
    Ok(QualName {
        prefix: prefix.map(Prefix::from),
        ..qual_name_ns(local, namespace)
    })
}

fn create_element_ns(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let ns = match args.get_or_undefined(0) {
        value if value.is_null_or_undefined() => String::new(),
        value => to_rust_string(value, context)?,
    };
    let tag = to_rust_string(args.get_or_undefined(1), context)?;
    let name = element_name(&ns, &tag, context)?;
    if ns == "http://www.w3.org/1999/xhtml"
        && other_document(&ctx.doc.borrow(), this)?.is_none()
        && let Some(element) = super::custom_elements::construct(&ctx, &tag, context)?
    {
        return Ok(element);
    }
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().create_element(name, Vec::new())
    };
    created(&ctx, this, node_id, context)
}

fn create_text_node(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let text = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().create_text_node(&text)
    };
    created(&ctx, this, node_id, context)
}

fn create_comment(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let text = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate().create_comment_node(&text)
    };
    created(&ctx, this, node_id, context)
}

fn create_document_fragment(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = {
        let mut doc = ctx.doc.borrow_mut();
        doc.mutate()
            .create_element(qual_name("#document-fragment"), Vec::new())
    };
    created(&ctx, this, node_id, context)
}

// === Lookup ===

fn get_element_by_id(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let node_id = {
        let doc = ctx.doc.borrow();
        match other_document(&doc, this)? {
            Some(root_id) => super::element::find_by_id(&doc, root_id, &id),
            None => doc.get_element_by_id(&id),
        }
    };
    Ok(node_or_null(&ctx, node_id, context))
}

fn get_elements_by_tag_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let name = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    live_list(this, Query::TagName(name), context)
}

fn get_elements_by_class_name(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let names = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let names = names.split_ascii_whitespace().map(str::to_string).collect();
    live_list(this, Query::ClassNames(names), context)
}

// === Hit testing ===

fn point_args(args: &[JsValue], context: &mut Context) -> JsResult<(f32, f32)> {
    let x = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_number(context)? as f32;
    let y = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .to_number(context)? as f32;
    Ok((x, y))
}

/// The elements at a point as seen from the tree at `root`, which only sees the hosts of the shadow
/// trees that it isn't in
fn elements_at(ctx: &DomCtx, root: NodeId, x: f32, y: f32, context: &mut Context) -> Vec<JsValue> {
    let mut element_ids: Vec<NodeId> = {
        let mut doc = ctx.doc.borrow_mut();
        // Hit testing consults layout, so make sure it is up to date
        doc.resolve_at_frame_time();
        let ids = doc.elements_from_point(x, y).into_iter();
        let ids = ids.map(|id| doc.retarget(id, root));
        ids.filter(|id| doc.get_node(*id).is_some_and(|node| node.is_element()))
            .collect()
    };
    element_ids.dedup();
    element_ids
        .into_iter()
        .map(|node_id| node_wrapper(ctx, node_id, context).into())
        .collect()
}

fn element_from_point(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root_id = this_node_id(this)?;
    let (x, y) = point_args(args, context)?;
    let elements = elements_at(&ctx, root_id, x, y, context);
    Ok(elements.into_iter().next().unwrap_or(JsValue::null()))
}

fn elements_from_point(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root_id = this_node_id(this)?;
    let (x, y) = point_args(args, context)?;
    let elements = elements_at(&ctx, root_id, x, y, context);
    Ok(JsArray::from_iter(elements, context).into())
}

/// `__blitz_elements_from_point(root, x, y)`
pub(crate) fn elements_from_point_in(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let point = args.get(1..).unwrap_or_default();
    elements_from_point(args.get_or_undefined(0), point, context)
}

/// A `DOMException` for an unparseable selector, per the spec for
/// `querySelector` and friends
fn invalid_selector_error(context: &mut Context, selector: &str) -> boa_engine::JsError {
    super::dom_exception(
        context,
        "SyntaxError",
        &format!("{selector:?} is not a valid selector"),
    )
}

fn query_selector(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let other_id = other_document(&ctx.doc.borrow(), this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let result = {
        let mut doc = ctx.doc.borrow_mut();
        let doc = doc.up_to_date_form_states();
        match other_id {
            Some(id) => doc.query_selector_in(id, &selector),
            None => doc.query_selector(&selector),
        }
    };
    let node_id = match result {
        Ok(node_id) => node_id,
        Err(_) => return Err(invalid_selector_error(context, &selector)),
    };
    Ok(node_or_null(&ctx, node_id, context))
}

fn query_selector_all(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let other_id = other_document(&ctx.doc.borrow(), this)?;
    let selector = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let result = {
        let mut doc = ctx.doc.borrow_mut();
        let doc = doc.up_to_date_form_states();
        match other_id {
            Some(id) => doc.query_selector_all_in(id, &selector).map(Vec::from_iter),
            None => doc.query_selector_all(&selector).map(Vec::from_iter),
        }
    };
    let matches = match result {
        Ok(matches) => matches,
        Err(_) => return Err(invalid_selector_error(context, &selector)),
    };
    let wrappers: Vec<JsValue> = matches
        .into_iter()
        .map(|match_id| node_wrapper(&ctx, match_id, context).into())
        .collect();
    Ok(crate::dom::dom_list(wrappers, context))
}
