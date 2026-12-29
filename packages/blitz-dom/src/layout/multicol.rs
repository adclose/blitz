//! Multi-column layout.
//! <https://drafts.csswg.org/css-multicol/>
//!
//! The children of the container are laid out as a single strip that is as wide as a column. The
//! strip is then cut into columns: between lines, between boxes that can't be broken, and anywhere
//! in the empty parts of other boxes. What is in it moves from its place in the strip to its place
//! in the container. A box that goes on in the next column keeps its size, and is drawn in pieces
//! (see [`BoxPiece`]).
//!
//! Children with `column-span: all` divide the strip into rows of columns.

use blitz_traits::node_id::NodeId;
use style::values::computed::{BreakBetween, BreakWithin, ColumnFill, ColumnSpan, Contain};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use stylo_taffy::CopyStyleGetters as _;
use taffy::{
    BoxSizing, CoreStyle as _, Direction, LayoutBlockContainer as _, LayoutInput, LayoutOutput,
    LayoutPartialTree as _, MaybeMath as _, MaybeResolve as _, Overflow, Point, Rect,
    RequestedAxis, ResolveOrZero as _, RunMode, ScrollableOverflow, SizingMode,
    compute_block_layout, prelude::*,
};

use super::table::{TableCell, TableContext};
use super::{LayoutPassState, resolve_calc_value};
use crate::Node;
use crate::node::SpecialElementData;

/// Room for rounding errors
const EPSILON: f32 = 0.01;
/// More columns than this are of no use to anyone.
const MAX_COLUMNS: usize = 10_000;

/// The style properties of a multi-column container
pub(crate) trait MulticolContainerStyle {
    /// The `column-count` property (`None` for `auto`)
    fn column_count(&self) -> Option<u16>;
    /// The `column-width` property (`None` for `auto`)
    fn column_width(&self) -> Option<f32>;
    /// The `column-gap` property. `normal` should be returned as a length of `1em`.
    fn column_gap(&self) -> LengthPercentage;
}

/// A part of a box that goes on in other columns
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxPiece {
    /// Where the piece starts and ends in the box, as if it was in one piece
    pub start: f32,
    pub end: f32,
    /// How far it is away from there
    pub offset: Point<f32>,
}

/// The line between two columns, relative to the container
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnRule {
    /// The middle of the line
    pub x: f32,
    pub top: f32,
    pub bottom: f32,
}

/// How bad it is to start a column somewhere. The best place that is left is taken, and the last
/// of them if there are several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Penalty {
    None,
    /// Too few lines of a paragraph would be in a column.
    Lines,
    /// `break-*: avoid`
    Avoid,
    Impossible,
}

/// A part of the strip that is in one column if it fits
#[derive(Debug, Clone, Copy)]
struct Item {
    start: f32,
    end: f32,
    /// For a column that starts in it
    inside: Penalty,
    /// For a column that starts with it
    before: Penalty,
    /// Whether it starts a column
    is_forced: bool,
    /// The margin above it
    margin: f32,
}

/// The items between two elements that span all columns, and the one after them
#[derive(Default)]
struct Group {
    items: Vec<Item>,
    /// With its place in the strip
    spanner: Option<(NodeId, f32)>,
}

/// Where the columns of a part of the strip start, and the worst of these places. The items are in
/// the order of where they start. Those beside each other, like floats and text, can overlap.
fn column_starts(items: &[Item], first_start: f32, column_height: f32) -> (Vec<f32>, Penalty) {
    let mut starts = vec![first_start];
    let mut worst = Penalty::None;
    let mut start = first_start;
    let mut items = items;
    while starts.len() < MAX_COLUMNS {
        while let Some((_, rest)) = items
            .split_first()
            .filter(|(it, _)| it.end <= start + EPSILON)
        {
            items = rest;
        }
        let content_start = items.first().map_or(start, |item| item.start.max(start));
        // What is at the start of a column stays there, even if it is too high.
        let mut limit = items
            .iter()
            .take_while(|item| item.start <= content_start + EPSILON)
            .filter(|item| item.inside == Penalty::Impossible || column_height < 1.0)
            .map(|item| item.end)
            .fold(start + column_height, f32::max);
        let end = loop {
            match next_break(items, content_start, limit) {
                NextBreak::None => return (starts, worst),
                NextBreak::At(end, penalty) => {
                    worst = worst.max(penalty);
                    break end;
                }
                NextBreak::After(end) => limit = end.max(limit + 1.0),
            }
        };
        let mut left = items.iter().filter(|item| item.end > end + EPSILON);
        let Some(next) = left.next() else {
            break;
        };
        // Space between the columns is left out.
        start = next.start.max(end);
        starts.push(start);
    }
    (starts, worst)
}

enum NextBreak {
    /// Everything fits.
    None,
    At(f32, Penalty),
    /// Not possible until there
    After(f32),
}

/// The best place for the end of a column that has room until `limit`
fn next_break(items: &[Item], content_start: f32, limit: f32) -> NextBreak {
    const PENALTIES: [Penalty; 4] = [
        Penalty::None,
        Penalty::Lines,
        Penalty::Avoid,
        Penalty::Impossible,
    ];
    // How far the items go that can be divided with each of the penalties
    let mut ends = [f32::MIN; PENALTIES.len()];
    let crossing = |ends: &[f32; PENALTIES.len()], y: f32| {
        let index = ends.iter().rposition(|end| *end > y + EPSILON);
        index.map(|index| PENALTIES[index])
    };
    let mut best: Option<(f32, Penalty)> = None;
    let mut add = |y: f32, penalty: Penalty| {
        if penalty < Penalty::Impossible && best.is_none_or(|(_, other)| penalty <= other) {
            best = Some((y, penalty));
        }
    };

    let mut rest = items;
    let mut is_done = false;
    while let Some(first) = rest.first() {
        let y = first.start;
        let count = rest.partition_point(|item| item.start <= y + EPSILON);
        let (here, after) = rest.split_at(count);
        rest = after;
        if y > content_start + EPSILON {
            let before = here.iter().map(|item| item.before).max();
            let before = before.unwrap_or(Penalty::None);
            if y > limit - EPSILON {
                if crossing(&ends, limit).is_none() {
                    // The rest of a box that starts right here is divided.
                    let penalties = here.iter().map(|item| match item.before {
                        Penalty::Impossible => item.inside,
                        before => before,
                    });
                    add(y, penalties.max().unwrap_or(before));
                    is_done = true;
                }
                break;
            }
            let inside = crossing(&ends, y).unwrap_or(Penalty::None);
            if here.iter().any(|item| item.is_forced) {
                return NextBreak::At(y, Penalty::None);
            }
            add(y, inside.max(before));
        }
        for item in here {
            let end = &mut ends[item.inside as usize];
            *end = end.max(item.end);
        }
    }
    if !is_done {
        match crossing(&ends, limit) {
            Some(penalty) => add(limit, penalty),
            None => return NextBreak::None,
        }
    }
    match best {
        Some((y, penalty)) => NextBreak::At(y, penalty),
        None => NextBreak::After(ends[Penalty::Impossible as usize]),
    }
}

/// The index of the column with this position in the strip
fn column_at(starts: &[f32], y: f32) -> usize {
    starts
        .partition_point(|start| *start <= y + EPSILON)
        .saturating_sub(1)
}

/// The smallest height with which everything fits into this many columns
fn balanced_height(items: &[Item], first_start: f32, column_count: usize) -> f32 {
    let end = items
        .iter()
        .map(|item| item.end)
        .fold(first_start, f32::max);
    let total = end - first_start;
    // Those that start a column anyway don't need to fit.
    let forced = items.iter().skip(1).filter(|item| item.is_forced).count();
    let column_count = column_count.max(forced + 1);
    let solid = items
        .iter()
        .filter(|item| item.inside == Penalty::Impossible);
    let tallest = solid.map(|item| item.end - item.start).fold(0.0, f32::max);
    let fits = |height: f32| {
        let (starts, worst) = column_starts(items, first_start, height);
        starts.len() <= column_count && worst == Penalty::None
    };

    let smallest = tallest.max(total / column_count as f32).min(total);
    if fits(smallest) {
        return smallest;
    }
    let (mut too_small, mut height) = (smallest, total);
    for _ in 0..24 {
        let middle = (too_small + height) / 2.0;
        // Without the room for errors, so that the columns that are made with it are the same
        match fits(middle - EPSILON) {
            true => height = middle,
            false => too_small = middle,
        }
    }
    // Most sizes are whole pixels or simple parts of them.
    let rounded = (height * 64.0).round() / 64.0;
    if (rounded - height).abs() < EPSILON && fits(rounded) {
        return rounded;
    }
    height
}

/// A part of the strip without elements that span all columns
struct Row {
    /// The position of each column in the strip
    starts: Vec<f32>,
    /// Where the last of them ends in the strip
    end: f32,
    /// The position of the columns in the container
    top: f32,
    /// How high the columns are
    height: f32,
    /// An element that spans all columns, and how far it is from the left of the container
    spanner: Option<(NodeId, f32)>,
}

/// Where the parts of the strip are in the container
struct Columns {
    rows: Vec<Row>,
    /// The distance from one column to the next
    stride: f32,
    /// That of the first column in the container from the strip
    first_x: f32,
}

impl Columns {
    /// The row and the column with this position in the strip
    fn find(&self, y: f32) -> (usize, usize) {
        let row = self
            .rows
            .partition_point(|row| row.starts[0] <= y + EPSILON)
            .saturating_sub(1);
        (row, column_at(&self.rows[row].starts, y))
    }

    fn offset(&self, (row, column): (usize, usize)) -> Point<f32> {
        let row = &self.rows[row];
        Point {
            x: self.first_x + column as f32 * self.stride,
            y: row.top - row.starts[column],
        }
    }

    fn offset_at(&self, y: f32) -> Point<f32> {
        self.offset(self.find(y))
    }

    /// The pieces of a box in the strip, relative to where it starts. There are none if it is in
    /// one column.
    fn pieces(&self, start: f32, end: f32) -> Vec<BoxPiece> {
        let first = self.find(start);
        let first_offset = self.offset(first);
        let mut pieces = Vec::new();
        for (row_index, row) in self.rows.iter().enumerate().skip(first.0) {
            // Those that span all columns aren't in the box around them.
            if row.spanner.is_some() {
                continue;
            }
            let end = match row_index + 1 < self.rows.len() {
                true => end.min(row.end),
                false => end,
            };
            let first_column = if row_index == first.0 { first.1 } else { 0 };
            for column in first_column..row.starts.len() {
                let column_start = row.starts[column];
                if (row_index, column) != first && column_start >= end - EPSILON {
                    break;
                }
                let next = row.starts.get(column + 1);
                let goes_on = next.is_some_and(|next| *next < end - EPSILON);
                let offset = self.offset((row_index, column));
                pieces.push(BoxPiece {
                    start: column_start.max(start) - start,
                    // The rest of the column is empty, but still in the box.
                    end: match goes_on {
                        true => column_start + row.height,
                        false => end,
                    } - start,
                    offset: Point {
                        x: offset.x - first_offset.x,
                        y: offset.y - first_offset.y,
                    },
                });
            }
        }
        if pieces.len() < 2 {
            pieces.clear();
        }
        pieces
    }
}

/// How a box is divided
#[derive(PartialEq)]
enum Content {
    /// Not at all
    Solid,
    Lines,
    /// Between them
    Boxes,
    /// The boxes can be beside each other.
    Rows,
}

/// What the styles of a box say about the columns around it
#[derive(Debug, Clone, Copy, Default)]
struct Breaks {
    is_forced_before: bool,
    is_forced_after: bool,
    avoid_before: bool,
    avoid_after: bool,
    avoid_inside: bool,
}

impl Breaks {
    fn of(tree: &LayoutPassState<'_>, node_id: NodeId) -> Self {
        let Some(style) = tree.nodes[node_id].primary_styles() else {
            return Self::default();
        };
        let style = style.get_box();
        let is_forced =
            |value: BreakBetween| matches!(value, BreakBetween::Always | BreakBetween::Column);
        // The other values are about pages.
        let avoid =
            |value: BreakBetween| matches!(value, BreakBetween::Avoid | BreakBetween::AvoidColumn);
        Self {
            is_forced_before: is_forced(style.break_before),
            is_forced_after: is_forced(style.break_after),
            avoid_before: avoid(style.break_before),
            avoid_after: avoid(style.break_after),
            avoid_inside: matches!(
                style.break_inside,
                BreakWithin::Avoid | BreakWithin::AvoidColumn
            ),
        }
    }

    /// Those of a cell are those of its row and the group that is in as well.
    fn of_cell(tree: &LayoutPassState<'_>, table: &TableContext, cell: &TableCell) -> Self {
        let mut breaks = Self::of(tree, cell.node_id);
        let first = usize::from(cell.row);
        let last = first + usize::from(cell.rowspan.max(1)) - 1;
        let row_at = |index: usize| table.rows.get(index);
        let group_at = |index: usize| row_at(index).and_then(|row| row.group);
        let of = |node_id: Option<NodeId>| {
            node_id.map_or(Self::default(), |node_id| Self::of(tree, node_id))
        };
        let row = of(row_at(first).and_then(|row| row.node_id));
        let last_row = of(row_at(last).and_then(|row| row.node_id));
        breaks.is_forced_before |= row.is_forced_before;
        breaks.avoid_before |= row.avoid_before;
        breaks.avoid_inside |= row.avoid_inside;
        breaks.is_forced_after |= last_row.is_forced_after;
        breaks.avoid_after |= last_row.avoid_after;
        if let Some(group_id) = group_at(first) {
            let group = Self::of(tree, group_id);
            breaks.avoid_inside |= group.avoid_inside;
            match first > 0 && group_at(first - 1) == Some(group_id) {
                true => breaks.avoid_before |= group.avoid_inside,
                false => {
                    breaks.is_forced_before |= group.is_forced_before;
                    breaks.avoid_before |= group.avoid_before;
                }
            }
            if group_at(last + 1) != Some(group_id) {
                breaks.is_forced_after |= group.is_forced_after;
                breaks.avoid_after |= group.avoid_after;
            }
        }
        breaks
    }
}

/// Collects the [`Item`]s of a strip
struct Collector<'a, 'doc> {
    tree: &'a LayoutPassState<'doc>,
    groups: Vec<Group>,
    /// Where the boxes around the next item start, if it is the first in them, and their margin
    box_start: Option<(f32, f32)>,
    /// Whether the next item starts a column
    is_forced: bool,
    /// The penalty if it does so otherwise
    before: Penalty,
    /// Where the last element that spans all columns is
    spanner_start: f32,
    spanner_end: f32,
    /// Whether those are possible here
    can_span: bool,
    /// Where the last box ends that is positioned relative to one in the strip
    positioned_end: f32,
}

impl Collector<'_, '_> {
    fn push(&mut self, start: f32, end: f32, inside: Penalty) {
        let (start, margin) = self.box_start.take().unwrap_or((start, 0.0));
        let item = Item {
            start,
            end,
            inside,
            before: std::mem::replace(&mut self.before, Penalty::None),
            is_forced: std::mem::take(&mut self.is_forced),
            margin,
        };
        self.items().push(item);
    }

    fn items(&mut self) -> &mut Vec<Item> {
        if self
            .groups
            .last()
            .is_none_or(|group| group.spanner.is_some())
        {
            self.groups.push(Group::default());
        }
        &mut self.groups.last_mut().unwrap().items
    }

    fn start(&mut self, is_forced: bool, avoid: bool) {
        self.is_forced |= is_forced;
        if avoid {
            self.before = Penalty::Avoid;
        }
    }

    /// `top` is that of the box around it in the strip.
    fn add(&mut self, node_id: NodeId, top: f32) {
        if self.can_span && spans_all_columns(self.tree, node_id) {
            let layout = self.tree.nodes[node_id].unrounded_layout();
            self.spanner_end = top + layout.location.y + layout.size.height;
            self.spanner_start = top + layout.location.y;
            self.box_start = None;
            self.is_forced = false;
            self.before = Penalty::None;
            self.items();
            self.groups.last_mut().unwrap().spanner = Some((node_id, self.spanner_start));
            return;
        }
        let breaks = Breaks::of(self.tree, node_id);
        self.start(breaks.is_forced_before, breaks.avoid_before);
        self.add_box(node_id, top, breaks.avoid_inside);
        self.start(breaks.is_forced_after, breaks.avoid_after);
    }

    /// Adds the boxes in one whose children can be beside each other, in the order of where they are.
    fn add_rows(&mut self, node: &Node, top: f32) {
        let table = node.element_data().and_then(|it| match &it.special_data {
            SpecialElementData::TableRoot(table) => Some(table),
            _ => None,
        });
        let children = node.layout_children.borrow();
        let mut boxes: Vec<_> = children
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, child_id)| is_in_flow(self.tree, **child_id))
            .map(|(index, &child_id)| {
                // The cells are the first children of a table.
                let cell = table.and_then(|table| Some((table, table.cells.get(index)?)));
                let breaks = match cell.filter(|(_, cell)| cell.node_id == child_id) {
                    Some((table, cell)) => Breaks::of_cell(self.tree, table, cell),
                    None => Breaks::of(self.tree, child_id),
                };
                let layout = self.tree.nodes[child_id].unrounded_layout();
                let start = layout.location.y;
                (child_id, start, start + layout.size.height, breaks)
            })
            .collect();
        boxes.sort_by(|a, b| a.1.total_cmp(&b.1));

        let mut rest = &boxes[..];
        while let Some(&(_, start, mut end, _)) = rest.first() {
            let mut count = 1;
            while let Some(next) = rest.get(count).filter(|it| it.1 < end - EPSILON) {
                end = end.max(next.2);
                count += 1;
            }
            let (row, after) = rest.split_at(count);
            rest = after;
            for (.., breaks) in row {
                self.start(breaks.is_forced_before, breaks.avoid_before);
            }
            // All of those at the top of the row are at its start.
            let (box_start, is_forced, before) = (self.box_start, self.is_forced, self.before);
            let item_count = self.items().len();
            for (child_id, child_start, _, breaks) in row {
                self.box_start = box_start;
                let is_first = box_start.is_some() || *child_start <= start + EPSILON;
                self.is_forced = is_forced && is_first;
                self.before = if is_first { before } else { Penalty::None };
                self.add_box(*child_id, top, breaks.avoid_inside);
            }
            if self.items().len() > item_count {
                (self.box_start, self.is_forced, self.before) = (None, false, Penalty::None);
            } else {
                (self.box_start, self.is_forced, self.before) = (box_start, is_forced, before);
            }
            for (.., breaks) in row {
                self.start(breaks.is_forced_after, breaks.avoid_after);
            }
        }
    }

    fn add_box(&mut self, node_id: NodeId, top: f32, avoid_inside: bool) {
        let node = &self.tree.nodes[node_id];
        let layout = node.unrounded_layout();
        let start = top + layout.location.y;
        let end = start + layout.size.height;
        let content = content_of(self.tree, node_id);
        self.box_start
            .get_or_insert((start, layout.margin.top.max(0.0)));
        if content == Content::Solid {
            self.push(start, end, Penalty::Impossible);
        } else {
            for &child_id in node.hoisted_children.borrow().iter() {
                let layout = self.tree.nodes[child_id].unrounded_layout();
                let end = start + layout.location.y + layout.size.height;
                self.positioned_end = self.positioned_end.max(end);
            }
            let box_start = self.box_start.map_or(start, |(start, _)| start);
            let item_count = self.items().len();
            let group_count = self.groups.len();
            let edges = layout.border.bottom + layout.padding.bottom;
            match content {
                Content::Lines => {
                    self.add_lines(node, start);
                    // The floats beside the lines
                    for child_id in node.layout_children.borrow().iter().flatten() {
                        let style = self.tree.nodes[*child_id].primary_styles();
                        if style.is_some_and(|style| style.clone_float().is_floating()) {
                            self.add(*child_id, start);
                        }
                    }
                }
                Content::Rows => {
                    let could_span = std::mem::replace(&mut self.can_span, false);
                    self.add_rows(node, start);
                    self.can_span = could_span;
                }
                _ => {
                    let could_span = self.can_span;
                    self.can_span &= !keeps_spanners(self.tree, node_id);
                    for child_id in node.layout_children.borrow().iter().flatten() {
                        if is_in_flow(self.tree, *child_id) {
                            self.add(*child_id, start);
                        }
                    }
                    self.can_span = could_span;
                }
            }
            let is_after_spanner = self.groups.len() > group_count
                || self
                    .groups
                    .last()
                    .is_some_and(|group| group.spanner.is_some());
            let first = if is_after_spanner { 0 } else { item_count };
            let spanner_end = is_after_spanner.then_some(self.spanner_end);
            let added = &mut self.items()[first..];
            let content_end = added.iter().map(|item| item.end).reduce(f32::max);
            match content_end.or(spanner_end) {
                None => {
                    // Borders and padding can't be divided.
                    let edges = edges + layout.border.top + layout.padding.top;
                    if end > start {
                        let inside = match end - start > edges + EPSILON {
                            true => Penalty::None,
                            false => Penalty::Impossible,
                        };
                        self.push(start, end, inside);
                    }
                }
                // The end of a box doesn't stand alone.
                Some(content_end) if end - content_end <= edges + EPSILON => {
                    if end > content_end {
                        match added.last_mut() {
                            Some(last) => last.end = end,
                            None => self.push(content_end, end, Penalty::Impossible),
                        }
                    }
                }
                // The rest of the box, which can only be divided further down. What the last box in
                // this one says about the next column is about what comes after both.
                Some(content_end) => {
                    let is_forced = std::mem::take(&mut self.is_forced);
                    let before = std::mem::replace(&mut self.before, Penalty::Impossible);
                    self.push(content_end, end, Penalty::None);
                    (self.is_forced, self.before) = (is_forced, before);
                }
            }
            if avoid_inside {
                for item in &mut self.items()[first..] {
                    item.inside = item.inside.max(Penalty::Avoid);
                    if item.start > box_start + EPSILON {
                        item.before = item.before.max(Penalty::Avoid);
                    }
                }
            }
        }
    }

    fn add_lines(&mut self, node: &Node, start: f32) {
        let Some(text) = node
            .element_data()
            .and_then(|it| it.inline_layout_data.as_ref())
        else {
            return;
        };
        let layout = node.unrounded_layout();
        let start = start + layout.border.top + layout.padding.top + text.block_offset;
        let scale = text.layout.scale();
        let mut lines: Vec<_> = text.layout.lines().collect();
        // Nothing is in the line after a `<br>` at the end.
        if let [.., before, last] = &lines[..]
            && before.break_reason() == parley::BreakReason::Explicit
            && last.text_range().is_empty()
            && last.items().next().is_none()
        {
            lines.pop();
        }
        let lines: Vec<_> = lines
            .iter()
            .map(|line| line.metrics())
            .filter(|line| line.block_max_coord > line.block_min_coord)
            .collect();
        let count = lines.len();
        let (first_lines, last_lines) = node.primary_styles().map_or((1, 1), |style| {
            let style = style.get_inherited_box();
            (
                style.orphans.0.max(1) as usize,
                style.widows.0.max(1) as usize,
            )
        });
        for (index, line) in lines.iter().enumerate() {
            // Neither the first nor the last lines of a paragraph are alone in a column.
            if index > 0 && (index < first_lines || count - index < last_lines) {
                self.before = self.before.max(Penalty::Lines);
            }
            // Boxes in the text can be higher than its lines.
            self.push(
                start + line.block_min_coord / scale,
                start + line.block_max_coord / scale,
                Penalty::Impossible,
            );
        }
    }
}

fn is_in_flow(tree: &LayoutPassState<'_>, node_id: NodeId) -> bool {
    let style = tree.child_layout_style(&tree.nodes[node_id]);
    style.box_generation_mode() != taffy::BoxGenerationMode::None
        && !style.position().is_out_of_flow()
}

/// Whether this in-flow box is outside of the columns, unless something around it is in the way
fn spans_all_columns(tree: &LayoutPassState<'_>, node_id: NodeId) -> bool {
    tree.nodes[node_id].primary_styles().is_some_and(|style| {
        style.get_column().column_span == ColumnSpan::All && !style.clone_float().is_floating()
    })
}

/// Whether `column-span` has no effect in this box
fn keeps_spanners(tree: &LayoutPassState<'_>, node_id: NodeId) -> bool {
    tree.nodes[node_id].primary_styles().is_some_and(|style| {
        style.clone_display().inside() == DisplayInside::FlowRoot
            || !style.get_effects().filter.0.is_empty()
            || style
                .clone_contain()
                .intersects(Contain::LAYOUT | Contain::PAINT)
    })
}

/// How a box in a column can be divided
fn content_of(tree: &LayoutPassState<'_>, node_id: NodeId) -> Content {
    let node = &tree.nodes[node_id];
    let style = node.primary_styles();
    let inside = style.as_ref().map(|style| style.clone_display().inside());
    let content = match inside {
        _ if node.flags.is_inline_root() => Content::Lines,
        Some(DisplayInside::Flex | DisplayInside::Grid | DisplayInside::Table) => Content::Rows,
        _ => Content::Boxes,
    };
    let Some(style) = style else {
        return content;
    };
    let display = style.clone_display();
    let is_cell = display.inside() == DisplayInside::TableCell;
    let style_overflow = tree.child_layout_style(node).overflow();
    let is_solid = (display.outside() != DisplayOutside::Block
        && !is_cell
        && !node.is_anonymous()
        && !node.is_inline_with_only_block_children())
        || !matches!(
            display.inside(),
            DisplayInside::Flow
                | DisplayInside::FlowRoot
                | DisplayInside::Flex
                | DisplayInside::Grid
                | DisplayInside::Table
                | DisplayInside::TableCell
        )
        || style.get_column().is_multicol()
        || node.layout_parent.get().is_some_and(|parent| {
            let parent = tree.nodes[parent].primary_styles();
            parent.is_some_and(|parent| {
                parent.get_inherited_box().writing_mode != style.get_inherited_box().writing_mode
            })
        })
        || stylo_taffy::convert::containment(&style).contains(Contain::SIZE)
        || style_overflow.x != Overflow::Visible
        || style_overflow.y != Overflow::Visible
        || !style.get_box().transform.0.is_empty()
        || node.element_data().is_some_and(|element| {
            super::replaced::is_replaced_element(&element.name.local)
                || !matches!(
                    element.special_data,
                    SpecialElementData::None | SpecialElementData::TableRoot(_)
                )
        });
    match is_solid {
        true => Content::Solid,
        false => content,
    }
}

/// Compute the layout of a multi-column container
pub(crate) fn compute_multicol_layout(
    tree: &mut LayoutPassState<'_>,
    node_id: taffy::NodeId,
    inputs: LayoutInput,
) -> LayoutOutput {
    let LayoutInput {
        known_dimensions,
        parent_size,
        run_mode,
        ..
    } = inputs;
    let container_id = crate::dom_node_id(node_id);

    // The container's styles. The sizing of its own box mirrors that done by block layout.
    let style = tree.get_block_container_style(node_id);
    let column_count = style.column_count().map(|count| count.max(1) as usize);
    let column_width = style.column_width();
    let column_gap = style.column_gap();
    let direction = style.direction();
    let aspect_ratio = style.aspect_ratio();
    let padding = style
        .padding()
        .resolve_or_zero(parent_size.width, resolve_calc_value);
    let border = style
        .border()
        .resolve_or_zero(parent_size.width, resolve_calc_value);
    let scrollbar_gutter = style.overflow().transpose().map(|overflow| match overflow {
        Overflow::Scroll => style.scrollbar_width(),
        _ => 0.0,
    });
    let padding_border_size = (padding + border).sum_axes();
    let content_box_inset = Size {
        width: padding_border_size.width + scrollbar_gutter.x,
        height: padding_border_size.height + scrollbar_gutter.y,
    };
    let box_sizing_adjustment = if style.box_sizing() == BoxSizing::ContentBox {
        padding_border_size
    } else {
        Size::ZERO
    };
    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, resolve_calc_value)
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, resolve_calc_value)
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let style_size = if inputs.sizing_mode == SizingMode::InherentSize {
        style
            .size()
            .maybe_resolve(parent_size, resolve_calc_value)
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment)
            .maybe_clamp(min_size, max_size)
    } else {
        Size::NONE
    };
    drop(style);
    let min_max_definite_size = min_size.zip_map(max_size, |min, max| match (min, max) {
        (Some(min), Some(max)) if max <= min => Some(min),
        _ => None,
    });
    let definite_size = known_dimensions
        .or(min_max_definite_size)
        .or(style_size)
        .maybe_max(padding_border_size);

    // The container's width. If it is not definite then it is computed from its intrinsic widths.
    let outer_width = definite_size.width.unwrap_or_else(|| {
        let gap = column_gap.resolve_or_zero(None, resolve_calc_value);
        let content_width = intrinsic_content_width(
            tree,
            node_id,
            inputs,
            (column_count, column_width, gap),
            content_box_inset.width,
        );
        (content_width + content_box_inset.width)
            .maybe_clamp(min_size.width, max_size.width)
            .max(padding_border_size.width)
    });

    if run_mode == RunMode::ComputeSize
        && (inputs.axis == RequestedAxis::Horizontal || definite_size.height.is_some())
    {
        return LayoutOutput::from_outer_size(Size {
            width: outer_width,
            height: definite_size.height.unwrap_or(0.0),
        });
    }

    let content_width = (outer_width - content_box_inset.width).max(0.0);
    let gap = column_gap.resolve_or_zero(Some(content_width), resolve_calc_value);
    let (column_count, column_width) = used_columns(content_width, gap, column_count, column_width);

    // Lay out the children as a single strip. This is always a full layout (even when only
    // the container's size has been requested) because the positions of the children are
    // needed to cut the strip into columns.
    let strip_width = column_width + content_box_inset.width;
    let strip_inputs = LayoutInput {
        run_mode: RunMode::PerformLayout,
        axis: RequestedAxis::Both,
        known_dimensions: Size {
            width: Some(strip_width),
            height: definite_size.height,
        },
        // A multi-column container establishes a block formatting context
        vertical_margins_are_collapsible: Line::FALSE,
        ..inputs
    };
    let mut output = compute_block_layout(tree, node_id, strip_inputs, None);
    let strip_height = output.size.height;
    let content_top = padding.top + border.top;
    let height_limit = definite_size
        .height
        .or(max_size.height)
        .map(|height| (height - content_box_inset.height).max(0.0));

    // Without a height there is nothing to fill the columns to.
    let is_balanced = height_limit.is_none()
        || tree.nodes[container_id]
            .primary_styles()
            .is_none_or(|style| style.get_column().column_fill == ColumnFill::Balance);

    // The legend of a `<fieldset>` is above the columns.
    let legend = tree.nodes[container_id]
        .rendered_legend()
        .map(|legend| legend.id);
    let columns_top = legend.map_or(content_top, |legend| {
        let layout = tree.nodes[legend].unrounded_layout();
        layout.location.y + layout.size.height + layout.margin.bottom.max(0.0)
    });
    let children: Vec<NodeId> = {
        let children = tree.nodes[container_id].layout_children.borrow();
        let children = children.iter().flatten().copied();
        children
            .filter(|id| Some(*id) != legend && is_in_flow(tree, *id))
            .collect()
    };
    let mut collector = Collector {
        tree,
        groups: Vec::new(),
        box_start: None,
        is_forced: false,
        before: Penalty::None,
        spanner_start: 0.0,
        spanner_end: 0.0,
        can_span: true,
        positioned_end: f32::MIN,
    };
    for child in &children {
        collector.add(*child, 0.0);
    }
    let positioned_end = collector.positioned_end;
    let groups = collector.groups;
    // The margin after the last box isn't next to a break, so it stays.
    let end_margin = children.last().map_or(0.0, |last| {
        tree.nodes[*last].unrounded_layout().margin.bottom.max(0.0)
    });
    let group_count = groups.len();

    let mut columns = Columns {
        rows: Vec::new(),
        stride: match direction {
            Direction::Ltr => column_width + gap,
            Direction::Rtl => -(column_width + gap),
        },
        first_x: match direction {
            Direction::Ltr => 0.0,
            Direction::Rtl => outer_width - strip_width,
        },
    };
    let mut rules = Vec::new();
    let mut used_column_count = 1;
    let mut top = columns_top;
    let mut last_margin = 0.0;
    for (index, Group { mut items, spanner }) in groups.into_iter().enumerate() {
        items.sort_by(|a, b| a.start.total_cmp(&b.start));
        if index + 1 == group_count && spanner.is_none() {
            if let Some(item) = items.last_mut() {
                item.end += end_margin;
            }
        }
        if let Some(first) = items.first_mut() {
            first.is_forced = false;
            let first_start = match index {
                0 => columns_top,
                _ => first.start - first.margin,
            };

            top += last_margin;
            last_margin = 0.0;
            let space = height_limit.map(|limit| (limit - (top - content_top)).max(0.0));
            let height = match space {
                Some(space) if !is_balanced && spanner.is_none() => space,
                _ => balanced_height(&items, first_start, column_count).maybe_min(space),
            };
            let (mut starts, _) = column_starts(&items, first_start, height);
            let ends = starts[1..].iter().copied();
            let content_height = items
                .iter()
                .map(|item| match item.inside != Penalty::Impossible {
                    // It can be in several columns.
                    true => {
                        let start = starts[column_at(&starts, item.start)];
                        let next = ends.clone().find(|next| *next > item.start + EPSILON);
                        match next.is_some_and(|next| next < item.end - EPSILON) {
                            true => height,
                            false => item.end - start,
                        }
                    }
                    false => item.end - starts[column_at(&starts, item.start)],
                })
                .fold(0.0, f32::max);

            // Positioned boxes can need more columns. They have no effect on the height.
            let is_last = index + 1 == group_count && spanner.is_none();
            while is_last && height >= 1.0 && starts.len() < MAX_COLUMNS {
                let next = starts[starts.len() - 1] + height;
                if next >= positioned_end - EPSILON {
                    break;
                }
                starts.push(next);
            }

            used_column_count = used_column_count.max(starts.len());
            for index in 1..starts.len() {
                let half_gap = gap / 2.0 * columns.stride.signum();
                let start_x = match direction {
                    Direction::Ltr => padding.left + border.left,
                    Direction::Rtl => outer_width - padding.right - border.right,
                };
                rules.push(ColumnRule {
                    x: start_x + index as f32 * columns.stride - half_gap,
                    top,
                    bottom: top + content_height,
                });
            }
            columns.rows.push(Row {
                starts,
                end: items
                    .iter()
                    .map(|item| item.end)
                    .fold(first_start, f32::max),
                top,
                height: height.max(content_height),
                spanner: None,
            });
            top += content_height;
        }
        if let Some((spanner, start)) = spanner {
            let (size, margin, x) = lay_out_spanner(tree, spanner, content_width, strip_inputs);
            top += margin.top.max(last_margin);
            columns.rows.push(Row {
                starts: vec![start],
                end: start + size.height,
                top,
                height: size.height,
                spanner: Some((spanner, padding.left + border.left + x)),
            });
            top += size.height;
            last_margin = margin.bottom;
        }
    }
    let content_height = top + last_margin - content_top;

    let outer_height = definite_size.height.unwrap_or_else(|| {
        (content_height + content_box_inset.height)
            .maybe_clamp(min_size.height, max_size.height)
            .max(padding_border_size.height)
    });
    // The lines go on to the end of the container.
    if definite_size.height.is_some()
        && let Some(last_top) = rules.last().map(|rule: &ColumnRule| rule.top)
    {
        let bottom = outer_height - padding.bottom - border.bottom - scrollbar_gutter.y;
        for rule in rules.iter_mut().filter(|rule| rule.top == last_top) {
            rule.bottom = rule.bottom.max(bottom);
        }
    }
    let outer_size = Size {
        width: outer_width,
        height: outer_height,
    };
    let size_delta = Size {
        width: outer_width - strip_width,
        height: outer_height - strip_height,
    };
    output.size = outer_size;
    if let Some(area) = output.oof_positioning_area.as_mut() {
        area.size = area.size + size_delta;
    }
    if run_mode == RunMode::ComputeSize {
        output.oof_candidates.clear();
        return output;
    }

    if !columns.rows.is_empty() {
        for child in children {
            move_into_columns(tree, child, (0.0, Point::ZERO, 0.0), &columns);
        }
        for candidate in output.oof_candidates.as_mut_slice() {
            let offset = columns.offset_at(candidate.static_position.y.area.start);
            candidate.static_position.x.area.start += offset.x;
            candidate.static_position.x.area.end += offset.x;
            candidate.static_position.y.area.start += offset.y;
            candidate.static_position.y.area.end += offset.y;
        }
    }
    if let Some(element) = tree.nodes[container_id].element_data_mut() {
        element.column_rules = (!rules.is_empty()).then(|| rules.into_boxed_slice());
    }

    // Approximate the scrollable overflow by growing the strip's inline extent to cover all
    // of the columns and shrinking its block extent by the amount that the content got shorter.
    let overflow = output.scrollable_overflow_rect;
    let mut rect = overflow.rect();
    let inline_growth = (used_column_count - 1) as f32 * columns.stride.abs();
    match direction {
        Direction::Ltr => rect.right += inline_growth,
        Direction::Rtl => {
            rect.right += size_delta.width;
            rect.left = (rect.left - (inline_growth - size_delta.width)).min(0.0);
        }
    }
    let strip_content_height = strip_height - content_box_inset.height;
    let shrunk = match definite_size.height {
        Some(_) => rect.bottom - content_top - content_height - padding.bottom,
        None => strip_content_height - content_height,
    };
    rect.bottom = (rect.bottom - shrunk).max(0.0);
    output.scrollable_overflow_rect = ScrollableOverflow::new(rect, overflow.is_reversed());

    output
}

/// Lays out an element that spans all columns. Returns its size, its margins, and how far it is from
/// the left of the content of the container.
fn lay_out_spanner(
    tree: &mut LayoutPassState<'_>,
    node_id: NodeId,
    content_width: f32,
    inputs: LayoutInput,
) -> (Size<f32>, Rect<f32>, f32) {
    let style = tree.child_layout_style(&tree.nodes[node_id]);
    let parent_size = Size {
        width: Some(content_width),
        height: inputs.known_dimensions.height,
    };
    let margin = style
        .margin()
        .resolve_or_zero(parent_size, resolve_calc_value);
    let available = (content_width - margin.left - margin.right).max(0.0);
    // Images have a width of their own.
    let is_auto = style.size().width.is_auto()
        && !tree.nodes[node_id]
            .element_data()
            .is_some_and(|element| super::replaced::is_replaced_element(&element.name.local));
    let adjustment = match style.box_sizing() {
        BoxSizing::ContentBox => {
            let padding = style
                .padding()
                .resolve_or_zero(Some(content_width), resolve_calc_value);
            let border = style
                .border()
                .resolve_or_zero(Some(content_width), resolve_calc_value);
            padding.left + padding.right + border.left + border.right
        }
        BoxSizing::BorderBox => 0.0,
    };
    let limit = |size: taffy::LengthPercentageAuto| {
        size.maybe_resolve(Some(content_width), resolve_calc_value)
            .map(|width| width + adjustment)
    };
    let (min, max) = (limit(style.min_size().width), limit(style.max_size().width));
    let direction = style.direction();
    let auto_margins = style.margin().map(|side| side.is_auto());
    drop(style);
    let output = tree.compute_child_layout(
        crate::taffy_node_id(node_id),
        LayoutInput {
            run_mode: RunMode::PerformLayout,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: Size {
                width: is_auto.then(|| available.maybe_clamp(min, max)),
                height: None,
            },
            parent_size,
            available_space: Size {
                width: AvailableSpace::Definite(available),
                height: AvailableSpace::MaxContent,
            },
            vertical_margins_are_collapsible: Line::FALSE,
            ..inputs
        },
    );
    let layout = tree.nodes[node_id].unrounded_layout_mut();
    layout.size = output.size;
    layout.scrollable_overflow_rect = output.scrollable_overflow_rect;
    layout.margin = margin;
    let free = (available - output.size.width).max(0.0);
    let is_rtl = direction == Direction::Rtl;
    let shift = match (auto_margins.left, auto_margins.right) {
        (true, true) => free / 2.0,
        (true, false) => free,
        (false, true) => 0.0,
        (false, false) if is_rtl => free,
        _ => 0.0,
    };
    (output.size, margin, margin.left + shift)
}

/// Moves a box and what is in it from its place in the strip to that in the container. The rest
/// is about the box around it: where it starts in the strip, how far it has moved, and how far it
/// is from the left of the container.
fn move_into_columns(
    tree: &mut LayoutPassState<'_>,
    node_id: NodeId,
    (top, offset, left): (f32, Point<f32>, f32),
    columns: &Columns,
) {
    let layout = tree.nodes[node_id].unrounded_layout_mut();
    let start = top + layout.location.y;
    let end = start + layout.size.height;
    // Floats can go on below the box.
    let overflow_end = end.max(start + layout.scrollable_overflow_rect.bottom());
    let own_offset = columns.offset_at(start);
    layout.location.x += own_offset.x - offset.x;
    layout.location.y += own_offset.y - offset.y;
    let own_left = left + layout.location.x;

    if let Some((spanner, x)) = columns.rows[columns.find(start).0].spanner
        && spanner == node_id
    {
        tree.nodes[node_id].unrounded_layout_mut().location.x = x - left;
        return;
    }
    let content = content_of(tree, node_id);
    if content == Content::Solid {
        return;
    }
    if columns.pieces(start, overflow_end).is_empty() {
        return;
    }
    let pieces = columns.pieces(start, end);

    // It has to be laid out as one piece again before it can be divided in another way.
    tree.nodes[node_id].clear_layout_cache();
    let layout = tree.nodes[node_id].unrounded_layout_mut();
    let overflow = layout.scrollable_overflow_rect;
    let mut rect = overflow.rect();
    for piece in &pieces {
        rect.left = rect.left.min(piece.offset.x);
        rect.right = rect.right.max(piece.offset.x + layout.size.width);
        rect.top = rect.top.min(piece.start + piece.offset.y);
    }
    layout.scrollable_overflow_rect = ScrollableOverflow::new(rect, overflow.is_reversed());
    if let Some(element) = tree.nodes[node_id].element_data_mut() {
        element.pieces = (!pieces.is_empty()).then(|| pieces.into_boxed_slice());
    }

    if content == Content::Lines {
        move_lines(tree, node_id, start, own_offset, columns);
    }
    let children: Vec<NodeId> = {
        let children = tree.nodes[node_id].layout_children.borrow();
        children.iter().flatten().copied().collect()
    };
    for child in children {
        if is_in_flow(tree, child) {
            move_into_columns(tree, child, (start, own_offset, own_left), columns);
        }
    }
    // Those that are positioned relative to this box
    let hoisted: Vec<NodeId> = tree.nodes[node_id]
        .hoisted_children
        .borrow()
        .iter()
        .copied()
        .collect();
    for child in hoisted {
        move_into_columns(tree, child, (start, own_offset, own_left), columns);
    }
}

/// Moves the lines of a text. `top` is that of its box in the strip, and `offset` how far that has
/// moved.
fn move_lines(
    tree: &mut LayoutPassState<'_>,
    node_id: NodeId,
    top: f32,
    offset: Point<f32>,
    columns: &Columns,
) {
    let node = &mut tree.nodes[node_id];
    let layout = *node.unrounded_layout();
    let Some(text) = node
        .element_data_mut()
        .and_then(|element| element.inline_layout_data.as_mut())
    else {
        return;
    };
    let scale = text.layout.scale();
    let top = top + layout.border.top + layout.padding.top + text.block_offset;
    let lines: Vec<_> = text.layout.lines().map(|line| *line.metrics()).collect();

    // The width of the lines is the same, so they are broken like before.
    let max_advance = text.layout.layout_max_advance();
    let mut breaker = text.layout.break_lines();
    breaker.state_mut().set_layout_max_advance(max_advance);
    let mut index = 0;
    let place = |state: &mut parley::BreakerState, index: usize| {
        let Some(line) = lines.get(index) else {
            return;
        };
        let line_offset = columns.offset_at(top + line.block_min_coord / scale);
        state.set_line_max_advance(line.inline_max_coord - line.inline_min_coord);
        state.set_line_x(line.inline_min_coord + (line_offset.x - offset.x) * scale);
        state.set_line_y((line.block_min_coord + (line_offset.y - offset.y) * scale) as f64);
    };
    place(breaker.state_mut(), index);
    while let Some(data) = breaker.break_next() {
        if let parley::YieldData::LineBreak(_) = data {
            index += 1;
            place(breaker.state_mut(), index);
        }
    }
    breaker.finish();
    text.is_in_columns = true;
}

/// The intrinsic width of a multi-column container's content box: that of a single column if
/// only `column-width` is set, and otherwise that of `column-count` columns and the gaps between
/// them. A definite available width gives the fit-content width.
fn intrinsic_content_width(
    tree: &mut LayoutPassState<'_>,
    node_id: taffy::NodeId,
    inputs: LayoutInput,
    (column_count, column_width, gap): (Option<usize>, Option<f32>, f32),
    content_box_inset_width: f32,
) -> f32 {
    let mut intrinsic_width = |available_width: AvailableSpace| {
        let count = column_count.unwrap_or(1);
        let column_width = match column_width {
            Some(width) if available_width != AvailableSpace::MaxContent => return width,
            Some(width) => width,
            None => {
                let strip_inputs = LayoutInput {
                    run_mode: RunMode::ComputeSize,
                    axis: RequestedAxis::Horizontal,
                    known_dimensions: Size::NONE,
                    available_space: Size {
                        width: available_width,
                        height: inputs.available_space.height,
                    },
                    ..inputs
                };
                let strip = compute_block_layout(tree, node_id, strip_inputs, None);
                (strip.size.width - content_box_inset_width).max(0.0)
            }
        };
        column_width * count as f32 + gap * (count - 1) as f32
    };
    match inputs.available_space.width {
        AvailableSpace::Definite(available_width) => {
            let available_width = available_width - content_box_inset_width;
            let max_content = intrinsic_width(AvailableSpace::MaxContent);
            if max_content <= available_width {
                max_content
            } else {
                intrinsic_width(AvailableSpace::MinContent).max(available_width)
            }
        }
        available_width => intrinsic_width(available_width),
    }
}

/// The used column count and column width of a multi-column container
/// <https://drafts.csswg.org/css-multicol/#pseudo-algorithm>
fn used_columns(
    content_width: f32,
    gap: f32,
    column_count: Option<usize>,
    column_width: Option<f32>,
) -> (usize, f32) {
    let column_count = match column_width {
        Some(width) => {
            let fitting = ((content_width + gap) / (width + gap).max(f32::EPSILON)).floor();
            (fitting.max(1.0) as usize).min(column_count.unwrap_or(usize::MAX))
        }
        None => column_count.unwrap_or(1),
    };
    let column_width = ((content_width + gap) / column_count as f32 - gap).max(0.0);
    (column_count, column_width)
}
