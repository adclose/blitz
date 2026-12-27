//! Dragging and keyboard control of `<input type="range">`.

use blitz_traits::events::{BlitzInputEvent, BlitzKeyEvent, DomEventData};
use blitz_traits::time::Timestamp;
use keyboard_types::{Key, NamedKey};
use style::computed_values::direction::T as Direction;
use stylo_taffy::CopyStyleGetters;

use crate::{BaseDocument, NodeId, local_name};

/// The radius of the thumb of an `<input type="range">` with a content box of the given size, in
/// CSS pixels
pub fn range_thumb_radius(width: f64, height: f64) -> f64 {
    (width.min(height) / 2.0).clamp(0.0, 8.0)
}

impl BaseDocument {
    /// Set the value of an `<input type="range">`, or go back to its default value.
    pub fn set_range_input_value(&mut self, node_id: NodeId, value: Option<f64>) {
        let Some(element) = self
            .get_node_mut(node_id)
            .and_then(|node| node.element_data_mut())
        else {
            return;
        };
        let changed = match value.filter(|value| value.is_finite()) {
            Some(value) => element.set_range_input_value(value),
            None => element.reset_range_input_value(),
        };
        if changed {
            self.shell_provider.request_redraw();
        }
    }

    fn range_input_is_rtl(&self, node_id: NodeId) -> bool {
        self.nodes[node_id]
            .primary_styles()
            .is_some_and(|style| style.clone_direction() == Direction::Rtl)
    }

    /// Change the value as the user, firing an `input` event if that changes it.
    fn input_range_value(&mut self, node_id: NodeId, value: f64, timestamp: Timestamp) -> bool {
        let Some(element) = self.nodes[node_id].element_data_mut() else {
            return false;
        };
        if !element.set_range_input_value(value) {
            return false;
        }
        self.queue_range_event(node_id, DomEventData::Input, timestamp);
        self.shell_provider.request_redraw();
        true
    }

    fn queue_range_event(
        &mut self,
        node_id: NodeId,
        event: fn(BlitzInputEvent) -> DomEventData,
        timestamp: Timestamp,
    ) {
        if let Some(value) = self.nodes[node_id]
            .element_data()
            .and_then(|element| element.range_input_value())
        {
            let value = value.to_string();
            self.queue_ua_event(node_id, event(BlitzInputEvent { value }), timestamp);
        }
    }

    /// Move the thumb to a viewport-relative horizontal position in CSS pixels.
    pub(crate) fn drag_range_input_to(
        &mut self,
        node_id: NodeId,
        x: f32,
        timestamp: Timestamp,
    ) -> bool {
        let Some((min, max, _)) = self
            .get_node(node_id)
            .and_then(|node| node.element_data())
            .and_then(|element| element.range_input_limits())
        else {
            return false;
        };
        let Some(rect) = self.get_client_bounding_rect(node_id) else {
            return false;
        };
        let layout = self.nodes[node_id].final_layout();
        let left = f64::from(layout.border.left + layout.padding.left);
        let width = f64::from(layout.content_box_width());
        let height = f64::from(layout.content_box_height());
        let radius = range_thumb_radius(width, height);
        let track = width - 2.0 * radius;
        if track <= 0.0 {
            return false;
        }

        let fraction = ((f64::from(x) - rect.x - left - radius) / track).clamp(0.0, 1.0);
        let fraction = if self.range_input_is_rtl(node_id) {
            1.0 - fraction
        } else {
            fraction
        };
        self.input_range_value(node_id, min + fraction * (max - min), timestamp)
    }

    /// Fire the `change` event once the thumb is let go of, if the value is a different one.
    pub(crate) fn end_range_input_drag(
        &mut self,
        node_id: NodeId,
        initial_value: f64,
        timestamp: Timestamp,
    ) {
        let value = self
            .get_node(node_id)
            .and_then(|node| node.element_data())
            .and_then(|element| element.range_input_value());
        if value.is_some_and(|value| value != initial_value) {
            self.queue_range_event(node_id, DomEventData::Change, timestamp);
        }
    }

    pub(crate) fn handle_range_input_key(
        &mut self,
        node_id: NodeId,
        event: &BlitzKeyEvent,
        timestamp: Timestamp,
    ) {
        let Some(element) = self.nodes[node_id]
            .element_data()
            .filter(|element| !element.has_attr(local_name!("disabled")))
        else {
            return;
        };
        let (Some((min, max, step)), Some(value)) =
            (element.range_input_limits(), element.range_input_value())
        else {
            return;
        };
        let Key::Named(key) = &event.key else {
            return;
        };
        let step = step.unwrap_or((max - min) / 100.0);
        let page = ((max - min) / 10.0).max(step);
        let forward = if self.range_input_is_rtl(node_id) {
            -step
        } else {
            step
        };
        let value = match key {
            NamedKey::ArrowRight => value + forward,
            NamedKey::ArrowLeft => value - forward,
            NamedKey::ArrowUp => value + step,
            NamedKey::ArrowDown => value - step,
            NamedKey::PageUp => value + page,
            NamedKey::PageDown => value - page,
            NamedKey::Home => min,
            NamedKey::End => max,
            _ => return,
        };
        if self.input_range_value(node_id, value, timestamp) {
            self.queue_range_event(node_id, DomEventData::Change, timestamp);
        }
    }
}
