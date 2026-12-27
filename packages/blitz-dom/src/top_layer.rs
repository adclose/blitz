//! Opening and closing of popovers and dialogs.
//!
//! See <https://html.spec.whatwg.org/multipage/popover.html> and
//! <https://html.spec.whatwg.org/multipage/interactive-elements.html#the-dialog-element>

use blitz_traits::events::{BlitzToggleEvent, DomEventData};
use blitz_traits::time::Timestamp;
use markup5ever::{LocalName, local_name};
use style::color::AbsoluteColor;
use style::selector_parser::PseudoElement;
use style::shared_lock::StylesheetGuards;
use style::stylist::RuleInclusion;
use style_dom::ElementState;
use stylo_taffy::CopyStyleGetters;

use crate::document::TopLayerEntry;
use crate::layout::damage::ALL_DAMAGE;
use crate::node::{ElementData, NodeFlags};
use crate::traversal::{AncestorTraverser, TreeTraverser};
use crate::{BaseDocument, FocusSource, NodeId, qual_name};

/// Whether a popover closes when the user clicks elsewhere or opens another one. `None` if the
/// element isn't a popover.
fn is_auto_popover(element: &ElementData) -> Option<bool> {
    let kind = element.attr(LocalName::from("popover"))?;
    Some(
        ["", "auto", "hint"]
            .iter()
            .any(|k| kind.eq_ignore_ascii_case(k)),
    )
}

impl BaseDocument {
    fn element(&self, id: NodeId) -> Option<&ElementData> {
        self.get_node(id)?.element_data()
    }

    pub fn is_popover_open(&self, id: NodeId) -> bool {
        self.has_state(id, ElementState::POPOVER_OPEN)
    }

    /// Whether `id` is a dialog that was opened with `showModal()`.
    pub fn is_modal(&self, id: NodeId) -> bool {
        self.has_state(id, ElementState::MODAL)
    }

    fn has_state(&self, id: NodeId, state: ElementState) -> bool {
        self.element(id)
            .is_some_and(|element| element.element_state.contains(state))
    }

    /// Add a popover or dialog to the top layer, or remove it.
    fn set_in_top_layer(&mut self, id: NodeId, entry: Option<TopLayerEntry>, state: ElementState) {
        let active = entry.is_some();
        self.top_layer.retain(|entry| entry.node != id);
        self.top_layer.extend(entry);
        self.snapshot_node_and(id, state, |node| {
            node.flags.set(NodeFlags::TOP_LAYER, active);
            if let Some(element) = node.element_data_mut() {
                element.element_state.set(state, active);
            }
            node.mark_ancestors_dirty();
            node.insert_damage(ALL_DAMAGE);
        });
        if let Some(parent) = self.nodes[id].parent {
            self.nodes[parent].insert_damage(ALL_DAMAGE);
        }
        self.shell_provider.request_redraw();
    }

    /// Take a node out of the top layer without telling anyone, as it is being removed or isn't
    /// a popover any more.
    pub(crate) fn drop_from_top_layer(&mut self, id: NodeId) {
        for state in [ElementState::POPOVER_OPEN, ElementState::MODAL] {
            if self.has_state(id, state) {
                self.set_in_top_layer(id, None, state);
            }
        }
    }

    /// Whether `id` is within `popover`, or within one that was opened from there.
    fn is_in_popover(&self, id: NodeId, popover: NodeId) -> bool {
        let mut current = Some(id);
        // Each step goes to a popover that was opened before.
        for _ in 0..=self.top_layer.len() {
            let Some(start) = current else {
                return false;
            };
            let mut ancestors = std::iter::once(start).chain(AncestorTraverser::new(self, start));
            let Some(containing) = ancestors.find(|&id| self.is_popover_open(id)) else {
                return false;
            };
            if containing == popover {
                return true;
            }
            current = self
                .popover_invoker(containing)
                .or_else(|| self.nodes[containing].parent);
        }
        false
    }

    /// Open a popover, as `showPopover()` does.
    pub fn show_popover(&mut self, id: NodeId, invoker: Option<NodeId>, timestamp: Timestamp) {
        let Some(is_auto) = self.element(id).and_then(is_auto_popover) else {
            return;
        };
        if self.is_popover_open(id) || !self.nodes[id].flags.is_in_document() {
            return;
        }
        if is_auto {
            let origin = invoker.or(self.nodes[id].parent);
            self.hide_auto_popovers_except(origin, timestamp);
        }
        let entry = TopLayerEntry {
            node: id,
            invoker,
            backdrop: None,
        };
        self.set_in_top_layer(id, Some(entry), ElementState::POPOVER_OPEN);
        self.queue_ua_event(
            id,
            DomEventData::Toggle(BlitzToggleEvent { is_open: true }),
            timestamp,
        );
        self.focus_autofocus_in(id, timestamp);
    }

    /// Close a popover and those that were opened from it, as `hidePopover()` does.
    pub fn hide_popover(&mut self, id: NodeId, timestamp: Timestamp) {
        if !self.is_popover_open(id) {
            return;
        }
        let nested: Vec<NodeId> = self
            .top_layer
            .iter()
            .rev()
            .map(|entry| entry.node)
            .filter(|&other| other != id && self.is_popover_open(other))
            .filter(|&other| {
                self.popover_invoker(other)
                    .or(self.nodes[other].parent)
                    .is_some_and(|origin| self.is_in_popover(origin, id))
            })
            .collect();
        let had_focus = self
            .get_focussed_node_id()
            .is_some_and(|focused| self.contains(id, focused));
        let invoker = self.popover_invoker(id);
        for id in nested.into_iter().chain([id]) {
            self.set_in_top_layer(id, None, ElementState::POPOVER_OPEN);
            self.queue_ua_event(
                id,
                DomEventData::Toggle(BlitzToggleEvent { is_open: false }),
                timestamp,
            );
        }
        if had_focus {
            match invoker {
                Some(invoker) => {
                    self.set_focus_to_with_source_at(invoker, FocusSource::Script, timestamp);
                }
                None => self.clear_focus_at(timestamp),
            }
        }
    }

    fn contains(&self, ancestor: NodeId, id: NodeId) -> bool {
        id == ancestor || AncestorTraverser::new(self, id).any(|parent| parent == ancestor)
    }

    /// Close the popovers that `origin` isn't in, unless a script has to close them.
    fn hide_auto_popovers_except(&mut self, origin: Option<NodeId>, timestamp: Timestamp) {
        let outside: Vec<NodeId> = self
            .top_layer
            .iter()
            .rev()
            .map(|entry| entry.node)
            .filter(|&id| self.is_open_auto_popover(id))
            .filter(|&id| !origin.is_some_and(|origin| self.is_in_popover(origin, id)))
            .collect();
        for id in outside {
            self.hide_popover(id, timestamp);
        }
    }

    fn is_open_auto_popover(&self, id: NodeId) -> bool {
        self.is_popover_open(id) && self.element(id).and_then(is_auto_popover) == Some(true)
    }

    /// Close the popovers that the user clicked outside of.
    pub(crate) fn light_dismiss(&mut self, target: Option<NodeId>, timestamp: Timestamp) {
        if !self
            .top_layer
            .iter()
            .any(|entry| self.is_open_auto_popover(entry.node))
        {
            return;
        }
        // The button of a popover closes it by itself.
        let by_invoker = target.and_then(|target| {
            let entries = self.top_layer.iter().rev();
            entries
                .filter(|entry| entry.invoker.is_some_and(|i| self.contains(i, target)))
                .map(|entry| entry.node)
                .next()
        });
        self.hide_auto_popovers_except(by_invoker.or(target), timestamp);
    }

    /// Close what is on top because the user pressed Escape. Returns whether there was anything.
    pub(crate) fn close_topmost(&mut self, timestamp: Timestamp) -> bool {
        let closable = |entry: &&TopLayerEntry| {
            self.is_open_auto_popover(entry.node) || self.is_modal(entry.node)
        };
        let Some(id) = self
            .top_layer
            .iter()
            .rev()
            .find(closable)
            .map(|entry| entry.node)
        else {
            return false;
        };
        if self.is_modal(id) {
            // The default action of this event closes it.
            self.queue_ua_event(id, DomEventData::Cancel, timestamp);
        } else {
            self.hide_popover(id, timestamp);
        }
        true
    }

    /// Open a dialog, as `show()` and `showModal()` do.
    pub fn show_dialog(&mut self, id: NodeId, is_modal: bool, timestamp: Timestamp) {
        let is_closed_dialog = self.element(id).is_some_and(|element| {
            element.name.local == local_name!("dialog") && !element.has_attr(local_name!("open"))
        });
        if !is_closed_dialog {
            return;
        }
        self.mutate().set_attribute(id, qual_name!("open"), "");
        if is_modal && self.nodes[id].flags.is_in_document() {
            self.hide_auto_popovers_except(Some(id), timestamp);
            let previous_focus = self.get_focussed_node_id();
            let entry = TopLayerEntry {
                node: id,
                invoker: previous_focus,
                backdrop: None,
            };
            self.set_in_top_layer(id, Some(entry), ElementState::MODAL);
        }
        if !self.focus_autofocus_in(id, timestamp) {
            let first =
                TreeTraverser::new_with_root(self, id).find(|&id| self.nodes[id].is_focussable());
            match first {
                Some(first) => {
                    self.set_focus_to_with_source_at(first, FocusSource::Script, timestamp);
                }
                None => self.clear_focus_at(timestamp),
            }
        }
    }

    /// Close a dialog, as `close()` does.
    pub fn close_dialog(&mut self, id: NodeId, timestamp: Timestamp) {
        let is_open = self.element(id).is_some_and(|element| {
            element.name.local == local_name!("dialog") && element.has_attr(local_name!("open"))
        });
        if !is_open {
            return;
        }
        let previous_focus = self.popover_invoker(id);
        let was_modal = self.is_modal(id);
        self.drop_from_top_layer(id);
        self.mutate().clear_attribute(id, qual_name!("open"));
        if was_modal && let Some(previous_focus) = previous_focus {
            self.set_focus_to_with_source_at(previous_focus, FocusSource::Script, timestamp);
        }
        self.queue_ua_event(id, DomEventData::Close, timestamp);
    }

    /// The value that a dialog was closed with
    pub fn dialog_return_value(&self, id: NodeId) -> &str {
        self.dialog_return_values
            .get(&id)
            .map_or("", String::as_str)
    }

    pub fn set_dialog_return_value(&mut self, id: NodeId, value: String) {
        self.dialog_return_values.insert(id, value);
    }

    fn focus_autofocus_in(&mut self, id: NodeId, timestamp: Timestamp) -> bool {
        let target = TreeTraverser::new_with_root(self, id).find(|&id| {
            self.nodes[id].is_focussable()
                && self
                    .element(id)
                    .is_some_and(|element| element.has_attr(local_name!("autofocus")))
        });
        if let Some(target) = target {
            self.set_focus_to_with_source_at(target, FocusSource::Script, timestamp);
        }
        target.is_some()
    }

    /// Whether a modal dialog keeps the user from interacting with a node.
    pub(crate) fn is_blocked_by_modal(&self, id: NodeId) -> bool {
        let Some(modal) = self
            .top_layer
            .iter()
            .rposition(|entry| self.is_modal(entry.node))
        else {
            return false;
        };
        !self.top_layer[modal..]
            .iter()
            .any(|entry| self.contains(entry.node, id))
    }

    /// What a button does to the popover or dialog that it refers to. Returns whether it refers
    /// to any.
    pub(crate) fn activate_invoker(&mut self, invoker: NodeId, timestamp: Timestamp) -> bool {
        let Some(button) = self.element(invoker) else {
            return false;
        };
        let find = |name: &str| self.get_element_by_id(button.attr(LocalName::from(name))?);
        let action = |name: &str| {
            let action = button.attr(LocalName::from(name)).unwrap_or_default();
            action.to_ascii_lowercase()
        };

        if let Some(target) = find("commandfor") {
            let is_open = self.is_popover_open(target);
            match action("command").as_str() {
                "show-modal" => self.show_dialog(target, true, timestamp),
                "close" => {
                    let value = button.attr(local_name!("value")).map(str::to_string);
                    if let Some(value) = value {
                        self.set_dialog_return_value(target, value);
                    }
                    self.close_dialog(target, timestamp);
                }
                "request-close" => self.queue_ua_event(target, DomEventData::Cancel, timestamp),
                "show-popover" => self.toggle_by_user(target, invoker, true, timestamp),
                "hide-popover" => self.toggle_by_user(target, invoker, false, timestamp),
                "toggle-popover" => self.toggle_by_user(target, invoker, !is_open, timestamp),
                _ => return false,
            }
            return true;
        }

        let Some(target) = find("popovertarget") else {
            return false;
        };
        if self.element(target).and_then(is_auto_popover).is_none() {
            return false;
        }
        let show = match action("popovertargetaction").as_str() {
            "show" => true,
            "hide" => false,
            _ => !self.is_popover_open(target),
        };
        self.toggle_by_user(target, invoker, show, timestamp);
        true
    }

    /// Open or close a popover, unless a listener of the `beforetoggle` event prevents it.
    fn toggle_by_user(&mut self, id: NodeId, invoker: NodeId, show: bool, timestamp: Timestamp) {
        if show == self.is_popover_open(id) {
            return;
        }
        self.pending_popover_invoker = Some((id, invoker));
        self.queue_ua_event(
            id,
            DomEventData::BeforeToggle(BlitzToggleEvent { is_open: show }),
            timestamp,
        );
    }

    /// The default action of a `beforetoggle` event
    pub(crate) fn toggle_popover(&mut self, id: NodeId, show: bool, timestamp: Timestamp) {
        let invoker = self
            .pending_popover_invoker
            .take_if(|(popover, _)| *popover == id)
            .map(|(_, invoker)| invoker);
        if show {
            self.show_popover(id, invoker, timestamp);
        } else {
            self.hide_popover(id, timestamp);
        }
    }

    /// Close the dialog that a `<form method="dialog">` is in.
    pub(crate) fn submit_to_dialog(&mut self, form: NodeId, submitter: NodeId, at: Timestamp) {
        let Some(dialog) = AncestorTraverser::new(self, form).find(|&ancestor| {
            self.nodes[ancestor]
                .data
                .is_element_with_tag_name(&local_name!("dialog"))
        }) else {
            return;
        };
        let value = self
            .element(submitter)
            .filter(|element| element.is_submit_button())
            .and_then(|element| element.attr(local_name!("value")))
            .map(str::to_string);
        if let Some(value) = value {
            self.set_dialog_return_value(dialog, value);
        }
        self.close_dialog(dialog, at);
    }

    /// Update the colors of the backdrops of what is in the top layer.
    pub(crate) fn resolve_backdrops(&mut self) {
        for index in 0..self.top_layer.len() {
            let Some(id) = self.visible_layer_root(index) else {
                continue;
            };
            let color = {
                let node = &self.nodes[id];
                let guard = self.guard.read();
                let guards = StylesheetGuards::same(&guard);
                node.primary_styles().and_then(|style| {
                    let backdrop = self.stylist.lazily_compute_pseudo_element_style(
                        &guards,
                        crate::stylo::BlitzNode(node),
                        &PseudoElement::Backdrop,
                        RuleInclusion::All,
                        &style,
                        false,
                        None,
                    )?;
                    let color = &backdrop.get_background().background_color;
                    let color = color.resolve_to_absolute(&backdrop.clone_color());
                    (color.alpha > 0.0).then_some(color)
                })
            };
            self.top_layer[index].backdrop = color;
        }
    }

    /// The color to cover the window with below something in the top layer.
    pub fn backdrop_color(&self, id: NodeId) -> Option<AbsoluteColor> {
        self.top_layer
            .iter()
            .find(|entry| entry.node == id)?
            .backdrop
            .clone()
    }
}
