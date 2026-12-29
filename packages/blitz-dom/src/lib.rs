//! The core DOM abstraction in Blitz
//!
//! This crate implements a flexible headless DOM ([`BaseDocument`]), which is designed to emebedded in and "driven" by external code. Most users will want
//! to use a wrapper:
//!
//!  - [`HtmlDocument`](https://docs.rs/blitz-html/latest/blitz_html/struct.HtmlDocument.html) from the [blitz-html](https://docs.rs/blitz-html) crate.
//!    Allows you to parse HTML (or XHTML) into a Blitz [`BaseDocument`], and can be combined with a markdown-to-html converter like [comrak](https://docs.rs/comrak)
//!    or [pulldown-cmark](https://docs.rs/pulldown-cmark) to render/process markdown.
//!  - [`DioxusDocument`](https://docs.rs/dioxus-native/latest/dioxus_native/struct.DioxusDocument.html) from the [dioxus-native](https://docs.rs/dioxus-native) crate.
//!    Combines a [`BaseDocument`] with a Dioxus `VirtualDom` to enable dynamic rendering and event handling.
//!
//! It includes: A DOM tree respresentation, CSS parsing and resolution, layout and event handling. Additional functionality is available in
//! separate crates, including html parsing ([blitz-html](https://docs.rs/blitz-html)), networking ([blitz-net](https://docs.rs/blitz-html)),
//! rendering ([blitz-paint](https://docs.rs/blitz-paint)) and windowing ([blitz-shell](https://docs.rs/blitz-shell)).
//!
//! Most of the functionality in this crates is provided through the  struct.
//!
//! `blitz-dom` has a native Rust API that is designed for higher-level abstractions to be built on top (although it can also be used directly).
//!
//! The goal behind this crate is that any implementor can interact with the DOM and render it out using any renderer
//! they want.
//!

#![allow(clippy::collapsible_if)]

// TODO: Document features
// ## Feature flags
//  - `default`: Enables the features listed below.
//  - `tracing`: Enables tracing support.

pub const DEFAULT_CSS: &str = include_str!("../assets/default.css");
pub const BULLET_FONT: &[u8] = include_bytes!("../assets/moz-bullet-font.otf");

/// The DOM implementation.
///
/// This is the primary entry point for this crate.
mod anchor;
mod document;
mod editing;

/// The nodes themsleves, and their data.
pub mod node;

mod animated_image;
pub mod canvas;
mod config;
mod control_value;
pub mod csp;
/// CSSOM stylesheet access (`document.styleSheets`, `CSSStyleSheet`, `CSSRule`)
mod cssom;
mod custom_elements;
mod debug;
pub mod encoding;
mod events;
mod form;
mod html;
/// Loading of `<iframe>` elements into sub-documents.
/// Documents in `<iframe>` elements
pub mod iframe;
mod image_cache;
/// Integration of taffy and the DOM.
mod layout;
mod live_range;
mod media;
mod mutation_observer;
mod shadow;
pub use custom_elements::{CustomElementReaction, is_valid_custom_element_name};
pub use live_range::{BoundaryPoint, LiveNodePointer, LiveRange};
pub use shadow::{ShadowRootData, ShadowRootOptions};
mod mutator;
pub use mutation_observer::{MutationObserverOptions, ObservedMutation, ObservedMutationKind};
mod motion;
mod query_selector;
mod quirks;
mod resolve;
/// Computation of resolved CSS property values (`getComputedStyle()`)
mod resolved_style;
mod responsive_image;
/// Scrolling of nodes and the viewport, and scroll animations.
mod scrolling;
mod select;
mod select_overlay;
pub mod shapes;
pub use select_overlay::{SelectOverlay, SelectOverlayRow};
mod selection;
pub use selection::TextSelection;
/// Implementations that interact with servo's style engine
mod stylo;
mod stylo_to_cursor_icon;
mod stylo_to_kurbo;
#[cfg(feature = "svg")]
mod svg_references;
pub mod text;
/// Versioned storage for the nodes of the DOM tree.
mod top_layer;
/// White space collapsing and offset mapping for inline layout text.
pub mod traversal;
mod tree;

/// Which elements are visible.
pub mod intersection;
mod url;
mod validity;
pub mod web_animations;
pub use validity::ValidityState;

pub use cssom::{CssRuleInfo, CssomError};
pub use resolved_style::{
    css_property_is_supported, parse_transform_matrix, resolved_style_property_names,
};
pub use stylo_taffy::CopyStyleGetters;
pub use stylo_to_kurbo::resolve_2d_transform;

pub mod net;
pub mod util;

#[cfg(feature = "accessibility")]
mod accessibility;

pub use crate::layout::LayoutPassState;
pub use crate::layout::paint_tree::{HoistedPaintChild, StackingContext, hoisted_child_position};
pub use crate::layout::replaced::IntrinsicSizes;
#[cfg(feature = "custom-widget")]
pub use crate::node::Widget;
pub use parley_web::{full_size_kana, full_width};

pub use blitz_traits::node_id::NodeId;
// Re-export taffy: it is part of blitz-dom's public API (e.g. `Node::style`,
// `Node::final_layout`)
pub use config::{DocumentConfig, StyleThreading};
pub use document::{
    BaseDocument, BoundingRect, DocGuard, DocGuardMut, Document, FocusOptions, FocusSource,
    PlainDocument,
};
pub use markup5ever::{
    ExpandedName, LocalName, Namespace, NamespaceStaticSet, Prefix, PrefixStaticSet, QualName,
    local_name, namespace_prefix, namespace_url, ns,
};
pub use media::{ParsedMediaQuery, parse_media_query};
pub use mutator::DocumentMutator;
pub use node::{
    Attribute, DoctypeData, DocumentData, ElementData, Node, NodeData, ProcessingInstructionData,
    TextNodeData,
};
pub use parley::FontContext;
pub use scrolling::{ScrollBehavior, ScrollLogicalPosition};
pub use stylo::{MAX_RENDERED_DEPTH, UserAgentStylesheet};
pub use tree::NodeTree;

/// Convert a Blitz [`NodeId`] into a [`taffy::NodeId`] (which wraps a `u64`).
#[inline]
pub fn taffy_node_id(id: NodeId) -> taffy::NodeId {
    taffy::NodeId::from(id.as_u64())
}

/// Convert a [`taffy::NodeId`] produced by [`taffy_node_id`] back into a Blitz [`NodeId`].
#[inline]
pub fn dom_node_id(id: taffy::NodeId) -> NodeId {
    NodeId::from_u64(u64::from(id))
}
pub use style::Atom;
pub use style::invalidation::element::restyle_hints::RestyleHint;
pub use style::media_queries::MediaType;
pub use style::stylist::RegisterCustomPropertyResult;
pub type SelectorList = selectors::SelectorList<style::selector_parser::SelectorImpl>;
pub use events::{
    ClickEffect, ClickSource, ClickState, ControlPart, EventDriver, EventHandler, NoopEventHandler,
    range_thumb_radius,
};
pub use html::{DummyHtmlParserProvider, HtmlParserProvider};
pub use layout::table::TableContext;
pub use util::{Point, decode_font_bytes};

/// Convenience builder for the one-font case: produces a [`FontContext`] with
/// system-font discovery disabled and the supplied font registered as the
/// fallback for every generic family. The standard setup for WASM, where
/// browsers don't expose system fonts. WOFF/WOFF2 inputs are decoded
/// automatically.
pub fn build_single_font_ctx(font_data: &[u8]) -> FontContext {
    use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily, SourceCache};
    use std::sync::Arc;

    let mut ctx = FontContext {
        source_cache: SourceCache::new_shared(),
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        }),
    };
    let decoded = decode_font_bytes(font_data).into_owned();
    let registered = ctx
        .collection
        .register_fonts(Blob::new(Arc::new(decoded) as _), None);
    let family_ids: Vec<_> = registered.iter().map(|(id, _)| *id).collect();
    for generic in [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::SystemUi,
    ] {
        ctx.collection
            .append_generic_families(generic, family_ids.iter().copied());
    }
    ctx
}
