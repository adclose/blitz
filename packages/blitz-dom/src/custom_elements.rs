//! What the document has to know about [custom elements](https://html.spec.whatwg.org/#custom-elements):
//! which elements are custom, and what has happened to them that their class wants to hear about.
//!
//! The classes, and calling them, are up to the script engine. It takes the reactions that are
//! recorded here after each change it makes. Without any definitions, nothing is recorded.

use std::collections::{HashMap, VecDeque};

use markup5ever::{LocalName, QualName, local_name, ns};
use style_dom::ElementState;

use crate::{BaseDocument, NodeId};

/// Whether an HTML element with this name can be defined by a script
pub fn is_valid_custom_element_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('-')
        && !name.contains(|c: char| c.is_ascii_uppercase() || "\0\t\n\x0C\r />".contains(c))
        && !matches!(
            name,
            "annotation-xml"
                | "color-profile"
                | "font-face"
                | "font-face-src"
                | "font-face-uri"
                | "font-face-format"
                | "font-face-name"
                | "missing-glyph"
        )
}

/// Something that the class of a custom element has to be told
#[derive(Clone, Debug, PartialEq)]
pub enum CustomElementReaction {
    /// There is a definition for the element, which isn't custom yet.
    Upgrade,
    Connected,
    Disconnected,
    AttributeChanged {
        name: QualName,
        old_value: Option<String>,
        new_value: Option<String>,
    },
}

struct Definition {
    /// The name of the elements, which differs from that of the definition if these have an `is`
    local_name: LocalName,
    observed_attributes: Vec<LocalName>,
}

struct CustomElement {
    definition: LocalName,
    /// Whether the constructor has succeeded
    is_custom: bool,
}

#[derive(Default)]
pub(crate) struct CustomElements {
    definitions: HashMap<LocalName, Definition>,
    elements: HashMap<NodeId, CustomElement>,
    /// The `is` that elements were created with
    is_values: HashMap<NodeId, LocalName>,
    reactions: HashMap<NodeId, VecDeque<CustomElementReaction>>,
    /// The elements with new reactions, in the order in which these are due
    queue: Vec<NodeId>,
}

impl CustomElements {
    fn push(&mut self, node_id: NodeId, reaction: CustomElementReaction) {
        self.reactions
            .entry(node_id)
            .or_default()
            .push_back(reaction);
        if self.queue.last() != Some(&node_id) {
            self.queue.push(node_id);
        }
    }

    /// Whether `node_id` is custom and its class observes the attribute
    fn observes(&self, node_id: NodeId, attribute: &LocalName) -> bool {
        let element = self.elements.get(&node_id).filter(|el| el.is_custom);
        element
            .and_then(|element| self.definitions.get(&element.definition))
            .is_some_and(|definition| definition.observed_attributes.contains(attribute))
    }

    pub(crate) fn forget(&mut self, node_id: NodeId) {
        if !self.is_values.is_empty() {
            self.is_values.remove(&node_id);
        }
        if !self.definitions.is_empty() {
            self.elements.remove(&node_id);
            self.reactions.remove(&node_id);
        }
    }
}

impl BaseDocument {
    /// Define the elements called `local_name`, or if `name` is another one, those of them that
    /// have it as their `is`. Existing ones in the document are going to be upgraded.
    pub fn define_custom_element(
        &mut self,
        name: LocalName,
        local_name: LocalName,
        observed_attributes: Vec<LocalName>,
    ) {
        let definition = Definition {
            local_name,
            observed_attributes,
        };
        self.custom_elements.definitions.insert(name, definition);
        self.upgrade_custom_elements(self.root_node_id);
    }

    /// Upgrade those elements among `root_id` and its descendants that are not custom yet but have
    /// a definition.
    pub fn upgrade_custom_elements(&mut self, root_id: NodeId) {
        if self.custom_elements.definitions.is_empty() {
            return;
        }
        for node_id in self.light_subtree(root_id) {
            self.try_to_upgrade(node_id);
        }
    }

    /// `node_id` and its descendants in tree order, with those in shadow trees but without the
    /// contents of templates
    fn light_subtree(&self, node_id: NodeId) -> Vec<NodeId> {
        let mut subtree = Vec::new();
        let mut stack = vec![node_id];
        while let Some(node_id) = stack.pop() {
            if let Some(node) = self.get_node(node_id) {
                subtree.push(node_id);
                stack.extend(node.children.iter().rev().copied());
                stack.extend(node.shadow_root().map(|root| root.id));
            }
        }
        subtree
    }

    /// The name of the definition that applies to an element
    fn custom_element_definition(&self, node_id: NodeId) -> Option<&LocalName> {
        let name = &self.get_node(node_id)?.element_data()?.name;
        let this = &self.custom_elements;
        let applies = |definition: &&LocalName| {
            name.ns == ns!(html)
                && this
                    .definitions
                    .get(*definition)
                    .is_some_and(|definition| definition.local_name == name.local)
        };
        let is_value = || this.is_values.get(&node_id).filter(applies);
        Some(&name.local).filter(applies).or_else(is_value)
    }

    fn try_to_upgrade(&mut self, node_id: NodeId) {
        if !self.custom_elements.elements.contains_key(&node_id)
            && self.custom_element_definition(node_id).is_some()
        {
            self.custom_elements
                .push(node_id, CustomElementReaction::Upgrade);
        }
    }

    /// The first step of an upgrade: until it is [finished](Self::finish_custom_element), it
    /// counts as failed. Returns the name of the definition, unless there is nothing to do.
    pub fn start_custom_element_upgrade(&mut self, node_id: NodeId) -> Option<LocalName> {
        if self.custom_elements.elements.contains_key(&node_id) {
            return None;
        }
        let name = self.custom_element_definition(node_id)?.clone();
        let observed = &self.custom_elements.definitions[&name].observed_attributes;
        let node = self.get_node(node_id)?;
        let attrs = node.element_data()?.attrs().iter();
        let mut reactions: Vec<_> = attrs
            .filter(|attr| observed.contains(&attr.name.local))
            .map(|attr| CustomElementReaction::AttributeChanged {
                name: attr.name.clone(),
                old_value: None,
                new_value: Some(attr.value.clone()),
            })
            .collect();
        if node.flags.is_in_document() {
            reactions.push(CustomElementReaction::Connected);
        }
        let element = CustomElement {
            definition: name.clone(),
            is_custom: false,
        };
        self.custom_elements.elements.insert(node_id, element);
        // The element is being processed, so this doesn't put it into the queue.
        let queue = self.custom_elements.reactions.entry(node_id).or_default();
        queue.extend(reactions);
        Some(name)
    }

    /// The constructor of the class called `definition` has succeeded for the element.
    pub fn finish_custom_element(&mut self, node_id: NodeId, definition: LocalName) {
        let element = CustomElement {
            definition,
            is_custom: true,
        };
        self.custom_elements.elements.insert(node_id, element);
        self.snapshot_node_and(node_id, ElementState::DEFINED, |node| {
            if let Some(element) = node.element_data_mut() {
                element.element_state.insert(ElementState::DEFINED);
            }
            node.mark_ancestors_dirty();
        });
    }

    /// The constructor has failed. The element will stay as it is.
    pub fn fail_custom_element(&mut self, node_id: NodeId, definition: LocalName) {
        let element = CustomElement {
            definition,
            is_custom: false,
        };
        self.custom_elements.elements.insert(node_id, element);
        self.custom_elements.reactions.remove(&node_id);
    }

    /// Set the `is` of an element that has just been created.
    pub fn set_custom_element_is(&mut self, node_id: NodeId, is: LocalName) {
        self.custom_elements.is_values.insert(node_id, is);
        if let Some(element) = self
            .get_node_mut(node_id)
            .and_then(|node| node.element_data_mut())
        {
            element.element_state.remove(ElementState::DEFINED);
        }
    }

    /// Give a clone the `is` that the original was created with.
    pub fn copy_custom_element_is(&mut self, from: NodeId, to: NodeId) {
        if let Some(is) = self.custom_elements.is_values.get(&from).cloned() {
            self.set_custom_element_is(to, is);
        }
    }

    /// Whether there are elements to [take](Self::take_custom_element_queue)
    pub fn has_custom_element_reactions(&self) -> bool {
        !self.custom_elements.queue.is_empty()
    }

    /// The elements that have reactions, in the order in which these are due
    pub fn take_custom_element_queue(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.custom_elements.queue)
    }

    pub fn next_custom_element_reaction(
        &mut self,
        node_id: NodeId,
    ) -> Option<CustomElementReaction> {
        let reactions = self.custom_elements.reactions.get_mut(&node_id)?;
        let reaction = reactions.pop_front();
        if reactions.is_empty() {
            self.custom_elements.reactions.remove(&node_id);
        }
        reaction
    }

    /// The subtree has been inserted into the document.
    pub(crate) fn custom_elements_connected(&mut self, root_id: NodeId) {
        if self.custom_elements.definitions.is_empty() {
            return;
        }
        for node_id in self.light_subtree(root_id) {
            if self.is_custom_element(node_id) {
                self.custom_elements
                    .push(node_id, CustomElementReaction::Connected);
            } else {
                self.try_to_upgrade(node_id);
            }
        }
    }

    /// The subtree has been removed from the document.
    pub(crate) fn custom_elements_disconnected(&mut self, root_id: NodeId) {
        if self.custom_elements.elements.is_empty() {
            return;
        }
        for node_id in self.light_subtree(root_id) {
            if self.is_custom_element(node_id) {
                self.custom_elements
                    .push(node_id, CustomElementReaction::Disconnected);
            }
        }
    }

    /// Whether the constructor of a class has succeeded for the element
    pub fn is_custom_element(&self, node_id: NodeId) -> bool {
        let element = self.custom_elements.elements.get(&node_id);
        element.is_some_and(|element| element.is_custom)
    }

    /// An attribute is about to change to `new_value`.
    pub(crate) fn custom_element_attribute_changes(
        &mut self,
        node_id: NodeId,
        name: &QualName,
        new_value: Option<&str>,
    ) {
        if self.custom_elements.elements.is_empty()
            || !self.custom_elements.observes(node_id, &name.local)
        {
            return;
        }
        let element = self.get_node(node_id).and_then(|node| node.element_data());
        let attr = element.and_then(|el| el.attrs().iter().find(|attr| attr.name == *name));
        let reaction = CustomElementReaction::AttributeChanged {
            name: name.clone(),
            old_value: attr.map(|attr| attr.value.clone()),
            new_value: new_value.map(str::to_string),
        };
        self.custom_elements.push(node_id, reaction);
    }

    /// Whether the class of a custom element has to know about changes of its `style`
    pub(crate) fn is_style_observed_by_class(&self, node_id: NodeId) -> bool {
        !self.custom_elements.elements.is_empty()
            && self
                .custom_elements
                .observes(node_id, &local_name!("style"))
    }

    /// A property of the `style` attribute has changed, which had the value `old_value`.
    pub(crate) fn custom_element_style_changed(
        &mut self,
        node_id: NodeId,
        old_value: Option<String>,
    ) {
        if !self.is_style_observed_by_class(node_id) {
            return;
        }
        let element = self.get_node(node_id).and_then(|node| node.element_data());
        let new_value = element.and_then(|element| element.attr(local_name!("style")));
        let reaction = CustomElementReaction::AttributeChanged {
            name: QualName::new(None, ns!(), local_name!("style")),
            old_value,
            new_value: new_value.map(str::to_string),
        };
        self.custom_elements.push(node_id, reaction);
    }
}
