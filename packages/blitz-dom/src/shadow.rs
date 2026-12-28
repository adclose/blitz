//! [Shadow trees](https://dom.spec.whatwg.org/#shadow-trees), and the assignment of nodes to slots.
//!
//! The root of a shadow tree is a node of its own, which has no parent: it only refers to its host.
//! Whatever is about rendering uses the *flat tree* instead of the DOM, in which the children of a
//! host are those of its shadow root, and those of a slot are the nodes that are assigned to it:
//! see [`Node::flat_children`] and [`Node::flat_parent`].

use std::collections::{HashMap, HashSet};

use markup5ever::{local_name, ns};
use style::author_styles::AuthorStyles;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::stylesheets::DocumentStyleSheet;

use crate::layout::damage::ALL_DAMAGE;
use crate::node::{DocumentData, NodeData, NodeFlags};
use crate::{BaseDocument, Node, NodeId};

/// What `attachShadow()` takes
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShadowRootOptions {
    /// Whether scripts can get the root from its host
    pub is_open: bool,
    pub delegates_focus: bool,
    /// Whether scripts assign nodes to slots, rather than the `slot` attribute
    pub has_manual_slots: bool,
}

/// The data of the node at the root of a shadow tree
pub struct ShadowRootData {
    pub host: NodeId,
    pub options: ShadowRootOptions,
    /// Whether the parser has created it, so that a script can still attach it
    pub is_declarative: bool,
    /// What it has in common with the root of the document
    pub(crate) common: DocumentData,
    pub(crate) styles: AuthorStyles<DocumentStyleSheet>,
    /// The nodes in each slot that has some
    slots: HashMap<NodeId, Vec<NodeId>>,
    slot_of_node: HashMap<NodeId, NodeId>,
    /// Whether an element in the tree has a `part` attribute
    pub(crate) has_parts: bool,
    /// The owners of stylesheets that a script has adopted
    pub(crate) adopted: Vec<NodeId>,
}

impl std::fmt::Debug for ShadowRootData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShadowRootData")
            .field("host", &self.host)
            .field("options", &self.options)
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

/// The state of a document that has to do with shadow trees
#[derive(Default)]
pub(crate) struct ShadowTrees {
    pub(crate) roots: HashSet<NodeId>,
    /// The roots whose nodes may have to be assigned to other slots
    dirty_slots: HashSet<NodeId>,
    /// The roots whose stylesheets have changed
    dirty_styles: HashSet<NodeId>,
    /// What scripts have assigned to slots, which don't have to be in shadow trees yet
    manual: HashMap<NodeId, Vec<NodeId>>,
    /// The slots whose nodes have changed since the last time that scripts were told
    changed_slots: Vec<NodeId>,
    /// The scopes of stylesheets that don't belong to the document as a whole
    pub(crate) sheet_scopes: HashMap<NodeId, SheetScope>,
    /// The owners of stylesheets that a script has adopted for the document
    pub(crate) adopted: Vec<NodeId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SheetScope {
    /// Within a shadow root
    Shadow(NodeId),
    /// A script has constructed it. It applies wherever it is adopted.
    Constructed,
}

/// Children that were taken from a node, to go through them while changing the document
pub(crate) struct TakenChildren {
    pub(crate) ids: thin_vec::ThinVec<NodeId>,
    are_own: bool,
}

impl Node {
    pub fn shadow_root_data(&self) -> Option<&ShadowRootData> {
        match &self.data {
            NodeData::ShadowRoot(data) => Some(data),
            _ => None,
        }
    }

    pub(crate) fn shadow_root_data_mut(&mut self) -> Option<&mut ShadowRootData> {
        match &mut self.data {
            NodeData::ShadowRoot(data) => Some(data),
            _ => None,
        }
    }

    /// The shadow root of which this node is the host
    pub fn shadow_root(&self) -> Option<&Node> {
        match &self.data {
            NodeData::Element(element) => Some(self.with(element.shadow_root?)),
            _ => None,
        }
    }

    /// The root of the shadow tree that this node is in. That of a root is itself.
    pub fn containing_shadow_root(&self) -> Option<&Node> {
        if !self.flags.contains(NodeFlags::IS_IN_SHADOW_TREE) {
            return None;
        }
        let mut node = self;
        while let Some(parent) = node.parent_node() {
            node = parent;
        }
        node.shadow_root_data().is_some().then_some(node)
    }

    /// Whether this is a `<slot>` in a shadow tree
    pub fn is_slot(&self) -> bool {
        self.flags.contains(NodeFlags::IS_IN_SHADOW_TREE)
            && self.element_data().is_some_and(|element| {
                element.name.local == local_name!("slot") && element.name.ns == ns!(html)
            })
    }

    /// The nodes that are assigned to this slot
    pub fn assigned_nodes(&self) -> &[NodeId] {
        if !self.is_slot() {
            return &[];
        }
        let data = self
            .containing_shadow_root()
            .and_then(|root| root.shadow_root_data());
        data.and_then(|data| data.slots.get(&self.id))
            .map_or(&[], Vec::as_slice)
    }

    /// The slot that this node is assigned to
    pub fn assigned_slot(&self) -> Option<&Node> {
        let parent = self.tree().get(self.parent?)?;
        let data = parent.shadow_root()?.shadow_root_data()?;
        // A slot that is gone may not have been noticed yet.
        self.tree().get(*data.slot_of_node.get(&self.id)?)
    }

    /// The children in the flat tree, if they aren't those in the DOM
    fn other_flat_children(&self) -> Option<&[NodeId]> {
        if let Some(root) = self.shadow_root() {
            return Some(&root.children);
        }
        Some(self.assigned_nodes()).filter(|nodes| !nodes.is_empty())
    }

    /// The children in the flat tree, which are the ones to render
    pub fn flat_children(&self) -> &[NodeId] {
        self.other_flat_children().unwrap_or(&self.children)
    }

    /// The parent in the flat tree. For a node that isn't rendered since it has no slot, this is
    /// its host.
    pub fn flat_parent(&self) -> Option<NodeId> {
        let parent_id = self.parent?;
        // While a tree is being dropped, the parent may be gone already.
        let Some(parent) = self.tree().get(parent_id) else {
            return Some(parent_id);
        };
        match &parent.data {
            NodeData::ShadowRoot(root) => Some(root.host),
            NodeData::Element(element) if element.shadow_root.is_some() => {
                // Generated boxes have the host as their parent.
                let slot = self.assigned_slot().filter(|_| !self.is_anonymous());
                Some(slot.map_or(parent.id, |slot| slot.id))
            }
            _ => Some(parent.id),
        }
    }

    pub fn flat_parent_node(&self) -> Option<&Node> {
        self.flat_parent().map(|id| self.with(id))
    }

    /// The next node on the path of an event: that of a node in a slot is the slot, and that of a
    /// shadow root is its host.
    pub fn event_parent(&self) -> Option<NodeId> {
        if let NodeData::ShadowRoot(root) = &self.data {
            return Some(root.host);
        }
        let slot = self.assigned_slot().map(|slot| slot.id);
        slot.or(self.parent)
    }

    /// Whether the element has `name` in its `part` attribute
    pub(crate) fn is_part(&self, name: &str) -> bool {
        self.part_names().any(|part| part == name)
    }

    pub(crate) fn part_names(&self) -> impl Iterator<Item = &str> {
        let parts = self.attr(markup5ever::LocalName::from("part"));
        parts.unwrap_or_default().split_ascii_whitespace()
    }

    /// The pairs of inner and outer names in the `exportparts` attribute
    pub(crate) fn exported_parts(&self) -> impl Iterator<Item = (&str, &str)> {
        let parts = self.attr(markup5ever::LocalName::from("exportparts"));
        parts.unwrap_or_default().split(',').filter_map(|part| {
            let (inner, outer) = part.split_once(':').unwrap_or((part, part));
            let (inner, outer) = (inner.trim(), outer.trim());
            (!inner.is_empty() && !outer.is_empty()).then_some((inner, outer))
        })
    }

    pub(crate) fn take_flat_children(&mut self) -> TakenChildren {
        if let Some(children) = self.other_flat_children() {
            return TakenChildren {
                ids: children.iter().copied().collect(),
                are_own: false,
            };
        }
        TakenChildren {
            ids: std::mem::take(&mut self.children),
            are_own: true,
        }
    }

    pub(crate) fn restore_flat_children(&mut self, taken: TakenChildren) {
        if taken.are_own {
            self.children = taken.ids;
        }
    }
}

impl BaseDocument {
    /// Give an element a shadow root. Returns its ID.
    pub fn attach_shadow(&mut self, host: NodeId, options: ShadowRootOptions) -> NodeId {
        let common = DocumentData {
            guard: Some(self.guard.clone()),
            ..DocumentData::new()
        };
        let root = self.create_node(NodeData::ShadowRoot(Box::new(ShadowRootData {
            host,
            options,
            is_declarative: false,
            common,
            styles: AuthorStyles::new(),
            slots: HashMap::new(),
            slot_of_node: HashMap::new(),
            has_parts: false,
            adopted: Vec::new(),
        })));
        let is_in_document = self.nodes[host].flags.is_in_document();
        let flags = &mut self.nodes[root].flags;
        flags.insert(NodeFlags::IS_IN_SHADOW_TREE);
        flags.set(NodeFlags::IS_IN_DOCUMENT, is_in_document);
        if let Some(element) = self.nodes[host].element_data_mut() {
            element.shadow_root = Some(root);
        }
        self.shadow_trees.roots.insert(root);
        // Without a slot, the children aren't rendered any more.
        for child in self.nodes[host].children.clone() {
            self.clear_styles_of_subtree(child);
        }
        self.restyle_host(host);
        root
    }

    /// Note whether the parser has created a shadow root.
    pub fn set_shadow_root_is_declarative(&mut self, root: NodeId, is_declarative: bool) {
        if let Some(data) = self.shadow_root_mut(root) {
            data.is_declarative = is_declarative;
        }
    }

    fn shadow_root_mut(&mut self, root: NodeId) -> Option<&mut ShadowRootData> {
        self.get_node_mut(root)?.shadow_root_data_mut()
    }

    pub fn has_shadow_roots(&self) -> bool {
        !self.shadow_trees.roots.is_empty()
    }

    /// Everything in the shadow tree of `host` may look different.
    fn restyle_host(&mut self, host: NodeId) {
        if let Some(host) = self.get_node_mut(host) {
            host.set_restyle_hint(RestyleHint::restyle_subtree());
            host.insert_damage(ALL_DAMAGE);
        }
    }

    // === Changes of the tree ===

    /// `node_ids` have been inserted into `parent_id`, or removed from it.
    pub(crate) fn update_shadow_tree(&mut self, parent_id: NodeId, node_ids: &[NodeId]) {
        if self.shadow_trees.roots.is_empty() {
            return;
        }
        let parent = &self.nodes[parent_id];
        // The nodes that slots are for
        if let Some(root) = parent.shadow_root().map(|root| root.id) {
            self.shadow_trees.dirty_slots.insert(root);
        }

        let root = parent.containing_shadow_root().map(|root| root.id);
        let is_direct = root == Some(parent_id);
        let mut has_slots = false;
        let mut has_parts = false;
        let mut stack = node_ids.to_vec();
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get_mut(id) else {
                continue;
            };
            let was_in_tree = node.flags.contains(NodeFlags::IS_IN_SHADOW_TREE);
            // This is still the parent of the ones that have been inserted.
            let is_in_tree = root.is_some() && node.parent.is_some();
            if !was_in_tree && !is_in_tree {
                continue;
            }
            has_slots |= node.is_slot();
            node.flags.set(NodeFlags::IS_IN_SHADOW_TREE, is_in_tree);
            has_slots |= node.is_slot();
            has_parts |= node.attr(markup5ever::LocalName::from("part")).is_some();
            stack.extend(node.children.iter().copied());
        }
        if let Some(root) = root {
            if has_slots {
                self.shadow_trees.dirty_slots.insert(root);
            }
            if let Some(data) = self.shadow_root_mut(root) {
                data.has_parts |= has_parts;
                if is_direct {
                    let host = data.host;
                    self.restyle_host(host);
                }
            }
        }
    }

    /// The attribute of an element has changed.
    pub(crate) fn update_shadow_tree_for_attribute(&mut self, node_id: NodeId, name: &str) {
        if self.shadow_trees.roots.is_empty() {
            return;
        }
        let node = &self.nodes[node_id];
        let tree_of_node = node.containing_shadow_root().map(|root| root.id);
        match name {
            // Which slot the element goes into
            "slot" => {
                let root = node.parent_node().and_then(|parent| parent.shadow_root());
                let root = root.map(|root| root.id);
                self.shadow_trees.dirty_slots.extend(root);
            }
            "name" if node.is_slot() => self.shadow_trees.dirty_slots.extend(tree_of_node),
            "part" | "exportparts" => {
                if let Some(data) = tree_of_node.and_then(|root| self.shadow_root_mut(root)) {
                    data.has_parts = true;
                }
                self.nodes[node_id].set_restyle_hint(RestyleHint::restyle_subtree());
                return;
            }
            _ => {}
        }
        self.restyle_related_trees(node_id);
    }

    /// Stylo can't find these elements on its own if a selector for them depends on `node_id`:
    /// what is in it if it is a slot, its parts if it is a host, and what `::slotted()` matches.
    pub(crate) fn restyle_related_trees(&mut self, node_id: NodeId) {
        let node = &self.nodes[node_id];
        let has_parts = |root: &Node| root.shadow_root_data().is_some_and(|data| data.has_parts);
        if node.is_slot() || node.shadow_root().is_some_and(has_parts) {
            self.nodes[node_id].set_restyle_hint(RestyleHint::restyle_subtree());
        }

        let node = &self.nodes[node_id];
        let roots = [node.shadow_root(), node.containing_shadow_root()];
        let mut slotted: Vec<NodeId> = roots
            .into_iter()
            .flatten()
            .filter_map(|root| root.shadow_root_data())
            .filter(|data| data.styles.data.any_slotted_rule())
            .flat_map(|data| data.slot_of_node.keys().copied())
            .collect();
        while let Some(id) = slotted.pop() {
            let Some(node) = self.get_node_mut(id) else {
                continue;
            };
            node.set_restyle_hint(RestyleHint::RESTYLE_SELF);
            // `::slotted()` sees through slots within slots.
            if node.is_slot() {
                let root = node.containing_shadow_root();
                let slots = root.and_then(|root| root.shadow_root_data());
                slotted.extend(
                    slots
                        .and_then(|data| data.slots.get(&id))
                        .into_iter()
                        .flatten(),
                );
            }
        }
    }

    /// A node is being dropped.
    pub(crate) fn forget_in_shadow_trees(&mut self, node_id: NodeId) {
        if !self.shadow_trees.manual.is_empty() {
            self.shadow_trees.manual.remove(&node_id);
            for nodes in self.shadow_trees.manual.values_mut() {
                nodes.retain(|id| *id != node_id);
            }
        }
        if self.shadow_trees.roots.is_empty() {
            return;
        }
        let trees = &mut self.shadow_trees;
        trees.roots.remove(&node_id);
        trees.dirty_slots.remove(&node_id);
        trees.dirty_styles.remove(&node_id);
        trees.changed_slots.retain(|id| *id != node_id);
        // Parents are dropped before their children.
        let parent = self.nodes.get(node_id).and_then(|node| node.parent);
        let parent = parent.and_then(|parent| self.nodes.get(parent));
        let root = parent.and_then(|parent| parent.shadow_root());
        if let Some(root) = root.map(|root| root.id) {
            self.shadow_trees.dirty_slots.insert(root);
            if let Some(data) = self.shadow_root_mut(root)
                && let Some(slot) = data.slot_of_node.remove(&node_id)
                && let Some(nodes) = data.slots.get_mut(&slot)
            {
                nodes.retain(|id| *id != node_id);
            }
        }
    }

    // === Slots ===

    /// Assign `node_ids` to a slot by hand.
    pub fn assign_to_slot(&mut self, slot: NodeId, node_ids: Vec<NodeId>) {
        let mut slots = vec![slot];
        for (other, nodes) in &mut self.shadow_trees.manual {
            let count = nodes.len();
            nodes.retain(|id| !node_ids.contains(id));
            if nodes.len() != count {
                slots.push(*other);
            }
        }
        self.shadow_trees.manual.insert(slot, node_ids);
        for slot in slots {
            let node = self.get_node(slot);
            if let Some(root) = node.and_then(|node| node.containing_shadow_root()) {
                self.shadow_trees.dirty_slots.insert(root.id);
            }
        }
    }

    /// Whether nodes may have to be assigned to other slots, or scripts have to be told so
    pub fn has_slot_changes(&self) -> bool {
        !(self.shadow_trees.dirty_slots.is_empty() && self.shadow_trees.changed_slots.is_empty())
    }

    /// The slots whose nodes have changed since the last call
    pub fn take_changed_slots(&mut self) -> Vec<NodeId> {
        self.update_slots();
        std::mem::take(&mut self.shadow_trees.changed_slots)
    }

    /// Assign nodes to slots after changes.
    ///
    /// See <https://dom.spec.whatwg.org/#find-slotables>
    pub fn update_slots(&mut self) {
        for root in std::mem::take(&mut self.shadow_trees.dirty_slots) {
            self.update_slots_of(root);
        }
    }

    fn update_slots_of(&mut self, root_id: NodeId) {
        let Some(root) = self.get_node(root_id) else {
            return;
        };
        let Some(data) = root.shadow_root_data() else {
            return;
        };
        let Some(host) = self.get_node(data.host) else {
            return;
        };
        let host_id = host.id;

        // The slots in tree order. Of those with the same name, only the first one counts.
        let mut slot_ids = Vec::new();
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            if node.is_slot() {
                slot_ids.push(id);
            }
            stack.extend(node.children.iter().rev().copied());
        }

        let mut slots: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        let is_slottable = |id: &NodeId| {
            let node = self.get_node(*id);
            node.is_some_and(|node| node.is_element() || node.is_text_node())
        };
        if data.options.has_manual_slots {
            for slot in &slot_ids {
                let nodes = self
                    .shadow_trees
                    .manual
                    .get(slot)
                    .into_iter()
                    .flatten()
                    .copied();
                let is_child = |id: &NodeId| self.nodes[*id].parent == Some(host_id);
                let nodes: Vec<_> = nodes.filter(is_slottable).filter(is_child).collect();
                if !nodes.is_empty() {
                    slots.insert(*slot, nodes);
                }
            }
        } else {
            let mut by_name: HashMap<&str, NodeId> = HashMap::new();
            for slot in &slot_ids {
                let name = self.nodes[*slot].attr(local_name!("name"));
                by_name.entry(name.unwrap_or_default()).or_insert(*slot);
            }
            for child in host.children.iter().copied().filter(is_slottable) {
                let name = self.nodes[child].attr(local_name!("slot"));
                if let Some(slot) = by_name.get(name.unwrap_or_default()) {
                    slots.entry(*slot).or_default().push(child);
                }
            }
        }
        if slots == data.slots {
            return;
        }

        let old = &data.slots;
        let mut changed: Vec<NodeId> = slot_ids
            .iter()
            .copied()
            .filter(|slot| slots.get(slot) != old.get(slot))
            .collect();
        let slot_of_node: HashMap<NodeId, NodeId> = slots
            .iter()
            .flat_map(|(slot, nodes)| nodes.iter().map(|node| (*node, *slot)))
            .collect();
        // They keep their styles if they are still rendered in the same place.
        let hidden: Vec<NodeId> = data
            .slot_of_node
            .iter()
            .filter(|(node, slot)| slot_of_node.get(node) != Some(slot))
            .map(|(node, _)| *node)
            .collect();
        if let Some(data) = self.shadow_root_mut(root_id) {
            data.slots = slots;
            data.slot_of_node = slot_of_node;
        }
        for node in hidden {
            self.clear_styles_of_subtree(node);
        }
        for slot in &changed {
            self.nodes[*slot].insert_damage(ALL_DAMAGE);
        }
        self.restyle_host(host_id);
        let trees = &mut self.shadow_trees;
        changed.retain(|slot| !trees.changed_slots.contains(slot));
        trees.changed_slots.append(&mut changed);
    }

    /// Nodes that aren't rendered any more must not keep styles, as those get out of date.
    pub(crate) fn clear_styles_of_subtree(&mut self, node_id: NodeId) {
        if self.get_node(node_id).is_none() {
            return;
        }
        self.iter_subtree_mut(node_id, |node_id, doc| {
            let node = &mut doc.nodes[node_id];
            if node.has_snapshot() {
                let opaque = node.opaque();
                doc.snapshots.remove(&opaque);
                node.set_has_snapshot(false);
            }
            if let Some(data) = node.try_stylo_element_data_mut() {
                // SAFETY: no style traversal is running, as it only has shared access.
                unsafe { data.clear() };
            }
            node.clear_layout_cache();
        });
    }

    /// Whether `node_id` is the host of a shadow root that delegates the focus
    pub fn delegates_focus(&self, node_id: NodeId) -> bool {
        self.get_node(node_id)
            .and_then(|node| node.shadow_root()?.shadow_root_data())
            .is_some_and(|data| data.options.delegates_focus)
    }

    /// The element that gets the focus instead of the host of a shadow root that delegates it
    pub fn focus_delegate(&self, host: NodeId) -> Option<NodeId> {
        if !self.delegates_focus(host) {
            return None;
        }
        let root = self.get_node(host)?.shadow_root()?;
        let mut stack: Vec<NodeId> = root.children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let node = self.get_node(id)?;
            if node.accepts_focus() {
                return Some(id);
            }
            if let Some(delegate) = self.focus_delegate(id) {
                return Some(delegate);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        None
    }

    /// Whether the focus is in the shadow tree of `host`, or in one within that
    pub fn has_focus_in_shadow_tree(&self, host: NodeId) -> bool {
        let root = self.get_node(host).and_then(|node| node.shadow_root());
        root.zip(self.get_focussed_node_id())
            .is_some_and(|(root, focused)| self.is_in_tree_of(root.id, focused))
    }

    /// The hosts of the shadow trees that `node_id` is in. `:focus` matches them too if it does
    /// match the node.
    pub(crate) fn hosts_around(&self, node_id: NodeId) -> Vec<NodeId> {
        std::iter::successors(self.host_of(self.tree_root(node_id)), |host| {
            self.host_of(self.tree_root(*host))
        })
        .collect()
    }

    // === Trees that nodes are in ===

    /// The node at the root of the tree that `node_id` is in: a document, a shadow root, or a node
    /// that has no parent
    pub fn tree_root(&self, mut node_id: NodeId) -> NodeId {
        while let Some(parent) = self.get_node(node_id).and_then(|node| node.parent) {
            node_id = parent;
        }
        node_id
    }

    fn host_of(&self, root: NodeId) -> Option<NodeId> {
        Some(self.get_node(root)?.shadow_root_data()?.host)
    }

    /// Like [`Self::tree_root`], but goes on from shadow roots to their hosts
    pub fn composed_tree_root(&self, node_id: NodeId) -> NodeId {
        let mut root = self.tree_root(node_id);
        while let Some(host) = self.host_of(root) {
            root = self.tree_root(host);
        }
        root
    }

    /// Whether `node_id` is within the tree at `root`, or in a shadow tree within that
    pub fn is_in_tree_of(&self, root: NodeId, node_id: NodeId) -> bool {
        let mut current = self.tree_root(node_id);
        loop {
            if current == root {
                return true;
            }
            match self.host_of(current) {
                Some(host) => current = self.tree_root(host),
                None => return false,
            }
        }
    }

    /// What `other` may know of `node_id`: the node itself, or the host of the shadow tree that
    /// hides it.
    ///
    /// See <https://dom.spec.whatwg.org/#retarget>
    pub fn retarget(&self, mut node_id: NodeId, other: NodeId) -> NodeId {
        loop {
            let root = self.tree_root(node_id);
            match self.host_of(root) {
                Some(host) if !self.is_in_tree_of(root, other) => node_id = host,
                _ => return node_id,
            }
        }
    }

    // === Stylesheets ===

    /// The scope that stylesheets of an element in the document have
    pub(crate) fn sheet_scope_for_node(&self, node_id: NodeId) -> Option<SheetScope> {
        if let Some(SheetScope::Constructed) = self.shadow_trees.sheet_scopes.get(&node_id) {
            return Some(SheetScope::Constructed);
        }
        let root = self.get_node(node_id)?.containing_shadow_root()?;
        Some(SheetScope::Shadow(root.id))
    }

    /// Whether a stylesheet applies to the document as a whole
    pub(crate) fn is_document_sheet(&self, owner: NodeId) -> bool {
        !self.shadow_trees.sheet_scopes.contains_key(&owner)
    }

    /// The owners of the stylesheets of a shadow root in tree order, without adopted ones
    pub fn stylesheet_owners_in_shadow_root(&self, root: NodeId) -> Vec<NodeId> {
        let mut owners = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(node) = self.get_node(id) else {
                continue;
            };
            if self.nodes_to_stylesheet.contains_key(&id) {
                owners.push(id);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        owners
    }

    pub(crate) fn mark_shadow_styles_dirty(&mut self, scope: SheetScope) {
        match scope {
            SheetScope::Shadow(root) => {
                self.shadow_trees.dirty_styles.insert(root);
            }
            SheetScope::Constructed => self.mark_all_shadow_styles_dirty(),
        }
        self.has_changes = true;
    }

    pub(crate) fn mark_all_shadow_styles_dirty(&mut self) {
        let trees = &mut self.shadow_trees;
        trees.dirty_styles.extend(trees.roots.iter().copied());
    }

    /// The rules of some stylesheet have changed.
    pub(crate) fn force_author_styles_dirty(&mut self) {
        self.stylist
            .force_stylesheet_origins_dirty(style::stylesheets::OriginSet::all());
        self.mark_all_shadow_styles_dirty();
        if self.has_shadow_roots() {
            // Stylo shares the data of equal lists of stylesheets, without looking for changes in
            // them. It has to forget that data, which it only does once nothing uses it.
            for root in self.shadow_trees.roots.clone() {
                if let Some(data) = self.shadow_root_mut(root) {
                    data.styles = AuthorStyles::new();
                }
            }
            self.stylist.remove_unique_author_data_cache_entries();
        }
    }

    /// Build the data that Stylo needs from the stylesheets in shadow trees.
    pub(crate) fn update_shadow_styles(&mut self) {
        for root in std::mem::take(&mut self.shadow_trees.dirty_styles) {
            let Some(data) = self
                .get_node(root)
                .filter(|node| node.flags.is_in_document())
                .and_then(|node| node.shadow_root_data())
            else {
                continue;
            };
            let host = data.host;
            let owners = self.stylesheet_owners_in_shadow_root(root);
            let owners = owners.into_iter().chain(data.adopted.iter().copied());
            let sheets: Vec<DocumentStyleSheet> = owners
                .filter_map(|owner| self.nodes_to_stylesheet.get(&owner).cloned())
                .collect();
            let mut styles = AuthorStyles::new();
            {
                let guard = self.guard.read();
                for sheet in sheets {
                    styles.stylesheets.append_stylesheet(sheet, &guard);
                }
                styles.flush(&mut self.stylist, &guard);
            }
            if let Some(data) = self.shadow_root_mut(root) {
                data.styles = styles;
            }
            self.restyle_host(host);
        }
    }

    /// Set which constructed stylesheets apply to the document, or to a shadow root.
    pub fn adopt_stylesheets(&mut self, root: Option<NodeId>, owners: Vec<NodeId>) {
        if let Some(root) = root {
            if let Some(data) = self.shadow_root_mut(root) {
                data.adopted = owners;
                self.mark_shadow_styles_dirty(SheetScope::Shadow(root));
            }
            return;
        }
        let old = std::mem::replace(&mut self.shadow_trees.adopted, owners);
        let guard = self.guard.read();
        for owner in old {
            if let Some(sheet) = self.nodes_to_stylesheet.get(&owner) {
                self.stylist.remove_stylesheet(sheet.clone(), &guard);
            }
        }
        for owner in &self.shadow_trees.adopted {
            if let Some(sheet) = self.nodes_to_stylesheet.get(owner) {
                self.stylist.append_stylesheet(sheet.clone(), &guard);
            }
        }
        drop(guard);
        self.has_changes = true;
    }

    /// Create a stylesheet that applies wherever it is adopted. Returns the ID of an element that
    /// stands for it and never gets into the document.
    pub fn construct_stylesheet(&mut self, css: &str, media: &str) -> NodeId {
        let name = crate::qual_name!("style", html);
        let owner = self.mutate().create_element(name, Vec::new());
        let scopes = &mut self.shadow_trees.sheet_scopes;
        scopes.insert(owner, SheetScope::Constructed);
        self.replace_constructed_stylesheet(owner, css);
        if let Some(sheet) = self.nodes_to_stylesheet.get(&owner).cloned() {
            self.set_stylesheet_media(&sheet, media);
        }
        owner
    }

    /// Replace the rules of a constructed stylesheet.
    pub fn replace_constructed_stylesheet(&mut self, owner: NodeId, css: &str) {
        let sheet = self.make_constructed_stylesheet(css);
        let old = self.nodes_to_stylesheet.insert(owner, sheet.clone());
        if let Some(old) = old {
            let guard = self.guard.read();
            sheet.0.set_disabled(old.0.disabled());
            if self.shadow_trees.adopted.contains(&owner) {
                self.stylist
                    .insert_stylesheet_before(sheet, old.clone(), &guard);
                self.stylist.remove_stylesheet(old, &guard);
            }
        }
        self.stylesheet_generation += 1;
        self.mark_shadow_styles_dirty(SheetScope::Constructed);
    }
}
