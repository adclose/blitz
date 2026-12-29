use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::FontFamily;
use parley_web::{CaseTransform, InlineBuilder};
use style::Atom;
use style::computed_values::list_style_type::T as ListStyleType;
use style::{
    computed_values::list_style_position::T as ListStylePosition, counter_style::CounterStyle,
};
use stylo_taffy::CopyStyleGetters;

use super::counter_style::CounterStyles;
use crate::{
    BaseDocument,
    node::{ListItemLayout, ListItemLayoutPosition, Marker},
    text::parley::stylo_to_parley,
};

pub(super) const BULLET_FONT_FAMILY: &str = "Bullet, monospace, sans-serif";

/// The numbers of the items in a list: its `list-item` counter
/// <https://drafts.csswg.org/css-lists-3/#list-item-counter>
pub(super) struct Numbering {
    value: i64,
    step: i64,
}

/// What an item does to the counter
struct Change {
    increment: Option<i64>,
    set: Option<i64>,
}

impl Change {
    fn of(doc: &BaseDocument, item: NodeId) -> Self {
        let node = &doc.nodes[item];
        let element = node.element_data();
        let li = element.filter(|element| element.name.local == local_name!("li"));
        let mut change = Self {
            increment: None,
            set: li
                .and_then(|li| li.attr_parsed::<i32>(local_name!("value")))
                .map(i64::from),
        };
        let Some(style) = node.primary_styles() else {
            return change;
        };
        let is_list_item = |name: &Atom| **name == *"list-item";
        let counters = style.get_counters();
        for pair in counters.counter_increment.iter() {
            if is_list_item(&pair.name.0) {
                *change.increment.get_or_insert(0) += i64::from(pair.value);
            }
        }
        for pair in counters.counter_set.iter() {
            if is_list_item(&pair.name.0) {
                change.set = Some(pair.value.into());
            }
        }
        change
    }
}

impl Numbering {
    pub(super) fn new(doc: &BaseDocument, list: NodeId) -> Self {
        let node = &doc.nodes[list];
        let element = node.element_data();
        let element = element.filter(|element| element.name.local == local_name!("ol"));
        let start = element.and_then(|it| it.attr_parsed::<i32>(local_name!("start")));
        // The default style of lists has one that is zero or `reversed()`.
        let style = node.primary_styles();
        let reset = style.as_ref().and_then(|style| {
            let resets = style.get_counters().counter_reset.iter();
            let mut resets = resets.filter(|pair| *pair.name.0 == *"list-item");
            resets.next_back()
        });
        let is_reversed = reset.is_some_and(|reset| reset.is_reversed);
        let step = if is_reversed { -1 } else { 1 };
        let value = match (reset.map(|reset| reset.value), start) {
            (None | Some(0 | i32::MIN), Some(start)) => i64::from(start) - step,
            (Some(i32::MIN), None) if is_reversed => reversed_start(doc, list),
            (value, _) => value.unwrap_or(0).into(),
        };
        Self { value, step }
    }

    /// The number of this child of the list, or of what is after it if it has none
    fn next(&mut self, doc: &BaseDocument, child: NodeId) -> i64 {
        let change = Change::of(doc, child);
        let step = if is_list_item(doc, child) {
            self.step
        } else {
            0
        };
        self.value += change.increment.unwrap_or(step);
        self.value = change.set.unwrap_or(self.value);
        self.value
    }
}

/// Where a list that counts down starts, so that its last item is the first
/// <https://drafts.csswg.org/css-lists-3/#instantiating-reversed-counters>
fn reversed_start(doc: &BaseDocument, list: NodeId) -> i64 {
    let (mut start, mut last) = (0, 0);
    let mut stack: Vec<NodeId> = doc.nodes[list].flat_children().to_vec();
    stack.reverse();
    while let Some(id) = stack.pop() {
        let change = Change::of(doc, id);
        let is_item = is_list_item(doc, id);
        let decrement = -change.increment.unwrap_or(if is_item { -1 } else { 0 });
        if decrement != 0 {
            start += decrement;
            last = decrement;
        }
        if let Some(value) = change.set {
            // Without a step of its own there is one like before.
            return start + value + if decrement == 0 { last } else { 0 };
        }
        if is_item {
            stack.extend(doc.nodes[id].flat_children().iter().rev());
        }
    }
    start + last
}

pub(super) fn collect_list_item_children(
    doc: &mut BaseDocument,
    numbering: &mut Numbering,
    node_id: NodeId,
) {
    let children = doc.nodes[node_id].flat_children().to_vec();
    for child in children.into_iter() {
        // The marker counts from zero.
        let index = numbering.next(doc, child) - 1;
        let layout = match is_list_item(doc, child) {
            true => node_list_item_child(doc, child, index).map(Box::new),
            false => None,
        };
        let has_marker = layout.is_some();
        // Unset marker in case it was previously set
        if let Some(element) = doc.nodes[child].element_data_mut() {
            element.list_item_data = layout;
        }
        if has_marker {
            collect_list_item_children(doc, numbering, child);
        }
    }
}

/// Whether this is an item of the list around it (`li`s have `display: list-item`)
fn is_list_item(doc: &BaseDocument, node_id: NodeId) -> bool {
    let node = &doc.nodes[node_id];
    node.primary_styles()
        .is_some_and(|style| style.get_box().display.is_list_item())
        // Lists in it have numbers of their own.
        && !node.element_data().is_some_and(|element| {
            matches!(element.name.local, local_name!("ol") | local_name!("ul"))
        })
}

// The marker of an item
fn node_list_item_child(
    doc: &mut BaseDocument,
    child_id: NodeId,
    index: i64,
) -> Option<ListItemLayout> {
    let node = &doc.nodes[child_id];

    let styles = node.primary_styles().unwrap();
    let list_style_type = styles.get_list_style_type();
    let list_style_position = styles.clone_list_style_position();
    let guard = doc.guard.read();
    let counter_styles = CounterStyles {
        stylist: doc.custom_counter_stylist(),
        guard: &guard,
    };
    let marker = marker_for_style(&counter_styles, list_style_type, index)?;
    let is_custom = match &list_style_type.0 {
        CounterStyle::Name(name) => counter_styles.has_rule(&name.0),
        _ => false,
    };
    drop(guard);

    let position = match list_style_position {
        ListStylePosition::Inside => ListItemLayoutPosition::Inside,
        ListStylePosition::Outside => {
            let mut parley_style = stylo_to_parley::style(child_id, &styles);
            // The UA stylesheet gives `::marker` `white-space: pre` (CSS Lists 3
            // §3.1). Without it the builder collapses the trailing space of
            // "1. " away and an outside marker ends flush against the item text.
            parley_style.white_space_collapse = parley::WhiteSpaceCollapse::Preserve;

            if let Some(font_family) = font_for_bullet_style(list_style_type).filter(|_| !is_custom)
            {
                parley_style.font_family = font_family;
            }

            let mut font_ctx = doc.font_ctx.lock().unwrap();
            let runs = doc
                .layout_ctx
                .style_run_builder(&mut font_ctx, doc.viewport.scale(), true);
            let mut builder = InlineBuilder::new(
                runs,
                &mut doc.inline_scratch,
                parley_style,
                CaseTransform::NONE,
                String::new(),
            );
            let marker_id = child_id.as_u64();
            match &marker {
                Marker::Char(char) => {
                    let mut buf = [0u8; 4];
                    builder.push_generated_text(marker_id, char.encode_utf8(&mut buf));
                }
                Marker::String(str) => builder.push_generated_text(marker_id, str),
            };

            let mut layout = parley::Layout::new();
            builder.build_into(&mut layout);
            let width = layout.calculate_content_widths().max;
            layout.break_all_lines(Some(width));

            ListItemLayoutPosition::Outside(Box::new(layout))
        }
    };

    Some(ListItemLayout {
        marker,
        position,
        content_box_subpixel_offset: taffy::Point::ZERO,
    })
}

// Determine the marker to render for a given list style type
fn marker_for_style(
    counter_styles: &CounterStyles,
    list_style_type: &ListStyleType,
    index: i64,
) -> Option<Marker> {
    let style = &list_style_type.0;
    let bullet = match style {
        CounterStyle::None => return None,
        CounterStyle::Name(name) if !counter_styles.has_rule(&name.0) => match &*name.0 {
            "disc" => Some('•'),
            "circle" => Some('◦'),
            "square" => Some('▪'),
            "disclosure-open" => Some('▾'),
            "disclosure-closed" => Some('▸'),
            _ => None,
        },
        _ => None,
    };
    Some(match bullet {
        Some(bullet) => Marker::Char(bullet),
        None => Marker::String(counter_styles.marker(style, index + 1)),
    })
}

// Override the font to our specific bullet font when rendering bullets
fn font_for_bullet_style(list_style_type: &ListStyleType) -> Option<FontFamily<'static>> {
    if list_style_type.0.is_bullet() {
        return Some(BULLET_FONT_FAMILY.into());
    }

    None
}

#[cfg(test)]
mod tests {
    use crate::node::Marker;
    use style::{
        Atom,
        counter_style::CounterStyle,
        values::{CustomIdent, computed::ListStyleType},
    };

    fn marker_for_style(style: &ListStyleType, index: i64) -> Option<Marker> {
        let lock = style::shared_lock::SharedRwLock::new();
        let styles = super::CounterStyles {
            stylist: None,
            guard: &lock.read(),
        };
        super::marker_for_style(&styles, style, index)
    }

    fn list_style(s: &str) -> ListStyleType {
        ListStyleType(CounterStyle::Name(CustomIdent(Atom::from(s))))
    }

    #[test]
    fn test_marker_for_disc() {
        let result = marker_for_style(&ListStyleType::disc(), 0);
        assert_eq!(result, Some(Marker::Char('•')));
    }

    #[test]
    fn test_marker_for_decimal() {
        let result_1 = marker_for_style(&list_style("decimal"), 0);
        let result_2 = marker_for_style(&list_style("decimal"), 1);
        assert_eq!(result_1, Some(Marker::String("1. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("2. ".to_string())));
    }

    #[test]
    fn test_nonpositive_list_markers() {
        for style in ["decimal", "lower-alpha", "upper-alpha"] {
            assert_eq!(
                marker_for_style(&list_style(style), -1),
                Some(Marker::String("0. ".into()))
            );
            assert_eq!(
                marker_for_style(&list_style(style), -3),
                Some(Marker::String("-2. ".into()))
            );
        }
    }

    #[test]
    fn test_marker_for_decimal_leading_zero() {
        let style = list_style("decimal-leading-zero");
        for (index, expected) in [(0, "01. "), (8, "09. "), (9, "10. "), (99, "100. ")] {
            assert_eq!(
                marker_for_style(&style, index),
                Some(Marker::String(expected.into()))
            );
        }
    }

    #[test]
    fn test_marker_for_lower_alpha() {
        let result_1 = marker_for_style(&list_style("lower-alpha"), 0);
        let result_2 = marker_for_style(&list_style("lower-alpha"), 1);
        let result_extended_1 = marker_for_style(&list_style("lower-alpha"), 26);
        let result_extended_2 = marker_for_style(&list_style("lower-alpha"), 27);
        assert_eq!(result_1, Some(Marker::String("a. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("b. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("aa. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("ab. ".to_string())));
    }

    #[test]
    fn test_marker_for_upper_alpha() {
        let result_1 = marker_for_style(&list_style("upper-alpha"), 0);
        let result_2 = marker_for_style(&list_style("upper-alpha"), 1);
        let result_extended_1 = marker_for_style(&list_style("upper-alpha"), 26);
        let result_extended_2 = marker_for_style(&list_style("upper-alpha"), 27);
        assert_eq!(result_1, Some(Marker::String("A. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("B. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("AA. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("AB. ".to_string())));
    }
}
