//! Finds the rows and cells of a table. What isn't in a cell gets an anonymous one, and cells
//! that aren't in a row get an anonymous row. See <https://drafts.csswg.org/css-tables-3/#fixup>.

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use style::computed_values::visibility::T as Visibility;
use style::selector_parser::PseudoElement;
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use stylo_taffy::CopyStyleGetters;

use crate::BaseDocument;
use crate::layout::construct::{LayoutChildren, create_anonymous_box, flush_pseudo_elements};
use crate::layout::damage::{CONSTRUCT_BOX, CONSTRUCT_DESCENDENT, CONSTRUCT_FC};
use crate::layout::replaced::is_inline_box_element;
use crate::node::NodeKind;

pub(super) enum TableItem {
    GroupStart(NodeId),
    GroupEnd,
    /// All cells up to the next row are in it. Anonymous rows have no node.
    Row(Option<NodeId>),
    Cell(NodeId),
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Table,
    Group,
    Row,
}

/// The anonymous boxes that the next child can go into
#[derive(Default)]
struct Open {
    has_row: bool,
    cell: Option<NodeId>,
    /// White space that only counts if text follows
    spaces: Vec<NodeId>,
}

#[derive(Default)]
pub(super) struct TableItems {
    pub items: Vec<TableItem>,
    pub captions: Vec<NodeId>,
    pub out_of_flow: Vec<NodeId>,
    header: Vec<TableItem>,
    footer: Vec<TableItem>,
}

pub(super) fn find_items(
    doc: &mut BaseDocument,
    table: NodeId,
    out: &mut LayoutChildren,
) -> TableItems {
    let mut found = TableItems::default();
    let mut body = Vec::new();
    found.add_children(doc, table, Level::Table, out, &mut body);
    // The header and the footer are at the top and the bottom, wherever they are in the document.
    found.items = std::mem::take(&mut found.header);
    found.items.append(&mut body);
    found.items.append(&mut found.footer);
    found
}

/// The children with pseudo-elements. Those of `display: contents` take the place of their parent.
fn add_child_ids(doc: &mut BaseDocument, parent: NodeId, ids: &mut Vec<NodeId>) {
    let node = &doc.nodes[parent];
    let children = node.before().into_iter();
    let children = children.chain(node.flat_children().iter().copied());
    for child in children.chain(node.after()).collect::<Vec<_>>() {
        let display = doc.nodes[child].display_style();
        if display.is_some_and(|display| display.inside() == DisplayInside::Contents) {
            flush_pseudo_elements(doc, child);
            remove_damage(doc, child);
            add_child_ids(doc, child, ids);
        } else {
            ids.push(child);
        }
    }
}

/// For nodes that have no box of their own in the tree of boxes
fn remove_damage(doc: &mut BaseDocument, id: NodeId) {
    doc.nodes[id].remove_damage(CONSTRUCT_DESCENDENT | CONSTRUCT_FC | CONSTRUCT_BOX);
}

impl TableItems {
    fn add_children(
        &mut self,
        doc: &mut BaseDocument,
        parent: NodeId,
        level: Level,
        out: &mut LayoutChildren,
        items: &mut Vec<TableItem>,
    ) {
        let mut children = Vec::new();
        add_child_ids(doc, parent, &mut children);
        let mut open = Open::default();
        for child in children {
            let node = &doc.nodes[child];
            if node.data.kind() == NodeKind::Comment || node.is_layer_root() {
                continue;
            }
            if node.is_whitespace_node() {
                // It can be between words.
                match open.cell {
                    Some(cell) => doc.nodes[cell].children.push(child),
                    None => open.spaces.push(child),
                }
                continue;
            }
            if node.data.kind() == NodeKind::Text {
                wrap(doc, parent, child, level, out, items, &mut open);
                continue;
            }
            let Some(display) = node.display_style() else {
                continue;
            };
            if display.outside() == DisplayOutside::None {
                remove_damage(doc, child);
                continue;
            }
            let is_out_of_flow = node
                .primary_styles()
                .is_some_and(|style| style.clone_position().is_absolutely_positioned());
            if is_out_of_flow {
                self.out_of_flow.push(child);
                continue;
            }

            // The parser moves the content of forms between rows elsewhere.
            let is_empty_form = node.data.is_element_with_tag_name(&local_name!("form"))
                && node.flat_children().is_empty();
            if is_empty_form {
                remove_damage(doc, child);
                continue;
            }
            // Images and the like can't be parts of tables.
            let is_replaced = node
                .element_data()
                .is_some_and(|element| is_inline_box_element(&element.name.local));
            if is_replaced {
                wrap(doc, parent, child, level, out, items, &mut open);
                continue;
            }
            let is_collapsed = node
                .primary_styles()
                .is_some_and(|style| style.clone_visibility() == Visibility::Collapse);

            let inside = display.inside();
            let is_caption = display.outside() == DisplayOutside::TableCaption;
            match inside {
                DisplayInside::TableCell => {
                    open.cell = None;
                    open.spaces.clear();
                    if level != Level::Row && !open.has_row {
                        items.push(TableItem::Row(None));
                        open.has_row = true;
                    }
                    items.push(TableItem::Cell(child));
                }
                DisplayInside::TableRow if level != Level::Row => {
                    open = Open::default();
                    flush_pseudo_elements(doc, child);
                    remove_damage(doc, child);
                    if is_collapsed {
                        continue;
                    }
                    items.push(TableItem::Row(Some(child)));
                    self.add_children(doc, child, Level::Row, out, items);
                }
                DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup
                    if level == Level::Table =>
                {
                    open = Open::default();
                    flush_pseudo_elements(doc, child);
                    remove_damage(doc, child);
                    if is_collapsed {
                        continue;
                    }
                    let mut group = vec![TableItem::GroupStart(child)];
                    self.add_children(doc, child, Level::Group, out, &mut group);
                    group.push(TableItem::GroupEnd);
                    // Only the first header and the first footer are special.
                    let place = match inside {
                        DisplayInside::TableHeaderGroup if self.header.is_empty() => {
                            &mut self.header
                        }
                        DisplayInside::TableFooterGroup if self.footer.is_empty() => {
                            &mut self.footer
                        }
                        _ => &mut *items,
                    };
                    place.append(&mut group);
                }
                DisplayInside::TableColumn | DisplayInside::TableColumnGroup => {
                    open = Open::default();
                    remove_damage(doc, child);
                }
                _ if is_caption && level == Level::Table => {
                    open = Open::default();
                    self.captions.push(child);
                }
                _ => wrap(doc, parent, child, level, out, items, &mut open),
            }
        }
    }
}

/// Puts a child into an anonymous cell, together with its neighbors.
fn wrap(
    doc: &mut BaseDocument,
    parent: NodeId,
    child: NodeId,
    level: Level,
    out: &mut LayoutChildren,
    items: &mut Vec<TableItem>,
    open: &mut Open,
) {
    let cell = open.cell.unwrap_or_else(|| {
        if level != Level::Row && !open.has_row {
            items.push(TableItem::Row(None));
            open.has_row = true;
        }
        let cell = create_anonymous_box(doc, parent, &PseudoElement::ServoAnonymousTableCell);
        out.anonymous_blocks.push(cell);
        items.push(TableItem::Cell(cell));
        cell
    });
    open.cell = Some(cell);
    let children = &mut doc.nodes[cell].children;
    children.extend(open.spaces.drain(..));
    children.push(child);
}
