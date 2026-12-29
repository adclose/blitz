//! The corner that changes the size of a box with `resize`

use blitz_traits::events::BlitzPointerEvent;
use blitz_traits::node_id::NodeId;
use cursor_icon::CursorIcon;
use style::values::computed::{Overflow, Resize};
use taffy::{BoxSizing, CoreStyle as _, Size};

use crate::events::DragMode;
use crate::{BaseDocument, Node};

/// The width and height of the corner
const RESIZER_SIZE: f64 = 15.0;

/// A corner that is being dragged
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ResizeDragState {
    pub(crate) node_id: NodeId,
    axes: Size<bool>,
    /// The `width` and `height` when the drag has started
    size: Size<f32>,
    /// Where it has started
    x: f32,
    y: f32,
}

impl Node {
    /// The axes in which the user can change the size, if there is one
    pub fn resizable_axes(&self) -> Option<Size<bool>> {
        // Generated boxes have no size of their own to change.
        let style = self.primary_styles().filter(|_| !self.is_anonymous())?;
        let (width, height) = match style.slow_clone_resize() {
            Resize::None => return None,
            Resize::Both => (true, true),
            Resize::Horizontal => (true, false),
            Resize::Vertical => (false, true),
        };
        let is_text_area = self
            .data
            .is_element_with_tag_name(&markup5ever::local_name!("textarea"));
        let overflow = self.used_overflow();
        let is_clipped = overflow.x != Overflow::Visible || overflow.y != Overflow::Visible;
        let applies = (is_text_area || is_clipped) && !self.is_non_atomic_inline();
        applies.then_some(Size { width, height })
    }
}

impl BaseDocument {
    /// The box whose corner is at this position in the window, and in which axes it resizes
    fn resizer_at(&self, hit: Option<NodeId>, x: f32, y: f32) -> Option<(NodeId, Size<bool>)> {
        let mut next = hit;
        while let Some(node) = next.and_then(|id| self.nodes.get(id)) {
            if let Some(axes) = node.resizable_axes() {
                let rect = self.get_client_bounding_rect(node.id)?;
                let border = node.final_layout().border;
                let right = rect.x + rect.width - f64::from(border.right);
                let bottom = rect.y + rect.height - f64::from(border.bottom);
                let (x, y) = (f64::from(x), f64::from(y));
                if (right - RESIZER_SIZE..=right).contains(&x)
                    && (bottom - RESIZER_SIZE..=bottom).contains(&y)
                {
                    return Some((node.id, axes));
                }
            }
            next = node.flat_parent();
        }
        None
    }

    /// Starts dragging if there is a corner at the position.
    pub(crate) fn start_resizing(
        &mut self,
        hit: Option<NodeId>,
        event: &BlitzPointerEvent,
    ) -> bool {
        let (x, y) = (event.client_x(), event.client_y());
        let Some((node_id, axes)) = self.resizer_at(hit, x, y) else {
            return false;
        };
        let node = &self.nodes[node_id];
        let layout = node.final_layout();
        let size = match node.layout_style().box_sizing() {
            BoxSizing::BorderBox => layout.size,
            BoxSizing::ContentBox => {
                layout.size - layout.border.sum_axes() - layout.padding.sum_axes()
            }
        };
        self.drag_mode = DragMode::Resizing(ResizeDragState {
            node_id,
            axes,
            size,
            x,
            y,
        });
        true
    }

    pub(crate) fn continue_resizing(&mut self, state: ResizeDragState, event: &BlitzPointerEvent) {
        let ResizeDragState {
            node_id,
            axes,
            size,
            ..
        } = state;
        let width = (size.width + event.client_x() - state.x).max(0.0);
        let height = (size.height + event.client_y() - state.y).max(0.0);
        if axes.width {
            self.set_style_property(node_id, "width", &format!("{width}px"));
        }
        if axes.height {
            self.set_style_property(node_id, "height", &format!("{height}px"));
        }
        self.shell_provider.request_redraw();
    }

    /// The cursor over a corner, or while one is dragged
    pub(crate) fn resizer_cursor(&self) -> Option<CursorIcon> {
        let axes = match &self.drag_mode {
            DragMode::Resizing(state) => state.axes,
            _ => self.hovered_resizer?,
        };
        Some(match (axes.width, axes.height) {
            (true, false) => CursorIcon::EwResize,
            (false, true) => CursorIcon::NsResize,
            _ => CursorIcon::NwseResize,
        })
    }

    /// Notes whether the pointer is over a corner of `hit` or something around it.
    pub(crate) fn update_hovered_resizer(&mut self, hit: Option<NodeId>, x: f32, y: f32) {
        self.hovered_resizer = self.resizer_at(hit, x, y).map(|(_, axes)| axes);
    }
}
