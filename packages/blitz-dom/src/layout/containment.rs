//! Size containment: the size of a box doesn't depend on its content. See
//! <https://drafts.csswg.org/css-contain-2/#containment-size>.

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use style::values::computed::{Contain, ContainIntrinsicSize, ContainerType};
use style::values::generics::position::PreferredRatio;
use taffy::{LayoutInput, Size};

use super::replaced::{
    IntrinsicSizes, ReplacedContext, compute_replaced_layout, is_replaced_element,
};
use super::{LayoutPassState, resolve_calc_value};

impl LayoutPassState<'_> {
    /// Gives a box with size containment the size that it would have without content.
    pub(crate) fn apply_size_containment(&self, id: NodeId, inputs: &mut LayoutInput) {
        let known = inputs.known_dimensions;
        if known.width.is_some() && known.height.is_some() {
            return;
        }
        let node = &self.nodes[id];
        let Some(style) = node.primary_styles() else {
            return;
        };
        let contain = stylo_taffy::convert::containment(&style);
        let container = style.get_box().container_type;
        let both = contain.contains(Contain::SIZE) || container.contains(ContainerType::SIZE);
        let inline = contain.contains(Contain::INLINE_SIZE)
            || container.contains(ContainerType::INLINE_SIZE);
        // Drop-downs still have room for their arrow.
        let is_replaced = node
            .element_data()
            .is_some_and(|element| is_replaced_element(&element.name.local));
        let is_special = (is_replaced && !both)
            || node
                .element_data()
                .is_some_and(|element| element.name.local == local_name!("select"));
        if !(both || inline) || is_special || node.is_anonymous() {
            return;
        }
        let position = style.get_position();
        let size_of = |size: &ContainIntrinsicSize| match size {
            ContainIntrinsicSize::None | ContainIntrinsicSize::AutoNone => 0.0,
            ContainIntrinsicSize::Length(length) | ContainIntrinsicSize::AutoLength(length) => {
                length.0.px()
            }
        };
        let mut size = Size {
            width: size_of(&position.contain_intrinsic_width),
            height: size_of(&position.contain_intrinsic_height),
        };
        if style.writing_mode.is_vertical() {
            size = Size {
                width: size.height,
                height: size.width,
            };
        }
        let ratio = match &position.aspect_ratio.ratio {
            // It is ignored for others with `auto`, but nothing else is known here.
            PreferredRatio::Ratio(ratio) if is_replaced => {
                let ratio = ratio.0.0 / ratio.1.0;
                (ratio.is_finite() && ratio > 0.0).then_some(ratio)
            }
            _ if is_replaced => {
                let attr = |name| node.element_data()?.attr_parsed::<f32>(name);
                let ratio = attr(local_name!("width")).zip(attr(local_name!("height")));
                ratio
                    .map(|(width, height)| width / height)
                    .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
            }
            _ => None,
        };
        let without_content = ReplacedContext {
            intrinsic_sizes: IntrinsicSizes {
                width: ratio.is_none().then_some(size.width),
                height: ratio.is_none().then_some(size.height),
                ratio,
            },
            default_object_size: size,
        };
        let style = node.layout_style();
        let size =
            compute_replaced_layout(*inputs, &style, resolve_calc_value, &without_content).size;
        if known.width.is_none() {
            inputs.known_dimensions.width = Some(size.width);
        }
        if both && known.height.is_none() {
            inputs.known_dimensions.height = Some(size.height);
        }
    }
}
