//! `::first-letter`, which gets a box, and `::first-line`. See
//! <https://drafts.csswg.org/css-pseudo-4/#first-line-pseudo>.

use std::sync::atomic::Ordering;

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use style::data::ElementData as StyloElementData;
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc;
use style::values::computed::{Display, Float};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use stylo_taffy::CopyStyleGetters;

use super::damage::ALL_DAMAGE;
use super::replaced::is_inline_box_element;
use crate::layout::construct::DUMMY_NAME;
use crate::node::{ElementData, FirstLetter, NodeData, NodeFlags};
use crate::{BaseDocument, Node};

/// What there is in some inline content
enum Found {
    /// Nothing that takes up space
    Nothing,
    /// Text with a first letter
    Text(NodeId),
    /// Something else, which comes before the text
    Other,
}

/// Whether the box is a float or absolutely positioned
fn is_beside_the_flow(node: &Node) -> bool {
    let style = node.primary_styles();
    node.is_out_of_flow() || style.is_some_and(|style| style.clone_float() != Float::None)
}

fn is_flow_container(node: &Node) -> bool {
    node.display_style().is_some_and(|display| {
        matches!(
            display.inside(),
            DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::TableCell
        )
    })
}

impl BaseDocument {
    /// Makes the box for the first letter in the inline formatting context of `root`, if there is
    /// a style for it.
    pub(crate) fn update_first_letter(&mut self, root: NodeId) {
        if !self.uses_first_letter.load(Ordering::Relaxed) {
            return;
        }
        let mut owner = None;
        let mut former = Vec::new();
        for id in self.blocks_starting_with(root) {
            let node = &self.nodes[id];
            let style = self.block_pseudo_style(node, PseudoElement::FirstLetter);
            let style = style.filter(|_| owner.is_none());
            let old = node.element_data().and_then(|element| element.first_letter);
            if let Some(old) = old {
                former.push((id, old));
            }
            if let Some(style) = style {
                owner = Some((id, style));
            }
        }
        for (id, (text, letter)) in former {
            self.nodes[id].element_data_mut().unwrap().first_letter = None;
            if let Some(text) = self
                .nodes
                .get_mut(text)
                .and_then(|text| text.text_data_mut())
            {
                text.first_letter.take_if(|first| first.node == letter);
            }
            self.remove_and_drop_pe(letter);
        }
        let Some((owner, style)) = owner else {
            return;
        };
        let Found::Text(text) = self.find_first_text(&self.nodes[root]) else {
            return;
        };
        self.create_first_letter(owner, text, style);
    }

    /// The style of the first line of the inline formatting context of `root`, if there is one
    pub(crate) fn first_line_style(&self, root: NodeId) -> Option<Arc<ComputedValues>> {
        if !self.uses_first_line.load(Ordering::Relaxed) {
            return None;
        }
        let blocks = self.blocks_starting_with(root).into_iter();
        let mut styles = blocks
            .filter_map(|id| self.block_pseudo_style(&self.nodes[id], PseudoElement::FirstLine));
        styles.next()
    }

    fn block_pseudo_style(
        &self,
        node: &Node,
        pseudo: PseudoElement,
    ) -> Option<Arc<ComputedValues>> {
        let is_container = node.display_style().is_some_and(|display| {
            matches!(
                display.inside(),
                DisplayInside::Flow | DisplayInside::FlowRoot
            ) && display != Display::Inline
                || display.inside() == DisplayInside::TableCell
        });
        let data = node.try_stylo_element_data()?.get()?;
        let style = data.styles.pseudos.get(&pseudo)?;
        is_container.then(|| style.clone())
    }

    /// The element of `root` and the blocks around it that have the same first line
    fn blocks_starting_with(&self, root: NodeId) -> Vec<NodeId> {
        let mut blocks = Vec::new();
        let mut node = &self.nodes[root];
        if node.is_anonymous() && !self.is_pseudo_element(node) {
            // The children of an anonymous block still have their parent from the DOM.
            let Some(&child) = node.children.first() else {
                return blocks;
            };
            let Some(parent) = self.nodes[child].flat_parent_node() else {
                return blocks;
            };
            if !is_flow_container(parent) || !self.is_first_child(parent, child) {
                return blocks;
            }
            node = parent;
        }
        loop {
            if node.is_element() {
                blocks.push(node.id);
            }
            let display = node.display_style().unwrap_or(Display::inline());
            if display.outside() != DisplayOutside::Block || is_beside_the_flow(node) {
                return blocks;
            }
            let Some(parent) = node.flat_parent_node() else {
                return blocks;
            };
            if !is_flow_container(parent) || !self.is_first_child(parent, node.id) {
                return blocks;
            }
            node = parent;
        }
    }

    fn is_pseudo_element(&self, node: &Node) -> bool {
        node.flat_parent_node().is_some_and(|parent| {
            parent.before() == Some(node.id) || parent.after() == Some(node.id)
        })
    }

    /// Whether nothing comes before `child` in the flow of `parent`
    fn is_first_child(&self, parent: &Node, child: NodeId) -> bool {
        let children = parent.flat_children().iter().copied();
        for id in parent.before().into_iter().chain(children) {
            if id == child {
                return true;
            }
            if !matches!(self.find_in(&self.nodes[id]), Found::Nothing) {
                return false;
            }
        }
        parent.after() == Some(child)
    }

    fn find_first_text(&self, root: &Node) -> Found {
        if root.is_anonymous() && !self.is_pseudo_element(root) {
            return self.find_among(root.children.iter().copied());
        }
        let children = root.flat_children().iter().copied();
        self.find_among(
            root.before()
                .into_iter()
                .chain(children)
                .chain(root.after()),
        )
    }

    fn find_among(&self, nodes: impl Iterator<Item = NodeId>) -> Found {
        for id in nodes {
            match self.find_in(&self.nodes[id]) {
                Found::Nothing => {}
                found => return found,
            }
        }
        Found::Nothing
    }

    fn find_in(&self, node: &Node) -> Found {
        match &node.data {
            NodeData::Text(text) => match text.content.trim_ascii().is_empty() {
                true => Found::Nothing,
                false => Found::Text(node.id),
            },
            NodeData::Element(element) | NodeData::AnonymousBlock(element) => {
                let tag = &element.name.local;
                let display = node.display_style().unwrap_or(Display::inline());
                if display.is_none() || is_beside_the_flow(node) {
                    return Found::Nothing;
                }
                let is_inline = display == Display::inline() && !is_inline_box_element(tag);
                if (is_inline || display.is_contents()) && *tag != local_name!("br") {
                    return self.find_first_text(node);
                }
                Found::Other
            }
            _ => Found::Nothing,
        }
    }

    fn create_first_letter(&mut self, owner: NodeId, text: NodeId, style: Arc<ComputedValues>) {
        let Some(data) = self.nodes[text].text_data() else {
            return;
        };
        let Some(range) = parley_web::first_letter(&data.content) else {
            return;
        };
        let end = range.end;
        let letter = data.content[range].to_owned();

        let node = self.create_node(NodeData::AnonymousBlock(Box::new(ElementData::new(
            DUMMY_NAME,
            Vec::new(),
        ))));
        let letter = self.create_text_node(&letter);
        self.nodes[letter].parent = Some(node);
        let is_in_document = self.nodes[text].flags.contains(NodeFlags::IS_IN_DOCUMENT);
        self.nodes[node].children.push(letter);
        self.nodes[node].parent = Some(text);
        self.nodes[node].layout_parent.set(Some(text));
        self.nodes[node]
            .flags
            .set(NodeFlags::IS_IN_DOCUMENT, is_in_document);
        self.nodes[node].record_out_of_flow(&style);
        let mut data = StyloElementData::default();
        data.styles.primary = Some(style);
        data.set_restyled();
        data.damage = ALL_DAMAGE;
        *self.nodes[node].stylo_element_data_mut().ensure_init_mut() = data;
        self.pending_style_image_nodes.push(node);

        self.nodes[owner].element_data_mut().unwrap().first_letter = Some((text, node));
        let text = self.nodes[text].text_data_mut().unwrap();
        text.first_letter = Some(Box::new(FirstLetter { node, owner, end }));
    }
}
