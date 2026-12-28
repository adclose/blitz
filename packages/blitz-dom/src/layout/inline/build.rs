use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::{FloatedBox, FontContext, InlineBox, LayoutContext, WhiteSpaceCollapse};
use style::{
    computed_values::position::T as PositionProperty,
    values::{
        computed::{Display, Float},
        specified::box_::{DisplayInside, DisplayOutside},
    },
};
use stylo_taffy::CopyStyleGetters;

use super::edges::{InlineEdge, InlineEdgeLengths, has_edges, has_rtl_text, no_break_at_edges};
use crate::{
    NodeData,
    layout::list::BULLET_FONT_FAMILY,
    layout::replaced::is_inline_box_element,
    node::{
        InlineLayoutBox, InlineLayoutBoxKind, ListItemLayout, ListItemLayoutPosition, Marker,
        TextBrush, TextLayout,
    },
    text::parley::stylo_to_parley,
};
use parley_web::{CaseTransform, InlineBuilder, InlineBuilderScratch};

type Builder<'a> = InlineBuilder<'a, TextBrush>;

/// The distance between tab stops in characters
fn tab_size(style: &style::properties::ComputedValues) -> usize {
    use style::values::generics::length::LengthOrNumber;

    let size = match &style.get_inherited_text().tab_size {
        LengthOrNumber::Number(number) => number.0,
        LengthOrNumber::Length(length) => {
            // Characters of code are about this wide.
            let font_size = style.slow_clone_font_size().used_size().px();
            length.0.px() / (font_size * 0.6).max(1.0)
        }
    };
    size.round().clamp(0.0, 100.0) as usize
}

/// Where the first line ends, for the style that only applies to that
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FirstLineEnd {
    /// Everything is on it.
    Content,
    /// It ends after so many bytes of a text node, and maybe with a line break there.
    Text(u64, usize, bool),
    /// It ends with a `<br>` or an inline box.
    Element(u64),
}

/// The style for the text on the first line
struct FirstLine {
    /// `None` after it
    end: Option<FirstLineEnd>,
    /// That of the element that the other text inherits from
    root: parley::TextStyle<'static, 'static, TextBrush>,
    root_transform: CaseTransform,
    style: parley::TextStyle<'static, 'static, TextBrush>,
    transform: CaseTransform,
}

impl FirstLine {
    /// The properties for text with `style`. What it doesn't share with the root is its own.
    fn properties(
        &self,
        style: parley::TextStyle<'static, 'static, TextBrush>,
    ) -> Vec<parley::StyleProperty<'static, TextBrush>> {
        use parley::StyleProperty::*;

        let mut properties = Vec::new();
        macro_rules! inherit {
            ($($field:ident => $property:ident),* $(,)?) => {$(
                if style.$field == self.root.$field && style.$field != self.style.$field {
                    properties.push($property(self.style.$field.clone()));
                }
            )*};
        }
        inherit!(
            font_family => FontFamily,
            font_size => FontSize,
            font_width => FontWidth,
            font_style => FontStyle,
            font_weight => FontWeight,
            font_variations => FontVariations,
            font_features => FontFeatures,
            line_height => LineHeight,
            word_spacing => WordSpacing,
            letter_spacing => LetterSpacing,
        );
        properties
    }

    fn push_text(&mut self, builder: &mut Builder, node: &crate::Node, text: &str, skipped: usize) {
        let id = node.id.as_u64();
        let Some(end) = self.end else {
            return builder.push_text_from(id, skipped, text);
        };
        let mut is_forced = false;
        let len = match end {
            FirstLineEnd::Text(last, end, has_break) if last == id => {
                self.end = None;
                is_forced = has_break;
                end.saturating_sub(skipped).min(text.len())
            }
            _ => text.len(),
        };
        let (first, rest) = text.split_at_checked(len).unwrap_or((text, ""));
        let parent = node.flat_parent_node();
        let style = parent.and_then(|parent| parent.primary_styles());
        let (style, transform) = match &style {
            Some(style) => (
                stylo_to_parley::style(node.id, style),
                stylo_to_parley::case_transform(style),
            ),
            None => (self.root.clone(), self.root_transform.clone()),
        };
        let own_transform = transform != self.root_transform;
        let transform = if own_transform {
            transform
        } else {
            self.transform.clone()
        };
        builder.push_modified_span(self.properties(style), transform);
        builder.push_text_from(id, skipped, first);
        builder.pop_span();
        if self.end.is_none() {
            if !is_forced {
                builder.push_soft_break();
            }
            builder.push_text_from(id, skipped + first.len(), rest);
        }
    }

    /// Notes that an element has been pushed.
    fn end_at(&mut self, id: NodeId) -> bool {
        let is_end = self.end == Some(FirstLineEnd::Element(id.as_u64()));
        if is_end {
            self.end = None;
        }
        is_end
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_inline_layout_into(
    nodes: &crate::NodeTree,
    layout_ctx: &mut LayoutContext<TextBrush>,
    font_ctx: &mut FontContext,
    inline_scratch: &mut InlineBuilderScratch,
    text_layout: &mut TextLayout,
    scale: f32,
    inline_context_root_node_id: NodeId,
    first_line_end: Option<FirstLineEnd>,
) {
    // Get the inline context's root node's text styles
    let root_node = &nodes[inline_context_root_node_id];
    let root_node_style = root_node.primary_styles().or_else(|| {
        root_node
            .flat_parent()
            .and_then(|parent_id| nodes[parent_id].primary_styles())
    });

    let mut parley_style = root_node_style
        .as_ref()
        .map(|s| stylo_to_parley::style(inline_context_root_node_id, s))
        .unwrap_or_else(|| parley::TextStyle {
            white_space_collapse: WhiteSpaceCollapse::Collapse,
            ..Default::default()
        });

    // The text of an image that couldn't be loaded leaves space for an icon of 16 pixels.
    let alternative = root_node
        .element_data()
        .and_then(|element| element.broken_image_text())
        .map(|text| {
            let font_size = root_node_style
                .as_ref()
                .map_or(16.0, |s| s.slow_clone_font_size().used_size().px());
            // Spaces are about a quarter as wide as the font size.
            let spaces = (16.0 / (font_size * 0.25).max(1.0)).ceil() as usize;
            format!("{}{text}", "\u{a0}".repeat(spaces))
        });

    // A drop-down shows the label of its selected option instead of its content
    let select_label = root_node
        .element_data()
        .and_then(|el| match &el.special_data {
            crate::node::SpecialElementData::Select(data) => Some(data.label.as_str()),
            crate::node::SpecialElementData::Option(label) => Some(label.as_str()),
            _ => None,
        })
        .or(alternative.as_deref());
    let select_labels = root_node
        .element_data()
        .and_then(|el| match &el.special_data {
            crate::node::SpecialElementData::Select(data) => Some(&data.longest_labels[..]),
            _ => None,
        })
        .unwrap_or_default();
    if select_label.is_some() {
        parley_style.white_space_collapse = WhiteSpaceCollapse::Preserve;
    }
    let label_style = parley_style.clone();

    let text_transform = root_node_style
        .as_deref()
        .map(|s| stylo_to_parley::case_transform(s))
        .unwrap_or(CaseTransform::NONE);

    let runs = layout_ctx.style_run_builder(font_ctx, scale, true);
    let mut builder = InlineBuilder::new(
        runs,
        inline_scratch,
        parley_style,
        text_transform,
        std::mem::take(&mut text_layout.text),
    );
    if let Some(style) = root_node_style.as_deref() {
        builder.set_tab_size(tab_size(style));
        builder.set_base_direction(stylo_to_parley::base_direction(
            style.clone_direction(),
            style.clone_unicode_bidi(),
        ));
    }

    if let Some(label) = select_label {
        builder.push_text(inline_context_root_node_id.as_u64(), label);
        text_layout.boxes.clear();
        let (text, offset_map) = builder.build_into(&mut text_layout.layout);
        text_layout.text = text;
        text_layout.offset_map = offset_map;
        text_layout.layout.break_all_lines(None);
        let mut widest = text_layout.layout.width();
        for label in select_labels {
            let mut runs = layout_ctx.tree_builder(font_ctx, scale, true, &label_style);
            runs.push_text(label);
            let (mut layout, _) = runs.build();
            layout.break_all_lines(None);
            widest = widest.max(layout.width());
        }
        text_layout.widest_option = widest / scale;
        return;
    }

    // Render position-inside list items
    if let Some(ListItemLayout {
        marker,
        position: ListItemLayoutPosition::Inside,
        ..
    }) = root_node
        .element_data()
        .and_then(|el| el.list_item_data.as_deref())
    {
        let marker_id = inline_context_root_node_id.as_u64();
        match marker {
            // Bullet glyphs live in the bundled bullet font. The position-outside
            // path already asks for it; without the same span here a marker like
            // disclosure-closed (U+25B8) falls back to the element's own font and
            // renders as a missing glyph.
            Marker::Char(char) => {
                builder.push_modified_span(
                    [parley::StyleProperty::FontFamily(BULLET_FONT_FAMILY.into())],
                    CaseTransform::NONE,
                );
                builder.push_generated_text(marker_id, &format!("{char} "));
                builder.pop_span();
            }
            Marker::String(str) => builder.push_generated_text(marker_id, str),
        }
    };
    // The marker is a separate box, so words in the content don't continue from it.
    builder.push_word_boundary();
    let boxes = &mut text_layout.boxes;
    boxes.clear();

    let mut first_line = match (&text_layout.first_line, first_line_end, &root_node_style) {
        (Some(style), Some(end), Some(root)) => Some(FirstLine {
            end: Some(end),
            root: stylo_to_parley::style(inline_context_root_node_id, root),
            root_transform: stylo_to_parley::case_transform(root),
            style: stylo_to_parley::style(inline_context_root_node_id, style),
            transform: stylo_to_parley::case_transform(style),
        }),
        _ => None,
    };
    build_inline_children(&mut builder, boxes, nodes, root_node, &mut first_line);
    text_layout.shifts.clear();
    boxes.retain(|inline_box| {
        let is_relative = inline_box.kind == InlineLayoutBoxKind::Relative;
        if is_relative {
            // How far is known after the layout.
            let shift = (inline_box.node_id, taffy::Point::ZERO);
            text_layout.shifts.push(shift);
        }
        !is_relative
    });
    let has = |kind| boxes.iter().any(|inline_box| inline_box.kind == kind);
    if has(InlineLayoutBoxKind::Edge) && !has(InlineLayoutBoxKind::Inline) {
        builder.set_line_break_override(Some(&no_break_at_edges));
    }

    let (text, offset_map) = builder.build_into(&mut text_layout.layout);
    let is_rtl = root_node
        .primary_styles()
        .is_some_and(|style| !style.writing_mode.is_bidi_ltr());
    text_layout.is_bidi = has(InlineLayoutBoxKind::Edge) && (is_rtl || has_rtl_text(&text));
    text_layout.text = text;
    text_layout.offset_map = offset_map;
    return;

    /// Takes up the space for one side of an inline element.
    fn push_edge(
        builder: &mut Builder,
        boxes: &mut Vec<InlineLayoutBox>,
        node: &crate::Node,
        edge: InlineEdge,
    ) {
        let style = node.primary_styles();
        if !style.is_some_and(|style| InlineEdgeLengths::new(&style, edge).width() > 0.0) {
            return;
        }
        // The width is set by the layout.
        let inline_box = InlineBox {
            id: edge.id(node.id),
            index: 0,
            width: 0.0,
            height: 0.0,
            baseline: None,
            vertical_align: Default::default(),
        };
        boxes.push(InlineLayoutBox {
            node_id: node.id,
            text_index: builder.push_inline_edge(inline_box),
            kind: InlineLayoutBoxKind::Edge,
        });
    }

    fn build_inline_children(
        builder: &mut Builder,
        boxes: &mut Vec<InlineLayoutBox>,
        nodes: &crate::NodeTree,
        node: &crate::Node,
        first_line: &mut Option<FirstLine>,
    ) {
        if let Some(before_id) = node.before() {
            build_inline_layout_recursive(builder, boxes, nodes, before_id, first_line);
        }
        for &child_id in node.flat_children() {
            build_inline_layout_recursive(builder, boxes, nodes, child_id, first_line);
        }
        if let Some(after_id) = node.after() {
            build_inline_layout_recursive(builder, boxes, nodes, after_id, first_line);
        }
    }

    fn build_inline_layout_recursive(
        builder: &mut Builder,
        boxes: &mut Vec<InlineLayoutBox>,
        nodes: &crate::NodeTree,
        node_id: NodeId,
        first_line: &mut Option<FirstLine>,
    ) {
        let node = &nodes[node_id];
        if node.is_layer_root() {
            return;
        }

        let style = node.primary_styles();
        let style = style.as_ref();

        let text_transform = style
            .map(|s| stylo_to_parley::case_transform(s))
            .unwrap_or(CaseTransform::NONE);

        match &node.data {
            NodeData::Element(element_data) | NodeData::AnonymousBlock(element_data) => {
                // if the input type is hidden, hide it
                if *element_data.name.local == *"input" {
                    if let Some("hidden") = element_data.attr(local_name!("type")) {
                        return;
                    }
                }

                let display = node.display_style().unwrap_or(Display::inline());
                let tag_name = &element_data.name.local;
                match (display.outside(), display.inside()) {
                    (DisplayOutside::None, DisplayInside::None) => {}
                    (DisplayOutside::None, DisplayInside::Contents) => {
                        let properties = style.map(|s| {
                            [
                                parley::StyleProperty::WhiteSpaceCollapse(
                                    stylo_to_parley::white_space_collapse(
                                        s.clone_white_space_collapse(),
                                    ),
                                ),
                                parley::StyleProperty::TextWrapMode(
                                    stylo_to_parley::text_wrap_mode(s.clone_text_wrap_mode()),
                                ),
                                parley::StyleProperty::CollapsedSpace(
                                    stylo_to_parley::collapsed_space(s.clone_text_transform()),
                                ),
                            ]
                        });
                        builder
                            .push_modified_span(properties.into_iter().flatten(), text_transform);
                        build_inline_children(builder, boxes, nodes, node, first_line);
                        builder.pop_span();
                    }
                    (DisplayOutside::Inline, DisplayInside::Flow)
                        if !is_inline_box_element(tag_name) =>
                    {
                        let is_relative =
                            style.is_some_and(|s| s.clone_position() == PositionProperty::Relative);
                        if is_relative {
                            boxes.push(InlineLayoutBox {
                                node_id,
                                text_index: 0,
                                kind: InlineLayoutBoxKind::Relative,
                            });
                        }
                        if *tag_name == local_name!("br") {
                            // TODO: update span id for br spans
                            builder.push_line_break(node_id.as_u64());
                            if let Some(first_line) = first_line {
                                first_line.end_at(node_id);
                            }
                        } else if node.before().is_some()
                            || !node.flat_children().is_empty()
                            || node.after().is_some()
                        {
                            let style = style
                                .map(|s| stylo_to_parley::style(node.id, s))
                                .unwrap_or_else(|| parley::TextStyle {
                                    white_space_collapse: WhiteSpaceCollapse::Collapse,
                                    ..Default::default()
                                });
                            builder.push_span(style, text_transform);
                            push_edge(builder, boxes, node, InlineEdge::Start);
                            build_inline_children(builder, boxes, nodes, node, first_line);
                            push_edge(builder, boxes, node, InlineEdge::End);
                            builder.pop_span();
                        } else if let Some(style) = style.filter(|style| has_edges(style)) {
                            let style = stylo_to_parley::style(node.id, style);
                            builder.push_span(style, text_transform);
                            push_edge(builder, boxes, node, InlineEdge::Start);
                            push_edge(builder, boxes, node, InlineEdge::End);
                            builder.pop_span();
                        }
                    }
                    (_, _) => {
                        let id = node_id.as_u64();
                        let position = style
                            .map(|s| s.clone_position())
                            .unwrap_or(PositionProperty::Static);
                        let float = style.map(|s| s.clone_float()).unwrap_or(Float::None);
                        let (kind, text_index) = if position.is_absolutely_positioned() {
                            (
                                InlineLayoutBoxKind::Absolute,
                                builder.push_out_of_flow_box(id),
                            )
                        } else if cfg!(feature = "floats") && float.is_floating() {
                            let floated_box = FloatedBox { id, index: 0 };
                            (
                                InlineLayoutBoxKind::Floated,
                                builder.push_floated_box(id, floated_box),
                            )
                        } else {
                            let inline_box = InlineBox {
                                id,
                                index: 0,
                                width: 0.0,
                                height: 0.0,
                                baseline: None,
                                vertical_align: style
                                    .map(|s| stylo_to_parley::vertical_align(s))
                                    .unwrap_or_default(),
                            };
                            (
                                InlineLayoutBoxKind::Inline,
                                builder.push_inline_box(id, inline_box),
                            )
                        };
                        boxes.push(InlineLayoutBox {
                            node_id,
                            text_index,
                            kind,
                        });
                        if kind == InlineLayoutBoxKind::Inline
                            && first_line
                                .as_mut()
                                .is_some_and(|first_line| first_line.end_at(node_id))
                        {
                            builder.push_soft_break();
                        }
                    }
                };
            }
            NodeData::Text(data) => {
                let letter = node.first_letter_box();
                let end = match (&data.first_letter, letter) {
                    (Some(letter), Some(_)) => letter.end,
                    _ => 0,
                };
                if let Some(letter) = letter {
                    build_inline_layout_recursive(builder, boxes, nodes, letter, first_line);
                }
                let rest = data.content.get(end..).unwrap_or_default();
                match first_line {
                    Some(first_line) => first_line.push_text(builder, node, rest, end),
                    None => builder.push_text_from(node_id.as_u64(), end, rest),
                }
            }
            NodeData::Comment { .. } => {
                // node.remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
            }
            NodeData::Document(_) | NodeData::ShadowRoot(_) => unreachable!(),
        }
    }
}
