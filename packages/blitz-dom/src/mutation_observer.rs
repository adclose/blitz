//! Recording changes of the DOM for [mutation observers](https://dom.spec.whatwg.org/#mutation-observers).
//!
//! Which observers a change concerns depends on the tree at that moment, so this is decided right
//! away. Without any observers, nothing is recorded.

use std::collections::HashMap;
use std::sync::Arc;

use markup5ever::{LocalName, QualName, local_name, ns};

use crate::node::NodeData;
use crate::{BaseDocument, NodeId};

/// What an observer wants to know about a node, like `MutationObserverInit`
#[derive(Clone, Debug, Default)]
pub struct MutationObserverOptions {
    pub child_list: bool,
    pub attributes: bool,
    pub character_data: bool,
    /// Also observe all descendants
    pub subtree: bool,
    pub attribute_old_value: bool,
    pub character_data_old_value: bool,
    /// Only observe these attributes
    pub attribute_filter: Option<Vec<LocalName>>,
}

/// A change of the DOM
#[derive(Clone, Debug, PartialEq)]
pub struct ObservedMutation {
    pub target: NodeId,
    pub kind: ObservedMutationKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObservedMutationKind {
    ChildList {
        added: Vec<NodeId>,
        removed: Vec<NodeId>,
        previous_sibling: Option<NodeId>,
        next_sibling: Option<NodeId>,
    },
    Attribute {
        name: QualName,
        /// Only if the observer wants it, like the one below
        old_value: Option<String>,
    },
    CharacterData {
        old_value: Option<String>,
    },
}

struct Registration {
    observer: u64,
    options: Arc<MutationObserverOptions>,
    /// Whether this is for a node that has been removed from an observed tree, whose changes
    /// still count until the observer is notified
    is_transient: bool,
}

/// A change of a child list that consists of several steps but counts as one
struct Replacement {
    target: NodeId,
    added: Vec<NodeId>,
    removed: Vec<NodeId>,
    previous_sibling: Option<NodeId>,
    next_sibling: Option<NodeId>,
}

#[derive(Default)]
pub(crate) struct MutationObservers {
    registrations: HashMap<NodeId, Vec<Registration>>,
    records: Vec<(u64, ObservedMutation)>,
    replacement: Option<Replacement>,
    needs_notification: bool,
}

impl BaseDocument {
    /// Record changes of `node_id` for `observer`, a number that the caller has chosen. This
    /// replaces the options if the observer observes the node already.
    pub fn observe_mutations(
        &mut self,
        observer: u64,
        node_id: NodeId,
        options: MutationObserverOptions,
    ) {
        let options = Arc::new(options);
        let registrations = self
            .mutation_observers
            .registrations
            .entry(node_id)
            .or_default();
        let existing = registrations
            .iter_mut()
            .find(|other| other.observer == observer && !other.is_transient);
        match existing {
            Some(existing) => {
                let old = std::mem::replace(&mut existing.options, options);
                self.remove_transient_observers(|registration| {
                    registration.observer == observer && Arc::ptr_eq(&registration.options, &old)
                });
            }
            None => registrations.push(Registration {
                observer,
                options,
                is_transient: false,
            }),
        }
    }

    /// Stop recording for `observer`, and forget what has been recorded.
    pub fn disconnect_mutation_observer(&mut self, observer: u64) {
        let observers = &mut self.mutation_observers;
        observers.registrations.retain(|_, registrations| {
            registrations.retain(|registration| registration.observer != observer);
            !registrations.is_empty()
        });
        observers.records.retain(|(other, _)| *other != observer);
    }

    /// Take what has been recorded for `observer`. `is_notified` tells that it is being notified,
    /// rather than asking on its own.
    pub fn take_mutation_records(
        &mut self,
        observer: u64,
        is_notified: bool,
    ) -> Vec<ObservedMutation> {
        if is_notified {
            self.remove_transient_observers(|registration| registration.observer == observer);
        }
        let records = &mut self.mutation_observers.records;
        records
            .extract_if(.., |(other, _)| *other == observer)
            .map(|(_, record)| record)
            .collect()
    }

    /// The observers to notify, in ascending order. These have something to report, or have to
    /// stop observing removed nodes.
    pub fn take_pending_mutation_observers(&mut self) -> Vec<u64> {
        let this = &mut self.mutation_observers;
        if !std::mem::take(&mut this.needs_notification) {
            return Vec::new();
        }
        let transient = this.registrations.values().flatten();
        let transient = transient.filter(|registration| registration.is_transient);
        let mut observers: Vec<u64> = transient
            .map(|registration| registration.observer)
            .chain(this.records.iter().map(|(observer, _)| *observer))
            .collect();
        observers.sort_unstable();
        observers.dedup();
        observers
    }

    /// Whether mutation observers have to be notified
    pub fn has_pending_mutation_observers(&self) -> bool {
        self.mutation_observers.needs_notification
    }

    fn remove_transient_observers(&mut self, should_remove: impl Fn(&Registration) -> bool) {
        let registrations = &mut self.mutation_observers.registrations;
        registrations.retain(|_, registrations| {
            registrations
                .retain(|registration| !(registration.is_transient && should_remove(registration)));
            !registrations.is_empty()
        });
    }

    fn has_mutation_observers(&self) -> bool {
        !self.mutation_observers.registrations.is_empty()
    }

    /// Call `visit` for the registrations of `target` and its ancestors that cover `target`.
    fn visit_mutation_observers(&self, target: NodeId, mut visit: impl FnMut(&Registration)) {
        let mut current = Some(target);
        while let Some(id) = current {
            let registrations = self.mutation_observers.registrations.get(&id);
            for registration in registrations.into_iter().flatten() {
                if id == target || registration.options.subtree {
                    visit(registration);
                }
            }
            current = self.get_node(id).and_then(|node| node.parent);
        }
    }

    /// Record a change for all observers that `wants` returns something for: whether they want
    /// the old value.
    fn record_mutation(
        &mut self,
        target: NodeId,
        wants: impl Fn(&MutationObserverOptions) -> Option<bool>,
        kind: impl Fn(bool) -> ObservedMutationKind,
    ) {
        let mut interested: Vec<(u64, bool)> = Vec::new();
        self.visit_mutation_observers(target, |registration| {
            let Some(wants_old_value) = wants(&registration.options) else {
                return;
            };
            let observer = registration.observer;
            match interested.iter_mut().find(|(other, _)| *other == observer) {
                Some((_, old_value)) => *old_value |= wants_old_value,
                None => interested.push((observer, wants_old_value)),
            }
        });
        self.mutation_observers.needs_notification |= !interested.is_empty();
        let records = interested.into_iter().map(|(observer, wants_old_value)| {
            let kind = kind(wants_old_value);
            (observer, ObservedMutation { target, kind })
        });
        self.mutation_observers.records.extend(records);
    }

    /// An attribute is about to change.
    pub(crate) fn record_attribute_mutation(&mut self, target: NodeId, name: &QualName) {
        self.tree_version += 1;
        if !self.has_mutation_observers() {
            return;
        }
        let Some(element) = self.get_node(target).and_then(|node| node.element_data()) else {
            return;
        };
        let old_value = element
            .attrs
            .iter()
            .find(|attr| attr.name == *name)
            .map(|attr| attr.value.to_string());
        self.record_mutation(
            target,
            |options| {
                let is_included = match &options.attribute_filter {
                    Some(filter) => name.ns == ns!() && filter.contains(&name.local),
                    None => true,
                };
                (options.attributes && is_included).then_some(options.attribute_old_value)
            },
            |wants_old_value| ObservedMutationKind::Attribute {
                name: name.clone(),
                old_value: old_value.clone().filter(|_| wants_old_value),
            },
        );
    }

    /// A property of the `style` attribute has changed, which had the value `old_value`.
    pub(crate) fn record_style_mutation(&mut self, target: NodeId, old_value: Option<String>) {
        let name = QualName::new(None, ns!(), local_name!("style"));
        self.record_mutation(
            target,
            |options| {
                let filter = options.attribute_filter.as_ref();
                let is_included = filter.is_none_or(|filter| filter.contains(&name.local));
                (options.attributes && is_included).then_some(options.attribute_old_value)
            },
            |wants_old_value| ObservedMutationKind::Attribute {
                name: name.clone(),
                old_value: old_value.clone().filter(|_| wants_old_value),
            },
        );
    }

    /// The value of the `style` attribute, if anything observes the element
    pub(crate) fn observed_style(&self, target: NodeId) -> Option<Option<String>> {
        let is_observed = self.has_mutation_observers() || self.is_style_observed_by_class(target);
        is_observed.then(|| {
            let element = self.get_node(target)?.element_data()?;
            element.attr(local_name!("style")).map(str::to_string)
        })
    }

    /// The text of a text or comment node is about to change.
    pub(crate) fn record_text_mutation(&mut self, target: NodeId) {
        if !self.has_mutation_observers() || self.mutation_observers.replacement.is_some() {
            return;
        }
        let old_value = match self.get_node(target).map(|node| &node.data) {
            Some(NodeData::Text(text)) => text.content.clone(),
            Some(NodeData::Comment { contents }) => contents.clone(),
            _ => return,
        };
        self.record_mutation(
            target,
            |options| {
                options
                    .character_data
                    .then_some(options.character_data_old_value)
            },
            |wants_old_value| ObservedMutationKind::CharacterData {
                old_value: wants_old_value.then(|| old_value.clone()),
            },
        );
    }

    fn record_child_list_mutation(&mut self, change: Replacement) {
        self.record_mutation(
            change.target,
            |options| options.child_list.then_some(false),
            |_| ObservedMutationKind::ChildList {
                added: change.added.clone(),
                removed: change.removed.clone(),
                previous_sibling: change.previous_sibling,
                next_sibling: change.next_sibling,
            },
        );
    }

    /// `node_id` has been removed from `parent_id`, where it was the child number `index`.
    pub(crate) fn record_removal(&mut self, parent_id: NodeId, node_id: NodeId, index: usize) {
        self.tree_version += 1;
        if !self.has_mutation_observers() {
            return;
        }
        let mut transient = Vec::new();
        self.visit_mutation_observers(parent_id, |registration| {
            if registration.options.subtree {
                transient.push(Registration {
                    observer: registration.observer,
                    options: Arc::clone(&registration.options),
                    is_transient: true,
                });
            }
        });
        if !transient.is_empty() {
            self.mutation_observers.needs_notification = true;
            let registrations = &mut self.mutation_observers.registrations;
            registrations.entry(node_id).or_default().extend(transient);
        }

        if let Some(replacement) = &mut self.mutation_observers.replacement {
            if replacement.target == parent_id {
                replacement.removed.push(node_id);
            }
            return;
        }
        let children = &self.nodes[parent_id].children;
        let change = Replacement {
            target: parent_id,
            added: Vec::new(),
            removed: vec![node_id],
            previous_sibling: index.checked_sub(1).and_then(|i| children.get(i).copied()),
            next_sibling: children.get(index).copied(),
        };
        self.record_child_list_mutation(change);
    }

    /// `node_ids` have been inserted into `parent_id`, starting as the child number `index`.
    pub(crate) fn record_insertion(
        &mut self,
        parent_id: NodeId,
        node_ids: &[NodeId],
        index: usize,
    ) {
        self.tree_version += 1;
        if node_ids.is_empty() || !self.has_mutation_observers() {
            return;
        }
        if let Some(replacement) = &mut self.mutation_observers.replacement {
            if replacement.target == parent_id {
                replacement.added.extend_from_slice(node_ids);
            }
            return;
        }
        let children = &self.nodes[parent_id].children;
        let change = Replacement {
            target: parent_id,
            added: node_ids.to_vec(),
            removed: Vec::new(),
            previous_sibling: index.checked_sub(1).and_then(|i| children.get(i).copied()),
            next_sibling: children.get(index + node_ids.len()).copied(),
        };
        self.record_child_list_mutation(change);
    }

    /// All changes to the children of `target` until [`Self::finish_replacement`] count as one,
    /// between the given siblings. Changes within the new children don't count.
    pub(crate) fn start_replacement(
        &mut self,
        target: NodeId,
        previous_sibling: Option<NodeId>,
        next_sibling: Option<NodeId>,
    ) {
        if self.has_mutation_observers() {
            self.mutation_observers.replacement = Some(Replacement {
                target,
                added: Vec::new(),
                removed: Vec::new(),
                previous_sibling,
                next_sibling,
            });
        }
    }

    pub(crate) fn finish_replacement(&mut self) {
        let replacement = self.mutation_observers.replacement.take();
        if let Some(replacement) =
            replacement.filter(|change| !(change.added.is_empty() && change.removed.is_empty()))
        {
            self.record_child_list_mutation(replacement);
        }
    }
}
