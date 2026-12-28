//! Pictures that use parts of others: an inline `<svg>` can refer to any element in the document,
//! like the icons in a hidden sprite. usvg only sees one `<svg>`, so these are added to its source.

use std::collections::HashSet;

use blitz_traits::node_id::NodeId;

use crate::BaseDocument;
use crate::layout::damage::ALL_DAMAGE;

/// The `id`s that some source refers to
fn references(source: &str) -> impl Iterator<Item = &str> {
    let links = source.split("href=\"#").skip(1).map(|rest| (rest, '"'));
    let urls = source.split("url(#").skip(1).map(|rest| (rest, ')'));
    links.chain(urls).filter_map(|(rest, end)| {
        let (id, _) = rest.split_once(end)?;
        (!id.is_empty()).then_some(id)
    })
}

fn ids(source: &str) -> impl Iterator<Item = &str> {
    let rest = source.split(" id=\"").skip(1);
    rest.filter_map(|rest| Some(rest.split_once('"')?.0))
}

impl BaseDocument {
    /// The source of an inline `<svg>` for usvg, with everything that it refers to
    pub(crate) fn svg_source(&mut self, node_id: NodeId) -> String {
        let mut source = self.nodes[node_id].svg_source();
        let mut known: HashSet<String> = ids(&source).map(String::from).collect();
        let mut definitions = String::new();
        let mut wanted: Vec<String> = references(&source).map(String::from).collect();
        while let Some(id) = wanted.pop() {
            if !known.insert(id.clone()) {
                continue;
            }
            let users = self.svg_references.entry(id.clone()).or_default();
            if !users.contains(&node_id) {
                users.push(node_id);
            }
            let Some(node) = self.get_element_by_id(&id).map(|id| &self.nodes[id]) else {
                continue;
            };
            // An ancestor would contain itself.
            let is_svg = node
                .element_data()
                .is_some_and(|element| element.name.ns == markup5ever::ns!(svg));
            if !is_svg || self.node_chain(node_id).contains(&node.id) {
                continue;
            }
            let definition = node.svg_definition_source();
            known.extend(ids(&definition).map(String::from));
            wanted.extend(references(&definition).map(String::from));
            definitions.push_str(&definition);
        }
        if !definitions.is_empty()
            && let Some(end) = source.rfind("</svg>")
        {
            source.insert_str(end, &format!("<defs>{definitions}</defs>"));
        }
        source
    }

    /// Draw the pictures again that refer to this `id`.
    pub(crate) fn redraw_svg_references(&mut self, id: &str) {
        for node_id in self.svg_references.remove(id).unwrap_or_default() {
            if let Some(node) = self.nodes.get_mut(node_id) {
                node.insert_damage(ALL_DAMAGE);
                node.mark_ancestors_dirty();
            }
        }
    }
}
