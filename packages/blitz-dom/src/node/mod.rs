#![allow(clippy::module_inception)]

mod attributes;
#[cfg(feature = "custom-widget")]
mod custom_widget;
mod element;
mod gauge;
mod node;
mod range_input;
pub(crate) mod scrollbar;
mod serialize;
mod stylo_data;
#[cfg(feature = "svg")]
mod svg;
#[cfg(feature = "svg")]
mod svg_geometry;
#[cfg(feature = "svg")]
mod svg_style;
mod text;

pub use crate::layout::inline::edges::{InlineEdge, InlineEdgeLengths};
pub use crate::text::parley::{INLINE_BOX_CHAR, TextBrush, TextLayout, TextOffsetMap};
pub(crate) use crate::text::parley::{InlineLayoutBox, InlineLayoutBoxKind};
pub use attributes::{Attribute, Attributes};
#[cfg(feature = "custom-widget")]
pub use custom_widget::{
    ComputedStyles, CustomWidgetData, CustomWidgetStatus, ProxyRenderContext, Widget,
};
pub(crate) use element::parse_classes;
pub use element::{
    CanvasData, DocumentData, ElementData, ImageData, ImageResourceData, LayoutData,
    ListItemLayout, ListItemLayoutPosition, Marker, RasterImageData, SelectData,
    SpecialElementData, SpecialElementType, Status,
};
pub use gauge::{Gauge, GaugeQuality, MeterValues};
pub use node::*;
pub use parley_web::Affinity;
pub(crate) use range_input::parse_number;
pub use scrollbar::{ScrollbarColor, ScrollbarRef, ScrollbarWidth};
pub use stylo_data::ComputedStyleRef;
#[cfg(feature = "svg")]
pub use svg::{SvgImageData, SvgIntrinsicDimensions};
pub use text::{GeneratedTextInputEvent, TextInputData, TextInputPlaceholder};
