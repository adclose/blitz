//! The borders of tables with `border-collapse: collapse`, where all that meet at an edge of a
//! cell compete for it. See <https://www.w3.org/TR/CSS22/tables.html#collapsing-borders>.

use blitz_traits::node_id::NodeId;
use style::color::AbsoluteColor;
use style::logical_geometry::{PhysicalSide, WritingMode};
use style::values::computed::BorderStyle;
use taffy::prelude::{Line, Rect, Size};

use super::{TableCell, TableColumn, TableRow, side_width};
use crate::BaseDocument;

/// A border that has won at least one edge
#[derive(Debug, Clone, PartialEq)]
pub struct CollapsedBorder {
    pub style: BorderStyle,
    pub color: AbsoluteColor,
    pub width: f32,
}

impl CollapsedBorder {
    /// `hidden` wins against all others, then the width counts, and then the style.
    fn strength(&self) -> (f32, u8) {
        let rank = match self.style {
            BorderStyle::Hidden => return (f32::INFINITY, 0),
            BorderStyle::Double => 8,
            BorderStyle::Solid => 7,
            BorderStyle::Dashed => 6,
            BorderStyle::Dotted => 5,
            BorderStyle::Ridge => 4,
            BorderStyle::Outset => 3,
            BorderStyle::Groove => 2,
            BorderStyle::Inset => 1,
            BorderStyle::None => 0,
        };
        (self.width, rank)
    }

    fn can_overlap(&self) -> bool {
        self.style == BorderStyle::Solid && self.color.alpha >= 1.0
    }
}

/// A border along some neighboring edges
#[derive(Debug, Clone)]
struct Run {
    /// Index of the border
    border: u32,
    /// Whether it goes along the block axis, between two columns
    is_block: bool,
    /// Index of the line between two tracks that it is on
    line: u32,
    /// The lines where it starts and ends
    from: u32,
    to: u32,
    /// How far it goes beyond the middle of these lines
    before: f32,
    after: f32,
}

/// A piece of a collapsed border, relative to the border box of the table
pub struct CollapsedBorderPiece<'a> {
    pub border: &'a CollapsedBorder,
    /// The middle of the border: it has no size across
    pub line: Rect<f32>,
    pub is_vertical: bool,
}

/// Which border an edge has: 0 for none, and otherwise the index of the border plus one
type Edge = u32;
/// An edge within a cell that spans several tracks
const INSIDE: Edge = Edge::MAX;

/// The sides in the order inline-start, inline-end, block-start, block-end
type Sides<T> = [T; 4];

struct Edges {
    columns: usize,
    rows: usize,
    borders: Vec<CollapsedBorder>,
    /// Those between columns, row by row, with one more than there are columns
    inline: Vec<Edge>,
    /// Those between rows, with one row more than there are
    block: Vec<Edge>,
}

impl Edges {
    fn border(&self, edge: Edge) -> Option<&CollapsedBorder> {
        match edge {
            0 | INSIDE => None,
            edge => self.borders.get(edge as usize - 1),
        }
    }

    fn strength(&self, edge: Edge) -> (f32, u8) {
        self.border(edge).map_or((0.0, 0), |it| it.strength())
    }

    fn width(&self, edge: Edge) -> f32 {
        self.border(edge).map_or(0.0, |border| border.width)
    }

    /// The edge at the start of a column
    fn inline_at(&self, row: usize, line: usize) -> usize {
        row * (self.columns + 1) + line
    }

    /// The edge at the top of a row
    fn block_at(&self, line: usize, column: usize) -> usize {
        line * self.columns + column
    }

    fn add(&mut self, is_inline: bool, index: usize, candidate: Edge) {
        let edges = if is_inline { &self.inline } else { &self.block };
        let current = edges[index];
        if current != INSIDE && self.strength(candidate) > self.strength(current) {
            let edges = if is_inline {
                &mut self.inline
            } else {
                &mut self.block
            };
            edges[index] = candidate;
        }
    }

    /// Adds the borders of a box that covers these tracks.
    fn add_box(&mut self, rows: Line<usize>, columns: Line<usize>, sides: Sides<Edge>) {
        if sides == [0; 4] || rows.start >= rows.end || columns.start >= columns.end {
            return;
        }
        for row in rows.start..rows.end {
            self.add(true, self.inline_at(row, columns.start), sides[0]);
            self.add(true, self.inline_at(row, columns.end), sides[1]);
        }
        for column in columns.start..columns.end {
            self.add(false, self.block_at(rows.start, column), sides[2]);
            self.add(false, self.block_at(rows.end, column), sides[3]);
        }
    }

    fn mark_inside(&mut self, rows: Line<usize>, columns: Line<usize>) {
        for row in rows.start..rows.end {
            for line in columns.start + 1..columns.end {
                let index = self.inline_at(row, line);
                self.inline[index] = INSIDE;
            }
        }
        for line in rows.start + 1..rows.end {
            for column in columns.start..columns.end {
                let index = self.block_at(line, column);
                self.block[index] = INSIDE;
            }
        }
    }

    /// The four edges that meet in a point: those before and after it on the line between two
    /// rows, and those on the line between two columns
    fn joint(&self, row: usize, column: usize) -> [Edge; 4] {
        [
            (column > 0).then(|| self.block[self.block_at(row, column - 1)]),
            (column < self.columns).then(|| self.block[self.block_at(row, column)]),
            (row > 0).then(|| self.inline[self.inline_at(row - 1, column)]),
            (row < self.rows).then(|| self.inline[self.inline_at(row, column)]),
        ]
        .map(|edge| edge.unwrap_or(0))
    }

    /// Finds the pieces of borders along a line. The strongest border goes through where
    /// several meet, and the others end there.
    fn add_runs(&self, is_block: bool, line: usize, runs: &mut Vec<Run>) {
        let count = if is_block { self.rows } else { self.columns };
        let mut current: Option<Run> = None;
        for position in 0..=count {
            let joint = if is_block {
                let [a, b, c, d] = self.joint(position, line);
                [c, d, a, b]
            } else {
                self.joint(line, position)
            };
            let [before, after, crossing_before, crossing_after] = joint;
            let half = self.width(crossing_before).max(self.width(crossing_after)) / 2.0;
            let strongest = |a: Edge, b: Edge| {
                let (a, b) = (self.strength(a), self.strength(b));
                if a >= b { a } else { b }
            };
            let along = strongest(before, after);
            let across = strongest(crossing_before, crossing_after);
            // Lines between rows win if they are equal.
            let is_through = if is_block {
                along > across
            } else {
                along >= across
            };
            let same = |edge: Edge| edge == before || self.width(edge) == 0.0;
            let can_overlap = same(crossing_before)
                && same(crossing_after)
                && self.border(before).is_some_and(|it| it.can_overlap());

            if before == after && (is_through || can_overlap) {
                continue;
            }
            // The strongest one covers the whole joint.
            let is_before_strongest = self.strength(before) >= self.strength(after);
            if let Some(mut run) = current.take() {
                run.to = position as u32;
                run.after = match is_through && is_before_strongest {
                    true => half,
                    false => -half,
                };
                runs.push(run);
            }
            if self.width(after) > 0.0 {
                current = Some(Run {
                    border: after - 1,
                    is_block,
                    line: line as u32,
                    from: position as u32,
                    to: 0,
                    before: match is_through && !is_before_strongest {
                        true => half,
                        false => -half,
                    },
                    after: 0.0,
                });
            }
        }
    }
}

/// The borders of a table that are left after the conflicts have been resolved
#[derive(Debug, Default)]
pub struct CollapsedBorders {
    borders: Vec<CollapsedBorder>,
    runs: Vec<Run>,
}

/// The widths that a table and its cells get as their borders, by physical side. Everyone has
/// one half of a border.
pub(super) struct UsedWidths {
    pub table: Rect<f32>,
    pub cells: Vec<Rect<f32>>,
}

/// Finds the winning borders of a table. Returns `None` if it has none at all.
pub(super) fn resolve(
    doc: &BaseDocument,
    table: NodeId,
    cells: &[TableCell],
    rows: &[TableRow],
    columns: &[TableColumn],
    column_count: usize,
    wm: WritingMode,
) -> Option<(CollapsedBorders, UsedWidths)> {
    let row_count = rows.len();
    let mut edges = Edges {
        columns: column_count,
        rows: row_count,
        borders: Vec::new(),
        inline: Vec::new(),
        block: Vec::new(),
    };
    let physical_sides: Sides<PhysicalSide> = [
        wm.inline_start_physical_side(),
        wm.inline_end_physical_side(),
        wm.block_start_physical_side(),
        wm.block_end_physical_side(),
    ];
    let mut find = |node: NodeId| -> Sides<Edge> {
        let Some(style) = doc.nodes[node].primary_styles() else {
            return [0; 4];
        };
        let border = style.get_border();
        physical_sides.map(|side| {
            let (width, style_of_side, color) = match side {
                PhysicalSide::Top => (
                    border.border_top_width.0,
                    border.border_top_style,
                    &border.border_top_color,
                ),
                PhysicalSide::Right => (
                    border.border_right_width.0,
                    border.border_right_style,
                    &border.border_right_color,
                ),
                PhysicalSide::Bottom => (
                    border.border_bottom_width.0,
                    border.border_bottom_style,
                    &border.border_bottom_color,
                ),
                PhysicalSide::Left => (
                    border.border_left_width.0,
                    border.border_left_style,
                    &border.border_left_color,
                ),
            };
            let width = side_width(width, style_of_side);
            if width == 0.0 && style_of_side != BorderStyle::Hidden {
                return 0;
            }
            let border = CollapsedBorder {
                style: style_of_side,
                color: color.resolve_to_absolute(&style.get_inherited_text().color),
                width,
            };
            let borders = &mut edges.borders;
            // Usually there are few different ones.
            let recent = borders.len().saturating_sub(32);
            if let Some(index) = borders[recent..].iter().rposition(|it| *it == border) {
                return (recent + index) as Edge + 1;
            }
            borders.push(border);
            borders.len() as Edge
        })
    };

    let of_cells: Vec<Sides<Edge>> = cells.iter().map(|cell| find(cell.node_id)).collect();
    let of_rows: Vec<Sides<Edge>> = rows
        .iter()
        .map(|row| row.node_id.map_or([0; 4], &mut find))
        .collect();
    let of_columns: Vec<Sides<Edge>> = columns.iter().map(|it| find(it.node_id)).collect();
    // Neighboring tracks of the same group
    let row_groups = groups(rows.iter().map(|row| row.group));
    let row_groups: Vec<_> = row_groups
        .into_iter()
        .map(|(group, range)| (find(group), range))
        .collect();
    let column_groups = groups(columns.iter().map(|column| column.group));
    let column_groups: Vec<_> = column_groups
        .into_iter()
        .map(|(group, range)| (find(group), range))
        .collect();
    let of_table = find(table);
    if edges.borders.is_empty() {
        return None;
    }

    edges.inline = vec![0; row_count * (column_count + 1)];
    edges.block = vec![0; (row_count + 1) * column_count];
    let area = |cell: &TableCell| {
        let (row, column) = (cell.row as usize, cell.column as usize);
        (
            Line {
                start: row,
                end: (row + cell.rowspan as usize).min(row_count),
            },
            Line {
                start: column,
                end: (column + cell.colspan as usize).min(column_count),
            },
        )
    };
    let all_rows = Line {
        start: 0,
        end: row_count,
    };
    let all_columns = Line {
        start: 0,
        end: column_count,
    };
    for cell in cells {
        let (rows, columns) = area(cell);
        edges.mark_inside(rows, columns);
    }
    // Those that come first win if they are equal.
    for (cell, sides) in cells.iter().zip(of_cells) {
        let (rows, columns) = area(cell);
        edges.add_box(rows, columns, sides);
    }
    for (row, sides) in of_rows.into_iter().enumerate() {
        let rows = Line {
            start: row,
            end: row + 1,
        };
        edges.add_box(rows, all_columns, sides);
    }
    for (sides, rows) in row_groups {
        edges.add_box(rows, all_columns, sides);
    }
    for (column, sides) in of_columns.into_iter().enumerate().take(column_count) {
        let columns = Line {
            start: column,
            end: column + 1,
        };
        edges.add_box(all_rows, columns, sides);
    }
    for (sides, mut columns) in column_groups {
        columns.end = columns.end.min(column_count);
        edges.add_box(all_rows, columns, sides);
    }
    edges.add_box(all_rows, all_columns, of_table);

    let widest = |edges: &Edges, indices: &mut dyn Iterator<Item = (bool, usize)>| {
        let widths = indices.map(|(is_inline, index)| {
            edges.width(if is_inline {
                edges.inline[index]
            } else {
                edges.block[index]
            })
        });
        widths.fold(0.0, f32::max) / 2.0
    };
    let physical = |widths: Sides<f32>| {
        let mut rect = Rect::ZERO;
        for (side, width) in physical_sides.into_iter().zip(widths) {
            match side {
                PhysicalSide::Top => rect.top = width,
                PhysicalSide::Right => rect.right = width,
                PhysicalSide::Bottom => rect.bottom = width,
                PhysicalSide::Left => rect.left = width,
            }
        }
        rect
    };
    let used = |rows: Line<usize>, inline_rows: Line<usize>, columns: Line<usize>| {
        let edges = &edges;
        let inline = |line| {
            let rows = inline_rows.start..inline_rows.end;
            widest(
                edges,
                &mut rows.map(|row| (true, edges.inline_at(row, line))),
            )
        };
        let block = |line| {
            let columns = columns.start..columns.end;
            widest(
                edges,
                &mut columns.map(|column| (false, edges.block_at(line, column))),
            )
        };
        physical([
            inline(columns.start),
            inline(columns.end),
            block(rows.start),
            block(rows.end),
        ])
    };
    let widths = UsedWidths {
        cells: cells
            .iter()
            .map(|cell| {
                let (rows, columns) = area(cell);
                used(rows, rows, columns)
            })
            .collect(),
        // Only the first row counts for the sides. Other borders can stick out.
        table: used(
            all_rows,
            Line {
                start: 0,
                end: row_count.min(1),
            },
            all_columns,
        ),
    };

    let mut runs = Vec::new();
    for line in 0..=row_count {
        edges.add_runs(false, line, &mut runs);
    }
    for line in 0..=column_count {
        edges.add_runs(true, line, &mut runs);
    }
    let borders = CollapsedBorders {
        borders: edges.borders,
        runs,
    };
    Some((borders, widths))
}

/// Finds the groups of tracks, and which tracks they have.
fn groups(of_tracks: impl Iterator<Item = Option<NodeId>>) -> Vec<(NodeId, Line<usize>)> {
    let mut groups: Vec<(NodeId, Line<usize>)> = Vec::new();
    for (index, group) in of_tracks.enumerate() {
        let Some(group) = group else {
            continue;
        };
        match groups.last_mut() {
            Some((last, range)) if *last == group && range.end == index => range.end += 1,
            _ => groups.push((
                group,
                Line {
                    start: index,
                    end: index + 1,
                },
            )),
        }
    }
    groups
}

impl CollapsedBorders {
    /// The borders with their positions in a table of this size. The tracks are in the axes and
    /// in the order of the table.
    pub(super) fn pieces(
        &self,
        columns: &[Line<f32>],
        rows: &[Line<f32>],
        size: Size<f32>,
        wm: WritingMode,
    ) -> impl Iterator<Item = CollapsedBorderPiece<'_>> {
        let is_vertical = cfg!(feature = "writing-mode") && wm.is_vertical();
        let inline_start = wm.inline_start_physical_side();
        let is_rtl = !matches!(inline_start, PhysicalSide::Left | PhysicalSide::Top);
        // The position of a line, and by how much a distance along the axis counts
        let columns = columns.to_vec();
        let rows = rows.to_vec();
        let line_at = |tracks: &[Line<f32>], line: u32, is_reversed: bool| {
            let line = line as usize;
            let (start, end) = match tracks.get(line) {
                Some(track) => (Some(track.start), Some(track.end)),
                None => (None, None),
            };
            let last = tracks.last().copied();
            if is_reversed {
                end.or(last.map(|last| last.start))
            } else {
                start.or(last.map(|last| last.end))
            }
            .unwrap_or(0.0)
        };
        let is_block_reversed =
            is_vertical && wm.block_start_physical_side() == PhysicalSide::Right;
        self.runs.iter().map(move |run| {
            let mut rect = Rect::ZERO;
            if run.is_block {
                let x = line_at(&columns, run.line, is_rtl);
                (rect.left, rect.right) = (x, x);
                rect.top = line_at(&rows, run.from, false) - run.before;
                rect.bottom = line_at(&rows, run.to, false) + run.after;
            } else {
                let y = line_at(&rows, run.line, false);
                (rect.top, rect.bottom) = (y, y);
                let from = line_at(&columns, run.from, is_rtl);
                let to = line_at(&columns, run.to, is_rtl);
                (rect.left, rect.right) = if is_rtl {
                    (to - run.after, from + run.before)
                } else {
                    (from - run.before, to + run.after)
                };
            }
            if is_vertical {
                rect = Rect {
                    left: rect.top,
                    right: rect.bottom,
                    top: rect.left,
                    bottom: rect.right,
                };
            }
            if is_block_reversed {
                (rect.left, rect.right) = (size.width - rect.right, size.width - rect.left);
            }
            CollapsedBorderPiece {
                border: &self.borders[run.border as usize],
                line: rect,
                is_vertical: run.is_block != is_vertical,
            }
        })
    }
}
