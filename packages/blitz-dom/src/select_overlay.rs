use crate::{
    BaseDocument, BoundingRect, NodeId, local_name,
    node::{SelectData, SpecialElementData, TextBrush},
};
use blitz_traits::events::{BlitzWheelDelta, UiEventData};
use blitz_traits::time::Timestamp;
use keyboard_types::{Key, Modifiers, NamedKey};
use parley::Layout;

pub struct SelectOverlayRow {
    /// The option, or the group that this is the heading of
    pub option: NodeId,
    pub is_heading: bool,
    pub indent: f64,
    pub rect: BoundingRect,
    pub disabled: bool,
    pub highlighted: bool,
    pub layout: Layout<TextBrush>,
}

pub struct SelectOverlay {
    pub select: NodeId,
    pub rect: BoundingRect,
    pub rows: Vec<SelectOverlayRow>,
    pub visible_rows: usize,
}

fn contains(rect: &BoundingRect, x: f32, y: f32) -> bool {
    x as f64 >= rect.x
        && y as f64 >= rect.y
        && (x as f64) < rect.x + rect.width
        && (y as f64) < rect.y + rect.height
}

impl BaseDocument {
    fn select_data_mut(&mut self, id: NodeId) -> Option<&mut SelectData> {
        match &mut self.nodes.get_mut(id)?.element_data_mut()?.special_data {
            SpecialElementData::Select(data) => Some(data),
            _ => None,
        }
    }

    pub fn close_select(&mut self) {
        if let Some(id) = self.open_select.take() {
            if let Some(data) = self.select_data_mut(id) {
                data.open = false;
            }
            self.has_changes = true;
            self.shell_provider.request_redraw();
        }
    }

    pub fn open_select(&mut self, id: NodeId) -> bool {
        if !self.select_nodes.contains(&id)
            || self.nodes[id].attr(local_name!("disabled")).is_some()
            || !matches!(
                self.nodes[id].element_data().map(|e| &e.special_data),
                Some(SpecialElementData::Select(_))
            )
        {
            return false;
        }
        self.close_select();
        self.set_focus_to(id);
        let selected = self
            .selected_option(id)
            .filter(|&o| !self.option_disabled(o))
            .or_else(|| {
                self.select_options(id)
                    .into_iter()
                    .find(|&o| !self.option_disabled(o))
            });
        let data = self.select_data_mut(id).unwrap();
        data.open = true;
        data.highlighted = selected;
        data.scroll_offset = 0;
        self.open_select = Some(id);
        self.has_changes = true;
        self.reveal_select_highlight(id);
        self.shell_provider.request_redraw();
        true
    }

    fn select_anchor(&self, id: NodeId) -> BoundingRect {
        self.get_client_bounding_rect(id).unwrap_or(BoundingRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })
    }

    pub fn select_overlay(&mut self) -> Option<SelectOverlay> {
        let id = self.open_select?;
        let node = self.get_node(id)?;
        let style = (*node.primary_styles()?).clone();
        let SpecialElementData::Select(data) = &node.element_data()?.special_data else {
            return None;
        };
        let highlight = data.highlighted;
        let offset = data.scroll_offset;
        let anchor = self.select_anchor(id);
        let font_size = style.get_font().slow_clone_font_size().used_size().px() as f64;
        let mut text_style = crate::text::parley::stylo_to_parley::style(id, &style);
        let font_weight = text_style.font_weight;
        let mut layouts = Vec::new();
        let mut width = anchor.width;
        let mut row_height = font_size * 1.2 + 8.0;
        for option in self.select_rows(id) {
            let is_heading = self.is_option_group(option);
            let label = if is_heading {
                let label = self.nodes[option].attr(local_name!("label"));
                label.unwrap_or_default().to_string()
            } else {
                self.option_label(option)
            };
            let is_in_group = self.nodes[option].parent != Some(id);
            let indent = if is_in_group { font_size } else { 0.0 };
            text_style.font_weight = if is_heading {
                parley::FontWeight::BOLD
            } else {
                font_weight
            };
            let mut layout = Layout::default();
            let mut fonts = self.font_ctx.lock().unwrap();
            let mut builder = self
                .layout_ctx
                .tree_builder(&mut fonts, 1.0, true, &text_style);
            builder.push_text(&label);
            builder.build_into(&mut layout);
            layout.break_all_lines(None);
            width = width.max(layout.width() as f64 + indent + 24.0);
            row_height = row_height.max(layout.height() as f64 + 8.0);
            layouts.push((option, is_heading, indent, layout));
        }
        let viewport_width = self.viewport.window_size.0 as f64 / self.viewport.scale_f64();
        let viewport_height = self.viewport.window_size.1 as f64 / self.viewport.scale_f64();
        let below = (viewport_height - anchor.y - anchor.height).max(0.0);
        let above = anchor.y.max(0.0).min(viewport_height);
        let desired_height = layouts.len().min(20) as f64 * row_height + 2.0;
        let flip = below < desired_height && above > below;
        let space = if flip { above } else { below };
        let visible_rows = layouts
            .len()
            .min(20)
            .min(((space - 2.0).max(0.0) / row_height) as usize);
        let height = visible_rows as f64 * row_height + 2.0;
        width = width.min(viewport_width);
        let rect = BoundingRect {
            x: anchor.x.clamp(0.0, (viewport_width - width).max(0.0)),
            y: if flip {
                anchor.y - height
            } else {
                anchor.y + anchor.height
            },
            width,
            height,
        };
        let offset = offset.min(layouts.len().saturating_sub(visible_rows));
        let rows = layouts
            .into_iter()
            .skip(offset)
            .take(visible_rows)
            .enumerate()
            .map(
                |(index, (option, is_heading, indent, layout))| SelectOverlayRow {
                    option,
                    is_heading,
                    indent,
                    disabled: is_heading || self.option_disabled(option),
                    highlighted: highlight == Some(option),
                    layout,
                    rect: BoundingRect {
                        x: rect.x + 1.0,
                        y: rect.y + 1.0 + index as f64 * row_height,
                        width: (width - 2.0).max(0.0),
                        height: row_height,
                    },
                },
            )
            .collect();
        Some(SelectOverlay {
            select: id,
            rect,
            rows,
            visible_rows,
        })
    }

    /// The message about the value of a control: where it is, and its text
    pub fn validation_bubble(&mut self) -> Option<(BoundingRect, Layout<TextBrush>)> {
        const PADDING: f64 = 8.0;
        let (id, message) = self.validation_bubble.clone()?;
        let style = (*self.get_node(id)?.primary_styles()?).clone();
        let anchor = self.get_client_bounding_rect(id)?;
        let mut text_style = crate::text::parley::stylo_to_parley::style(id, &style);
        text_style.font_size = 14.0;
        text_style.line_height = parley::LineHeight::MetricsRelative(1.0);
        let mut layout = Layout::default();
        {
            let mut fonts = self.font_ctx.lock().unwrap();
            let mut builder = self
                .layout_ctx
                .tree_builder(&mut fonts, 1.0, true, &text_style);
            builder.push_text(&message);
            builder.build_into(&mut layout);
        }
        layout.break_all_lines(Some(280.0));
        let width = layout.width() as f64 + 2.0 * PADDING;
        let height = layout.height() as f64 + 2.0 * PADDING;
        let viewport_width = self.viewport.window_size.0 as f64 / self.viewport.scale_f64();
        let viewport_height = self.viewport.window_size.1 as f64 / self.viewport.scale_f64();
        let below = anchor.y + anchor.height + 6.0;
        let rect = BoundingRect {
            x: anchor.x.clamp(0.0, (viewport_width - width).max(0.0)),
            y: if below + height > viewport_height && anchor.y > height + 6.0 {
                anchor.y - height - 6.0
            } else {
                below
            },
            width,
            height,
        };
        Some((rect, layout))
    }

    /// The rows of a drop-down list: its options and the headings of its groups
    fn select_rows(&self, select: NodeId) -> Vec<NodeId> {
        let mut rows = Vec::new();
        let mut group = Some(select);
        for option in self.select_options(select) {
            let parent = self.nodes[option].parent;
            if parent != group {
                group = parent;
                rows.extend(parent.filter(|&id| self.is_option_group(id)));
            }
            rows.push(option);
        }
        rows
    }

    fn is_option_group(&self, node_id: NodeId) -> bool {
        self.nodes[node_id]
            .data
            .is_element_with_tag_name(&local_name!("optgroup"))
    }

    fn reveal_select_highlight(&mut self, id: NodeId) {
        let Some(overlay) = self.select_overlay() else {
            return;
        };
        let options = self.select_rows(id);
        let data = self.select_data_mut(id).unwrap();
        if let Some(index) = data
            .highlighted
            .and_then(|o| options.iter().position(|&id| id == o))
        {
            if index < data.scroll_offset {
                data.scroll_offset = index;
            }
            if index >= data.scroll_offset + overlay.visible_rows {
                data.scroll_offset = (index + 1).saturating_sub(overlay.visible_rows.max(1));
            }
        }
    }

    fn commit_select(&mut self, id: NodeId, option: NodeId, timestamp: Timestamp) {
        if !self.option_disabled(option) && self.selected_option(id) != Some(option) {
            self.set_selected_option(id, Some(option));
            self.queue_select_events(id, timestamp);
        }
    }

    /// Open the list of the drop-down that the user pressed, if there is one there.
    pub(crate) fn press_dropdown(&mut self, node_id: NodeId, timestamp: Timestamp) -> bool {
        let mut current = Some(node_id);
        while let Some(id) = current {
            if self.select_nodes.contains(&id) {
                if self.nodes[id]
                    .element_data()
                    .is_none_or(|element| element.is_disabled())
                    || !self.is_dropdown(id)
                {
                    return false;
                }
                self.set_focus_to_with_source_at(id, crate::FocusSource::Pointer, timestamp);
                return self.open_select(id);
            }
            current = self.nodes[id].parent;
        }
        false
    }

    /// Let the open list handle an event before the page sees it. Returns whether it did.
    pub(crate) fn handle_select_ui_event(
        &mut self,
        event: &UiEventData,
        timestamp: Timestamp,
    ) -> bool {
        if self.select_pointer_capture
            && matches!(
                event,
                UiEventData::PointerUp(_) | UiEventData::PointerCancel(_)
            )
        {
            self.select_pointer_capture = false;
            return true;
        }
        let Some(id) = self.open_select else {
            return false;
        };
        match event {
            UiEventData::PointerDown(pointer) => {
                if pointer.button != blitz_traits::events::MouseEventButton::Main {
                    return false;
                }
                self.select_pointer_capture = true;
                if let Some(overlay) = self.select_overlay()
                    && let Some(row) = overlay
                        .rows
                        .iter()
                        .find(|r| contains(&r.rect, pointer.client_x(), pointer.client_y()))
                {
                    if row.disabled {
                        return true;
                    }
                    self.commit_select(id, row.option, timestamp);
                }
                self.close_select();
                true
            }
            UiEventData::PointerMove(pointer) => {
                if let Some(overlay) = self.select_overlay()
                    && let Some(row) = overlay
                        .rows
                        .iter()
                        .find(|r| contains(&r.rect, pointer.client_x(), pointer.client_y()))
                {
                    let highlight = (!row.disabled).then_some(row.option);
                    if let Some(data) = self.select_data_mut(id)
                        && data.highlighted != highlight
                    {
                        data.highlighted = highlight;
                        self.has_changes = true;
                        self.shell_provider.request_redraw();
                    }
                }
                true
            }
            UiEventData::Wheel(wheel) => {
                let Some(overlay) = self.select_overlay() else {
                    return false;
                };
                if !contains(&overlay.rect, wheel.client_x(), wheel.client_y()) {
                    return false;
                }
                let delta = match wheel.delta {
                    BlitzWheelDelta::Lines(_, y) => y,
                    BlitzWheelDelta::Pixels(_, y) => y / 24.0,
                };
                let max = self
                    .select_rows(id)
                    .len()
                    .saturating_sub(overlay.visible_rows);
                if let Some(data) = self.select_data_mut(id) {
                    data.scroll_offset = (data.scroll_offset as f64 - delta)
                        .round()
                        .clamp(0.0, max as f64) as usize;
                }
                self.has_changes = true;
                self.shell_provider.request_redraw();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn handle_select_key(
        &mut self,
        target: NodeId,
        event: &blitz_traits::events::BlitzKeyEvent,
        timestamp: Timestamp,
    ) -> bool {
        let Some(id) = self
            .focus_node_id
            .filter(|id| *id == target && self.select_nodes.contains(id))
        else {
            return false;
        };
        if event.state.is_pressed() && self.is_list_box(id) {
            return self.handle_list_box_key(id, event, timestamp);
        }
        if self.nodes[id].attr(local_name!("disabled")).is_some()
            || !event.state.is_pressed()
            || !matches!(
                self.nodes[id].element_data().map(|e| &e.special_data),
                Some(SpecialElementData::Select(_))
            )
        {
            return false;
        }
        let open = self.open_select == Some(id);
        if event.key == Key::Named(NamedKey::Enter)
            || matches!(&event.key, Key::Character(s) if s == " ")
        {
            if open {
                if let Some(option) = self.select_data_mut(id).and_then(|d| d.highlighted) {
                    self.commit_select(id, option, timestamp);
                }
                self.close_select();
            } else {
                self.open_select(id);
            }
            return true;
        }
        match &event.key {
            Key::Named(NamedKey::Tab) => {
                self.close_select();
                return false;
            }
            Key::Named(NamedKey::Escape) if open => {
                self.close_select();
                return true;
            }
            Key::Named(NamedKey::ArrowDown) if event.modifiers.contains(Modifiers::ALT) => {
                self.open_select(id);
                return true;
            }
            _ => {}
        }
        let options: Vec<_> = self
            .select_options(id)
            .into_iter()
            .filter(|&o| !self.option_disabled(o))
            .collect();
        let current = if open {
            self.select_data_mut(id)
                .and_then(|d| d.highlighted)
                .or_else(|| self.selected_option(id))
        } else {
            self.selected_option(id)
        };
        let index = current.and_then(|o| options.iter().position(|&id| id == o));
        let next = match &event.key {
            Key::Named(NamedKey::ArrowDown) => options
                .get(index.map_or(0, |i| (i + 1).min(options.len().saturating_sub(1))))
                .copied(),
            Key::Named(NamedKey::ArrowUp) => options
                .get(index.map_or(options.len().saturating_sub(1), |i| i.saturating_sub(1)))
                .copied(),
            Key::Named(NamedKey::Home) => options.first().copied(),
            Key::Named(NamedKey::End) => options.last().copied(),
            Key::Character(text)
                if !event
                    .modifiers
                    .intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT) =>
            {
                let start = index.map_or(0, |i| i + 1);
                options
                    .iter()
                    .cycle()
                    .skip(start)
                    .take(options.len())
                    .find(|&&o| {
                        self.option_label(o)
                            .to_lowercase()
                            .starts_with(&text.to_lowercase())
                    })
                    .copied()
            }
            _ => return false,
        };
        if let Some(option) = next {
            if open {
                self.select_data_mut(id).unwrap().highlighted = Some(option);
                self.reveal_select_highlight(id);
                self.shell_provider.request_redraw();
            } else {
                self.commit_select(id, option, timestamp);
            }
        }
        true
    }

    /// Move the selection of a `<select>` with rows.
    fn handle_list_box_key(
        &mut self,
        id: NodeId,
        event: &blitz_traits::events::BlitzKeyEvent,
        timestamp: Timestamp,
    ) -> bool {
        if self.nodes[id].attr(local_name!("disabled")).is_some()
            || event
                .modifiers
                .intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT)
        {
            return false;
        }
        let mut options = self.select_options(id);
        options.retain(|&option| !self.option_disabled(option));
        let selected = self.selected_options(id);
        let position = |option: Option<&NodeId>| {
            option.and_then(|option| options.iter().position(|id| id == option))
        };
        let last = options.len().saturating_sub(1);
        let next = match &event.key {
            Key::Named(NamedKey::ArrowDown) => {
                position(selected.last()).map_or(0, |index| (index + 1).min(last))
            }
            Key::Named(NamedKey::ArrowUp) => {
                position(selected.first()).map_or(last, |index| index.saturating_sub(1))
            }
            Key::Named(NamedKey::Home) => 0,
            Key::Named(NamedKey::End) => last,
            _ => return false,
        };
        if let Some(&option) = options.get(next) {
            let extend = event.modifiers.contains(Modifiers::SHIFT);
            self.press_list_box_option(id, option, extend, false, timestamp);
            self.scroll_into_view_for_focus(option);
        }
        true
    }
}
