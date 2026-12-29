use blitz_traits::node_id::NodeId;
use parley::ContentWidths;

use super::TextBrush;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineLayoutBoxKind {
    Inline,
    /// The start or end of an element whose content is in the same lines
    Edge,
    Floated,
    Absolute,
    /// An element with `position: relative` whose content is in the same lines. Only used while
    /// the layout is built.
    Relative,
}

#[derive(Clone, Copy)]
pub(crate) struct InlineLayoutBox {
    pub node_id: NodeId,
    pub text_index: usize,
    pub kind: InlineLayoutBoxKind,
}

#[derive(Clone, Default)]
pub struct TextLayout {
    pub text: String,
    pub content_widths: Option<ContentWidths>,
    /// The width of the widest option of a drop-down in CSS pixels, which it has room for
    pub widest_option: f32,
    pub layout: parley::layout::Layout<TextBrush>,
    pub(crate) boxes: Vec<InlineLayoutBox>,
    /// Block-axis offset (in CSS px) of the line boxes from the top of the container's content
    /// box, as applied by `align-content`.
    pub block_offset: f32,
    /// The out-of-flow positions for which some inline span with an inline box below it is a
    /// containing block (as `SPAN_*_CB` flags). The inline root claims those boxes in its place.
    /// Set by each `RunMode::PerformLayout` run of inline layout.
    pub span_cb_flags: stylo_taffy::StyleFlags,
    /// Offset (in physical CSS px) of the unrounded content box origin from the rounded one in
    /// `final_layout`. Paint draws text from the unrounded origin so that it keeps its sub-pixel
    /// position while box edges stay snapped. Set by the layout rounding pass.
    pub content_box_subpixel_offset: taffy::Point<f32>,
    /// Whether the lines are in several columns, so that later ones can be higher up
    pub is_in_columns: bool,
    /// The line breaks that end below floats: how many others are before them, and which floats
    #[cfg(feature = "floats")]
    pub(crate) clears: Vec<(usize, taffy::Clear)>,
    /// Maps DOM offsets in the formatting context to byte offsets in `text`.
    pub offset_map: TextOffsetMap,
    /// The elements with `position: relative` whose content is in these lines, and how far they
    /// are moved in CSS pixels, together with those around them. Outer ones are first.
    pub shifts: Vec<(NodeId, taffy::Point<f32>)>,
    /// Whether some text goes from right to left. The sides of inline elements aren't placed
    /// correctly between such text, so that they are left out.
    pub is_bidi: bool,
    /// The style of the first line, if it has another one
    pub first_line: Option<style::servo_arc::Arc<style::properties::ComputedValues>>,
}

impl TextLayout {
    /// How far `node` in these lines is moved by `position: relative`.
    pub fn shift_of(&self, node: &crate::Node) -> taffy::Point<f32> {
        if self.shifts.is_empty() {
            return taffy::Point::ZERO;
        }
        let mut next = Some(node);
        while let Some(node) = next.filter(|node| !node.flags.is_inline_root()) {
            if let Some((_, shift)) = self.shifts.iter().find(|(id, _)| *id == node.id) {
                return *shift;
            }
            next = node.flat_parent().map(|id| node.with(id));
        }
        taffy::Point::ZERO
    }

    pub fn new() -> Self {
        Default::default()
    }

    pub fn content_widths(&mut self) -> ContentWidths {
        *self
            .content_widths
            .get_or_insert_with(|| self.layout.calculate_content_widths())
    }

    /// Whether `byte_index` of `text` is the U+FFFC character that stands in for an in-flow
    /// inline box.
    pub fn is_inline_box_char(&self, byte_index: usize) -> bool {
        self.text
            .get(byte_index..)
            .is_some_and(|rest| rest.starts_with(INLINE_BOX_CHAR))
            && self.boxes.iter().any(|b| {
                b.text_index == byte_index
                    && matches!(
                        b.kind,
                        InlineLayoutBoxKind::Inline | InlineLayoutBoxKind::Edge
                    )
            })
    }

    /// What the character at `byte_index` of `text` is in the document, where tabs aren't
    /// replaced by spaces. This is `None` for all but the first of such spaces.
    pub fn source_char(&self, root: &crate::Node, byte_index: usize) -> Option<char> {
        let character = self.text.get(byte_index..)?.chars().next()?;
        if character != ' ' || self.offset_map.is_collapsible_space(byte_index, ' ') {
            return Some(character);
        }
        let is_tab = |(node, offset): (u64, usize)| {
            let node = root.tree().get(NodeId::from_u64(node))?;
            let source = node.text_data()?.content.get(offset..)?;
            Some(source.starts_with('\t'))
        };
        let position = |affinity| self.offset_map.source_position(byte_index, affinity);
        let next = position(parley_web::Affinity::Downstream);
        let previous = position(parley_web::Affinity::Upstream);
        // Within the spaces for a tab, that is the previous character and nothing follows.
        if let (Some(previous), Some(next)) = (previous, next)
            && previous.0 == next.0
            && previous.1 < next.1
            && is_tab(previous) == Some(true)
        {
            return None;
        }
        match next.and_then(is_tab) {
            Some(true) => Some('\t'),
            _ => Some(' '),
        }
    }

    /// The byte index in `text` of the U+FFFC character that stands in for `node_id`, if it is
    /// an in-flow inline box of this layout.
    pub fn inline_box_char_index(&self, node_id: NodeId) -> Option<usize> {
        self.boxes
            .iter()
            .find(|b| b.node_id == node_id && b.kind == InlineLayoutBoxKind::Inline)
            .map(|b| b.text_index)
    }

    /// The byte index and node id of each box in document order.
    pub fn boxes_in_document_order(&self) -> impl Iterator<Item = (usize, NodeId)> + '_ {
        self.boxes.iter().map(|b| (b.text_index, b.node_id))
    }
}

pub use parley_web::{INLINE_BOX_CHAR, TextOffsetMap};

impl std::fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TextLayout")
    }
}
