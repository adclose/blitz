//! The interfaces of elements (`HTMLDivElement`, ...) and which elements have them.

use std::collections::HashMap;

use blitz_dom::{ElementData, LocalName, is_valid_custom_element_name};
use boa_engine::Context;
use boa_engine::object::JsObject;

use super::{
    SPECIFIC_PROPERTIES, init_element_proto, init_html_element_proto, init_html_or_svg_proto,
};

/// The interfaces that inherit from `HTMLElement`, with the names of their elements.
/// Interfaces that others inherit from come first.
const HTML_INTERFACES: &[(&str, &str)] = &[
    ("HTMLUnknownElement", ""),
    ("HTMLMediaElement", ""),
    ("HTMLAnchorElement", "a"),
    ("HTMLAreaElement", "area"),
    ("HTMLAudioElement", "audio"),
    ("HTMLBRElement", "br"),
    ("HTMLBaseElement", "base"),
    ("HTMLBodyElement", "body"),
    ("HTMLButtonElement", "button"),
    ("HTMLCanvasElement", "canvas"),
    ("HTMLDListElement", "dl"),
    ("HTMLDataElement", "data"),
    ("HTMLDataListElement", "datalist"),
    ("HTMLDetailsElement", "details"),
    ("HTMLDialogElement", "dialog"),
    ("HTMLDirectoryElement", "dir"),
    ("HTMLDivElement", "div"),
    ("HTMLEmbedElement", "embed"),
    ("HTMLFieldSetElement", "fieldset"),
    ("HTMLFontElement", "font"),
    ("HTMLFormElement", "form"),
    ("HTMLFrameElement", "frame"),
    ("HTMLFrameSetElement", "frameset"),
    ("HTMLHRElement", "hr"),
    ("HTMLHeadElement", "head"),
    ("HTMLHeadingElement", "h1 h2 h3 h4 h5 h6"),
    ("HTMLHtmlElement", "html"),
    ("HTMLIFrameElement", "iframe"),
    ("HTMLImageElement", "img"),
    ("HTMLInputElement", "input"),
    ("HTMLLIElement", "li"),
    ("HTMLLabelElement", "label"),
    ("HTMLLegendElement", "legend"),
    ("HTMLLinkElement", "link"),
    ("HTMLMapElement", "map"),
    ("HTMLMarqueeElement", "marquee"),
    ("HTMLMenuElement", "menu"),
    ("HTMLMetaElement", "meta"),
    ("HTMLMeterElement", "meter"),
    ("HTMLModElement", "ins del"),
    ("HTMLOListElement", "ol"),
    ("HTMLObjectElement", "object"),
    ("HTMLOptGroupElement", "optgroup"),
    ("HTMLOptionElement", "option"),
    ("HTMLOutputElement", "output"),
    ("HTMLParagraphElement", "p"),
    ("HTMLParamElement", "param"),
    ("HTMLPictureElement", "picture"),
    ("HTMLPreElement", "pre listing xmp"),
    ("HTMLProgressElement", "progress"),
    ("HTMLQuoteElement", "blockquote q"),
    ("HTMLScriptElement", "script"),
    ("HTMLSelectElement", "select"),
    ("HTMLSlotElement", "slot"),
    ("HTMLSourceElement", "source"),
    ("HTMLSpanElement", "span"),
    ("HTMLStyleElement", "style"),
    ("HTMLTableCaptionElement", "caption"),
    ("HTMLTableCellElement", "td th"),
    ("HTMLTableColElement", "col colgroup"),
    ("HTMLTableElement", "table"),
    ("HTMLTableRowElement", "tr"),
    ("HTMLTableSectionElement", "tbody thead tfoot"),
    ("HTMLTemplateElement", "template"),
    ("HTMLTextAreaElement", "textarea"),
    ("HTMLTimeElement", "time"),
    ("HTMLTitleElement", "title"),
    ("HTMLTrackElement", "track"),
    ("HTMLUListElement", "ul"),
    ("HTMLVideoElement", "video"),
];

/// The elements whose interface is `HTMLElement` itself
const PLAIN_HTML_ELEMENTS: &str = "abbr acronym address article aside b basefont bdi bdo big center \
    cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav nobr noembed \
    noframes noscript plaintext rb rp rt rtc ruby s samp search section small strike strong sub \
    summary sup tt u var wbr";

/// The prototypes of the interfaces
pub(crate) struct Interfaces {
    /// Name, prototype and the name of the parent interface, with parents first
    pub all: Vec<(&'static str, JsObject, &'static str)>,
    html: JsObject,
    unknown: JsObject,
    svg: JsObject,
    svg_style: JsObject,
    math_ml: JsObject,
    by_html_name: HashMap<LocalName, JsObject>,
}

impl Interfaces {
    /// The prototype for an element, unless it is just an `Element`
    pub fn for_element(&self, element: &ElementData) -> Option<&JsObject> {
        let name = &element.name;
        if name.ns == markup5ever::ns!(html) {
            Some(self.for_html_name(&name.local))
        } else if name.ns == markup5ever::ns!(svg) {
            let is_style = name.local == blitz_dom::local_name!("style");
            Some(if is_style { &self.svg_style } else { &self.svg })
        } else if name.ns == markup5ever::ns!(mathml) {
            Some(&self.math_ml)
        } else {
            None
        }
    }

    pub fn for_html_name(&self, name: &LocalName) -> &JsObject {
        self.by_html_name.get(name).unwrap_or_else(|| {
            if is_valid_custom_element_name(name) {
                &self.html
            } else {
                &self.unknown
            }
        })
    }
}

/// Create the prototypes that inherit from that of `Node`.
pub(crate) fn init_interfaces(node: &JsObject, context: &mut Context) -> (JsObject, Interfaces) {
    let inherit = |parent: &JsObject, context: &mut Context| {
        let proto = JsObject::with_object_proto(context.intrinsics());
        proto.set_prototype(Some(parent.clone()));
        proto
    };
    let element = inherit(node, context);
    init_element_proto(&element, context);
    let html = inherit(&element, context);
    init_html_element_proto(&html, context);
    let svg = inherit(&element, context);
    let math_ml = inherit(&element, context);
    for proto in [&html, &svg, &math_ml] {
        init_html_or_svg_proto(proto, context);
    }
    let svg_style = inherit(&svg, context);

    let mut all = vec![
        ("Element", element.clone(), "Node"),
        ("HTMLElement", html.clone(), "Element"),
        ("SVGElement", svg.clone(), "Element"),
        ("MathMLElement", math_ml.clone(), "Element"),
        ("SVGStyleElement", svg_style.clone(), "SVGElement"),
    ];
    let mut by_name = HashMap::from([("SVGStyleElement", svg_style.clone())]);
    let mut by_html_name: HashMap<_, _> = PLAIN_HTML_ELEMENTS
        .split_ascii_whitespace()
        .map(|tag| (LocalName::from(tag), html.clone()))
        .collect();
    for &(name, tags) in HTML_INTERFACES {
        let parent = match name {
            "HTMLAudioElement" | "HTMLVideoElement" => "HTMLMediaElement",
            _ => "HTMLElement",
        };
        let proto = inherit(by_name.get(parent).unwrap_or(&html), context);
        let tags = tags.split_ascii_whitespace();
        by_html_name.extend(tags.map(|tag| (LocalName::from(tag), proto.clone())));
        all.push((name, proto.clone(), parent));
        by_name.insert(name, proto);
    }
    for (interfaces, init) in SPECIFIC_PROPERTIES {
        for name in *interfaces {
            init(&by_name[name], context);
        }
    }
    let interfaces = Interfaces {
        all,
        html,
        unknown: by_name["HTMLUnknownElement"].clone(),
        svg,
        svg_style,
        math_ml,
        by_html_name,
    };
    (element, interfaces)
}
