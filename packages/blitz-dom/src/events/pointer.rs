use blitz_traits::node_id::NodeId;
use std::collections::VecDeque;
use std::time::Duration;
use stylo_taffy::CopyStyleGetters;

use blitz_traits::{
    events::{
        BlitzInputEvent, BlitzPointerEvent, BlitzPointerId, DomEventData, MouseEventButton,
        MouseEventButtons, Point, PointerCoords, PointerDetails, PointerKind,
    },
    navigation::{NavigationOptions, NavigationTarget},
    time::Timestamp,
};
use markup5ever::{LocalName, local_name};
use style::values::computed::{Overflow, TouchAction, UserSelect};
use style_dom::ElementState;
use taffy::AbsoluteAxis;

use keyboard_types::Modifiers;

use crate::{
    BaseDocument, FocusSource,
    events::resizer::ResizeDragState,
    node::{ElementData, ScrollbarRef, SpecialElementData},
    scrolling::{FlingState, ScrollAnimationState},
    validity::input_type,
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PanState {
    pub(crate) target: NodeId,
    pub(crate) last_x: f32,
    pub(crate) last_y: f32,
    /// Whether horizontal panning is permitted by the `touch-action` property.
    pub(crate) allow_x: bool,
    /// Whether vertical panning is permitted by the `touch-action` property.
    pub(crate) allow_y: bool,
    pub(crate) samples: VecDeque<PanSample>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PanSample {
    pub(crate) time: Timestamp,
    pub(crate) dx: f32,
    pub(crate) dy: f32,
}

/// Only pointer movement within this long before a touch is released contributes to the
/// velocity of the resulting fling.
const FLING_SAMPLE_WINDOW: Duration = Duration::from_millis(100);

/// Two clicks within this long of each other (and close enough together) count as a
/// double click.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScrollbarDragState {
    /// The thumb being dragged
    pub(crate) scrollbar: ScrollbarRef,
    /// Last pointer position along the drag axis, in page coordinates
    pub(crate) last_pos: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DragMode {
    /// We are not currently dragging
    None,
    /// Waiting for selectstart's default action.
    PendingSelection { x: f32, y: f32 },
    /// We are currently dragging a selection (probably mouse)
    Selecting,
    /// Selectstart was canceled; this drag cannot select until release.
    SelectionCancelled,
    /// We are currently panning the document with a drag (probably touch)
    Panning(PanState),
    /// We are currently dragging a scrollbar thumb
    ScrollbarDrag(ScrollbarDragState),
    /// We are currently dragging the corner of a box with `resize`
    Resizing(ResizeDragState),
    /// We are currently dragging the thumb of an `<input type="range">`
    RangeInput {
        node_id: NodeId,
        /// The value before the drag
        initial_value: f64,
    },
}

impl DragMode {
    pub(crate) fn take(&mut self) -> DragMode {
        std::mem::replace(self, DragMode::None)
    }
}

impl PanState {
    fn update(&mut self, time: Timestamp, screen_x: f32, screen_y: f32) -> (f64, f64) {
        // Constrain panning to the axes permitted by the `touch-action` property. Positions are
        // still tracked on both axes so that deltas remain correct after a disallowed movement.
        let dx = if self.allow_x {
            (screen_x - self.last_x) as f64
        } else {
            0.0
        };
        let dy = if self.allow_y {
            (screen_y - self.last_y) as f64
        } else {
            0.0
        };
        self.last_x = screen_x;
        self.last_y = screen_y;

        self.samples.push_back(PanSample {
            time,
            // TODO: account for scroll delta not applied due to clamping
            dx: dx as f32,
            dy: dy as f32,
        });

        // Remove samples older than the fling window
        let is_stale = |sample: &PanSample| (time - sample.time) > FLING_SAMPLE_WINDOW;
        if self.samples.len() > 50 && is_stale(self.samples.front().unwrap()) {
            let idx = self.samples.partition_point(is_stale);
            // FIXME: use truncate_front once stable
            for _ in 0..idx {
                self.samples.pop_front();
            }
        }

        (dx, dy)
    }

    fn generate_fling(&self, time: Timestamp) -> Option<FlingState> {
        // Generate "fling"
        if let Some(last_sample) = self.samples.back()
            && time >= last_sample.time
            && (time - last_sample.time) < FLING_SAMPLE_WINDOW
        {
            let idx = self
                .samples
                .partition_point(|sample| (time - sample.time) > FLING_SAMPLE_WINDOW);

            // Compute pan_time (in ms). Will always be <= the fling window as we ignore
            // samples older than that.
            let pan_start_time = self.samples[idx].time;
            let pan_time = (time - pan_start_time).as_secs_f64() * 1000.0;

            // Avoid division by 0
            if pan_time > 0.0 {
                let (pan_x, pan_y) = self
                    .samples
                    .iter()
                    .skip(idx)
                    .fold((0.0, 0.0), |(dx, dy), sample| {
                        (dx + sample.dx as f64, dy + sample.dy as f64)
                    });

                let x_velocity = if pan_x.abs() > pan_y.abs() {
                    pan_x / pan_time
                } else {
                    0.0
                };

                let y_velocity = if pan_y.abs() > pan_x.abs() {
                    pan_y / pan_time
                } else {
                    0.0
                };

                return Some(FlingState {
                    target: self.target,
                    last_seen_time: time,
                    x_velocity: x_velocity * 2.0,
                    y_velocity: y_velocity * 2.0,
                });
            }
        }

        None
    }
}

/// Compute which axes a touch pan gesture starting on `node_id` is allowed to scroll, according to
/// the `touch-action` property.
///
/// Per the Pointer Events spec the effective behaviour is the intersection of the `touch-action`
/// values of the target and its ancestors up to and including the nearest ancestor that implements
/// the pan (the nearest scroll container which can actually scroll on that axis), so the walk stops
/// per-axis at that scroller: `touch-action` values on elements *above* it do not restrict pans it
/// handles. `touch-action: none` blocks panning entirely, `pan-x`/`pan-y` restrict it to a single
/// axis, and `auto` / `manipulation` permit both.
fn touch_action_pan_axes(doc: &BaseDocument, node_id: NodeId) -> (bool, bool) {
    let pan_x_flags = TouchAction::AUTO | TouchAction::MANIPULATION | TouchAction::PAN_X;
    let pan_y_flags = TouchAction::AUTO | TouchAction::MANIPULATION | TouchAction::PAN_Y;

    let mut allow_x = true;
    let mut allow_y = true;
    // Whether the nearest scroller for the axis has been reached (its own `touch-action` counts,
    // but its ancestors' do not).
    let mut done_x = false;
    let mut done_y = false;
    let mut current = Some(node_id);
    while let Some(id) = current {
        let node = &doc.nodes[id];
        if let Some(style) = node.primary_styles() {
            let touch_action = style.clone_touch_action();
            if !done_x {
                allow_x &= touch_action.intersects(pan_x_flags);
            }
            if !done_y {
                allow_y &= touch_action.intersects(pan_y_flags);
            }

            let scrolls_x = matches!(node.used_overflow().x, Overflow::Scroll | Overflow::Auto)
                && node.scroll_width() > node.client_width();
            let scrolls_y = matches!(node.used_overflow().y, Overflow::Scroll | Overflow::Auto)
                && node.scroll_height() > node.client_height();
            done_x |= scrolls_x;
            done_y |= scrolls_y;

            if (done_x || !allow_x) && (done_y || !allow_y) {
                break;
            }
        }
        current = node.flat_parent();
    }

    (allow_x, allow_y)
}

pub(crate) fn handle_pointermove(
    doc: &mut BaseDocument,
    target: NodeId,
    event: &BlitzPointerEvent,
    timestamp: Timestamp,
) -> bool {
    let (x, y) = (event.client_x(), event.client_y());
    let buttons = event.buttons;

    let mut changed = doc.set_pointer_hover_to(event.id, x, y);

    // Check if we've moved enough to be considered a selection drag (2px threshold).
    // A captured pointer is being dragged by the application, so it doesn't select text.
    if buttons != MouseEventButtons::None
        && doc.drag_mode == DragMode::None
        && doc.pointer_capture_target(event.id).is_none()
    {
        let dx = event.page_x() - doc.mousedown_position.x;
        let dy = event.page_y() - doc.mousedown_position.y;
        if dx.abs() > 2.0 || dy.abs() > 2.0 {
            match event.id.kind() {
                PointerKind::Mouse | PointerKind::Pen => {
                    let selection_target = doc.mousedown_node_id.filter(|&id| {
                        let node = &doc.nodes[id];
                        !node.element_data().is_some_and(|el| {
                            matches!(el.special_data, SpecialElementData::TextInput(_))
                        }) && node
                            .primary_styles()
                            .is_some_and(|style| style.clone_user_select() == UserSelect::Auto)
                            && node.flat_parent().is_some_and(|parent| {
                                doc.nodes[parent].primary_styles().is_some_and(|style| {
                                    style.clone_user_select() != UserSelect::None
                                })
                            })
                    });
                    if let Some(target) = selection_target {
                        doc.drag_mode = DragMode::PendingSelection { x, y };
                        doc.queue_ua_event_front(target, DomEventData::SelectStart, timestamp);
                    }
                }
                PointerKind::Finger => {
                    let (allow_x, allow_y) = touch_action_pan_axes(doc, target);
                    // If `touch-action` forbids panning on both axes (e.g. `touch-action: none`)
                    // there is nothing to scroll, so don't enter the panning drag mode.
                    if allow_x || allow_y {
                        doc.drag_mode = DragMode::Panning(PanState {
                            target,
                            last_x: event.screen_x(),
                            last_y: event.screen_y(),
                            allow_x,
                            allow_y,
                            samples: VecDeque::with_capacity(200),
                        });
                    }
                }
            }
        }
    }

    if let DragMode::Panning(state) = &mut doc.drag_mode {
        let target = state.target;
        let (dx, dy) = state.update(timestamp, event.screen_x(), event.screen_y());

        let has_changed = doc.scroll_chain_by(Some(target), dx, dy, timestamp);
        return has_changed;
    }

    if let DragMode::ScrollbarDrag(state) = &mut doc.drag_mode {
        let ScrollbarRef { node_id, axis } = state.scrollbar;
        let pos = match axis {
            AbsoluteAxis::Horizontal => event.page_x(),
            AbsoluteAxis::Vertical => event.page_y(),
        };
        let delta_px = (pos - state.last_pos) as f64;
        state.last_pos = pos;

        // Thumb px -> content px. scroll_by uses wheel-delta semantics
        // (positive delta decreases the offset), so negate.
        let ratio = doc.nodes[node_id].scrollbar_drag_ratio(axis);
        let (dx, dy) = match axis {
            AbsoluteAxis::Horizontal => (-delta_px * ratio, 0.0),
            AbsoluteAxis::Vertical => (0.0, -delta_px * ratio),
        };
        let has_changed = doc.scroll_chain_by(Some(node_id), dx, dy, timestamp);
        return has_changed;
    }

    if let DragMode::Resizing(state) = doc.drag_mode {
        doc.continue_resizing(state, event);
        return true;
    }

    if let DragMode::RangeInput { node_id, .. } = doc.drag_mode {
        return doc.drag_range_input_to(node_id, x, timestamp) | changed;
    }

    let Some(hit) = doc.hit(x, y) else {
        return changed;
    };

    if changed {
        doc.queue_ua_event(
            hit.node_id,
            DomEventData::MouseEnter(event.clone()),
            timestamp,
        );
    }

    // `target` is the event's canonicalized target (never a layout-generated
    // node), while the hit may be an anonymous block (e.g. bare text wrapped
    // in an anonymous box). Compare against the hit's canonical DOM ancestor
    // so selection drags keep working over anonymous blocks.
    if doc.nearest_non_anonymous_ancestor(hit.node_id) != Some(target) {
        return changed;
    }

    let node = &mut doc.nodes[target];
    let Some(el) = node.data.downcast_element_mut() else {
        // Handle text selection extension for non-element nodes
        if buttons != MouseEventButtons::None
            && doc.drag_mode == DragMode::Selecting
            && doc.extend_text_selection_to_point(x, y)
        {
            changed = true;
        }
        return changed;
    };

    let disabled = el.is_disabled();
    if disabled {
        return changed;
    }

    let final_layout = el.layout_data().final_layout;
    if let SpecialElementData::TextInput(ref mut text_input_data) = el.special_data {
        if buttons == MouseEventButtons::None {
            return changed;
        }

        let content_box_offset = taffy::Point {
            x: final_layout.padding.left + final_layout.border.left,
            y: final_layout.padding.top
                + final_layout.border.top
                + text_input_data.vertical_centering_offset(final_layout.content_box_height()),
        };

        let scroll_offset = text_input_data.scroll_offset;
        let (scroll_x, scroll_y) = if text_input_data.is_multiline {
            (0.0, scroll_offset)
        } else {
            (scroll_offset, 0.0)
        };

        let previous_selection = text_input_data.selection_endpoints();
        text_input_data.extend_selection_to_point(
            &mut doc.font_ctx.lock().unwrap(),
            &mut doc.layout_ctx,
            taffy::Point {
                x: hit.x - content_box_offset.x + scroll_x,
                y: hit.y - content_box_offset.y + scroll_y,
            },
        );
        let (selection_changed, selection) =
            text_input_data.selection_change_events(previous_selection, true);
        if let Some(selection) = selection {
            doc.queue_ua_event(target, DomEventData::Select(selection), timestamp);
        }
        if selection_changed {
            doc.queue_selectionchange(target, timestamp);
        }

        changed = true;
    } else if (event.is_mouse() || event.is_pen())
        && buttons != MouseEventButtons::None
        && doc.drag_mode == DragMode::Selecting
        && doc.extend_text_selection_to_point(x, y)
    {
        changed = true;
    }

    changed
}

/// Record that the pointer has pressed, for counting clicks and detecting drags, and stop
/// a scroll that is under way. Runs for every `pointerdown`, including one whose default
/// action was prevented.
pub(crate) fn record_pointerdown(
    doc: &mut BaseDocument,
    event: &BlitzPointerEvent,
    timestamp: Timestamp,
) {
    let (x, y) = (event.page_x(), event.page_y());
    // Compute click count using the previous mousedown position (before updating)
    // This handles both double-click detection and text input word/line selection
    // TODO: For text inputs, only increment click count if click maps to the same/similar caret position
    doc.click_count = if doc
        .last_mousedown_time
        .is_some_and(|last| timestamp >= last && (timestamp - last) < MULTI_CLICK_INTERVAL)
        && (doc.mousedown_position.x - x).abs() <= 2.0
        && (doc.mousedown_position.y - y).abs() <= 2.0
    {
        doc.click_count + 1
    } else {
        1
    };

    // Update mousedown tracking for next click and selection drag detection
    doc.last_mousedown_time = Some(timestamp);
    doc.mousedown_position = taffy::Point { x, y };
    doc.drag_mode = DragMode::None;
    doc.scroll_animation = ScrollAnimationState::None;
}

/// The default action of a `pointerdown`, which [`record_pointerdown`] has recorded.
pub(crate) fn handle_pointerdown(
    doc: &mut BaseDocument,
    target: NodeId,
    event: &BlitzPointerEvent,
    timestamp: Timestamp,
) {
    let (x, y) = (event.client_x(), event.client_y());
    let (button, mods) = (event.button, event.mods);

    // A finger only moves focus once it is lifted without panning (see `handle_pointerup`)
    let moves_focus = button == MouseEventButton::Main && !event.is_finger();

    let hit = doc.hit(x, y);
    doc.light_dismiss(hit.as_ref().map(|hit| hit.node_id), timestamp);
    let Some(hit) = hit else {
        // Clear text selection when clicking outside any element
        doc.clear_text_selection();
        if moves_focus {
            doc.clear_focus_at(timestamp);
        }
        return;
    };

    // Scrollbar thumb drags take precedence over content interactions and
    // are not dispatched to the page (matching native scrollbars). A
    // faded-out thumb doesn't capture: the click goes to the content.
    if button == MouseEventButton::Main {
        if let (_, Some(scrollbar)) = doc.hit_with_scrollbar(x, y)
            && doc.scrollbar_opacity(scrollbar.node_id) > 0.0
        {
            doc.drag_mode = DragMode::ScrollbarDrag(ScrollbarDragState {
                scrollbar,
                last_pos: match scrollbar.axis {
                    AbsoluteAxis::Horizontal => event.page_x(),
                    AbsoluteAxis::Vertical => event.page_y(),
                },
            });
            doc.shell_provider.request_redraw();
            return;
        }
    }

    if button == MouseEventButton::Main && doc.start_resizing(Some(hit.node_id), event) {
        return;
    }

    // Use hit.node_id for determining the actual clicked element.
    // This may differ from `target` for anonymous blocks (which are layout children
    // but not DOM children), so we use the hit result for text selection.
    let actual_target = hit.node_id;

    if button == MouseEventButton::Main && !event.is_finger() {
        if doc.press_dropdown(actual_target, timestamp) {
            return;
        }
        if let Some((select, option)) = doc.list_box_at(actual_target) {
            if doc.nodes[select]
                .element_data()
                .is_some_and(|element| !element.is_disabled())
            {
                doc.clear_text_selection();
                doc.set_focus_to_with_source_at(select, FocusSource::Pointer, timestamp);
                if let Some(option) = option {
                    let extend = mods.contains(Modifiers::SHIFT);
                    let toggle = mods.intersects(Modifiers::CONTROL | Modifiers::META);
                    doc.press_list_box_option(select, option, extend, toggle, timestamp);
                }
            }
            return;
        }
    }

    // Check what kind of element we're dealing with and extract needed info
    enum ClickTarget {
        TextInput {
            content_box_offset: taffy::Point<f32>,
            /// Scroll offset of the input along each axis, in CSS pixels.
            scroll: taffy::Point<f32>,
        },
        Disabled,
        RangeInput(f64),
        SelectableText,
    }

    let click_target = {
        let node = &doc.nodes[actual_target];
        match node.data.downcast_element() {
            Some(el) if el.is_disabled() => ClickTarget::Disabled,
            Some(el) => {
                if let SpecialElementData::TextInput(ref text_input_data) = el.special_data {
                    let content_box_offset = taffy::Point {
                        x: node.final_layout().padding.left + node.final_layout().border.left,
                        y: node.final_layout().padding.top
                            + node.final_layout().border.top
                            + node.text_input_v_centering_offset() as f32,
                    };
                    let scroll_offset = text_input_data.scroll_offset;
                    let scroll = if text_input_data.is_multiline {
                        taffy::Point {
                            x: 0.0,
                            y: scroll_offset,
                        }
                    } else {
                        taffy::Point {
                            x: scroll_offset,
                            y: 0.0,
                        }
                    };
                    ClickTarget::TextInput {
                        content_box_offset,
                        scroll,
                    }
                } else if let Some(value) = el.range_input_value() {
                    ClickTarget::RangeInput(value)
                } else {
                    ClickTarget::SelectableText
                }
            }
            None => ClickTarget::SelectableText,
        }
    };

    match click_target {
        ClickTarget::Disabled => (),
        ClickTarget::RangeInput(initial_value) => {
            doc.clear_text_selection();
            if button == MouseEventButton::Main {
                doc.set_focus_to_with_source_at(actual_target, FocusSource::Pointer, timestamp);
                doc.drag_mode = DragMode::RangeInput {
                    node_id: actual_target,
                    initial_value,
                };
                doc.drag_range_input_to(actual_target, x, timestamp);
            }
        }
        ClickTarget::SelectableText => {
            // Handle text selection for non-input elements
            if let Some((inline_root_id, byte_offset)) = doc.find_text_position(x, y) {
                doc.set_text_selection(inline_root_id, byte_offset, inline_root_id, byte_offset);
                doc.shell_provider.request_redraw();
            } else {
                doc.clear_text_selection();
            }

            if moves_focus {
                doc.focus_nearest_focussable_ancestor_at(target, timestamp);
            }
        }
        ClickTarget::TextInput {
            content_box_offset,
            scroll,
        } => {
            // Clear general text selection when focusing a text input
            doc.clear_text_selection();

            let point = taffy::Point {
                x: hit.x - content_box_offset.x + scroll.x,
                y: hit.y - content_box_offset.y + scroll.y,
            };

            // Now get mutable access to the text input
            let click_count = doc.click_count;
            let node = &mut doc.nodes[actual_target];
            let el = node.data.downcast_element_mut().unwrap();
            let (selection_changed, selection) =
                if let SpecialElementData::TextInput(ref mut text_input_data) = el.special_data {
                    let previous_selection = text_input_data.selection_endpoints();
                    text_input_data.click_at_point(
                        &mut doc.font_ctx.lock().unwrap(),
                        &mut doc.layout_ctx,
                        point,
                        click_count,
                        mods.shift(),
                    );
                    text_input_data.selection_change_events(previous_selection, true)
                } else {
                    (false, None)
                };

            doc.set_focus_to_with_source_at(hit.node_id, FocusSource::Pointer, timestamp);
            if let Some(selection) = selection {
                doc.queue_ua_event(actual_target, DomEventData::Select(selection), timestamp);
            }
            if selection_changed {
                doc.queue_selectionchange(actual_target, timestamp);
            }
        }
    }
}

/// Runs for every `pointerup`, including one whose default action was prevented: the drag
/// under way still ends and the click is still dispatched, as neither is `pointerup`'s
/// default action.
pub(crate) fn handle_pointerup(
    doc: &mut BaseDocument,
    target: NodeId,
    event: &BlitzPointerEvent,
    default_prevented: bool,
    timestamp: Timestamp,
) {
    if doc.devtools().highlight_hover {
        let mut node = doc.get_node(target).unwrap();
        if event.button == MouseEventButton::Secondary {
            if let Some(parent_id) = node.layout_parent.get() {
                node = doc.get_node(parent_id).unwrap();
            }
        }
        doc.debug_log_node(node.id);
        doc.devtools_mut().highlight_hover = false;
        return;
    }

    // Reset Document's drag state to DragMode::None, storing the state
    // locally for use within this function
    let drag_mode = doc.drag_mode.take();

    // Don't dispatch click if we were doing a text selection drag or panning
    // the document with a touch. Nor for a prevented touch or pen: that may be a
    // prevented `touchend`, which does suppress the click.
    let do_click = matches!(drag_mode, DragMode::None | DragMode::RangeInput { .. })
        && (!default_prevented || event.is_mouse());

    if let DragMode::RangeInput {
        node_id,
        initial_value,
    } = drag_mode
    {
        doc.end_range_input_drag(node_id, initial_value, timestamp);
    }

    // Repaint so a dragged scrollbar thumb drops its active styling, and
    // restart its fade-out delay now that the drag no longer holds it shown
    if let DragMode::ScrollbarDrag(state) = &drag_mode {
        doc.show_scrollbars(state.scrollbar.node_id);
        doc.shell_provider.request_redraw();
    }

    if let DragMode::Panning(state) = &drag_mode
        && !default_prevented
        && let Some(fling) = state.generate_fling(timestamp)
    {
        doc.scroll_animation = ScrollAnimationState::Fling(fling);
        doc.shell_provider.request_redraw();
    }

    if do_click {
        match event.button {
            MouseEventButton::Main => {
                if event.is_finger() {
                    doc.focus_nearest_focussable_ancestor_at(target, timestamp);
                }
                doc.queue_ua_event(target, DomEventData::Click(event.clone()), timestamp);
            }
            MouseEventButton::Secondary => {
                doc.queue_ua_event(target, DomEventData::AuxClick(event.clone()), timestamp);
                doc.queue_ua_event(target, DomEventData::ContextMenu(event.clone()), timestamp);
            }
            MouseEventButton::Auxiliary | MouseEventButton::Fourth | MouseEventButton::Fifth => {
                doc.queue_ua_event(target, DomEventData::AuxClick(event.clone()), timestamp);
            }
        }
    }
}

impl BaseDocument {
    /// Do what a click by a script on `target` does, unless its handlers have prevented that.
    /// `state` is what [`Self::begin_click`] has returned.
    pub fn activate_by_script(
        &mut self,
        target: NodeId,
        bubbles: bool,
        state: Option<ClickState>,
    ) -> Option<ClickEffect> {
        self.get_node(target)?;
        let event = BlitzPointerEvent {
            id: BlitzPointerId::MOUSE,
            is_primary: true,
            coords: PointerCoords {
                page_x: 0.0,
                page_y: 0.0,
                screen_x: 0.0,
                screen_y: 0.0,
                client_x: 0.0,
                client_y: 0.0,
            },
            button: MouseEventButton::Main,
            buttons: MouseEventButtons::None,
            mods: Default::default(),
            details: PointerDetails::default(),
            element: Point::default(),
            active_pointers: Default::default(),
        };
        let click_count = std::mem::replace(&mut self.click_count, 1);
        let source = ClickSource::Script { bubbles };
        let effect = handle_click(self, target, &event, source, state, self.frame_time());
        self.click_count = click_count;
        effect
    }

    /// A click checks a checkbox or radio button before the handlers of the event run, so that
    /// they see the new state. Either pass the result on, or undo it with
    /// [`Self::cancel_click`].
    ///
    /// See <https://html.spec.whatwg.org/#the-input-element:legacy-pre-activation-behavior>
    pub fn begin_click(&mut self, target: NodeId, source: ClickSource) -> Option<ClickState> {
        let bubbles = source != ClickSource::Script { bubbles: false };
        let target = self.activation_target(target, bubbles)?;
        let el = self.get_node(target)?.element_data()?;
        if el.checkbox_input_checked().is_none() {
            if el.name.local != local_name!("input")
                || !matches!(&*input_type(el), "checkbox" | "radio")
            {
                return None;
            }
            // It hasn't been in the document.
            let is_checked = self.control_checked(target);
            self.set_control_checked(target, is_checked);
        }
        let el = self.get_node(target)?.element_data()?;
        let was_checked = el.checkbox_input_checked()?;
        if el.is_disabled() && source == ClickSource::User {
            return None;
        }
        let was_indeterminate = el.element_state.contains(ElementState::INDETERMINATE);
        let has_name = el
            .attr(local_name!("name"))
            .is_some_and(|name| !name.is_empty());
        let mut previous_radio = None;
        if el.attr(local_name!("type")) == Some("radio") {
            if has_name {
                previous_radio = self.radio_group(target).into_iter().find(|&id| {
                    let el = self.nodes[id].element_data();
                    el.and_then(|el| el.checkbox_input_checked()) == Some(true)
                });
                self.toggle_radio(target);
            } else {
                self.set_checked_state(target, true, false);
            }
        } else {
            self.set_checked_state(target, !was_checked, false);
        }
        Some(ClickState {
            node_id: target,
            was_checked,
            was_indeterminate,
            previous_radio,
        })
    }

    /// The innermost element with an activation behavior that a click on `target` reaches
    fn activation_target(&self, target: NodeId, bubbles: bool) -> Option<NodeId> {
        let mut next = Some(target);
        while let Some(node) = next.and_then(|id| self.get_node(id)) {
            if node
                .element_data()
                .is_some_and(|el| self.can_be_activated(node.id, el))
            {
                return Some(node.id);
            }
            next = node.flat_parent().filter(|_| bubbles);
        }
        None
    }

    fn can_be_activated(&self, node_id: NodeId, el: &ElementData) -> bool {
        match el.name.local {
            local_name!("input") => matches!(
                &*input_type(el),
                "button" | "checkbox" | "color" | "file" | "image" | "radio" | "reset" | "submit"
            ),
            local_name!("a") | local_name!("area") => el.has_attr(local_name!("href")),
            local_name!("button") | local_name!("summary") => true,
            local_name!("label") => self.labeled_control(node_id).is_some(),
            _ => false,
        }
    }

    /// The default action of a click has been prevented.
    pub fn cancel_click(&mut self, state: ClickState) {
        self.set_checked_state(state.node_id, state.was_checked, state.was_indeterminate);
        if let Some(radio) = state.previous_radio {
            self.set_checked_state(radio, true, false);
        }
    }

    fn set_checked_state(&mut self, node_id: NodeId, is_checked: bool, is_indeterminate: bool) {
        if self.get_node(node_id).is_none() {
            return;
        }
        let states = ElementState::CHECKED | ElementState::INDETERMINATE;
        self.snapshot_node_and(node_id, states, |node| {
            if let Some(el) = node.element_data_mut() {
                el.set_checkbox_input_checked(is_checked);
                el.element_state
                    .set(ElementState::INDETERMINATE, is_indeterminate);
            }
            node.mark_ancestors_dirty();
        });
    }

    /// Whether a click on a checkbox or radio button has changed something
    fn is_changed_by(&self, state: &ClickState) -> bool {
        let Some(node) = self.get_node(state.node_id) else {
            return false;
        };
        let is_radio = node
            .attr(local_name!("type"))
            .is_some_and(|ty| ty.eq_ignore_ascii_case("radio"));
        node.flags.is_in_document() && !(is_radio && state.was_checked)
    }

    /// Queue the events of a control that the user has changed by a click.
    pub(crate) fn queue_change_by_click(&mut self, node_id: NodeId, timestamp: Timestamp) {
        let value = self.control_checked(node_id).to_string();
        let input = DomEventData::Input(BlitzInputEvent {
            value: value.clone(),
        });
        self.queue_ua_event(node_id, input, timestamp);
        let change = DomEventData::Change(BlitzInputEvent { value });
        self.queue_ua_event(node_id, change, timestamp);
    }
}

/// Who has clicked
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClickSource {
    User,
    Script { bubbles: bool },
}

/// What a click does apart from what has already happened. For scripts, this has to be done before
/// they go on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClickEffect {
    /// The control that has to be clicked as well since this was a click on its label
    Label(NodeId),
    /// This checkbox or radio button has changed.
    Changed(NodeId),
    Submit {
        form: NodeId,
        submitter: NodeId,
    },
    Reset {
        form: NodeId,
    },
}

/// How a checkbox or radio button was before a click on it
#[derive(Debug)]
pub struct ClickState {
    node_id: NodeId,
    was_checked: bool,
    was_indeterminate: bool,
    previous_radio: Option<NodeId>,
}

/// The default action of a click
pub(crate) fn handle_click(
    doc: &mut BaseDocument,
    target: NodeId,
    event: &BlitzPointerEvent,
    source: ClickSource,
    mut state: Option<ClickState>,
    timestamp: Timestamp,
) -> Option<ClickEffect> {
    let double_click_event = event.clone();
    let mut effect = None;
    let bubbles = source != ClickSource::Script { bubbles: false };

    let mut maybe_node_id = Some(target);
    'matched: {
        while let Some(node_id) = maybe_node_id {
            let maybe_element = {
                let node = &mut doc.nodes[node_id];
                node.data.downcast_element_mut()
            };

            let Some(el) = maybe_element else {
                maybe_node_id = doc.nodes[node_id].flat_parent().filter(|_| bubbles);
                continue;
            };

            // This has been changed already, even if the handlers have disabled it.
            if let Some(state) = state.take_if(|state| state.node_id == node_id) {
                if doc.is_changed_by(&state) {
                    effect = Some(ClickEffect::Changed(node_id));
                }
                if source == ClickSource::User {
                    doc.set_focus_to_with_source_at(node_id, FocusSource::Pointer, timestamp);
                }
                break 'matched;
            }

            let disabled = el.is_disabled();
            if disabled {
                break 'matched;
            }

            if el.is_reset_button() {
                let form = doc.controls_to_form.get(&node_id).copied();
                effect = form.map(|form| ClickEffect::Reset { form });
                break 'matched;
            }

            if let SpecialElementData::TextInput(_) = el.special_data {
                break 'matched;
            }

            match el.name.local {
                local_name!("button") | local_name!("input")
                    if (el.name.local == local_name!("button")
                        || el
                            .attr(local_name!("type"))
                            .is_some_and(|ty| ty.eq_ignore_ascii_case("button")))
                        && !(el.is_submit_button()
                            && doc.controls_to_form.contains_key(&node_id))
                        && (el.has_attr(LocalName::from("popovertarget"))
                            || el.has_attr(LocalName::from("commandfor"))) =>
                {
                    doc.activate_invoker(node_id, timestamp);
                    break 'matched;
                }
                local_name!("input") if el.checkbox_input_checked().is_some() => {
                    if let Some(state) = doc.begin_click(node_id, source) {
                        if doc.is_changed_by(&state) {
                            effect = Some(ClickEffect::Changed(node_id));
                        }
                        if source == ClickSource::User {
                            let source = FocusSource::Pointer;
                            doc.set_focus_to_with_source_at(node_id, source, timestamp);
                        }
                    }
                    break 'matched;
                }
                // Activating the first <summary> of a <details> element toggles
                // the details' `open` attribute (expand/collapse).
                local_name!("summary") => {
                    if let Some(parent_id) = doc.nodes[node_id].parent {
                        let parent = &doc.nodes[parent_id];
                        let is_first_summary = parent
                            .data
                            .is_element_with_tag_name(&local_name!("details"))
                            && parent.children.iter().copied().find(|&child_id| {
                                doc.nodes[child_id]
                                    .data
                                    .is_element_with_tag_name(&local_name!("summary"))
                            }) == Some(node_id);

                        if is_first_summary {
                            doc.toggle_details_open(parent_id);
                            doc.set_focus_to_with_source_at(
                                node_id,
                                FocusSource::Pointer,
                                timestamp,
                            );
                            break 'matched;
                        }
                    }
                }
                // Clicking labels triggers click, and possibly input event, of associated input
                local_name!("label") => {
                    // A click on the labeled control itself (including the synthetic click below)
                    // must not activate the label again, or a control without activation behavior
                    // (e.g. a range input) bubbles back here forever.
                    if let Some(target_node_id) =
                        doc.labeled_control(node_id)
                            .map(|n| n.id)
                            .filter(|&input_id| {
                                input_id != target && !doc.is_ancestor_of(input_id, target)
                            })
                    {
                        let control = &doc.nodes[target_node_id];
                        let is_disabled = control.element_data().is_some_and(|el| el.is_disabled());
                        if !is_disabled {
                            effect = Some(ClickEffect::Label(target_node_id));
                            doc.set_focus_to_with_source_at(
                                target_node_id,
                                FocusSource::Pointer,
                                timestamp,
                            );
                        }
                        break 'matched;
                    }
                }
                local_name!("a") | local_name!("area") => {
                    if let Some(href) = el.attr(local_name!("href")).map(str::to_string) {
                        let target = el.attr(local_name!("target")).map(str::to_string);
                        let target = target.as_deref();
                        let iframe = target.and_then(|name| doc.iframe_with_name(name));
                        let target = target.map(NavigationTarget::from_attr).unwrap_or_default();
                        if let Some(url) = doc.url.resolve_relative(&href) {
                            // If the link only differs from the current document URL by its
                            // fragment (this includes links whose href is just `#fragment`),
                            // perform in-page fragment navigation (scrolling) instead of a
                            // full navigation.
                            if url.scheme() == "javascript" {
                                if target == NavigationTarget::Self_ && iframe.is_none() {
                                    doc.keep_script_url(url);
                                }
                            } else if let Some(iframe) = iframe {
                                let options = NavigationOptions::new(url, None, doc.id())
                                    .with_source(doc.navigation_source());
                                doc.navigate_iframe(iframe, options);
                            } else if target == NavigationTarget::Self_
                                && url.fragment().is_some()
                                && crate::url::is_same_document(doc.document_url(), &url)
                            {
                                match &mut doc.clicked_fragments {
                                    Some(urls) => urls.push(url),
                                    None => {
                                        doc.scroll_to_fragment(url.fragment().unwrap_or_default());
                                    }
                                }
                            } else {
                                doc.navigation_provider.navigate_to(
                                    NavigationOptions::new(url, None, doc.id())
                                        .with_source(doc.navigation_source())
                                        .with_target(target),
                                );
                            }
                        } else {
                            #[cfg(feature = "tracing")]
                            tracing::warn!("{href} is not parseable as a url. : {:?}", *doc.url);
                        }
                        break 'matched;
                    } else {
                        #[cfg(feature = "tracing")]
                        tracing::info!("Clicked link without href: {:?}", el.attrs());
                    }
                }
                local_name!("input") | local_name!("button") if el.is_submit_button() => {
                    let form = doc.controls_to_form.get(&node_id).copied();
                    let submitter = node_id;
                    effect = form.map(|form| ClickEffect::Submit { form, submitter });
                    break 'matched;
                }
                #[cfg(feature = "file-input")]
                local_name!("input") if el.attr(local_name!("type")) == Some("file") => {
                    use crate::qual_name;
                    use blitz_traits::shell::FileDialogFilter;
                    let multiple = el.has_attr(local_name!("multiple"));
                    // Only extensions can be filters. Any file is fine for other types.
                    let accept = el.attr(local_name!("accept")).unwrap_or_default();
                    let accepted: Option<Vec<_>> = accept
                        .split(',')
                        .map(|ty| ty.trim().strip_prefix('.').map(str::to_string))
                        .collect();
                    let filter = accepted.map(|extensions| FileDialogFilter {
                        name: accept.to_string(),
                        extensions,
                    });
                    let files = doc.shell_provider.open_file_dialog(multiple, filter);
                    // The user has changed their mind.
                    if files.is_empty() {
                        break 'matched;
                    }

                    let sets_attribute = doc.attributes_set_control_state;
                    let Some(el) = doc.nodes[node_id].element_data_mut() else {
                        break 'matched;
                    };
                    if sets_attribute && let Some(file) = files.first() {
                        el.attrs
                            .set(qual_name!("value", html), &file.to_string_lossy());
                    }
                    let text_content = match files.len() {
                        0 => crate::form::EMPTY_FILE_INPUT_LABEL.to_string(),
                        1 => files
                            .first()
                            .unwrap()
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                        x => format!("{x} Files Selected"),
                    };

                    el.special_data = SpecialElementData::FileInput(files.into());
                    let child_label_id = doc.nodes[node_id].children[1];
                    let child_text_id = doc.nodes[child_label_id].children[0];
                    let text_data = doc.nodes[child_text_id]
                        .text_data_mut()
                        .expect("Text data not found");
                    text_data.content = text_content;
                    doc.nodes[child_label_id].insert_damage(crate::layout::damage::ALL_DAMAGE);
                    doc.nodes[child_label_id].mark_ancestors_dirty();
                    let value = doc.control_value(node_id).unwrap_or_default();
                    let input = BlitzInputEvent {
                        value: value.clone(),
                    };
                    doc.queue_ua_event(node_id, DomEventData::Input(input), timestamp);
                    let change = BlitzInputEvent { value };
                    doc.queue_ua_event(node_id, DomEventData::Change(change), timestamp);
                }
                _ => {}
            }

            // No match. Recurse up to parent.
            maybe_node_id = doc.nodes[node_id].flat_parent().filter(|_| bubbles);
        }
    }

    // Dispatch double-click event if this is the second click in quick succession
    // (click_count was already computed in handle_mousedown)
    if doc.click_count == 2 {
        doc.queue_ua_event(
            target,
            DomEventData::DoubleClick(double_click_event),
            timestamp,
        );
    }
    effect
}
