//! The box of an `<img>` that couldn't be loaded, with an icon and its `alt` text

use blitz_traits::node_id::NodeId;
use taffy::{CoreStyle as _, LayoutInput, LayoutOutput, ResolveOrZero as _, RunMode, Size};

use super::replaced::{IntrinsicSizes, ReplacedContext, compute_replaced_layout};
use super::{LayoutPassState, resolve_calc_value};

const ICON_SIZE: f32 = 16.0;

impl LayoutPassState<'_> {
    pub(crate) fn compute_broken_image_layout(
        &mut self,
        id: NodeId,
        inputs: LayoutInput,
    ) -> LayoutOutput {
        let node = &mut self.nodes[id];
        let has_text = node
            .element_data()
            .and_then(|element| element.broken_image_text())
            .is_some_and(|text| !text.is_empty());
        let element = node.element_data_mut().unwrap();
        let text = element.inline_layout_data.as_mut().unwrap();
        let scale = text.layout.scale();
        text.layout.break_all_lines(None);
        let width = match has_text {
            true => text.layout.width() / scale,
            false => ICON_SIZE,
        };
        let height = (text.layout.height() / scale).max(ICON_SIZE);
        let context = ReplacedContext {
            intrinsic_sizes: IntrinsicSizes {
                width: Some(width),
                height: Some(height),
                ratio: None,
            },
            default_object_size: Size::ZERO,
        };
        let style = self.nodes[id].layout_style();
        let basis = inputs.parent_size.width;
        let edges = style.padding().resolve_or_zero(basis, resolve_calc_value)
            + style.border().resolve_or_zero(basis, resolve_calc_value);
        let mut output = compute_replaced_layout(inputs, &style, resolve_calc_value, &context);
        drop(style);

        let element = self.nodes[id].element_data_mut().unwrap();
        let text = element.inline_layout_data.as_mut().unwrap();
        let available = output.size.width - edges.horizontal_axis_sum();
        if inputs.run_mode == RunMode::PerformLayout && available < width {
            text.layout.break_all_lines(Some(available * scale));
        }
        if let Some(line) = text.layout.get(0).filter(|_| has_text) {
            let baseline = edges.top + line.metrics().baseline / scale;
            output.baselines.first = Some(baseline);
        }
        output
    }
}
