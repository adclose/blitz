//! Container queries: styles that depend on the size of an ancestor. See
//! <https://drafts.csswg.org/css-conditional-5/#container-queries>.

use std::sync::atomic::{AtomicBool, Ordering};

use app_units::Au;
use blitz_traits::node_id::NodeId;
use style::invalidation::element::restyle_hints::RestyleHint;

use crate::BaseDocument;

/// How often styles and layout are resolved again if the sizes of containers have changed. Each
/// time can settle those in another container.
pub(crate) const MAX_PASSES: usize = 4;

/// Whether some stylesheet could have container queries or units
#[derive(Default)]
pub(crate) struct UsesContainers(AtomicBool);

impl UsesContainers {
    pub(crate) fn check_stylesheet(&self, css: &str) {
        const UNITS: [&str; 6] = ["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"];
        if css.contains("@container") || UNITS.iter().any(|unit| css.contains(unit)) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

impl BaseDocument {
    /// Remembers the sizes of all containers after a layout. Returns whether styles depend on one
    /// that has changed.
    pub(crate) fn update_containers(&mut self) -> bool {
        if !self.uses_containers.0.load(Ordering::Relaxed) {
            return false;
        }
        let mut changed: Vec<(NodeId, taffy::Size<Au>)> = Vec::new();
        for (id, node) in self.nodes.iter() {
            let Some(element) = node.element_data() else {
                continue;
            };
            let is_container = node.primary_styles().is_some_and(|style| {
                let container_type = style.get_box().get_container_type();
                container_type.is_size_container_type()
            });
            if !is_container {
                continue;
            }
            let layout = node.unrounded_layout();
            let edges = (layout.padding + layout.border).sum_axes();
            let size = taffy::Size {
                width: Au::from_f32_px((layout.size.width - edges.width).max(0.0)),
                height: Au::from_f32_px((layout.size.height - edges.height).max(0.0)),
            };
            if element.container_size != Some(size) {
                changed.push((id, size));
            }
        }
        for (id, size) in &changed {
            let node = &mut self.nodes[*id];
            if let Some(element) = node.element_data_mut() {
                element.container_size = Some(*size);
            }
            node.set_restyle_hint(RestyleHint::RESTYLE_DESCENDANTS);
        }
        !changed.is_empty()
    }
}
