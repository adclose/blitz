//! The computed styles of SVG elements, written so that usvg can read them.
//!
//! usvg only sees the source of an `<svg>`, and knows nothing about the style sheets of the page.
//! So what they come to is written into the `style` attribute of each element.

use std::fmt::Write;

use markup5ever::ns;
use style::properties::{ComputedValues, LonghandId, PropertyDeclarationId};
use style::values::computed::{Color, SVGPaint};
use style::values::generics::color::GenericColor;
use style::values::generics::svg::{SVGPaintFallback, SVGPaintKind};
use style_traits::ToCss;
use stylo_taffy::CopyStyleGetters;

use super::{ElementData, Node};

type Property = (&'static str, LonghandId);

/// The inherited properties, by the struct of the computed style that they are in
const PAINT: &[Property] = &[
    ("fill-opacity", LonghandId::FillOpacity),
    ("fill-rule", LonghandId::FillRule),
    ("clip-rule", LonghandId::ClipRule),
    ("stroke-width", LonghandId::StrokeWidth),
    ("stroke-opacity", LonghandId::StrokeOpacity),
    ("stroke-linecap", LonghandId::StrokeLinecap),
    ("stroke-linejoin", LonghandId::StrokeLinejoin),
    ("stroke-miterlimit", LonghandId::StrokeMiterlimit),
    ("stroke-dasharray", LonghandId::StrokeDasharray),
    ("stroke-dashoffset", LonghandId::StrokeDashoffset),
    ("marker-start", LonghandId::MarkerStart),
    ("marker-mid", LonghandId::MarkerMid),
    ("marker-end", LonghandId::MarkerEnd),
    ("paint-order", LonghandId::PaintOrder),
    ("text-anchor", LonghandId::TextAnchor),
];
const FONT: &[Property] = &[
    ("font-family", LonghandId::FontFamily),
    ("font-size", LonghandId::FontSize),
    ("font-style", LonghandId::FontStyle),
    ("font-weight", LonghandId::FontWeight),
];
const TEXT: &[Property] = &[
    ("letter-spacing", LonghandId::LetterSpacing),
    ("word-spacing", LonghandId::WordSpacing),
];
const BOX: &[Property] = &[
    ("visibility", LonghandId::Visibility),
    ("direction", LonghandId::Direction),
];

/// Properties that aren't inherited, with their initial values
const OWN: &[(&str, LonghandId, &str)] = &[
    ("opacity", LonghandId::Opacity, "1"),
    ("mix-blend-mode", LonghandId::MixBlendMode, "normal"),
    ("stop-opacity", LonghandId::StopOpacity, "1"),
    ("flood-opacity", LonghandId::FloodOpacity, "1"),
    ("clip-path", LonghandId::ClipPath, "none"),
    ("filter", LonghandId::Filter, "none"),
];

fn value_of(style: &ComputedValues, id: LonghandId) -> String {
    style.computed_value_to_string(PropertyDeclarationId::Longhand(id))
}

/// usvg only knows the older syntax of colors.
fn write_color(style: &ComputedValues, color: &Color, out: &mut String) {
    let color = style.resolve_color(color).into_srgb_legacy();
    out.push_str(&color.to_css_string());
}

/// Just the fragment of a URL that points into the same document
fn local_url(css: &str) -> Option<String> {
    let fragment = css.strip_prefix("url(")?.strip_suffix(')')?;
    let (_, fragment) = fragment.trim_matches('"').rsplit_once('#')?;
    Some(format!("url(#{fragment})"))
}

fn paint_to_css(style: &ComputedValues, paint: &SVGPaint) -> String {
    let mut out = String::new();
    match &paint.kind {
        SVGPaintKind::None => out.push_str("none"),
        SVGPaintKind::Color(color) => write_color(style, color, &mut out),
        SVGPaintKind::ContextFill => out.push_str("context-fill"),
        SVGPaintKind::ContextStroke => out.push_str("context-stroke"),
        SVGPaintKind::PaintServer(url) => {
            let css = url.to_css_string();
            out.push_str(&local_url(&css).unwrap_or(css));
            match &paint.fallback {
                SVGPaintFallback::Unset => {}
                SVGPaintFallback::None => out.push_str(" none"),
                SVGPaintFallback::Color(color) => {
                    out.push(' ');
                    write_color(style, color, &mut out);
                }
            }
        }
    }
    out
}

impl Node {
    /// Whether the node is an SVG element that usvg draws, unlike definitions
    pub(crate) fn is_drawn_svg_element(&self) -> bool {
        self.element_data().is_some_and(|element| {
            element.name.ns == ns!(svg)
                && matches!(
                    element.name.local.as_ref(),
                    "svg"
                        | "g"
                        | "a"
                        | "switch"
                        | "use"
                        | "path"
                        | "rect"
                        | "circle"
                        | "ellipse"
                        | "line"
                        | "polyline"
                        | "polygon"
                        | "text"
                        | "tspan"
                        | "textPath"
                        | "image"
                        | "foreignObject"
                )
        })
    }
}

/// Writes the declarations of an element that differ from what usvg would make of the source.
/// The outermost element is painted as a box, so only what it inherits matters there.
pub(super) fn write_declarations(
    node: &Node,
    element: &ElementData,
    is_root: bool,
    out: &mut String,
) {
    let Some(style) = node.primary_styles() else {
        return;
    };
    let style: &ComputedValues = &style;
    let parent = (!is_root)
        .then(|| node.parent.and_then(|id| node.tree().get(id)))
        .flatten()
        .and_then(|parent| parent.primary_styles());
    let parent: Option<&ComputedValues> = parent.as_deref().map(|style| &**style);

    let inline = element.attr(markup5ever::local_name!("style"));
    // Whether the source has a value of its own for the property, which could be another one
    let is_written = |name: &str| {
        inline.is_some_and(|css| css.contains(name))
            || element
                .attrs()
                .iter()
                .any(|attr| attr.name.ns == ns!() && *attr.name.local == *name)
    };
    let has_own_attributes = !element.attrs().is_empty();

    macro_rules! inherited {
        ($getter:ident, $properties:expr) => {
            let is_same = parent.is_some_and(|parent| {
                std::ptr::eq(parent.$getter() as *const _, style.$getter() as *const _)
            });
            if !is_same || has_own_attributes {
                for (name, id) in $properties {
                    let written = has_own_attributes && is_written(name);
                    if is_same && !written {
                        continue;
                    }
                    let mut value = value_of(style, *id);
                    let is_inherited =
                        || parent.is_some_and(|parent| value_of(parent, *id) == value);
                    if !written && is_inherited() {
                        continue;
                    }
                    if name.starts_with("marker") {
                        value = local_url(&value).unwrap_or(value);
                    }
                    let _ = write!(out, "{name}:{value};");
                }
            }
        };
    }
    inherited!(get_inherited_svg, PAINT);
    inherited!(get_font, FONT);
    inherited!(get_inherited_text, TEXT);
    inherited!(get_inherited_box, BOX);

    // `currentColor` can make these differ from those of the parent, although they are inherited.
    let has_same_paint = parent.is_some_and(|parent| {
        std::ptr::eq(parent.get_inherited_svg(), style.get_inherited_svg())
            && std::ptr::eq(parent.get_inherited_text(), style.get_inherited_text())
    });
    for (name, get) in [
        (
            "fill",
            (|style| paint_to_css(style, &style.get_inherited_svg().fill))
                as fn(&ComputedValues) -> String,
        ),
        ("stroke", |style| {
            paint_to_css(style, &style.get_inherited_svg().stroke)
        }),
    ] {
        let written = has_own_attributes && is_written(name);
        if has_same_paint && !written {
            continue;
        }
        let value = get(style);
        if written || parent.is_none_or(|parent| get(parent) != value) {
            let _ = write!(out, "{name}:{value};");
        }
    }

    if is_root {
        return;
    }

    for (name, id, initial) in OWN {
        let value = value_of(style, *id);
        if value == *initial && !is_written(name) {
            continue;
        }
        if value.contains("url(") {
            // Only references, and not lists of filters
            if let Some(url) = local_url(&value) {
                let _ = write!(out, "{name}:{url};");
            }
        } else {
            let _ = write!(out, "{name}:{value};");
        }
    }
    let svg = style.get_svg();
    for (name, color) in [
        ("stop-color", &svg.stop_color),
        ("flood-color", &svg.flood_color),
    ] {
        // Black is the initial value.
        if is_written(name) || *color != GenericColor::Absolute(style::color::AbsoluteColor::BLACK)
        {
            let _ = write!(out, "{name}:");
            write_color(style, color, out);
            out.push(';');
        }
    }
    if node.is_drawn_svg_element() && style.clone_display().is_none() {
        out.push_str("display:none;");
    }
    if node.is_drawn_svg_element()
        && let Some(transform) = node.svg_css_transform()
    {
        let [a, b, c, d, e, f] = transform.as_coeffs();
        let _ = write!(out, "transform:matrix({a} {b} {c} {d} {e} {f});");
    }
}
