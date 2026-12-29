//! The captions of a table. They are above and below its grid, and belong to its box, but not to
//! what its borders and background are around.

use blitz_traits::node_id::NodeId;
use taffy::{
    AvailableSpace, CoreStyle as _, LayoutInput, LayoutOutput, LayoutPartialTree as _,
    MaybeResolve as _, RequestedAxis, ResolveOrZero as _, RunMode, Size, SizingMode,
};

use super::TableTreeWrapper;
use crate::layout::{resolve_calc_value, taffy_node_id};

#[derive(Debug, Clone, Copy)]
pub(super) struct Caption {
    pub node_id: NodeId,
    pub is_below: bool,
}

/// The heights of all captions above and of all those below the grid
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct CaptionHeights {
    pub above: f32,
    pub below: f32,
}

impl TableTreeWrapper<'_, '_> {
    /// The width that the captions need. The table is at least as wide.
    pub(super) fn captions_min_width(&mut self) -> f32 {
        let mut width: f32 = 0.0;
        for index in 0..self.ctx.captions.len() {
            let node_id = self.ctx.captions[index].node_id;
            let margin = self.margin_of(node_id, 0.0);
            let inputs = LayoutInput {
                known_dimensions: Size::NONE,
                known_dimensions_are_definite: Size {
                    width: true,
                    height: true,
                },
                parent_size: Size::NONE,
                available_space: Size {
                    width: AvailableSpace::MinContent,
                    height: AvailableSpace::MaxContent,
                },
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Horizontal,
                run_mode: RunMode::ComputeSize,
                vertical_margins_are_collapsible: taffy::Line::FALSE,
            };
            let output = self
                .doc
                .compute_child_layout(taffy_node_id(node_id), inputs);
            width = width.max(output.size.width + margin.left + margin.right);
        }
        width
    }

    fn margin_of(&self, node_id: NodeId, width: f32) -> taffy::Rect<f32> {
        let style = self.doc.nodes[node_id].layout_style();
        style
            .margin()
            .resolve_or_zero(Some(width), resolve_calc_value)
    }

    /// If the height of the whole table is known, but not that of its grid, leaves out the
    /// captions as they were laid out before.
    fn caption_heights(&mut self, inputs: LayoutInput, table_width: f32) -> CaptionHeights {
        let mut heights = CaptionHeights::default();
        for index in 0..self.ctx.captions.len() {
            let caption = self.ctx.captions[index];
            let height = self.lay_out_caption(caption, inputs, table_width, None);
            if caption.is_below {
                heights.below += height;
            } else {
                heights.above += height;
            }
        }
        heights
    }

    /// Lays out a caption, at this position if there is one. Returns its height with margins.
    fn lay_out_caption(
        &mut self,
        caption: Caption,
        inputs: LayoutInput,
        table_width: f32,
        position: Option<f32>,
    ) -> f32 {
        let node_id = taffy_node_id(caption.node_id);
        let style = self.doc.nodes[caption.node_id].layout_style();
        let raw_margin = style.margin();
        let margin = raw_margin.resolve_or_zero(Some(table_width), resolve_calc_value);
        let padding = style
            .padding()
            .resolve_or_zero(Some(table_width), resolve_calc_value);
        let border = style
            .border()
            .resolve_or_zero(Some(table_width), resolve_calc_value);
        let available = (table_width - margin.left - margin.right).max(0.0);
        let has_width = !style.size().width.is_auto();
        let max_width = style
            .max_size()
            .width
            .maybe_resolve(Some(table_width), resolve_calc_value);
        drop(style);
        let width = available.min(max_width.unwrap_or(f32::INFINITY));
        let output = self.doc.compute_child_layout(
            node_id,
            LayoutInput {
                known_dimensions: Size {
                    width: (!has_width).then_some(width),
                    height: None,
                },
                known_dimensions_are_definite: Size {
                    width: true,
                    height: true,
                },
                parent_size: Size {
                    width: Some(table_width),
                    height: None,
                },
                available_space: Size {
                    width: AvailableSpace::Definite(available),
                    height: AvailableSpace::MaxContent,
                },
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Both,
                run_mode: match position {
                    Some(_) => RunMode::PerformLayout,
                    None => RunMode::ComputeSize,
                },
                vertical_margins_are_collapsible: taffy::Line::FALSE,
            },
        );
        if let Some(y) = position {
            let free = (available - output.size.width).max(0.0);
            let x = match (raw_margin.left.is_auto(), raw_margin.right.is_auto()) {
                (true, true) => free / 2.0,
                (true, false) => free,
                _ => margin.left,
            };
            let layout = taffy::Layout {
                location: taffy::Point {
                    x,
                    y: y + margin.top,
                },
                size: output.size,
                scrollable_overflow_rect: output.scrollable_overflow_rect,
                padding,
                border,
                margin,
                ..taffy::Layout::new()
            };
            self.doc.set_unrounded_layout(node_id, &layout);
        }
        debug_assert!(inputs.run_mode != RunMode::PerformHiddenLayout);
        output.size.height + margin.top + margin.bottom
    }

    /// Lays out the grid between the captions.
    pub(crate) fn compute_layout(
        &mut self,
        node_id: taffy::NodeId,
        mut inputs: LayoutInput,
    ) -> LayoutOutput {
        self.style_override = self.auto_layout_style(inputs);
        let quirky_height = self.doc.nodes[crate::dom_node_id(node_id)]
            .primary_styles()
            .and_then(|style| {
                self.doc.nodes[crate::dom_node_id(node_id)]
                    .quirky_heights(&style)
                    .height
            });
        if let Some(height) = quirky_height {
            // Tables are at least as high as their rows.
            let style = self.style_override.take();
            let mut style = style.unwrap_or_else(|| self.ctx.style.clone());
            style.size.height = taffy::style_helpers::auto();
            style.min_size.height = taffy::style_helpers::length(height);
            self.style_override = Some(style);
        }
        if self.ctx.captions.is_empty() {
            return taffy::compute_grid_layout(self, node_id, inputs);
        }
        // A height that isn't from the style, like that of a flex item, is for all together.
        if let (Some(height), Some(width)) = (
            inputs.known_dimensions.height,
            inputs.known_dimensions.width,
        ) && self.ctx.style.size.height.is_auto()
        {
            let heights = self.caption_heights(inputs, width);
            inputs.known_dimensions.height =
                Some((height - heights.above - heights.below).max(0.0));
        }
        let mut output = taffy::compute_grid_layout(self, node_id, inputs);
        let width = output.size.width;
        let heights = self.caption_heights(inputs, width);
        let grid_height = output.size.height;
        output.size.height += heights.above + heights.below;
        let baselines = &mut output.baselines;
        for baseline in [&mut baselines.first, &mut baselines.last] {
            *baseline = baseline.map(|baseline| baseline + heights.above);
        }
        let overflow = &mut output.scrollable_overflow_rect;
        *overflow = taffy::ScrollableOverflow::new(
            taffy::Rect {
                left: 0.0,
                top: 0.0,
                right: overflow.right().max(width),
                bottom: (overflow.bottom() + heights.above).max(output.size.height),
            },
            overflow.is_reversed(),
        );
        if inputs.run_mode != RunMode::PerformLayout {
            return output;
        }

        let mut above = 0.0;
        let mut below = heights.above + grid_height;
        for index in 0..self.ctx.captions.len() {
            let caption = self.ctx.captions[index];
            let position = if caption.is_below {
                &mut below
            } else {
                &mut above
            };
            *position += self.lay_out_caption(caption, inputs, width, Some(*position));
        }
        for cell in &self.ctx.cells {
            let layout = self.doc.nodes[cell.node_id].unrounded_layout_mut();
            layout.location.y += heights.above;
        }
        *self.ctx.caption_heights.borrow_mut() = heights;
        output
    }
}
