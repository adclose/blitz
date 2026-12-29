use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::FontFamily;
use parley_web::{CaseTransform, InlineBuilder};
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

/// The numbers of the items in a list
pub(super) struct Numbering {
    next: i64,
    step: i64,
}

impl Numbering {
    pub(super) fn new(doc: &BaseDocument, list: NodeId) -> Self {
        let element = doc.nodes[list].element_data();
        let element = element.filter(|element| element.name.local == local_name!("ol"));
        let Some(element) = element else {
            return Self { next: 1, step: 1 };
        };
        let start = element.attr_parsed::<i32>(local_name!("start"));
        let is_reversed = element.has_attr(local_name!("reversed"));
        Self {
            next: match start {
                Some(start) => start.into(),
                None if is_reversed => {
                    let children = doc.nodes[list].flat_children().iter();
                    children.filter(|id| is_list_item(doc, **id)).count() as i64
                }
                None => 1,
            },
            step: if is_reversed { -1 } else { 1 },
        }
    }
}

pub(super) fn collect_list_item_children(
    doc: &mut BaseDocument,
    numbering: &mut Numbering,
    node_id: NodeId,
) {
    let children = doc.nodes[node_id].flat_children().to_vec();
    for child in children.into_iter() {
        let is_item = is_list_item(doc, child);
        if is_item
            && let Some(element) = doc.nodes[child].element_data()
            && element.name.local == local_name!("li")
            && let Some(value) = element.attr_parsed::<i32>(local_name!("value"))
        {
            numbering.next = value.into();
        }
        // The marker also counts from zero.
        let layout = is_item.then(|| node_list_item_child(doc, child, numbering.next - 1));
        let layout = layout.flatten().map(Box::new);
        let has_marker = layout.is_some();
        // Unset marker in case it was previously set
        if let Some(element) = doc.nodes[child].element_data_mut() {
            element.list_item_data = layout;
        }
        if is_item {
            numbering.next += numbering.step;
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
