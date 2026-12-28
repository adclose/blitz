use std::collections::HashMap;

use crate::layout::damage::ALL_DAMAGE;
use crate::mutator::DocumentMutator;
use crate::node::{NodeData, SpecialElementData};
use crate::{BaseDocument, LocalName, local_name, ns};
use blitz_traits::events::{BlitzInputEvent, DomEventData};
use blitz_traits::node_id::NodeId;
use blitz_traits::time::Timestamp;
use style_dom::ElementState;

/// Whether an `<option>` is selected, where that isn't just what its `selected` attribute says
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct OptionState {
    selected: bool,
    /// Whether the user or a script chose it, so that the attribute no longer matters
    dirty: bool,
}

/// What the user and scripts did to the options of the document
#[derive(Default)]
pub(crate) struct SelectStates {
    options: HashMap<NodeId, OptionState>,
    /// The drop-downs that a script left without a selected option, and how many options they
    /// had then. They go back to having one when that changes.
    cleared: HashMap<NodeId, usize>,
    /// The option that shift-clicking selects a range from
    anchor: Option<NodeId>,
}

impl SelectStates {
    pub(crate) fn forget(&mut self, node_id: NodeId) {
        self.options.remove(&node_id);
        self.cleared.remove(&node_id);
        self.anchor.take_if(|anchor| *anchor == node_id);
    }
}

impl BaseDocument {
    fn is_html_element(&self, node_id: NodeId, name: LocalName) -> bool {
        self.get_node(node_id)
            .and_then(|node| node.element_data())
            .is_some_and(|element| element.name.ns == ns!(html) && element.name.local == name)
    }

    fn is_option(&self, node_id: NodeId) -> bool {
        self.is_html_element(node_id, local_name!("option"))
    }

    fn is_select(&self, node_id: NodeId) -> bool {
        self.is_html_element(node_id, local_name!("select"))
    }

    /// The options of a `<select>`, in tree order
    pub fn select_options(&self, select: NodeId) -> Vec<NodeId> {
        fn collect(doc: &BaseDocument, parent: NodeId, options: &mut Vec<NodeId>) {
            for &child in &doc.nodes[parent].children {
                let Some(element) = doc.nodes[child].element_data() else {
                    continue;
                };
                match element.name.local {
                    local_name!("option") => options.push(child),
                    local_name!("select") | local_name!("datalist") | local_name!("hr") => {}
                    _ => collect(doc, child, options),
                }
            }
        }
        let mut options = Vec::new();
        if self.get_node(select).is_some() {
            collect(self, select, &mut options);
        }
        options
    }

    /// The `<select>` that an option belongs to
    pub fn select_of_option(&self, option: NodeId) -> Option<NodeId> {
        let mut parent = self.get_node(option)?.parent;
        while let Some(id) = parent {
            let node = self.get_node(id)?;
            match node.element_data()?.name.local {
                local_name!("select") => return Some(id),
                local_name!("option") | local_name!("datalist") | local_name!("hr") => return None,
                _ => parent = node.parent,
            }
        }
        None
    }

    fn select_has_multiple(&self, select: NodeId) -> bool {
        self.nodes[select].attr(local_name!("multiple")).is_some()
    }

    /// How many rows a `<select>` shows
    fn select_display_size(&self, select: NodeId) -> u32 {
        let node = &self.nodes[select];
        node.attr(local_name!("size"))
            .and_then(|size| size.trim().parse().ok())
            .filter(|size| *size > 0)
            .unwrap_or(if self.select_has_multiple(select) {
                4
            } else {
                1
            })
    }

    /// Whether a `<select>` is a button that opens a list, as opposed to a box with rows
    pub(crate) fn is_dropdown(&self, select: NodeId) -> bool {
        self.is_select(select)
            && !self.select_has_multiple(select)
            && self.select_display_size(select) == 1
    }

    pub(crate) fn is_list_box(&self, select: NodeId) -> bool {
        self.is_select(select) && !self.is_dropdown(select)
    }

    fn option_is_marked(&self, option: NodeId) -> bool {
        match self.select_states.options.get(&option) {
            Some(state) => state.selected,
            None => self.nodes[option].attr(local_name!("selected")).is_some(),
        }
    }

    /// The selected options of a `<select>`, in tree order
    pub fn selected_options(&self, select: NodeId) -> Vec<NodeId> {
        if !self.is_select(select) {
            return Vec::new();
        }
        let mut options = self.select_options(select);
        let is_multiple = self.select_has_multiple(select);
        if self.attributes_set_control_state
            && !is_multiple
            && let Some(value) = self.nodes[select].attr(local_name!("value"))
            && !options
                .iter()
                .any(|option| self.select_states.options.contains_key(option))
        {
            options.retain(|&option| self.option_value(option) == value);
            options.truncate(1);
            return options;
        }
        if is_multiple {
            options.retain(|&option| self.option_is_marked(option));
            return options;
        }

        let marked = options.iter().rev().find(|&&id| self.option_is_marked(id));
        if let Some(&option) = marked {
            return vec![option];
        }
        let is_cleared = self.select_states.cleared.get(&select) == Some(&options.len());
        if self.select_display_size(select) > 1 || is_cleared {
            return Vec::new();
        }
        options.retain(|&option| !self.option_disabled(option));
        options.truncate(1);
        options
    }

    /// The first selected option of a `<select>`
    pub fn selected_option(&self, select: NodeId) -> Option<NodeId> {
        self.selected_options(select).first().copied()
    }

    /// Whether an `<option>` is selected
    pub fn option_selected(&self, option: NodeId) -> bool {
        match self.select_of_option(option) {
            Some(select) => self.selected_options(select).contains(&option),
            None => self.is_option(option) && self.option_is_marked(option),
        }
    }

    pub fn option_label(&self, option: NodeId) -> String {
        let label = self.nodes[option].element_data().and_then(|element| {
            let mut attrs = element.attrs().iter();
            attrs.find(|attr| attr.name.local == local_name!("label") && attr.name.ns == ns!())
        });
        label
            .map(|label| &*label.value)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.option_text(option))
    }

    pub fn option_text(&self, option: NodeId) -> String {
        fn collect(doc: &BaseDocument, parent: NodeId, text: &mut String) {
            for &child in &doc.nodes[parent].children {
                match &doc.nodes[child].data {
                    NodeData::Text(data) => text.push_str(&data.content),
                    NodeData::Element(element) if element.is_html_img() => {
                        text.push_str(element.attr(local_name!("alt")).unwrap_or_default());
                    }
                    NodeData::Element(element) if element.name.local == local_name!("script") => {}
                    NodeData::Element(_) => collect(doc, child, text),
                    _ => {}
                }
            }
        }
        let mut text = String::new();
        collect(self, option, &mut text);
        text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn option_value(&self, option: NodeId) -> String {
        self.nodes[option]
            .attr(local_name!("value"))
            .map(str::to_owned)
            .unwrap_or_else(|| self.option_text(option))
    }

    pub fn option_disabled(&self, option: NodeId) -> bool {
        let node = &self.nodes[option];
        node.attr(local_name!("disabled")).is_some()
            || node.parent.is_some_and(|parent| {
                self.nodes[parent]
                    .data
                    .is_element_with_tag_name(&local_name!("optgroup"))
                    && self.nodes[parent].attr(local_name!("disabled")).is_some()
            })
    }

    /// The value of a `<select>`: that of its first selected option
    pub fn select_value(&self, select: NodeId) -> String {
        self.selected_option(select)
            .map(|option| self.option_value(option))
            .unwrap_or_default()
    }

    /// Whether a required `<select>` still needs the user to choose something
    pub(crate) fn is_select_value_missing(&self, select: NodeId) -> bool {
        let selected = self.selected_options(select);
        // The first option is a placeholder if it has no value.
        let placeholder = self
            .select_options(select)
            .first()
            .copied()
            .filter(|&option| {
                self.is_dropdown(select)
                    && self.nodes[option].parent == Some(select)
                    && self.option_value(option).is_empty()
            });
        selected.iter().all(|&option| Some(option) == placeholder)
    }

    /// Select an option and nothing else, or no option at all.
    ///
    /// Returns `false` if it isn't an option of the `<select>`.
    pub fn set_selected_option(&mut self, select: NodeId, option: Option<NodeId>) -> bool {
        if !self.is_select(select) {
            return false;
        }
        let options = self.select_options(select);
        if option.is_some_and(|id| !options.contains(&id)) {
            return false;
        }
        for &id in &options {
            let selected = Some(id) == option;
            let state = OptionState {
                selected,
                dirty: true,
            };
            self.select_states.options.insert(id, state);
        }
        match option {
            Some(_) => self.select_states.cleared.remove(&select),
            None => self.select_states.cleared.insert(select, options.len()),
        };
        self.sync_select(select);
        true
    }

    /// Set whether an `<option>` is selected, as a script does through its `selected` property.
    pub fn set_option_selected(&mut self, option: NodeId, selected: bool) {
        if !self.is_option(option) {
            return;
        }
        self.mark_option(option, selected, true);
        if let Some(select) = self.select_of_option(option) {
            self.select_states.cleared.remove(&select);
            self.sync_select(select);
        }
    }

    /// Select an option, or deselect it. The other options are deselected if there can only be one.
    fn mark_option(&mut self, option: NodeId, selected: bool, dirty: bool) {
        let state = OptionState { selected, dirty };
        self.select_states.options.insert(option, state);
        let Some(select) = self.select_of_option(option).filter(|_| selected) else {
            return;
        };
        if self.select_has_multiple(select) {
            return;
        }
        for id in self.select_options(select) {
            if id != option && self.option_is_marked(id) {
                let states = &mut self.select_states.options;
                let dirty = states.get(&id).is_some_and(|state| state.dirty);
                let selected = false;
                states.insert(id, OptionState { selected, dirty });
            }
        }
    }

    /// The `selected` attribute of an option was added or removed.
    pub(crate) fn option_attribute_changed(&mut self, option: NodeId, selected: bool) {
        let state = self.select_states.options.get(&option);
        if self.is_option(option)
            && !state.is_some_and(|state| state.dirty)
            && self.select_of_option(option).is_some()
        {
            self.mark_option(option, selected, false);
        }
    }

    /// Go back to the options that the markup selects.
    pub(crate) fn reset_select(&mut self, select: NodeId) -> bool {
        if !self.is_select(select) {
            return false;
        }
        for option in self.select_options(select) {
            self.select_states.options.remove(&option);
        }
        self.select_states.cleared.remove(&select);
        self.sync_select(select);
        true
    }

    /// Bring the label and the `:checked` states of a `<select>` up to date.
    pub(crate) fn sync_select(&mut self, select: NodeId) {
        let selected = self.selected_options(select);
        for option in self.select_options(select) {
            let is_selected = selected.contains(&option);
            let state = self.nodes[option].element_state();
            if state.contains(ElementState::CHECKED) != is_selected {
                self.snapshot_node_and(option, ElementState::CHECKED, |node| {
                    if let Some(element) = node.element_data_mut() {
                        element
                            .element_state
                            .set(ElementState::CHECKED, is_selected);
                    }
                    node.mark_ancestors_dirty();
                });
                self.has_changes = true;
            }
        }
        self.mark_form_state_dirty(select);
        self.sync_option_labels(select);

        let label = selected
            .first()
            .map(|&option| self.option_label(option))
            .unwrap_or_default();
        let node = &mut self.nodes[select];
        if let Some(SpecialElementData::Select(data)) = node
            .element_data_mut()
            .map(|element| &mut element.special_data)
        {
            data.selected = selected.first().copied();
            if data.label != label {
                data.label = label;
                node.insert_damage(ALL_DAMAGE);
                node.mark_ancestors_dirty();
            }
        }
        self.shell_provider.request_redraw();
    }

    /// Give the options the labels that they show in a list with rows.
    fn sync_option_labels(&mut self, select: NodeId) {
        let is_list_box = self.is_list_box(select);
        for option in self.select_options(select) {
            let label = is_list_box.then(|| self.option_label(option));
            let node = &mut self.nodes[option];
            let Some(element) = node.element_data_mut() else {
                continue;
            };
            let current = match &element.special_data {
                SpecialElementData::Option(label) => Some(label),
                _ => None,
            };
            if current != label.as_ref() {
                element.special_data = match label {
                    Some(label) => SpecialElementData::Option(label),
                    None => SpecialElementData::None,
                };
                node.insert_damage(ALL_DAMAGE);
                node.mark_ancestors_dirty();
            }
        }
    }

    /// Fire the events for a selection that the user changed.
    pub(crate) fn queue_select_events(&mut self, select: NodeId, timestamp: Timestamp) {
        let value = self.select_value(select);
        let input = BlitzInputEvent {
            value: value.clone(),
        };
        self.queue_ua_event(select, DomEventData::Input(input), timestamp);
        let change = BlitzInputEvent { value };
        self.queue_ua_event(select, DomEventData::Change(change), timestamp);
    }

    /// The `<select>` with rows that a node is in, and the option it is in
    pub(crate) fn list_box_at(&self, node_id: NodeId) -> Option<(NodeId, Option<NodeId>)> {
        let mut option = None;
        let mut current = Some(node_id);
        while let Some(id) = current {
            if self.is_option(id) {
                option = Some(id);
            } else if self.is_select(id) {
                return self.is_list_box(id).then_some((id, option));
            }
            current = self.get_node(id)?.parent;
        }
        None
    }

    /// Select the options of a `<select>` with rows between the anchor and another option.
    fn select_range(&mut self, select: NodeId, option: NodeId) {
        let options = self.select_options(select);
        let position = |id: Option<NodeId>| options.iter().position(|&other| Some(other) == id);
        let (Some(end), anchor) = (position(Some(option)), self.select_states.anchor) else {
            return;
        };
        let start = position(anchor).unwrap_or(end);
        let range = start.min(end)..=start.max(end);
        for (index, &id) in options.iter().enumerate() {
            let selected = range.contains(&index) && !self.option_disabled(id);
            self.mark_option(id, selected, true);
        }
        self.sync_select(select);
    }

    /// The user pressed the button on an option of a `<select>` with rows.
    pub(crate) fn press_list_box_option(
        &mut self,
        select: NodeId,
        option: NodeId,
        extend: bool,
        toggle: bool,
        timestamp: Timestamp,
    ) {
        if self.option_disabled(option) {
            return;
        }
        let before = self.selected_options(select);
        let is_multiple = self.select_has_multiple(select);
        if extend && is_multiple {
            self.select_range(select, option);
        } else {
            self.select_states.anchor = Some(option);
            if toggle && is_multiple {
                let selected = !before.contains(&option);
                self.set_option_selected(option, selected);
            } else {
                self.set_selected_option(select, Some(option));
            }
        }
        if self.selected_options(select) != before {
            self.queue_select_events(select, timestamp);
        }
    }

    pub(crate) fn is_registered_select(&self, node_id: NodeId) -> bool {
        self.select_nodes.contains(&node_id)
    }
}

impl DocumentMutator<'_> {
    /// Note that the options of the `<select>` around a node may have changed.
    pub(crate) fn mark_select_dirty(&mut self, node_id: NodeId) {
        if self.doc.select_nodes.is_empty() {
            return;
        }
        // An option doesn't have much of a tree above it.
        const MAX_DEPTH: usize = 8;
        let mut ancestor = Some(node_id);
        for _ in 0..MAX_DEPTH {
            let Some(id) = ancestor else {
                return;
            };
            if self.doc.is_registered_select(id) {
                self.doc.dirty_select_nodes.insert(id);
                return;
            }
            ancestor = self.doc.nodes[id].parent;
        }
    }

    pub(crate) fn mark_select_dirty_for_attribute(&mut self, node_id: NodeId) {
        let is_relevant = self.doc.nodes[node_id]
            .element_data()
            .is_some_and(|element| {
                matches!(
                    element.name.local,
                    local_name!("select") | local_name!("option") | local_name!("optgroup")
                )
            });
        if is_relevant {
            self.mark_select_dirty(node_id);
        }
    }

    pub(crate) fn refresh_selects(&mut self) {
        if self.doc.dirty_select_nodes.is_empty() {
            return;
        }
        for id in std::mem::take(&mut self.doc.dirty_select_nodes) {
            if !self.doc.is_registered_select(id) {
                continue;
            }
            let is_disabled = self.doc.nodes[id].attr(local_name!("disabled")).is_some();
            let is_dropdown = self.doc.is_dropdown(id);
            if self.doc.open_select == Some(id) && (is_disabled || !is_dropdown) {
                self.doc.close_select();
            }

            let value = self.doc.nodes[id]
                .attr(local_name!("value"))
                .filter(|_| self.doc.attributes_set_control_state)
                .map(str::to_owned);
            let options = self.doc.select_options(id);
            let previous = match &self.doc.nodes[id].element_data().unwrap().special_data {
                SpecialElementData::Select(data) => Some(data.clone()),
                _ => None,
            };
            if value.is_some() && previous.as_ref().is_some_and(|data| data.value != value) {
                // The attribute says what is selected again.
                for option in &options {
                    self.doc.select_states.options.remove(option);
                }
            }

            let mut labels: Vec<_> = options
                .iter()
                .filter(|_| is_dropdown)
                .map(|&option| self.doc.option_label(option))
                .collect();
            // The widest one is among those with the most characters, nearly always.
            const CANDIDATES: usize = 4;
            labels.sort_by_key(|label| std::cmp::Reverse(label.chars().count()));
            labels.dedup();
            labels.truncate(CANDIDATES);
            let has_new_labels = previous
                .as_ref()
                .is_some_and(|data| data.longest_labels != labels);

            let data = is_dropdown.then(|| {
                let mut data = previous.clone().unwrap_or_default();
                data.longest_labels = labels;
                data.value = value;
                data.highlighted = data.highlighted.filter(|option| {
                    options.contains(option) && !self.doc.option_disabled(*option)
                });
                data
            });
            if data.is_some() != previous.is_some() || has_new_labels {
                self.doc.nodes[id].insert_damage(ALL_DAMAGE);
                self.doc.nodes[id].mark_ancestors_dirty();
            }
            self.doc.nodes[id].element_data_mut().unwrap().special_data = match data {
                Some(data) => SpecialElementData::Select(data),
                None => SpecialElementData::None,
            };
            self.doc.sync_select(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentConfig, qual_name};

    fn fixture() -> (BaseDocument, NodeId, NodeId, NodeId) {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let root = doc.root_node_id;
        let (select, first, second);
        {
            let mut m = doc.mutate();
            select = m.create_element(qual_name!("select", html), vec![]);
            first = m.create_element(qual_name!("option", html), vec![]);
            second = m.create_element(qual_name!("option", html), vec![]);
            let text = m.create_text_node("  Second\n label  ");
            m.append_children(second, &[text]);
            m.append_children(select, &[first, second]);
            m.append_children(root, &[select]);
        }
        (doc, select, first, second)
    }

    #[test]
    fn select_initial_selectedness() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let root = doc.root_node_id;
        let (select, first, last);
        {
            let mut m = doc.mutate();
            select = m.create_element(qual_name!("select", html), vec![]);
            first = m.create_element(qual_name!("option", html), vec![]);
            last = m.create_element(qual_name!("option", html), vec![]);
            m.set_attribute(first, qual_name!("selected"), "");
            m.set_attribute(last, qual_name!("selected"), "");
            m.append_children(select, &[first, last]);
            m.append_children(root, &[select]);
        }
        assert_eq!(doc.selected_option(select), Some(last));
        {
            let mut m = doc.mutate();
            m.clear_attribute(first, qual_name!("selected"));
            m.clear_attribute(last, qual_name!("selected"));
            m.set_attribute(first, qual_name!("disabled"), "");
            m.set_attribute(last, qual_name!("label"), "Displayed label");
        }
        assert_eq!(doc.selected_option(select), Some(last));
        assert_eq!(doc.option_label(last), "Displayed label");
        let SpecialElementData::Select(data) =
            &doc.nodes[select].element_data().unwrap().special_data
        else {
            panic!()
        };
        assert_eq!(data.label, "Displayed label");
    }

    #[test]
    fn select_initial_and_attribute_selection() {
        let (mut doc, select, first, second) = fixture();
        assert_eq!(doc.selected_option(select), Some(first));
        doc.mutate()
            .set_attribute(first, qual_name!("selected"), "");
        doc.mutate()
            .set_attribute(second, qual_name!("selected"), "");
        assert_eq!(doc.selected_option(select), Some(second));
        assert_eq!(doc.option_label(second), "Second label");
        doc.mutate().clear_attribute(second, qual_name!("selected"));
        assert_eq!(doc.selected_option(select), Some(first));
        doc.mutate()
            .set_attribute(select, qual_name!("value"), "Second label");
        assert_eq!(doc.selected_option(select), Some(second));
        doc.mutate()
            .set_attribute(select, qual_name!("value"), "missing");
        assert_eq!(doc.selected_option(select), None);
    }

    #[test]
    fn select_disabled_optgroup_and_removal() {
        let (mut doc, select, first, second) = fixture();
        let group;
        {
            let mut m = doc.mutate();
            group = m.create_element(qual_name!("optgroup", html), vec![]);
            m.append_children(group, &[first]);
            m.insert_nodes_before(second, &[group]);
            m.set_attribute(group, qual_name!("disabled"), "");
        }
        assert_eq!(doc.selected_option(select), Some(second));
        doc.mutate().remove_and_drop_node(second);
        assert_eq!(doc.selected_option(select), None);
        doc.mutate().clear_attribute(group, qual_name!("disabled"));
        assert_eq!(doc.selected_option(select), Some(first));
        assert!(!doc.set_selected_option(select, Some(group)));
        assert!(doc.set_selected_option(select, None));
        assert_eq!(doc.selected_option(select), None);
    }

    #[test]
    fn select_empty_and_unsupported() {
        let (mut doc, select, first, second) = fixture();
        doc.mutate()
            .set_attribute(select, qual_name!("multiple"), "");
        assert!(!matches!(
            doc.nodes[select].element_data().unwrap().special_data,
            SpecialElementData::Select(_)
        ));
        doc.mutate().clear_attribute(select, qual_name!("multiple"));
        doc.mutate().remove_and_drop_node(first);
        doc.mutate().remove_and_drop_node(second);
        assert_eq!(doc.selected_option(select), None);
        doc.mutate().set_attribute(select, qual_name!("size"), "2");
        assert!(!matches!(
            doc.nodes[select].element_data().unwrap().special_data,
            SpecialElementData::Select(_)
        ));
    }

    #[test]
    fn select_dirty_tracking_and_registration() {
        let (mut doc, select, _, second) = fixture();
        assert!(doc.select_nodes.contains(&select));
        assert!(doc.dirty_select_nodes.is_empty());
        let root = doc.root_node_id;
        {
            let mut m = doc.mutate();
            let unrelated = m.create_element(qual_name!("div", html), vec![]);
            m.append_children(root, &[unrelated]);
            m.set_attribute(unrelated, qual_name!("title"), "unrelated");
            assert!(m.doc.dirty_select_nodes.is_empty());
            m.set_attribute(second, qual_name!("label"), "Updated");
            assert_eq!(m.doc.dirty_select_nodes.len(), 1);
            assert!(m.doc.dirty_select_nodes.contains(&select));
        }
        assert!(doc.dirty_select_nodes.is_empty());
        doc.mutate().remove_node(select);
        assert!(!doc.select_nodes.contains(&select));
        assert!(doc.dirty_select_nodes.is_empty());
        doc.mutate().append_children(root, &[select]);
        assert!(doc.select_nodes.contains(&select));
        doc.mutate().remove_and_drop_node(select);
        assert!(!doc.select_nodes.contains(&select));
        assert!(doc.dirty_select_nodes.is_empty());
    }

    #[test]
    fn select_label_is_not_a_dom_child() {
        let (mut doc, select, first, second) = fixture();
        assert_eq!(&*doc.nodes[select].children, &[first, second]);
        assert!(doc.set_selected_option(select, Some(second)));
        assert_eq!(&*doc.nodes[select].children, &[first, second]);
        assert!(!doc.set_selected_option(select, Some(doc.root_node_id)));
        assert_eq!(doc.selected_option(select), Some(second));
        assert!(doc.set_selected_option(select, None));
        let SpecialElementData::Select(data) =
            &doc.nodes[select].element_data().unwrap().special_data
        else {
            panic!()
        };
        assert!(data.label.is_empty());
        assert_eq!(&*doc.nodes[select].children, &[first, second]);
    }

    #[test]
    fn select_non_html_namespace_is_not_registered() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let root = doc.root_node_id;
        let select;
        {
            let mut m = doc.mutate();
            select = m.create_element(qual_name!("select", svg), vec![]);
            m.append_children(root, &[select]);
            m.set_attribute(select, qual_name!("value"), "value");
        }
        assert!(!doc.select_nodes.contains(&select));
        assert!(matches!(
            doc.nodes[select].element_data().unwrap().special_data,
            SpecialElementData::None
        ));
        assert!(!doc.open_select(select));
        assert!(!doc.set_selected_option(select, None));
    }

    #[test]
    fn select_option_text_mutations_update_label() {
        let (mut doc, select, _, second) = fixture();
        assert!(doc.set_selected_option(select, Some(second)));
        let text = doc.nodes[second].children[0];
        {
            let mut m = doc.mutate();
            m.set_node_text(text, "Changed");
            assert!(m.doc.dirty_select_nodes.contains(&select));
        }
        doc.mutate().append_text_to_node(text, " text").unwrap();
        let SpecialElementData::Select(data) =
            &doc.nodes[select].element_data().unwrap().special_data
        else {
            panic!()
        };
        assert_eq!(data.label, "Changed text");
        assert!(doc.dirty_select_nodes.is_empty());
    }
}
