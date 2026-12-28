//! Size containment: the size of a box doesn't depend on its content. See
//! <https://drafts.csswg.org/css-contain-2/#containment-size>.

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use style::values::computed::{Contain, ContainerType};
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
        let box_style = style.get_box();
        let (contain, container) = (box_style.contain, box_style.container_type);
        let both = contain.contains(Contain::SIZE) || container.contains(ContainerType::SIZE);
        let inline = contain.contains(Contain::INLINE_SIZE)
            || container.contains(ContainerType::INLINE_SIZE);
        // Drop-downs still have room for their arrow.
        let is_special = node.element_data().is_some_and(|element| {
            let tag = &element.name.local;
            is_replaced_element(tag) || *tag == local_name!("select")
        });
        if !(both || inline) || is_special || node.is_anonymous() {
            return;
        }
        let without_content = ReplacedContext {
            intrinsic_sizes: IntrinsicSizes {
                width: Some(0.0),
                height: Some(0.0),
                ratio: None,
            },
            default_object_size: Size::ZERO,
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
