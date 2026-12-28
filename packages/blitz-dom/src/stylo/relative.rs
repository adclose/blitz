//! Restyles what `:has()` depends on.
//!
//! Usually, a change can only affect the styles of the element itself, its descendants and later
//! siblings. With `:has()`, it is also about ancestors and earlier siblings, called anchors.
//! Matching leaves flags on all elements that it has looked at, so changes elsewhere are cheap.

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use selectors::Element;
use selectors::matching::ElementSelectorFlags;
use style::Atom;
use style::context::QuirksMode;
use style::dom::{TElement, TNode};
use style::invalidation::element::element_wrapper::Snapshots;
use style::invalidation::element::invalidation_map::TSStateForInvalidation as TreeState;
use style::invalidation::element::invalidator::{InvalidationResult, SiblingTraversalMap};
use style::invalidation::element::relative_selector::{
    DomMutationOperation, RelativeSelectorInvalidator,
};
use style::selector_parser::SnapshotMap;
use style::stylist::{CascadeData, Stylist};
use style::thread_state::ThreadState;
use style_dom::ElementState;

use super::dom::BlitzNode;
use crate::BaseDocument;

type Flags = ElementSelectorFlags;

const QUIRKS_MODE: QuirksMode = QuirksMode::NoQuirks;

/// Has the traversal visit an anchor and what depends on it. The anchor has restyle hints already.
fn note_invalidation(anchor: BlitzNode<'_>, result: &InvalidationResult) {
    if result.has_invalidated_descendants() {
        anchor.0.set_dirty_descendants();
    }
    // The parent also has the siblings.
    anchor.0.mark_ancestors_dirty();
}

fn invalidator<'a, 'b, 'dom>(
    element: BlitzNode<'dom>,
    snapshots: Option<&'a Snapshots<'b>>,
    sibling_traversal_map: SiblingTraversalMap<BlitzNode<'dom>>,
) -> RelativeSelectorInvalidator<'a, 'b, BlitzNode<'dom>> {
    RelativeSelectorInvalidator {
        element,
        quirks_mode: QUIRKS_MODE,
        snapshots,
        invalidated: note_invalidation,
        sibling_traversal_map,
    }
}

/// In which directions `:has()` has looked past the place of an element, going by those around it
fn inherited_directions(element: BlitzNode<'_>) -> Flags {
    let mut directions = Flags::empty();
    if let Some(parent) = Element::parent_element(&element) {
        directions |= parent.relative_selector_search_direction()
            & Flags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR;
    }
    if let Some(sibling) = element.prev_sibling_element() {
        directions |= sibling.relative_selector_search_direction();
    }
    directions
}

/// `:empty`, `:first-child` and so on can be different for an element now.
fn invalidate_tree_state(element: BlitzNode<'_>, stylist: &Stylist, state: TreeState) {
    let invalidator = invalidator(element, None, SiblingTraversalMap::default());
    invalidator.invalidate_relative_selectors_for_this(
        stylist,
        |element, host, data, quirks_mode, collector| {
            let map = data.relative_invalidation_map_attributes();
            map.ts_state_to_selector.lookup_with_additional(
                *element,
                quirks_mode,
                None,
                &[],
                ElementState::empty(),
                |dependency| {
                    if dependency.state.intersects(state) {
                        collector.add_dependency(&dependency.dep, *element, host);
                    }
                    true
                },
            );
        },
    );
}

/// An element is added, or is going to be removed. It is in the tree at the moment.
fn invalidate_for_mutation(element: BlitzNode<'_>, stylist: &Stylist, is_removal: bool) {
    let directions = match is_removal {
        true => element.relative_selector_search_direction() | inherited_directions(element),
        false => inherited_directions(element),
    };
    let (previous, next) = (
        element.prev_sibling_element(),
        element.next_sibling_element(),
    );
    if !directions.is_empty() {
        let operation = match is_removal {
            true => DomMutationOperation::Remove,
            false => DomMutationOperation::Insert,
        };
        invalidator(element, None, SiblingTraversalMap::default())
            .invalidate_relative_selectors_for_dom_mutation(true, stylist, directions, operation);
    }

    // `:has(+ .a)` depends on who is next to each other. This is about the time when the element
    // isn't there.
    if let Some(previous) = previous {
        let siblings = SiblingTraversalMap::new(previous, previous.prev_sibling_element(), next);
        invalidator(previous, None, siblings).invalidate_relative_selectors_for_dom_mutation(
            false,
            stylist,
            Flags::empty(),
            DomMutationOperation::SideEffectPrevSibling,
        );
        invalidate_tree_state(previous, stylist, TreeState::NTH_EDGE_LAST);
    }
    if let Some(next) = next {
        let siblings = SiblingTraversalMap::new(next, previous, next.next_sibling_element());
        invalidator(next, None, siblings).invalidate_relative_selectors_for_dom_mutation(
            false,
            stylist,
            Flags::empty(),
            DomMutationOperation::SideEffectNextSibling,
        );
        invalidate_tree_state(next, stylist, TreeState::NTH_EDGE_FIRST);
    }
    if let Some(parent) = Element::parent_element(&element) {
        let counts_siblings = Flags::HAS_SLOW_SELECTOR
            | Flags::HAS_SLOW_SELECTOR_LATER_SIBLINGS
            | Flags::HAS_SLOW_SELECTOR_NTH_OF;
        if parent.0.selector_flags().get().intersects(counts_siblings) {
            for sibling in parent.as_node().dom_children() {
                if let Some(sibling) = sibling.as_element().filter(|it| *it != element) {
                    invalidate_tree_state(sibling, stylist, TreeState::NTH);
                }
            }
        }
    }
}

/// The attributes or the state of an element are different from those in its snapshot.
fn invalidate_for_snapshot(element: BlitzNode<'_>, stylist: &Stylist, snapshots: &SnapshotMap) {
    let Some(snapshot) = snapshots.get(&element) else {
        return;
    };
    let old_state = snapshot.state.unwrap_or(element.state());
    let changed_state = old_state ^ element.state();
    let class_or_id = |name: &str| {
        let value = |value: &style::attr::AttrValue| Atom::from(&**value);
        let old = snapshot.attrs.as_ref().map_or(&[][..], |attrs| attrs);
        let old = old.iter().find(|(ident, _)| *ident.name.0 == *name);
        old.map(|(_, old)| value(old))
    };
    let new = |name| element.0.attr(name).map(Atom::from);
    let has_attrs = snapshot.attrs.is_some();
    let old_id = class_or_id("id").filter(|_| has_attrs);
    let new_id = new(local_name!("id")).filter(|_| has_attrs);
    let split = |classes: Option<Atom>| -> Vec<Atom> {
        let classes = classes.filter(|_| has_attrs);
        let classes = classes.as_deref().unwrap_or_default();
        classes.split_ascii_whitespace().map(Atom::from).collect()
    };
    let old_classes = split(class_or_id("class"));
    let new_classes = split(new(local_name!("class")));
    let is_changed = |class: &&Atom| !(old_classes.contains(class) && new_classes.contains(class));
    let classes = old_classes.iter().chain(&new_classes).filter(is_changed);
    let classes: Vec<&Atom> = classes.collect();

    let changes = Snapshots::new(snapshots);
    let invalidator = invalidator(element, Some(&changes), SiblingTraversalMap::default());
    invalidator.invalidate_relative_selectors_for_this(
        stylist,
        |element, host, data: &CascadeData, quirks_mode, collector| {
            let map = data.relative_selector_invalidation_map();
            if old_id != new_id {
                for id in old_id.iter().chain(&new_id) {
                    for dependency in map
                        .id_to_selector
                        .get(id, quirks_mode)
                        .into_iter()
                        .flatten()
                    {
                        collector.add_dependency(dependency, *element, host);
                    }
                }
            }
            for class in &classes {
                let dependencies = map.class_to_selector.get(class, quirks_mode);
                for dependency in dependencies.into_iter().flatten() {
                    collector.add_dependency(dependency, *element, host);
                }
            }
            for name in &snapshot.changed_attrs {
                let dependencies = map.other_attribute_affecting_selectors.get(name);
                for dependency in dependencies.into_iter().flatten() {
                    collector.add_dependency(dependency, *element, host);
                }
            }
            if !changed_state.is_empty() {
                map.state_affecting_selectors.lookup_with_additional(
                    *element,
                    quirks_mode,
                    None,
                    &[],
                    changed_state,
                    |dependency| {
                        if dependency.state.intersects(changed_state) {
                            collector.add_dependency(&dependency.dep, *element, host);
                        }
                        true
                    },
                );
            }
        },
    );
}

/// After this many changes to the children of an element, everything that could depend on them is
/// restyled instead of looking at each change.
const MAX_CHANGES: usize = 50;

/// The child lists that have changed since styles were computed
#[derive(Default)]
pub(crate) struct ChildListChanges {
    inserted: Vec<NodeId>,
    /// How many changes there were by the parent
    counts: std::collections::HashMap<NodeId, usize>,
}

impl BaseDocument {
    /// Whether there have been so many changes to the children of the parent that this one doesn't
    /// matter.
    fn has_many_changes(&mut self, node_id: NodeId) -> bool {
        let Some(parent_id) = self.nodes.get(node_id).and_then(|node| node.parent) else {
            return false;
        };
        let count = self.child_list_changes.counts.entry(parent_id).or_default();
        *count += 1;
        if *count != MAX_CHANGES {
            return *count > MAX_CHANGES;
        }
        // The outermost element that `:has()` has looked at from, or its parent as siblings can
        // depend on it
        let mut outermost = None;
        let mut current = self.element_for_style(parent_id);
        while let Some(element) = current {
            let is_anchor = element.has_selector_flags(Flags::ANCHORS_RELATIVE_SELECTOR)
                || element.has_selector_flags(Flags::ANCHORS_RELATIVE_SELECTOR_NON_SUBJECT);
            if is_anchor || !element.relative_selector_search_direction().is_empty() {
                outermost = Element::parent_element(&element).or(Some(element));
            }
            current = Element::parent_element(&element);
        }
        let outermost = outermost.map_or(parent_id, |element| element.0.id);
        let hint = style::invalidation::element::restyle_hints::RestyleHint::restyle_subtree();
        self.nodes[outermost].set_restyle_hint(hint);
        true
    }

    /// These nodes have been added to the document.
    pub(crate) fn note_insertion(&mut self, node_ids: &[NodeId]) {
        if self.uses_relative_selectors() {
            for node_id in node_ids {
                if !self.has_many_changes(*node_id) {
                    self.child_list_changes.inserted.push(*node_id);
                }
            }
        }
    }

    /// An element that has no styles, like in one that isn't displayed, is about to change.
    pub(crate) fn note_change_without_styles(&mut self, node_id: NodeId) {
        if self.uses_relative_selectors() && self.element_for_style(node_id).is_some() {
            self.invalidate_relative_selectors_for_removal(node_id);
            self.child_list_changes.inserted.push(node_id);
        }
    }

    pub(crate) fn uses_relative_selectors(&self) -> bool {
        let mut origins = self.stylist.iter_origins();
        // Shadow trees have styles of their own.
        self.has_shadow_roots()
            || origins.any(|(data, _)| data.relative_invalidation_map_attributes().used)
    }

    fn element_for_style(&self, node_id: NodeId) -> Option<BlitzNode<'_>> {
        let node = self.nodes.get(node_id)?;
        let is_usable = node.is_element() && node.flags.is_in_document();
        is_usable.then_some(BlitzNode(node))
    }

    /// `node_id` is about to be removed from its parent in the document.
    pub(crate) fn invalidate_relative_selectors_for_removal(&mut self, node_id: NodeId) {
        if !self.uses_relative_selectors() || self.has_many_changes(node_id) {
            return;
        }
        style::thread_state::enter(ThreadState::LAYOUT);
        if let Some(element) = self.element_for_style(node_id) {
            // What it matched before it was changed counts as well.
            if !self.snapshots.is_empty() {
                let descendants = element.as_node().dom_descendants();
                let descendants = descendants.filter_map(|node| node.as_element());
                for changed in std::iter::once(element).chain(descendants) {
                    if changed.has_snapshot() {
                        invalidate_for_snapshot(changed, &self.stylist, &self.snapshots);
                    }
                }
            }
            invalidate_for_mutation(element, &self.stylist, true);
        }
        self.invalidate_empty_parent(node_id);
        style::thread_state::exit(ThreadState::LAYOUT);
    }

    /// The parent can become empty, or not be empty any more.
    fn invalidate_empty_parent(&self, node_id: NodeId) {
        let parent = self.nodes.get(node_id).and_then(|node| node.parent);
        if let Some(parent) = parent.and_then(|parent| self.element_for_style(parent)) {
            invalidate_tree_state(parent, &self.stylist, TreeState::EMPTY);
        }
    }

    /// Before styles are computed: finds what is affected by the changes since the last time.
    pub(crate) fn invalidate_relative_selectors(&mut self) {
        let inserted = std::mem::take(&mut self.child_list_changes).inserted;
        if !self.uses_relative_selectors() {
            return;
        }
        for opaque in self.snapshots.keys() {
            let id = NodeId::from_u64(opaque.id() as u64);
            if let Some(element) = self.element_for_style(id) {
                invalidate_for_snapshot(element, &self.stylist, &self.snapshots);
            }
        }
        for id in inserted {
            if let Some(element) = self.element_for_style(id) {
                invalidate_for_mutation(element, &self.stylist, false);
            }
            self.invalidate_empty_parent(id);
        }
    }
}
