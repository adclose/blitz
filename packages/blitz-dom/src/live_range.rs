//! [Live ranges](https://dom.spec.whatwg.org/#concept-live-range), whose boundary points follow
//! the changes of the tree, and the operations on text that such points are affected by.
//!
//! Offsets in text count UTF-16 code units, as in JavaScript.

use std::cmp::Ordering;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::node::NodeData;
use crate::{BaseDocument, DocumentMutator, NodeId};

/// A node, and an offset into its children or text
pub type BoundaryPoint = (NodeId, usize);

/// A range that the document keeps up to date for as long as this exists
#[derive(Debug)]
pub struct LiveRange(Arc<Mutex<[BoundaryPoint; 2]>>);

impl LiveRange {
    /// The start and the end
    pub fn points(&self) -> [BoundaryPoint; 2] {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_points(&self, points: [BoundaryPoint; 2]) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = points;
    }
}

/// The position of a [node iterator](https://dom.spec.whatwg.org/#nodeiterator), which moves along
/// if its node is removed, for as long as this exists
#[derive(Debug)]
pub struct LiveNodePointer(Arc<Mutex<NodePointer>>);

#[derive(Clone, Copy, Debug)]
struct NodePointer {
    root: NodeId,
    node: NodeId,
    is_before: bool,
}

impl LiveNodePointer {
    /// The node, and whether the position is before rather than after it
    pub fn get(&self) -> (NodeId, bool) {
        let pointer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (pointer.node, pointer.is_before)
    }

    pub fn set(&self, node: NodeId, is_before: bool) {
        let mut pointer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pointer.node = node;
        pointer.is_before = is_before;
    }
}

#[derive(Default)]
pub(crate) struct LiveRanges {
    ranges: Vec<Weak<Mutex<[BoundaryPoint; 2]>>>,
    pointers: Vec<Weak<Mutex<NodePointer>>>,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl BaseDocument {
    /// Create a range that starts and ends at `point`.
    pub fn create_live_range(&mut self, point: BoundaryPoint) -> LiveRange {
        let ranges = &mut self.live_ranges.ranges;
        // Forget those that are gone, at a cost that is constant on average.
        if ranges.len() == ranges.capacity() {
            ranges.retain(|range| range.strong_count() > 0);
        }
        let range = Arc::new(Mutex::new([point; 2]));
        ranges.push(Arc::downgrade(&range));
        LiveRange(range)
    }

    fn update_live_ranges(&mut self, update: impl Fn(&Self, &mut BoundaryPoint)) {
        if self.live_ranges.ranges.is_empty() {
            return;
        }
        let mut ranges = std::mem::take(&mut self.live_ranges.ranges);
        ranges.retain(|range| {
            let Some(range) = range.upgrade() else {
                return false;
            };
            let mut points = range.lock().unwrap_or_else(PoisonError::into_inner);
            points.iter_mut().for_each(|point| update(self, point));
            true
        });
        self.live_ranges.ranges = ranges;
    }

    /// `node_id` has been removed from `parent_id`, where it was the child number `index`.
    pub(crate) fn update_ranges_for_removal(
        &mut self,
        parent_id: NodeId,
        node_id: NodeId,
        index: usize,
    ) {
        self.update_live_ranges(|doc, point| {
            if point.0 == parent_id {
                point.1 -= usize::from(point.1 > index);
            } else if doc.is_inclusive_ancestor(node_id, point.0) {
                *point = (parent_id, index);
            }
        });
        self.update_node_pointers_for_removal(parent_id, node_id, index);
    }

    /// Create a position before `root`, for going through it and its descendants.
    pub fn create_live_node_pointer(&mut self, root: NodeId) -> LiveNodePointer {
        let pointers = &mut self.live_ranges.pointers;
        if pointers.len() == pointers.capacity() {
            pointers.retain(|pointer| pointer.strong_count() > 0);
        }
        let pointer = Arc::new(Mutex::new(NodePointer {
            root,
            node: root,
            is_before: true,
        }));
        pointers.push(Arc::downgrade(&pointer));
        LiveNodePointer(pointer)
    }

    fn update_node_pointers_for_removal(
        &mut self,
        parent_id: NodeId,
        node_id: NodeId,
        index: usize,
    ) {
        if self.live_ranges.pointers.is_empty() {
            return;
        }
        let mut pointers = std::mem::take(&mut self.live_ranges.pointers);
        pointers.retain(|pointer| {
            let Some(pointer) = pointer.upgrade() else {
                return false;
            };
            let mut pointer = pointer.lock().unwrap_or_else(PoisonError::into_inner);
            if !self.is_inclusive_ancestor(node_id, pointer.node)
                || self.is_inclusive_ancestor(node_id, pointer.root)
            {
                return true;
            }
            if pointer.is_before {
                if let Some(next) = self.next_in_subtree(pointer.root, parent_id, index) {
                    pointer.node = next;
                    return true;
                }
                pointer.is_before = false;
            }
            // The node before the removed one in tree order
            pointer.node = parent_id;
            let children = &self.nodes[parent_id].children;
            let mut previous = index.checked_sub(1).and_then(|i| children.get(i));
            while let Some(id) = previous {
                pointer.node = *id;
                previous = self.nodes[*id].children.last();
            }
            true
        });
        self.live_ranges.pointers = pointers;
    }

    /// The first node in tree order at or after the child number `index` of `parent_id`, among
    /// the descendants of `root_id`
    fn next_in_subtree(
        &self,
        root_id: NodeId,
        mut parent_id: NodeId,
        mut index: usize,
    ) -> Option<NodeId> {
        loop {
            if let Some(child_id) = self.nodes[parent_id].children.get(index) {
                return Some(*child_id);
            }
            if parent_id == root_id {
                return None;
            }
            index = self.index_in_parent(parent_id)? + 1;
            parent_id = self.nodes[parent_id].parent?;
        }
    }

    /// `count` nodes have been inserted into `parent_id`, starting as the child number `index`.
    pub(crate) fn update_ranges_for_insertion(
        &mut self,
        parent_id: NodeId,
        index: usize,
        count: usize,
    ) {
        self.update_live_ranges(|_, point| {
            if point.0 == parent_id && point.1 > index {
                point.1 += count;
            }
        });
    }

    /// Whether `ancestor_id` is `node_id` or one of its ancestors
    pub fn is_inclusive_ancestor(&self, ancestor_id: NodeId, node_id: NodeId) -> bool {
        let mut current = Some(node_id);
        while let Some(id) = current {
            if id == ancestor_id {
                return true;
            }
            current = self.get_node(id).and_then(|node| node.parent);
        }
        false
    }

    /// The number of the node among the children of its parent
    pub fn index_in_parent(&self, node_id: NodeId) -> Option<usize> {
        let parent_id = self.get_node(node_id)?.parent?;
        self.get_node(parent_id)?.index_of_child(node_id)
    }

    /// The nodes from the root of the tree down to `node_id`
    fn path_from_root(&self, node_id: NodeId) -> Vec<NodeId> {
        let mut path = vec![node_id];
        let mut current = node_id;
        while let Some(parent_id) = self.get_node(current).and_then(|node| node.parent) {
            path.push(parent_id);
            current = parent_id;
        }
        path.reverse();
        path
    }

    /// Whether the point `a` is before, at or after `b`. `None` if these are in different trees.
    pub fn compare_boundary_points(&self, a: BoundaryPoint, b: BoundaryPoint) -> Option<Ordering> {
        if a.0 == b.0 {
            return Some(a.1.cmp(&b.1));
        }
        let path_a = self.path_from_root(a.0);
        let path_b = self.path_from_root(b.0);
        let common = path_a.iter().zip(&path_b).take_while(|(a, b)| a == b);
        let common = common.count();
        if common == 0 {
            return None;
        }
        let index = |path: &[NodeId]| self.index_in_parent(*path.get(common)?);
        // A child is after the point with its own number, and before the next one.
        Some(match (index(&path_a), index(&path_b)) {
            (None, Some(index_b)) if index_b < a.1 => Ordering::Greater,
            (None, _) => Ordering::Less,
            (Some(index_a), None) if index_a < b.1 => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(index_a), Some(index_b)) => index_a.cmp(&index_b),
        })
    }

    /// The text of a text node, comment or processing instruction
    pub fn character_data(&self, node_id: NodeId) -> Option<&str> {
        match &self.get_node(node_id)?.data {
            NodeData::Text(text) => Some(&text.content),
            NodeData::Comment { contents } => Some(contents),
            NodeData::ProcessingInstruction(data) => Some(&data.contents),
            _ => None,
        }
    }
}

impl DocumentMutator<'_> {
    /// Replace `count` code units of a text or comment node, starting at `offset`. Both are
    /// limited to the length of the text.
    pub fn replace_character_data(
        &mut self,
        node_id: NodeId,
        offset: usize,
        count: usize,
        data: &str,
    ) {
        let Some(old) = self.doc.character_data(node_id) else {
            return;
        };
        let old: Vec<u16> = old.encode_utf16().collect();
        let offset = offset.min(old.len());
        let end = offset.saturating_add(count).min(old.len());
        let mut text = String::from_utf16_lossy(&old[..offset]);
        text.push_str(data);
        text.push_str(&String::from_utf16_lossy(&old[end..]));

        self.write_node_text(node_id, &text);
        let added = utf16_len(data);
        self.doc.update_live_ranges(|_, point| {
            if point.0 == node_id && point.1 > offset {
                point.1 = match point.1.checked_sub(end) {
                    Some(rest) if rest > 0 => offset + added + rest,
                    _ => offset,
                };
            }
        });
    }

    /// Set the content of a text node, or of a comment
    pub fn set_node_text(&mut self, node_id: NodeId, value: &str) {
        self.write_node_text(node_id, value);
        self.doc.update_live_ranges(|_, point| {
            if point.0 == node_id {
                point.1 = 0;
            }
        });
    }

    /// Move the text from `offset` on into a new text node after `node_id`, which is returned.
    pub fn split_text(&mut self, node_id: NodeId, offset: usize) -> NodeId {
        let text = self.doc.character_data(node_id).unwrap_or_default();
        let text: Vec<u16> = text.encode_utf16().collect();
        let offset = offset.min(text.len());
        let new_id = self.create_text_node(&String::from_utf16_lossy(&text[offset..]));

        if let Some(parent_id) = self.parent_id(node_id) {
            self.insert_nodes_after(node_id, &[new_id]);
            let next_index = self.doc.index_in_parent(new_id);
            self.doc.update_live_ranges(|_, point| {
                if point.0 == node_id && point.1 > offset {
                    *point = (new_id, point.1 - offset);
                } else if point.0 == parent_id && Some(point.1) == next_index {
                    point.1 += 1;
                }
            });
        }
        self.replace_character_data(node_id, offset, usize::MAX, "");
        new_id
    }

    /// Remove empty text nodes from the descendants of `root_id`, and join adjacent ones. The
    /// nodes are detached rather than dropped.
    pub fn normalize(&mut self, root_id: NodeId) {
        let mut stack = vec![root_id];
        while let Some(parent_id) = stack.pop() {
            // The text node that following ones are added to, and its length
            let mut previous: Option<(NodeId, usize)> = None;
            for id in self.child_ids(parent_id) {
                let node = &self.doc.nodes[id];
                let NodeData::Text(text) = &node.data else {
                    previous = None;
                    stack.push(id);
                    continue;
                };
                let content = text.content.clone();
                if content.is_empty() {
                    self.remove_node(id);
                    continue;
                }
                let added = utf16_len(&content);
                let Some((first, length)) = &mut previous else {
                    previous = Some((id, added));
                    continue;
                };
                let (first, offset) = (*first, *length);
                *length += added;
                self.replace_character_data(first, offset, 0, &content);
                let index = self.doc.index_in_parent(id);
                self.doc.update_live_ranges(|_, point| {
                    if point.0 == id {
                        *point = (first, offset + point.1);
                    } else if point.0 == parent_id && Some(point.1) == index {
                        *point = (first, offset);
                    }
                });
                self.remove_node(id);
            }
        }
    }

    /// Insert nodes before `anchor_id` and remove that. The standard has it the other way around,
    /// which makes a difference for boundary points next to it.
    pub(crate) fn insert_and_remove_anchor(&mut self, anchor_id: NodeId, new_ids: &[NodeId]) {
        if let (Some(parent_id), Some(index)) = (
            self.parent_id(anchor_id),
            self.doc.index_in_parent(anchor_id),
        ) {
            self.doc
                .update_ranges_for_removal(parent_id, anchor_id, index);
            self.insert_nodes_before(anchor_id, new_ids);
            // Make up for the update by `remove_node`.
            let index = self.doc.index_in_parent(anchor_id).unwrap_or(index);
            self.doc.update_ranges_for_insertion(parent_id, index, 1);
        } else {
            self.insert_nodes_before(anchor_id, new_ids);
        }
        self.remove_node(anchor_id);
    }
}
