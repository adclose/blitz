//! What editing the content of `contenteditable` elements needs from the layout: where the
//! selection and its caret are. The editing itself is up to the script engine.

use blitz_traits::node_id::NodeId;
use parley::{Affinity, Cursor};

use crate::selection::TextSelection;
use crate::{BaseDocument, BoundingRect};

/// The width of a caret in CSS pixels
const CARET_WIDTH: f32 = 1.5;

impl BaseDocument {
    /// The selection of text outside of text inputs
    pub fn text_selection(&self) -> &TextSelection {
        &self.text_selection
    }

    /// Where the selection started and where it ends: elements with an inline layout, and offsets
    /// into its text
    pub fn text_selection_points(&self) -> Option<[(NodeId, usize); 2]> {
        let TextSelection { anchor, focus } = &self.text_selection;
        let resolve = |point: &crate::selection::SelectionEndpoint| {
            let lookup = |parent, index| self.find_anonymous_block_by_index(parent, index);
            let id = point.resolve_node_id(lookup)?;
            let is_in_document = self.get_node(id)?.flags.is_in_document();
            is_in_document.then_some((id, point.offset))
        };
        Some([resolve(anchor)?, resolve(focus)?])
    }

    /// The element with the focus, if its content can be edited
    pub fn focused_editable(&self) -> Option<NodeId> {
        let id = self.focus_node_id?;
        let is_control = self
            .get_node(id)?
            .element_data()
            .is_some_and(|element| element.text_input_data().is_some());
        (!is_control && self.is_node_contenteditable(id)).then_some(id)
    }

    /// Where the caret is shown: an element with an inline layout, and the offset into its text
    pub fn visible_caret(&self) -> Option<(NodeId, usize)> {
        let host = self.focused_editable()?;
        let [anchor, focus] = self.text_selection_points()?;
        let is_visible = anchor == focus
            && (focus.0 == host || self.composed_ancestors(focus.0).any(|id| id == host));
        is_visible.then_some(focus)
    }

    /// The box of a caret in the text of an inline layout, relative to the viewport
    pub fn caret_client_rect(&self, inline_root_id: NodeId, offset: usize) -> Option<BoundingRect> {
        let root = self.get_node(inline_root_id)?;
        let inline = root.element_data()?.inline_layout_data.as_ref()?;
        let layout = &inline.layout;
        let scale = f64::from(layout.scale());
        let (pos, _) = self.physical_unrounded_geometry(inline_root_id);
        let scroll = self.client_scroll_offset(root);
        let root_layout = root.unrounded_layout();
        let inset = root_layout.padding + root_layout.border;
        let caret = Cursor::from_byte_index(layout, offset, Affinity::Downstream)
            .geometry(layout, CARET_WIDTH);
        Some(BoundingRect {
            x: f64::from(pos.x + inset.left) - scroll.x + caret.x0 / scale,
            y: f64::from(pos.y + inset.top + inline.block_offset) - scroll.y + caret.y0 / scale,
            width: 0.0,
            height: (caret.y1 - caret.y0) / scale,
        })
    }
}
