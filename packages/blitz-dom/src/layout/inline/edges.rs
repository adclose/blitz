//! The starts and ends of inline elements with margins, borders or padding, like `<a>` in a menu.
//!
//! Such an element isn't a box of its own: its text is a part of the lines around it, and it can
//! go over several. Its sides take up space, though, so there is an inline box without a height
//! for each of them. The ids of these boxes are those of the element with a mark.

use blitz_traits::node_id::NodeId;
use style::properties::ComputedValues;
use style::values::computed::{BorderSideWidth, BorderStyle, Length};
use style::values::generics::length::GenericMargin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineEdge {
    Start,
    End,
}

/// The highest bits of an id belong to the version of its slot, which doesn't get that far.
const START: u64 = 1 << 63;
const END: u64 = 1 << 62;

impl InlineEdge {
    pub(crate) fn id(self, node: NodeId) -> u64 {
        let mark = match self {
            Self::Start => START,
            Self::End => END,
        };
        node.as_u64() | mark
    }

    /// The element whose edge the inline box with this id is, if it is one
    pub fn of_box(id: u64) -> Option<(NodeId, Self)> {
        let edge = if id & START != 0 {
            Self::Start
        } else if id & END != 0 {
            Self::End
        } else {
            return None;
        };
        Some((NodeId::from_u64(id & !(START | END)), edge))
    }
}

/// The lengths of one side of an inline element, in CSS pixels
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InlineEdgeLengths {
    pub margin: f32,
    pub border: f32,
    pub padding: f32,
}

impl InlineEdgeLengths {
    /// Those at the start or end of an element. Percentages count as nothing, as the width of the
    /// container isn't known when the text is prepared.
    pub fn new(style: &ComputedValues, edge: InlineEdge) -> Self {
        let is_left = (edge == InlineEdge::Start) == style.writing_mode.is_bidi_ltr();
        let (margins, padding) = (style.get_margin(), style.get_padding());
        let border = style.get_border();
        let zero = Length::new(0.0);
        let margin = |value: &style::values::computed::Margin| match value {
            GenericMargin::LengthPercentage(value) => value.resolve(zero).px(),
            _ => 0.0,
        };
        // The width of a border that isn't drawn is still that of the property.
        let border_width = |style: BorderStyle, width: &BorderSideWidth| {
            if style.none_or_hidden() {
                0.0
            } else {
                width.0.to_f32_px()
            }
        };
        if is_left {
            Self {
                margin: margin(&margins.margin_left),
                border: border_width(border.border_left_style, &border.border_left_width),
                padding: padding.padding_left.0.resolve(zero).px(),
            }
        } else {
            Self {
                margin: margin(&margins.margin_right),
                border: border_width(border.border_right_style, &border.border_right_width),
                padding: padding.padding_right.0.resolve(zero).px(),
            }
        }
    }

    /// The space that it takes up in a line. A line can't take any back.
    pub fn width(&self) -> f32 {
        (self.margin + self.border + self.padding).max(0.0)
    }
}

/// Keeps the text of an element together with its edges, which would be places to break lines at
/// like other boxes. After a space there still can be a break.
pub(crate) fn no_break_at_edges(context: parley::LineBreakContext) -> Option<bool> {
    const BOX: char = parley_web::INLINE_BOX_CHAR;
    let is_at_box = context.before == BOX || context.after == BOX;
    (is_at_box && !context.before.is_whitespace()).then_some(false)
}

/// Whether an element takes up space besides its content
pub(crate) fn has_edges(style: &ComputedValues) -> bool {
    use InlineEdge::{End, Start};
    [Start, End]
        .iter()
        .any(|edge| InlineEdgeLengths::new(style, *edge).width() > 0.0)
}

/// Whether there are letters that go from right to left, or marks that change the direction
pub(crate) fn has_rtl_text(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c,
            '\u{590}'..='\u{8ff}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{fefe}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}')
    })
}
