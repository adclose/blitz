//! Grids that use the rows or columns of the grid around them (`subgrid`).
//! <https://drafts.csswg.org/css-grid-2/#subgrids>
//!
//! Taffy knows nothing about these. A grid with subgrids is laid out several times: first to find
//! out where its items are, then with what is in the subgrids as additional items, so that the
//! tracks get large enough for them. The sizes of the tracks are then those of the subgrids, which
//! are laid out like other grids.

use blitz_traits::node_id::NodeId;
use style::Atom;
use style::values::computed::{Contain, GridTemplateComponent};
use style::values::generics::grid::{LineNameListValue, RepeatCount};
use style::values::generics::length::GenericLengthPercentageOrNormal;
use style::values::specified::box_::DisplayInside;
use taffy::{
    AlignContent, AlignItems, CoreStyle as _, DetailedGridInfo, DetailedGridTracksInfo, Direction,
    GridPlacement, GridTemplateComponent as TaffyTemplate, LayoutInput, LayoutOutput,
    LayoutPartialTree, RequestedAxis, ResolveOrZero as _, RunMode, SizingMode, compute_grid_layout,
    prelude::*,
};

use super::{LayoutPassState, resolve_calc_value};

/// Something for each axis
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Axes<T> {
    columns: T,
    rows: T,
}

impl<T> Axes<T> {
    fn get(&self, axis: Axis) -> &T {
        match axis {
            Axis::Columns => &self.columns,
            Axis::Rows => &self.rows,
        }
    }

    fn get_mut(&mut self, axis: Axis) -> &mut T {
        match axis {
            Axis::Columns => &mut self.columns,
            Axis::Rows => &mut self.rows,
        }
    }
}

impl Axes<bool> {
    fn any(self) -> bool {
        self.columns || self.rows
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    Columns,
    Rows,
}

const BOTH: [Axis; 2] = [Axis::Columns, Axis::Rows];

/// The tracks of the grid around a subgrid that it uses
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tracks {
    sizes: Vec<f32>,
    /// The space between them, one less
    gaps: Vec<f32>,
    /// The names of the lines, one more
    names: Vec<Vec<Atom>>,
}

/// Those of a subgrid in both axes. An axis can also have tracks of its own.
pub type SubgridTracks = Axes<Option<Tracks>>;

impl Tracks {
    /// Those between two lines, which count from one
    fn between(info: &DetailedGridTracksInfo<Atom>, start: u16, end: u16) -> Self {
        let (first, last) = (usize::from(start) - 1, usize::from(end) - 1);
        let positions = info.positions.get(first..last).unwrap_or_default();
        let gap = |pair: &[Line<f32>]| match pair[1].start >= pair[0].end {
            true => pair[1].start - pair[0].end,
            // From right to left
            false => pair[0].start - pair[1].end,
        };
        Self {
            sizes: positions.iter().map(|it| it.end - it.start).collect(),
            gaps: positions
                .windows(2)
                .map(|pair| gap(pair).max(0.0))
                .collect(),
            names: (first..=last)
                .map(|line| info.names_for_line(line).to_vec())
                .collect(),
        }
    }

    fn gap(&self) -> f32 {
        self.gaps.first().copied().unwrap_or(0.0)
    }
}

/// The space that something takes up at the start and end of an axis
#[derive(Debug, Clone, Copy, Default)]
struct Edges {
    start: f32,
    end: f32,
}

fn template(style: &style::properties::ComputedValues, axis: Axis) -> &GridTemplateComponent {
    let position = style.get_position();
    match axis {
        Axis::Columns => &position.grid_template_columns,
        Axis::Rows => &position.grid_template_rows,
    }
}

/// In which axes a node uses the tracks of the grid around it
fn subgrid_axes(tree: &LayoutPassState<'_>, node_id: NodeId) -> Axes<bool> {
    let node = &tree.nodes[node_id];
    let is_grid = |style: &style::properties::ComputedValues| {
        style.get_box().display.inside() == DisplayInside::Grid
    };
    let Some(style) = node.primary_styles().filter(|style| is_grid(style)) else {
        return Axes::default();
    };
    let is_subgrid = |axis| matches!(template(&style, axis), GridTemplateComponent::Subgrid(_));
    let axes = Axes {
        columns: is_subgrid(Axis::Columns),
        rows: is_subgrid(Axis::Rows),
    };
    if !axes.any()
        || style
            .get_box()
            .contain
            .intersects(Contain::LAYOUT | Contain::PAINT)
        || !style.get_box().container_type.is_normal()
        || node.is_out_of_flow()
    {
        return Axes::default();
    }
    let parent = node.layout_parent.get();
    let parent = parent.and_then(|id| tree.nodes[id].primary_styles());
    // Those whose lines go in the other direction would have rows instead of columns, which isn't
    // supported.
    let is_vertical = |style: &style::properties::ComputedValues| style.writing_mode.is_vertical();
    let is_usable = |parent: &style::properties::ComputedValues| {
        is_grid(parent) && is_vertical(parent) == is_vertical(&style)
    };
    match parent.is_some_and(|parent| is_usable(&parent)) {
        true => axes,
        false => Axes::default(),
    }
}

/// Whether [`compute_subgrid_layout`] is needed for a grid
pub(super) fn has_subgrid(tree: &LayoutPassState<'_>, node_id: NodeId) -> bool {
    if subgrid_axes(tree, node_id).any() {
        return true;
    }
    let children = tree.nodes[node_id].layout_children.borrow();
    children
        .iter()
        .flatten()
        .any(|child| subgrid_axes(tree, *child).any())
}

/// The names in the list after `subgrid`, for each of the lines
fn own_names(component: &GridTemplateComponent, line_count: usize) -> Vec<Vec<Atom>> {
    let GridTemplateComponent::Subgrid(list) = component else {
        return Vec::new();
    };
    let to_atoms = |names: &[style::values::CustomIdent]| -> Vec<Atom> {
        names.iter().map(|name| name.0.clone()).collect()
    };
    let mut lines = Vec::new();
    for value in list.line_names.iter() {
        match value {
            LineNameListValue::LineNames(names) => lines.push(to_atoms(names)),
            LineNameListValue::Repeat(repeat) => {
                let count = match repeat.count {
                    RepeatCount::Number(count) => count.max(1) as usize,
                    _ => {
                        let left = line_count.saturating_sub(list.expanded_line_names_length);
                        left / repeat.line_names.len().max(1)
                    }
                };
                for _ in 0..count {
                    lines.extend(repeat.line_names.iter().map(|names| to_atoms(names)));
                }
            }
        }
    }
    lines.truncate(line_count);
    lines
}

/// The names of the lines of a subgrid, as in `subgrid [a] []`. This is `None` for other grids.
pub(crate) fn line_names(node: &crate::Node, is_columns: bool) -> Option<String> {
    let axis = if is_columns {
        Axis::Columns
    } else {
        Axis::Rows
    };
    let tracks = node.element_data()?.subgrid_tracks.as_deref()?;
    let line_count = tracks.get(axis).as_ref()?.sizes.len() + 1;
    let style = node.primary_styles()?;
    let component = template(&style, axis);
    if !matches!(component, GridTemplateComponent::Subgrid(_)) {
        return None;
    }
    let mut names = own_names(component, line_count);
    names.resize(line_count, Vec::new());
    let mut text = "subgrid".to_string();
    for names in names {
        let names: Vec<String> = names
            .into_iter()
            .map(|name| style_traits::ToCss::to_css_string(&style::values::CustomIdent(name)))
            .collect();
        text.push_str(&format!(" [{}]", names.join(" ")));
    }
    Some(text)
}

/// The style of a grid, with the tracks of the grid around it if it is a subgrid
fn grid_style(
    tree: &LayoutPassState<'_>,
    node_id: NodeId,
    tracks: &SubgridTracks,
) -> taffy::Style<Atom> {
    let axes = subgrid_axes(tree, node_id);
    let style = tree.nodes[node_id].primary_styles().unwrap();
    let mut taffy_style = tree.taffy_style_of(&style);
    for axis in BOTH {
        let Some(tracks) = tracks.get(axis).as_ref().filter(|_| *axes.get(axis)) else {
            continue;
        };
        let gap = gap_of(&style, axis, tracks);
        let edges = edges_of(tree, node_id, axis);
        let last = tracks.sizes.len().saturating_sub(1);
        // The difference between the gaps is taken from the tracks beside them.
        let half_gap = |index: usize| (gap - tracks.gaps[index]) / 2.0;
        let sizes = tracks.sizes.iter().enumerate().map(|(index, size)| {
            let before = match index {
                0 => edges.start,
                _ => half_gap(index - 1),
            };
            let after = if index == last {
                edges.end
            } else {
                half_gap(index)
            };
            // This can be negative for a wide gap, but not for the items in several tracks.
            size - before - after
        });
        let templates = sizes
            .map(|size| TaffyTemplate::Single(length(size)))
            .collect();
        let mut names = tracks.names.clone();
        let own = own_names(template(&style, axis), names.len());
        for (names, own) in names.iter_mut().zip(own) {
            names.extend(own);
        }
        match axis {
            Axis::Columns => {
                taffy_style.grid_template_columns = templates;
                taffy_style.grid_template_column_names = names;
                taffy_style.grid_auto_columns = vec![length(0.0)];
                taffy_style.gap.width = length(gap);
                taffy_style.justify_content = AlignContent::START;
            }
            Axis::Rows => {
                taffy_style.grid_template_rows = templates;
                taffy_style.grid_template_row_names = names;
                taffy_style.grid_auto_rows = vec![length(0.0)];
                taffy_style.gap.height = length(gap);
                taffy_style.align_content = AlignContent::START;
            }
        }
    }
    taffy_style
}

/// The gap of a subgrid, which is that of the grid around it if it has none
fn gap_of(style: &style::properties::ComputedValues, axis: Axis, tracks: &Tracks) -> f32 {
    let position = style.get_position();
    let gap = match axis {
        Axis::Columns => &position.column_gap,
        Axis::Rows => &position.row_gap,
    };
    match gap {
        GenericLengthPercentageOrNormal::Normal => tracks.gap(),
        GenericLengthPercentageOrNormal::LengthPercentage(gap) => {
            let size = tracks.sizes.iter().chain(&tracks.gaps).sum::<f32>();
            let basis = style::values::computed::CSSPixelLength::new(size);
            gap.0.resolve(basis).px()
        }
    }
}

/// The margins, borders and padding of a subgrid
fn edges_of(tree: &LayoutPassState<'_>, node_id: NodeId, axis: Axis) -> Edges {
    let style = tree.child_layout_style(&tree.nodes[node_id]);
    let resolve = |rect: Rect<LengthPercentage>| rect.resolve_or_zero(None, resolve_calc_value);
    let sum = resolve(style.padding())
        + resolve(style.border())
        + style.margin().resolve_or_zero(None, resolve_calc_value);
    let is_rtl = style.direction() == Direction::Rtl;
    let (start, end) = match axis {
        Axis::Columns if is_rtl => (sum.right, sum.left),
        Axis::Columns => (sum.left, sum.right),
        Axis::Rows => (sum.top, sum.bottom),
    };
    Edges { start, end }
}

enum Kind {
    Item,
    Subgrid(Axes<bool>),
    /// An item in a subgrid, which only counts for the sizes of the tracks in some axes
    Leaf(Leaf),
}

#[derive(Clone)]
struct Leaf {
    node_id: NodeId,
    /// The subgrid that is an item
    subgrid: NodeId,
    /// In which axes its size counts
    axes: Axes<bool>,
    /// The lines around it, which count from zero
    lines: Axes<Line<u16>>,
    /// The margins and gaps of the subgrids beside it
    edges: Axes<Edges>,
    /// Whether this is only a side of a subgrid, which takes up space even without items there
    is_side: bool,
}

struct Child {
    node_id: NodeId,
    style: taffy::Style<Atom>,
    kind: Kind,
}

/// A grid whose styles are changed and that has additional items
struct GridTree<'a, 'doc> {
    tree: &'a mut LayoutPassState<'doc>,
    style: taffy::Style<Atom>,
    children: Vec<Child>,
    /// Whether this is only about the places of the items, so that they have no sizes
    is_placement: bool,
    info: Option<DetailedGridInfo<Atom>>,
    /// The widths of the items of subgrids that have columns of their own, for a width of the
    /// subgrid
    widths: Vec<(NodeId, f32, f32)>,
}

impl<'a, 'doc> GridTree<'a, 'doc> {
    fn new(tree: &'a mut LayoutPassState<'doc>, node_id: NodeId, tracks: &SubgridTracks) -> Self {
        let style = grid_style(tree, node_id, tracks);
        let ids: Vec<NodeId> = {
            let children = tree.nodes[node_id].layout_children.borrow();
            children.iter().flatten().copied().collect()
        };
        let children = ids
            .into_iter()
            .map(|child| {
                let axes = subgrid_axes(tree, child);
                let node = &tree.nodes[child];
                let computed = node.primary_styles();
                let mut style = match &computed {
                    Some(style) => tree.taffy_style_of(style),
                    None => taffy::Style {
                        display: Display::Block,
                        ..taffy::Style::default()
                    },
                };
                style.item_is_replaced = node.element_data().is_some_and(|element| {
                    super::replaced::is_replaced_element(&element.name.local)
                });
                if let Some(computed) = computed.as_ref().filter(|_| axes.any()) {
                    prepare_subgrid(&mut style, computed, axes);
                }
                let kind = match axes.any() {
                    true => Kind::Subgrid(axes),
                    false => Kind::Item,
                };
                Child {
                    node_id: child,
                    style,
                    kind,
                }
            })
            .collect();
        Self {
            tree,
            style,
            children,
            is_placement: false,
            info: None,
            widths: Vec::new(),
        }
    }

    fn compute(&mut self, node_id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.info = None;
        compute_grid_layout(self, crate::taffy_node_id(node_id), inputs)
    }

    /// Finds out where the items are.
    fn place(&mut self, node_id: NodeId, inputs: LayoutInput) -> Option<DetailedGridInfo<Atom>> {
        self.is_placement = true;
        self.compute(node_id, inputs);
        self.is_placement = false;
        self.info.take()
    }

    /// A subgrid has no other tracks than those of the grid around it, so that items that would
    /// be outside of them are in the last ones.
    fn keep_items_inside(&mut self, node_id: NodeId, tracks: &SubgridTracks, inputs: LayoutInput) {
        let counts = Axes {
            columns: tracks.columns.as_ref().map(|it| it.sizes.len() as u16),
            rows: tracks.rows.as_ref().map(|it| it.sizes.len() as u16),
        };
        if counts.columns.is_none() && counts.rows.is_none() {
            return;
        }
        let inputs = LayoutInput {
            run_mode: RunMode::PerformLayout,
            axis: RequestedAxis::Both,
            ..inputs
        };
        let Some(info) = self.place(node_id, inputs) else {
            return;
        };
        let items = self
            .children
            .iter_mut()
            .filter(|child| is_placed(&child.style));
        for (child, item) in items.zip(&info.items) {
            for axis in BOTH {
                let (info, start, end) = match axis {
                    Axis::Columns => (&info.columns, item.column_start, item.column_end),
                    Axis::Rows => (&info.rows, item.row_start, item.row_end),
                };
                let Some(count) = counts.get(axis).filter(|count| *count > 0) else {
                    continue;
                };
                let before = info.negative_implicit_tracks;
                let start = start.saturating_sub(before).clamp(1, count);
                let end = end.saturating_sub(before).clamp(start + 1, count + 1);
                let placement = Line {
                    start: taffy::style_helpers::line(start as i16),
                    end: taffy::style_helpers::line(end as i16),
                };
                match axis {
                    Axis::Columns => child.style.grid_column = placement,
                    Axis::Rows => child.style.grid_row = placement,
                }
            }
        }
    }

    fn child(&self, node_id: taffy::NodeId) -> &Child {
        let id = crate::dom_node_id(node_id);
        let child = self.children.iter().find(|child| child.node_id == id);
        child.expect("not an item of the grid")
    }

    /// Lays out an item of a subgrid to see how large it is.
    fn measure_leaf(&mut self, leaf: &Leaf, mut inputs: LayoutInput) -> LayoutOutput {
        let is_needed = match inputs.axis {
            RequestedAxis::Horizontal => leaf.axes.columns,
            RequestedAxis::Vertical => leaf.axes.rows,
            RequestedAxis::Both => true,
        };
        if inputs.run_mode != RunMode::ComputeSize || !is_needed || leaf.is_side {
            let size = inputs.known_dimensions.map(|size| size.unwrap_or(0.0));
            return LayoutOutput::from_outer_size(size);
        }
        if !leaf.axes.columns {
            // Its width depends on the columns of the subgrid.
            let width = inputs.known_dimensions.width;
            let Some(width) = width.or(inputs.available_space.width.into_option()) else {
                return LayoutOutput::from_outer_size(Size::ZERO);
            };
            let width = self.width_of_leaf(leaf, width, inputs);
            inputs.known_dimensions.width = Some(width);
            inputs.available_space.width = AvailableSpace::Definite(width);
        }
        let node_id = crate::taffy_node_id(leaf.node_id);
        let mut size = self.tree.compute_child_layout(node_id, inputs).size;
        if !leaf.axes.columns {
            size.width = 0.0;
        }
        if !leaf.axes.rows {
            size.height = 0.0;
        }
        LayoutOutput::from_outer_size(size)
    }

    fn width_of_leaf(&mut self, leaf: &Leaf, subgrid_width: f32, inputs: LayoutInput) -> f32 {
        let is_known = |it: &&(NodeId, f32, f32)| it.0 == leaf.node_id && it.1 == subgrid_width;
        if let Some((_, _, width)) = self.widths.iter().find(is_known) {
            return *width;
        }
        self.tree.nodes[leaf.subgrid].clear_layout_cache();
        self.tree.compute_child_layout(
            crate::taffy_node_id(leaf.subgrid),
            LayoutInput {
                run_mode: RunMode::PerformLayout,
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Both,
                known_dimensions: Size {
                    width: Some(subgrid_width),
                    height: None,
                },
                available_space: Size {
                    width: AvailableSpace::Definite(subgrid_width),
                    height: AvailableSpace::MaxContent,
                },
                ..inputs
            },
        );
        self.tree.nodes[leaf.subgrid].clear_layout_cache();
        for child in &self.children {
            if let Kind::Leaf(other) = &child.kind
                && other.subgrid == leaf.subgrid
                && !other.is_side
            {
                let width = self.tree.nodes[other.node_id].unrounded_layout().size.width;
                self.widths.push((other.node_id, subgrid_width, width));
            }
        }
        self.tree.nodes[leaf.node_id].unrounded_layout().size.width
    }
}

/// Subgrids fill their area whatever their style says, and have as many tracks as they name lines
/// if nothing else is known.
fn prepare_subgrid(
    style: &mut taffy::Style<Atom>,
    computed: &style::properties::ComputedValues,
    axes: Axes<bool>,
) {
    let span = |axis, placement: &mut Line<GridPlacement<Atom>>| {
        let GridTemplateComponent::Subgrid(list) = template(computed, axis) else {
            return;
        };
        let is_auto = *placement
            == Line {
                start: GridPlacement::Auto,
                end: GridPlacement::Auto,
            };
        if is_auto && list.expanded_line_names_length > 1 {
            let count = (list.expanded_line_names_length - 1).min(1000) as u16;
            placement.start = GridPlacement::Span(count);
        }
    };
    if axes.columns {
        span(Axis::Columns, &mut style.grid_column);
        style.size.width = auto();
        style.min_size.width = auto();
        style.max_size.width = auto();
        style.justify_self = Some(AlignItems::STRETCH);
    }
    if axes.rows {
        span(Axis::Rows, &mut style.grid_row);
        style.size.height = auto();
        style.min_size.height = auto();
        style.max_size.height = auto();
        style.align_self = Some(AlignItems::STRETCH);
    }
    style.aspect_ratio = None;
}

/// The items of a subgrid in the axes in which their sizes count for the grid around it.
/// `tracks` are those of that grid.
fn collect_leaves(
    tree: &mut LayoutPassState<'_>,
    node_id: NodeId,
    axes: Axes<bool>,
    tracks: &SubgridTracks,
) -> Vec<Leaf> {
    let mut grid = GridTree::new(tree, node_id, tracks);
    let inputs = LayoutInput {
        run_mode: RunMode::PerformLayout,
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Both,
        known_dimensions: Size::NONE,
        known_dimensions_are_definite: Size {
            width: true,
            height: true,
        },
        parent_size: Size::NONE,
        available_space: Size::MAX_CONTENT,
        vertical_margins_are_collapsible: Line::FALSE,
    };
    let Some(info) = grid.place(node_id, inputs) else {
        return Vec::new();
    };
    let children: Vec<(NodeId, Axes<bool>)> = grid
        .children
        .iter()
        .filter(|child| is_placed(&child.style))
        .map(|child| match child.kind {
            Kind::Subgrid(axes) => (child.node_id, axes),
            _ => (child.node_id, Axes::default()),
        })
        .collect();

    let gap_difference = |axis| {
        let style = tree.nodes[node_id].primary_styles();
        let tracks = tracks.get(axis).as_ref();
        match (style, tracks) {
            (Some(style), Some(tracks)) => (gap_of(&style, axis, tracks) - tracks.gap()) / 2.0,
            _ => 0.0,
        }
    };
    let gaps = Axes {
        columns: gap_difference(Axis::Columns),
        rows: gap_difference(Axis::Rows),
    };
    let own_edges = Axes {
        columns: edges_of(tree, node_id, Axis::Columns),
        rows: edges_of(tree, node_id, Axis::Rows),
    };
    let mut leaves = Vec::new();
    for ((child, child_axes), item) in children.into_iter().zip(&info.items) {
        let no_lines = Line { start: 0, end: 0 };
        let mut lines = Axes {
            columns: no_lines,
            rows: no_lines,
        };
        let mut edges = Axes::<Edges>::default();
        let mut child_tracks = SubgridTracks::default();
        for axis in BOTH {
            let (info, start, end) = match axis {
                Axis::Columns => (&info.columns, item.column_start, item.column_end),
                Axis::Rows => (&info.rows, item.row_start, item.row_end),
            };
            // There are no other tracks than those of the grid around this one.
            let count = tracks
                .get(axis)
                .as_ref()
                .map_or(1, |it| it.sizes.len().max(1) as u16);
            let before = info.negative_implicit_tracks;
            let start = start.saturating_sub(1 + before).min(count - 1);
            let end = end.saturating_sub(1 + before).clamp(start + 1, count);
            *lines.get_mut(axis) = Line { start, end };
            let gap = *gaps.get(axis);
            let own = own_edges.get(axis);
            *edges.get_mut(axis) = Edges {
                start: if start == 0 { own.start } else { gap },
                end: if end == count { own.end } else { gap },
            };
            if let Some(tracks) = tracks.get(axis) {
                let (first, last) = (usize::from(start), usize::from(end));
                let gaps = vec![tracks.gap() + 2.0 * gap; last - first - 1];
                *child_tracks.get_mut(axis) = Some(Tracks {
                    sizes: vec![0.0; last - first],
                    gaps,
                    names: tracks.names.get(first..=last).unwrap_or_default().to_vec(),
                });
            }
        }

        let shared = Axes {
            columns: axes.columns && child_axes.columns,
            rows: axes.rows && child_axes.rows,
        };
        if shared.any() {
            for mut leaf in collect_leaves(tree, child, shared, &child_tracks) {
                for axis in BOTH {
                    let around = lines.get(axis);
                    let line = leaf.lines.get_mut(axis);
                    let (is_first, is_last);
                    if *shared.get(axis) {
                        *line = Line {
                            start: around.start + line.start,
                            end: around.start + line.end,
                        };
                        (is_first, is_last) = (line.start == around.start, line.end == around.end);
                    } else {
                        *line = *around;
                        (is_first, is_last) = (true, true);
                    }
                    let edge = leaf.edges.get_mut(axis);
                    let own = edges.get(axis);
                    let gap = *gaps.get(axis);
                    edge.start += if is_first { own.start } else { gap };
                    edge.end += if is_last { own.end } else { gap };
                }
                leaf.subgrid = node_id;
                leaves.push(leaf);
            }
        }
        let own_axes = Axes {
            columns: axes.columns && !shared.columns,
            rows: axes.rows && !shared.rows,
        };
        if own_axes.any() {
            leaves.push(Leaf {
                node_id: child,
                subgrid: node_id,
                axes: own_axes,
                lines,
                edges,
                is_side: false,
            });
        }
    }

    for axis in BOTH.into_iter().filter(|axis| *axes.get(*axis)) {
        let count = |axis| {
            let tracks = tracks.get(axis).as_ref();
            tracks.map_or(1, |it| it.sizes.len().max(1) as u16)
        };
        let last = count(axis) - 1;
        let own = own_edges.get(axis);
        let start = Edges {
            start: own.start,
            end: 0.0,
        };
        let end = Edges {
            start: 0.0,
            end: own.end,
        };
        for (line, side) in [(0, start), (last, end)] {
            let mut leaf = Leaf {
                node_id,
                subgrid: node_id,
                axes: Axes::default(),
                lines: Axes {
                    columns: Line {
                        start: 0,
                        end: count(Axis::Columns),
                    },
                    rows: Line {
                        start: 0,
                        end: count(Axis::Rows),
                    },
                },
                edges: Axes::default(),
                is_side: true,
            };
            *leaf.axes.get_mut(axis) = true;
            *leaf.lines.get_mut(axis) = Line {
                start: line,
                end: line + 1,
            };
            *leaf.edges.get_mut(axis) = side;
            leaves.push(leaf);
        }
    }
    leaves
}

/// Whether something is an item of the grid that it is in
fn is_placed(style: &taffy::Style<Atom>) -> bool {
    style.display != Display::None && !style.position.is_out_of_flow()
}

/// The placement at lines that count from one in the whole grid
fn at_lines(
    info: &DetailedGridTracksInfo<Atom>,
    start: u16,
    end: u16,
) -> Line<GridPlacement<Atom>> {
    let to_line = |line: u16| -> GridPlacement<Atom> {
        let line = i32::from(line) - i32::from(info.negative_implicit_tracks);
        // Those before the first one count from the end.
        let line = match line {
            1.. => line,
            _ => line - i32::from(info.explicit_tracks) - 2,
        };
        taffy::style_helpers::line(line as i16)
    };
    Line {
        start: to_line(start),
        end: to_line(end),
    }
}

/// Lays out a subgrid, or a grid with one.
pub(super) fn compute_subgrid_layout(
    tree: &mut LayoutPassState<'_>,
    node_id: taffy::NodeId,
    inputs: LayoutInput,
) -> LayoutOutput {
    let node_id = crate::dom_node_id(node_id);
    let tracks = tree.nodes[node_id]
        .element_data()
        .and_then(|element| element.subgrid_tracks.as_deref().cloned())
        .unwrap_or_default();
    let mut grid = GridTree::new(tree, node_id, &tracks);
    grid.keep_items_inside(node_id, &tracks, inputs);
    let is_subgrid = |child: &Child| matches!(child.kind, Kind::Subgrid(_));
    if !grid.children.iter().any(is_subgrid) {
        let output = grid.compute(node_id, inputs);
        store_info(&mut grid, node_id);
        return output;
    }

    let full_inputs = LayoutInput {
        run_mode: RunMode::PerformLayout,
        axis: RequestedAxis::Both,
        ..inputs
    };
    let Some(info) = grid.place(node_id, full_inputs) else {
        return grid.compute(node_id, inputs);
    };
    let mut subgrids = Vec::new();
    let mut axes = Axes::default();
    let items = grid
        .children
        .iter_mut()
        .filter(|child| is_placed(&child.style));
    for (child, item) in items.zip(&info.items) {
        // More items come, but the others stay where they are.
        child.style.grid_column = at_lines(&info.columns, item.column_start, item.column_end);
        child.style.grid_row = at_lines(&info.rows, item.row_start, item.row_end);
        if let Kind::Subgrid(own) = child.kind {
            axes.columns |= own.columns;
            axes.rows |= own.rows;
            subgrids.push((child.node_id, own, item.clone()));
        }
    }
    let item_count = info.items.len();

    let tracks_of = |info: &DetailedGridInfo<Atom>, item: &taffy::DetailedGridItemsInfo| Axes {
        columns: Tracks::between(&info.columns, item.column_start, item.column_end),
        rows: Tracks::between(&info.rows, item.row_start, item.row_end),
    };
    let mut side_count = 0;
    for (subgrid, own, item) in &subgrids {
        let tracks = tracks_of(&info, item);
        let tracks = Axes {
            columns: own.columns.then_some(tracks.columns),
            rows: own.rows.then_some(tracks.rows),
        };
        let margin = grid.child(crate::taffy_node_id(*subgrid)).style.margin;
        for leaf in collect_leaves(grid.tree, *subgrid, *own, &tracks) {
            let style = leaf_style(grid.tree, &leaf, margin, &info, item);
            // There are no nodes for the sides.
            side_count += u64::from(leaf.is_side);
            grid.children.push(Child {
                node_id: match leaf.is_side {
                    true => NodeId::from_u64(u64::MAX - side_count),
                    false => leaf.node_id,
                },
                style,
                kind: Kind::Leaf(leaf),
            });
        }
    }

    // The heights of subgrids depend on their columns, so the rows come later.
    let needs_tracks =
        inputs.run_mode != RunMode::ComputeSize || inputs.axis != RequestedAxis::Horizontal;
    for axis in BOTH
        .into_iter()
        .filter(|axis| needs_tracks && *axes.get(*axis))
    {
        grid.compute(node_id, full_inputs);
        let Some(info) = grid.info.take() else {
            break;
        };
        for (subgrid, own, item) in &subgrids {
            if !own.get(axis) {
                continue;
            }
            let tracks = Some(tracks_of(&info, item).get(axis).clone());
            let node = &mut grid.tree.nodes[*subgrid];
            let Some(element) = node.element_data_mut() else {
                continue;
            };
            let stored = element.subgrid_tracks.get_or_insert_default().get_mut(axis);
            if *stored != tracks {
                *stored = tracks;
                node.clear_layout_cache();
                grid.widths.clear();
            }
        }
    }
    let output = grid.compute(node_id, inputs);
    if let Some(info) = &mut grid.info {
        info.items.truncate(item_count);
    }
    store_info(&mut grid, node_id);
    output
}

fn store_info(grid: &mut GridTree<'_, '_>, node_id: NodeId) {
    use taffy::LayoutGridContainer as _;
    if let Some(info) = grid.info.take() {
        let node_id = crate::taffy_node_id(node_id);
        grid.tree.set_detailed_grid_info(node_id, info);
    }
}

/// The style of an item in a subgrid as one of the grid around that
fn leaf_style(
    tree: &LayoutPassState<'_>,
    leaf: &Leaf,
    subgrid_margin: Rect<LengthPercentageAuto>,
    info: &DetailedGridInfo<Atom>,
    subgrid: &taffy::DetailedGridItemsInfo,
) -> taffy::Style<Atom> {
    let node = &tree.nodes[leaf.node_id];
    let mut style = match node.primary_styles() {
        Some(style) if !leaf.is_side => tree.taffy_style_of(&style),
        _ => taffy::Style::default(),
    };
    style.display = Display::Block;
    let margin = style.margin.resolve_or_zero(None, resolve_calc_value);
    if leaf.axes.columns {
        let edges = leaf.edges.columns;
        let is_rtl = style.direction == Direction::Rtl;
        let (left, right) = match is_rtl {
            true => (edges.end, edges.start),
            false => (edges.start, edges.end),
        };
        style.margin.left = length(margin.left + left);
        style.margin.right = length(margin.right + right);
        let lines = leaf.lines.columns;
        let first = subgrid.column_start;
        style.grid_column = at_lines(&info.columns, first + lines.start, first + lines.end);
    } else {
        // It is as wide as the subgrid, whose columns then give it its own width.
        style.margin.left = subgrid_margin.left;
        style.margin.right = subgrid_margin.right;
        style.size.width = auto();
        style.min_size.width = auto();
        style.max_size.width = auto();
        style.aspect_ratio = None;
        style.justify_self = Some(AlignItems::STRETCH);
        style.grid_column = at_lines(&info.columns, subgrid.column_start, subgrid.column_end);
    }
    if leaf.axes.rows {
        let edges = leaf.edges.rows;
        style.margin.top = length(margin.top + edges.start);
        style.margin.bottom = length(margin.bottom + edges.end);
        let lines = leaf.lines.rows;
        let first = subgrid.row_start;
        style.grid_row = at_lines(&info.rows, first + lines.start, first + lines.end);
    } else {
        style.margin.top = length(0.0);
        style.margin.bottom = length(0.0);
        style.size.height = auto();
        style.min_size.height = auto();
        style.max_size.height = auto();
        style.aspect_ratio = None;
        style.grid_row = at_lines(&info.rows, subgrid.row_start, subgrid.row_end);
    }
    style
}

impl taffy::TraversePartialTree for GridTree<'_, '_> {
    type ChildIter<'a>
        = std::vec::IntoIter<taffy::NodeId>
    where
        Self: 'a;

    fn child_ids(&self, _: taffy::NodeId) -> Self::ChildIter<'_> {
        let ids = self.children.iter();
        let ids = ids.map(|child| crate::taffy_node_id(child.node_id));
        ids.collect::<Vec<_>>().into_iter()
    }

    fn child_count(&self, _: taffy::NodeId) -> usize {
        self.children.len()
    }

    fn get_child_id(&self, _: taffy::NodeId, index: usize) -> taffy::NodeId {
        crate::taffy_node_id(self.children[index].node_id)
    }
}

impl LayoutPartialTree for GridTree<'_, '_> {
    type CoreContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, _: taffy::NodeId) -> &taffy::Style<Atom> {
        &self.style
    }

    fn resolve_calc_value(&self, calc: taffy::CalcHandle, parent_size: f32) -> f32 {
        resolve_calc_value(calc, parent_size)
    }

    fn set_unrounded_layout(&mut self, node_id: taffy::NodeId, layout: &taffy::Layout) {
        let kind = &self.child(node_id).kind;
        if !self.is_placement && !matches!(kind, Kind::Leaf(_)) {
            self.tree.set_unrounded_layout(node_id, layout);
        }
    }

    fn compute_child_layout(
        &mut self,
        node_id: taffy::NodeId,
        inputs: LayoutInput,
    ) -> LayoutOutput {
        if self.is_placement {
            let size = inputs.known_dimensions.map(|size| size.unwrap_or(0.0));
            return LayoutOutput::from_outer_size(size);
        }
        match &self.child(node_id).kind {
            Kind::Item => self.tree.compute_child_layout(node_id, inputs),
            Kind::Leaf(leaf) => {
                let leaf = leaf.clone();
                self.measure_leaf(&leaf, inputs)
            }
            Kind::Subgrid(axes) => {
                let axes = *axes;
                let mut output = self.tree.compute_child_layout(node_id, inputs);
                if inputs.run_mode == RunMode::ComputeSize {
                    // Its items count instead.
                    let style = &self.child(node_id).style;
                    let edges = style.padding.resolve_or_zero(None, resolve_calc_value)
                        + style.border.resolve_or_zero(None, resolve_calc_value);
                    let known = inputs.known_dimensions;
                    if axes.columns {
                        output.size.width = known.width.unwrap_or(edges.left + edges.right);
                    }
                    if axes.rows {
                        output.size.height = known.height.unwrap_or(edges.top + edges.bottom);
                    }
                }
                output
            }
        }
    }
}

impl taffy::LayoutGridContainer for GridTree<'_, '_> {
    type GridContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    fn get_grid_container_style(&self, _: taffy::NodeId) -> Self::GridContainerStyle<'_> {
        &self.style
    }

    fn get_grid_child_style(&self, child_node_id: taffy::NodeId) -> Self::GridItemStyle<'_> {
        &self.child(child_node_id).style
    }

    fn set_detailed_grid_info(&mut self, _: taffy::NodeId, info: DetailedGridInfo<Atom>) {
        self.info = Some(info);
    }
}
