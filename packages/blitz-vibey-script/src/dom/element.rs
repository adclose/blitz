//! Element prototype installation and tree navigation.

use blitz_dom::NodeId;
use boa_engine::object::JsObject;
use boa_engine::{Context, JsArgs, JsResult, JsValue};

use super::{define_accessor, define_method, dom_ctx, js_str, node_wrapper, this_node_id};

mod attributes;
mod form_controls;
mod geometry;
mod interfaces;
mod markup;
mod scrolling;
mod selectors;
mod top_layer;

pub(crate) use attributes::{
    attr_name, list as list_attributes, read_attr, remove as remove_attribute,
    set as set_attribute, write_attr,
};
pub(crate) use geometry::{make_rect_object, node_has_boxes};
pub(crate) use interfaces::{Interfaces, init_interfaces};
pub(crate) use markup::parse_fragment_with_scripts;
pub(crate) use scrolling::parse_scroll_to_args;

/// A property that is the value of an attribute
macro_rules! reflect {
    ($name:literal, $attribute:literal, $proto:ident, $context:ident) => {
        define_accessor(
            $proto,
            $name,
            Some(|this, _, context| attributes::attr_getter($attribute, this, context)),
            Some(|this, args, context| attributes::attr_setter($attribute, this, args, context)),
            $context,
        );
    };
}

/// What all elements have
pub(crate) fn init_element_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "tagName", Some(tag_name), None, context);
    define_accessor(proto, "localName", Some(local_name), None, context);
    define_accessor(proto, "namespaceURI", Some(namespace_uri), None, context);
    define_accessor(
        proto,
        "id",
        Some(attributes::get_id),
        Some(attributes::set_id),
        context,
    );
    define_accessor(
        proto,
        "className",
        Some(attributes::get_class_name),
        Some(attributes::set_class_name),
        context,
    );
    reflect!("slot", "slot", proto, context);
    define_accessor(
        proto,
        "innerHTML",
        Some(markup::get_inner_html),
        Some(markup::set_inner_html),
        context,
    );
    define_accessor(
        proto,
        "outerHTML",
        Some(markup::get_outer_html),
        Some(markup::set_outer_html),
        context,
    );
    define_accessor(proto, "children", Some(children), None, context);
    define_accessor(
        proto,
        "childElementCount",
        Some(child_element_count),
        None,
        context,
    );
    define_accessor(
        proto,
        "firstElementChild",
        Some(first_element_child),
        None,
        context,
    );
    define_accessor(
        proto,
        "lastElementChild",
        Some(last_element_child),
        None,
        context,
    );
    define_accessor(
        proto,
        "nextElementSibling",
        Some(next_element_sibling),
        None,
        context,
    );
    define_accessor(
        proto,
        "previousElementSibling",
        Some(previous_element_sibling),
        None,
        context,
    );
    define_accessor(
        proto,
        "clientWidth",
        Some(geometry::client_width),
        None,
        context,
    );
    define_accessor(
        proto,
        "clientTop",
        Some(geometry::client_top),
        None,
        context,
    );
    define_accessor(
        proto,
        "clientLeft",
        Some(geometry::client_left),
        None,
        context,
    );
    define_accessor(
        proto,
        "clientHeight",
        Some(geometry::client_height),
        None,
        context,
    );
    define_accessor(
        proto,
        "scrollWidth",
        Some(geometry::scroll_width),
        None,
        context,
    );
    define_accessor(
        proto,
        "scrollHeight",
        Some(geometry::scroll_height),
        None,
        context,
    );
    define_accessor(
        proto,
        "scrollTop",
        Some(scrolling::get_scroll_top),
        Some(scrolling::set_scroll_top),
        context,
    );
    define_accessor(
        proto,
        "scrollLeft",
        Some(scrolling::get_scroll_left),
        Some(scrolling::set_scroll_left),
        context,
    );
    define_method(proto, "scroll", 2, scrolling::scroll_to_method, context);
    define_method(proto, "scrollTo", 2, scrolling::scroll_to_method, context);
    define_method(proto, "scrollBy", 2, scrolling::scroll_by_method, context);
    define_method(
        proto,
        "scrollIntoView",
        0,
        scrolling::scroll_into_view,
        context,
    );
    define_method(
        proto,
        "insertAdjacentHTML",
        2,
        markup::insert_adjacent_html,
        context,
    );
    define_method(
        proto,
        "insertAdjacentElement",
        2,
        markup::insert_adjacent_element,
        context,
    );
    define_method(
        proto,
        "insertAdjacentText",
        2,
        markup::insert_adjacent_text,
        context,
    );
    define_method(proto, "getAttribute", 1, attributes::get_attribute, context);
    define_method(
        proto,
        "getAttributeNS",
        2,
        attributes::get_attribute_ns,
        context,
    );
    define_method(
        proto,
        "setAttributeNS",
        3,
        attributes::set_attribute_ns,
        context,
    );
    define_method(
        proto,
        "removeAttributeNS",
        2,
        attributes::remove_attribute_ns,
        context,
    );
    define_method(
        proto,
        "hasAttributeNS",
        2,
        attributes::has_attribute_ns,
        context,
    );
    define_method(
        proto,
        "hasAttributes",
        0,
        attributes::has_attributes,
        context,
    );
    define_method(proto, "setAttribute", 2, attributes::set_attribute, context);
    define_method(
        proto,
        "removeAttribute",
        1,
        attributes::remove_attribute,
        context,
    );
    define_method(proto, "hasAttribute", 1, attributes::has_attribute, context);
    define_method(
        proto,
        "getAttributeNames",
        0,
        attributes::get_attribute_names,
        context,
    );
    define_method(
        proto,
        "getBoundingClientRect",
        0,
        geometry::get_bounding_client_rect,
        context,
    );
    define_method(
        proto,
        "getClientRects",
        0,
        geometry::get_client_rects,
        context,
    );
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
    define_method(
        proto,
        "querySelector",
        1,
        selectors::query_selector,
        context,
    );
    define_method(
        proto,
        "querySelectorAll",
        1,
        selectors::query_selector_all,
        context,
    );
    define_method(proto, "matches", 1, selectors::matches, context);
    define_method(
        proto,
        "webkitMatchesSelector",
        1,
        selectors::matches,
        context,
    );
    define_method(proto, "closest", 1, selectors::closest, context);
    define_method(
        proto,
        "getElementsByTagName",
        1,
        selectors::get_elements_by_tag_name,
        context,
    );
    define_method(
        proto,
        "getElementsByClassName",
        1,
        selectors::get_elements_by_class_name,
        context,
    );
}

/// What HTML elements have in common, apart from the properties below
pub(crate) fn init_html_element_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(
        proto,
        "hidden",
        Some(attributes::get_hidden),
        Some(attributes::set_hidden),
        context,
    );
    reflect!("title", "title", proto, context);
    reflect!("lang", "lang", proto, context);
    reflect!("dir", "dir", proto, context);
    reflect!("accessKey", "accesskey", proto, context);
    // The setter is approximated with `textContent` semantics (no `<br>` insertion)
    define_accessor(
        proto,
        "innerText",
        Some(markup::get_inner_text),
        Some(super::node::set_text_content),
        context,
    );
    // The `outerText` getter is the same as `innerText`'s
    define_accessor(
        proto,
        "outerText",
        Some(markup::get_inner_text),
        None,
        context,
    );
    define_accessor(
        proto,
        "offsetWidth",
        Some(geometry::offset_width),
        None,
        context,
    );
    define_accessor(
        proto,
        "offsetHeight",
        Some(geometry::offset_height),
        None,
        context,
    );
    define_accessor(
        proto,
        "offsetLeft",
        Some(geometry::offset_left),
        None,
        context,
    );
    define_accessor(
        proto,
        "offsetTop",
        Some(geometry::offset_top),
        None,
        context,
    );
    define_accessor(
        proto,
        "offsetParent",
        Some(geometry::offset_parent),
        None,
        context,
    );
    define_method(
        proto,
        "__setPopoverOpen",
        2,
        top_layer::set_popover_open,
        context,
    );
}

/// What HTML, SVG and MathML elements have in common
pub(crate) fn init_html_or_svg_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(
        proto,
        "autofocus",
        Some(form_controls::get_autofocus),
        Some(form_controls::set_autofocus),
        context,
    );
    // `style` is `[PutForwards=cssText]`: assignment sets `style.cssText`
    define_accessor(
        proto,
        "style",
        Some(markup::get_style),
        Some(super::style::set_css_text),
        context,
    );
    define_method(proto, "focus", 0, form_controls::focus, context);
    define_method(proto, "blur", 0, form_controls::blur, context);
}

type InitProto = fn(&JsObject, &mut Context);

/// What only some elements have, by the names of their interfaces
pub(crate) const SPECIFIC_PROPERTIES: &[(&[&str], InitProto)] = &[
    (
        &[
            "HTMLLinkElement",
            "HTMLStyleElement",
            "HTMLMetaElement",
            "HTMLSourceElement",
            "SVGStyleElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "media",
                Some(attributes::get_media),
                Some(attributes::set_media),
                context,
            );
        },
    ),
    (
        &[
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLOptionElement",
            "HTMLOutputElement",
            "HTMLDataElement",
            "HTMLLIElement",
            "HTMLMeterElement",
            "HTMLProgressElement",
            "HTMLParamElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "value",
                Some(form_controls::get_value),
                Some(form_controls::set_value),
                context,
            );
        },
    ),
    (&["HTMLInputElement"], |proto, context| {
        define_accessor(
            proto,
            "checked",
            Some(form_controls::get_checked),
            Some(form_controls::set_checked),
            context,
        );
        define_accessor(
            proto,
            "indeterminate",
            Some(form_controls::get_indeterminate),
            Some(form_controls::set_indeterminate),
            context,
        );
    }),
    (
        &[
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLFieldSetElement",
            "HTMLOptGroupElement",
            "HTMLOptionElement",
            "HTMLLinkElement",
            "HTMLStyleElement",
            "SVGStyleElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "disabled",
                Some(attributes::get_disabled),
                Some(attributes::set_disabled),
                context,
            );
        },
    ),
    (
        &[
            "HTMLCanvasElement",
            "HTMLImageElement",
            "HTMLVideoElement",
            "HTMLIFrameElement",
            "HTMLEmbedElement",
            "HTMLObjectElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "width",
                Some(attributes::get_width),
                Some(attributes::set_width),
                context,
            );
            define_accessor(
                proto,
                "height",
                Some(attributes::get_height),
                Some(attributes::set_height),
                context,
            );
        },
    ),
    (
        &["HTMLInputElement", "HTMLTextAreaElement"],
        |proto, context| {
            define_accessor(
                proto,
                "selectionStart",
                Some(form_controls::get_selection_start),
                Some(form_controls::set_selection_start),
                context,
            );
            define_accessor(
                proto,
                "selectionEnd",
                Some(form_controls::get_selection_end),
                Some(form_controls::set_selection_end),
                context,
            );
            define_method(
                proto,
                "setSelectionRange",
                2,
                form_controls::set_selection_range,
                context,
            );
            define_accessor(
                proto,
                "placeholder",
                Some(form_controls::get_placeholder),
                Some(form_controls::set_placeholder),
                context,
            );
        },
    ),
    (
        &[
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLOutputElement",
            "HTMLFieldSetElement",
            "HTMLObjectElement",
            "HTMLAnchorElement",
            "HTMLLinkElement",
            "HTMLStyleElement",
            "HTMLScriptElement",
            "HTMLSourceElement",
            "HTMLEmbedElement",
            "HTMLOListElement",
            "HTMLUListElement",
            "HTMLLIElement",
            "HTMLMenuElement",
            "HTMLParamElement",
            "SVGStyleElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "type",
                Some(form_controls::get_type),
                Some(form_controls::set_type),
                context,
            );
        },
    ),
    (
        &["HTMLImageElement", "HTMLAreaElement", "HTMLInputElement"],
        |proto, context| {
            reflect!("alt", "alt", proto, context);
        },
    ),
    (
        &[
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLOutputElement",
            "HTMLFieldSetElement",
            "HTMLObjectElement",
            "HTMLFormElement",
            "HTMLAnchorElement",
            "HTMLMetaElement",
            "HTMLIFrameElement",
            "HTMLFrameElement",
            "HTMLImageElement",
            "HTMLEmbedElement",
            "HTMLSlotElement",
            "HTMLMapElement",
            "HTMLParamElement",
            "HTMLDetailsElement",
        ],
        |proto, context| {
            reflect!("name", "name", proto, context);
        },
    ),
    (
        &[
            "HTMLAnchorElement",
            "HTMLAreaElement",
            "HTMLLinkElement",
            "HTMLBaseElement",
            "HTMLFormElement",
        ],
        |proto, context| {
            reflect!("target", "target", proto, context);
        },
    ),
    (
        &["HTMLLabelElement", "HTMLOutputElement", "HTMLScriptElement"],
        |proto, context| {
            reflect!("htmlFor", "for", proto, context);
        },
    ),
    (
        &[
            "HTMLAnchorElement",
            "HTMLAreaElement",
            "HTMLLinkElement",
            "HTMLFormElement",
        ],
        |proto, context| {
            reflect!("rel", "rel", proto, context);
        },
    ),
    (&["HTMLLinkElement"], |proto, context| {
        reflect!("as", "as", proto, context);
    }),
    (
        &["HTMLLinkElement", "HTMLScriptElement"],
        |proto, context| {
            reflect!("integrity", "integrity", proto, context);
        },
    ),
    (
        &[
            "HTMLLinkElement",
            "HTMLScriptElement",
            "HTMLImageElement",
            "HTMLMediaElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "crossOrigin",
                Some(attributes::get_cross_origin),
                Some(attributes::set_cross_origin),
                context,
            );
        },
    ),
    (
        &["HTMLLinkElement", "HTMLStyleElement", "SVGStyleElement"],
        |proto, context| {
            define_accessor(proto, "sheet", Some(markup::get_sheet), None, context);
        },
    ),
    (&["HTMLTemplateElement"], |proto, context| {
        define_accessor(proto, "content", Some(markup::get_content), None, context);
    }),
    (
        &[
            "HTMLScriptElement",
            "HTMLAnchorElement",
            "HTMLTitleElement",
            "HTMLOptionElement",
        ],
        |proto, context| {
            // `HTMLScriptElement.text` (also `HTMLAnchorElement`'s and `HTMLTitleElement`'s): the element's text content,
            // which a script copying another script reads and writes
            define_accessor(
                proto,
                "text",
                Some(super::node::text_content),
                Some(super::node::set_text_content),
                context,
            );
        },
    ),
    (&["HTMLScriptElement"], |proto, context| {
        define_accessor(
            proto,
            "async",
            Some(attributes::get_async),
            Some(attributes::set_async),
            context,
        );
        define_accessor(
            proto,
            "defer",
            Some(attributes::get_defer),
            Some(attributes::set_defer),
            context,
        );
    }),
    (
        &[
            "HTMLInputElement",
            "HTMLTextAreaElement",
            "HTMLSelectElement",
            "HTMLButtonElement",
            "HTMLOutputElement",
            "HTMLFieldSetElement",
            "HTMLObjectElement",
        ],
        |proto, context| {
            define_accessor(
                proto,
                "validity",
                Some(form_controls::get_validity),
                None,
                context,
            );
            define_accessor(
                proto,
                "willValidate",
                Some(form_controls::get_will_validate),
                None,
                context,
            );
            define_accessor(
                proto,
                "validationMessage",
                Some(form_controls::get_validation_message),
                None,
                context,
            );
            define_method(
                proto,
                "setCustomValidity",
                1,
                form_controls::set_custom_validity,
                context,
            );
        },
    ),
    (&["HTMLDialogElement"], |proto, context| {
        define_method(proto, "__showDialog", 1, top_layer::show_dialog, context);
        define_method(proto, "close", 1, top_layer::close_dialog, context);
        define_accessor(
            proto,
            "returnValue",
            Some(top_layer::get_return_value),
            Some(top_layer::set_return_value),
            context,
        );
    }),
    (&["HTMLMetaElement"], |proto, context| {
        reflect!("content", "content", proto, context);
    }),
    (
        &[
            "HTMLAnchorElement",
            "HTMLAreaElement",
            "HTMLLinkElement",
            "HTMLBaseElement",
        ],
        super::hyperlink::init_href,
    ),
    (
        &["HTMLAnchorElement", "HTMLAreaElement"],
        super::hyperlink::init_url_components,
    ),
    (
        &[
            "HTMLScriptElement",
            "HTMLImageElement",
            "HTMLIFrameElement",
            "HTMLEmbedElement",
            "HTMLInputElement",
            "HTMLSourceElement",
            "HTMLTrackElement",
            "HTMLMediaElement",
        ],
        super::hyperlink::init_src,
    ),
];

/// What shadow roots have besides the properties in `bootstrap/shadow.js`
pub(crate) fn init_shadow_root_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(
        proto,
        "innerHTML",
        Some(markup::get_inner_html),
        Some(markup::set_inner_html),
        context,
    );
}

/// What document fragments share with elements
pub(crate) fn init_fragment_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "children", Some(children), None, context);
    define_accessor(
        proto,
        "childElementCount",
        Some(child_element_count),
        None,
        context,
    );
    define_accessor(
        proto,
        "firstElementChild",
        Some(first_element_child),
        None,
        context,
    );
    define_accessor(
        proto,
        "lastElementChild",
        Some(last_element_child),
        None,
        context,
    );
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
    define_method(
        proto,
        "querySelector",
        1,
        selectors::query_selector,
        context,
    );
    define_method(
        proto,
        "querySelectorAll",
        1,
        selectors::query_selector_all,
        context,
    );
    define_method(proto, "getElementById", 1, get_element_by_id, context);
}

// === Basic element info ===

fn tag_name(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let name = doc
        .get_node(node_id)
        .and_then(|node| node.element_data())
        .map(|element| super::node::tag_name(&ctx, &doc, node_id, element))
        .unwrap_or_default();
    Ok(js_str(&name))
}

fn local_name(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let name = doc
        .get_node(node_id)
        .and_then(|node| node.element_data())
        .map(|element| element.name.local.to_string())
        .unwrap_or_default();
    Ok(js_str(&name))
}

fn namespace_uri(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let ns = doc
        .get_node(node_id)
        .and_then(|node| node.element_data())
        .map(|element| element.name.ns.to_string())
        .unwrap_or_default();
    Ok(js_str(&ns))
}

/// The ids of the node's element children (in tree order)
pub(crate) fn element_child_ids(doc: &blitz_dom::BaseDocument, node_id: NodeId) -> Vec<NodeId> {
    doc.get_node(node_id)
        .map(|node| {
            node.children
                .iter()
                .copied()
                .filter(|child_id| {
                    doc.get_node(*child_id)
                        .is_some_and(|child| child.is_element())
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn children(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let child_ids = element_child_ids(&ctx.doc.borrow(), node_id);
    let wrappers: Vec<JsValue> = child_ids
        .into_iter()
        .map(|child_id| node_wrapper(&ctx, child_id, context).into())
        .collect();
    Ok(crate::dom::dom_list(wrappers, context))
}

pub(crate) fn child_element_count(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let count = element_child_ids(&ctx.doc.borrow(), node_id).len();
    Ok(JsValue::from(count as f64))
}

pub(crate) fn first_element_child(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let child_id = element_child_ids(&ctx.doc.borrow(), node_id)
        .first()
        .copied();
    Ok(super::node_or_null(&ctx, child_id, context))
}

pub(crate) fn last_element_child(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let child_id = element_child_ids(&ctx.doc.borrow(), node_id)
        .last()
        .copied();
    Ok(super::node_or_null(&ctx, child_id, context))
}

/// Find the nearest element sibling in the direction given by `offset`
/// (+1 = next, -1 = previous)
fn element_sibling(
    doc: &blitz_dom::BaseDocument,
    node_id: NodeId,
    offset: isize,
) -> Option<NodeId> {
    let node = doc.get_node(node_id)?;
    let parent = doc.get_node(node.parent?)?;
    let mut index = parent.index_of_child(node_id)?;
    loop {
        index = index.checked_add_signed(offset)?;
        let sibling_id = *parent.children.get(index)?;
        if doc
            .get_node(sibling_id)
            .is_some_and(|node| node.is_element())
        {
            return Some(sibling_id);
        }
    }
}

fn next_element_sibling(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let sibling_id = element_sibling(&ctx.doc.borrow(), node_id, 1);
    Ok(super::node_or_null(&ctx, sibling_id, context))
}

fn previous_element_sibling(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let sibling_id = element_sibling(&ctx.doc.borrow(), node_id, -1);
    Ok(super::node_or_null(&ctx, sibling_id, context))
}

fn get_element_by_id(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let id = super::to_rust_string(args.get_or_undefined(0), context)?;
    let found = find_by_id(&ctx.doc.borrow(), node_id, &id);
    Ok(super::node_or_null(&ctx, found, context))
}

/// The first descendant of `root_id` with an ID, for trees that are not in the document
pub(crate) fn find_by_id(
    doc: &blitz_dom::BaseDocument,
    root_id: NodeId,
    id: &str,
) -> Option<NodeId> {
    let matches = super::collect_matching_descendants(doc, root_id, |element| {
        !id.is_empty() && element.attr(blitz_dom::local_name!("id")) == Some(id)
    });
    matches.first().copied()
}
