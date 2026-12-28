//! Dragging and keyboard control of `<input type="range">`.

use blitz_traits::events::{BlitzInputEvent, BlitzKeyEvent, DomEventData};
use blitz_traits::time::Timestamp;
use keyboard_types::{Key, NamedKey};
use style::computed_values::direction::T as Direction;
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc as ServoArc;
use style::values::computed::image::Image;
use style::values::computed::{Color, Length, Size};
use style::values::specified::Appearance;
use stylo_taffy::CopyStyleGetters;

use crate::{BaseDocument, NodeId};

/// The radius of the thumb of an `<input type="range">` with a content box of the given size, in
/// CSS pixels
pub fn range_thumb_radius(width: f64, height: f64) -> f64 {
    (width.min(height) / 2.0).clamp(0.0, 8.0)
}

/// A part of a form control that a page has rules for
pub struct ControlPart {
    pub style: ServoArc<ComputedValues>,
    /// The size in CSS pixels, as far as it is set. Percentages are of the control.
    pub width: Option<f64>,
    pub height: Option<f64>,
}

impl BaseDocument {
    /// A part of a form control, if the page has rules for it that change how it looks
    pub fn control_part(&self, node_id: NodeId, pseudo: &PseudoElement) -> Option<ControlPart> {
        let style = self.lazy_pseudo_style(node_id, pseudo)?;
        let control = self.nodes[node_id].final_layout();
        let position = style.get_position();
        let resolve = |size: &Size, whole: f32| match size {
            Size::LengthPercentage(size) => {
                Some(f64::from(size.0.resolve(Length::new(whole)).px()))
            }
            _ => None,
        };
        let width = resolve(&position.width, control.content_box_width());
        let height = resolve(&position.height, control.content_box_height());
        let background = style.get_background();
        let border = style.get_border();
        let has_look = background.background_color != Color::TRANSPARENT_BLACK
            || background
                .background_image
                .0
                .iter()
                .any(|it| !matches!(it, Image::None))
            || !border.border_top_style.none_or_hidden();
        let is_styled = width.is_some() || height.is_some() || has_look;
        is_styled.then_some(ControlPart {
            style,
            width,
            height,
        })
    }

    /// The width and height of the thumb of an `<input type="range">`, in CSS pixels
    pub fn range_thumb_size(&self, node_id: NodeId) -> (f64, f64) {
        let layout = self.nodes[node_id].final_layout();
        let width = f64::from(layout.content_box_width());
        let height = f64::from(layout.content_box_height());
        let default = 2.0 * range_thumb_radius(width, height);
        // The browser draws the slider otherwise.
        let style = self.nodes[node_id].primary_styles();
        let is_plain = style.is_some_and(|style| style.slow_clone_appearance() == Appearance::None);
        let part = is_plain.then(|| self.control_part(node_id, &PseudoElement::SliderThumb));
        let part = part.flatten();
        let (own_width, own_height) = part.map_or((None, None), |it| (it.width, it.height));
        (own_width.unwrap_or(default), own_height.unwrap_or(default))
    }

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
        let radius = self.range_thumb_size(node_id).0 / 2.0;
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
            .filter(|element| !element.is_disabled())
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
