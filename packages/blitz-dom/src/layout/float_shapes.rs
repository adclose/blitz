//! Lines next to floats with `shape-outside`. See <https://drafts.csswg.org/css-shapes-1/>.
//!
//! The layout engine places floats by their margin box, which is right for shapes, too. Only where
//! lines start and end next to them is found here.

use std::cell::Cell;

use kurbo::{BezPath, PathEl, Point, Rect, Shape, Size, Vec2};
use style::properties::generated::longhands::float::computed_value::T as Float;
use style::values::computed::basic_shape::ShapeOutside;
use style::values::generics::basic_shape::{GenericShapeOutside, ShapeBox};
use taffy::{BlockContext, BlockFormattingContext, Clear, ContentSlot};

use super::LayoutPassState;
use crate::NodeId;
use crate::shapes::{basic_shape_to_path, box_radii, resolve_lp, rounded_rect_path};

/// How far a flattened curve may be from the shape, in CSS px
const TOLERANCE: f64 = 0.05;

/// The size of a float in the last layout of it, and what its percentages refer to
#[derive(Clone, Copy)]
pub(crate) struct FloatSize {
    size: taffy::Size<f32>,
    parent_size: taffy::Size<Option<f32>>,
}

/// A float that lines can be next to, relative to the content of the block with the lines
struct FloatArea {
    is_left: bool,
    margin_box: Rect,
    /// The lines around its shape, if there is one. They can be further apart from the lines of
    /// text than that.
    outline: Option<Vec<(Point, Point)>>,
    distance: f64,
}

/// All floats of a formatting context in which some have shapes
pub(super) struct FloatShapes {
    floats: Vec<FloatArea>,
    /// Without floats
    open: ContentSlot,
    /// Whether the height of the current line is searched for in small steps
    is_stepping: Cell<bool>,
}

/// Where lines go from their left end, as seen by somebody who reads them
#[derive(Clone, Copy)]
enum LineAxes {
    Horizontal,
    /// Down, with the first line at the right or the left
    Down {
        from_right: bool,
    },
    /// Up, with the first line at the left
    Up,
}

impl LayoutPassState<'_> {
    fn line_axes(&self) -> LineAxes {
        #[cfg(feature = "writing-mode")]
        {
            use style::logical_geometry::PhysicalSide;
            use stylo_taffy::WritingModeExt;

            if self.layout_wm.swaps_axes() {
                return match self.layout_wm.line_left_is_bottom() {
                    true => LineAxes::Up,
                    false => LineAxes::Down {
                        from_right: self.layout_wm.block_start_physical_side()
                            == PhysicalSide::Right,
                    },
                };
            }
        }
        LineAxes::Horizontal
    }

    /// Remember the size of a float that has a shape. Those of the layout engine aren't there yet
    /// when the lines next to them are broken.
    pub(super) fn note_float_size(
        &mut self,
        node_id: NodeId,
        inputs: &taffy::LayoutInput,
        size: taffy::Size<f32>,
    ) {
        let node = &self.nodes[node_id];
        let has_shape = node.primary_styles().is_some_and(|styles| {
            let styles = styles.get_box();
            styles.float != Float::None
                && !matches!(styles.shape_outside, GenericShapeOutside::None)
        });
        if has_shape {
            let size = FloatSize {
                size,
                parent_size: inputs.parent_size,
            };
            self.doc.float_sizes.insert(node_id, size);
        } else if !self.doc.float_sizes.is_empty() {
            self.doc.float_sizes.remove(&node_id);
        }
    }

    /// `None` if no float has a shape
    pub(super) fn float_shapes(&self, block_ctx: &BlockContext<'_>) -> Option<FloatShapes> {
        if self.doc.float_sizes.is_empty() || !block_ctx.has_floats() {
            return None;
        }
        // From the first one
        let mark = BlockFormattingContext::new()
            .root_block_context()
            .float_mark();
        let floats: Vec<_> = block_ctx.floats_placed_since(mark).collect();
        let id_of = |id: u64| super::dom_node_id(taffy::NodeId::from(id));
        let has_shape = |(id, _): &(u64, _)| self.doc.float_sizes.contains_key(&id_of(*id));
        if !floats.iter().any(has_shape) {
            return None;
        }
        let areas = floats.iter().filter_map(|(id, position)| {
            let node_id = id_of(*id);
            let position = Point::new(position.x.into(), position.y.into());
            self.float_area(node_id, position)
        });
        Some(FloatShapes {
            floats: areas.collect(),
            is_stepping: Cell::new(false),
            open: block_ctx.find_content_slot(f32::MAX, 0.0, Clear::None, None),
        })
    }

    fn float_area(&self, node_id: NodeId, position: Point) -> Option<FloatArea> {
        use taffy::ResolveOrZero;

        let node = self.nodes.get(node_id)?;
        let styles = node.primary_styles()?;
        let style = self.child_layout_style(node);
        let is_left = matches!(taffy::BlockItemStyle::float(&style), taffy::Float::Left);
        let known = self.doc.float_sizes.get(&node_id);
        let size = known.map_or(node.unrounded_layout().size, |known| known.size);
        let basis = known
            .map_or(taffy::Size::NONE, |known| known.parent_size)
            .width;
        let resolve = |edges: taffy::Rect<taffy::LengthPercentageAuto>| {
            edges.resolve_or_zero(basis, super::resolve_calc_value)
        };
        let margin = resolve(taffy::CoreStyle::margin(&style));
        let border =
            taffy::CoreStyle::border(&style).resolve_or_zero(basis, super::resolve_calc_value);
        let padding =
            taffy::CoreStyle::padding(&style).resolve_or_zero(basis, super::resolve_calc_value);

        let border_box = Rect::from_origin_size(
            position + Vec2::new(margin.left.into(), margin.top.into()),
            (f64::from(size.width), f64::from(size.height)),
        );
        // Shapes are written in physical coordinates, but the layout is in those of the lines.
        let axes = self.line_axes();
        let edges = |rect: taffy::Rect<f32>| {
            let [top, right, bottom, left] =
                [rect.top, rect.right, rect.bottom, rect.left].map(f64::from);
            match axes {
                LineAxes::Horizontal => [top, right, bottom, left],
                LineAxes::Down { from_right: true } => [left, top, right, bottom],
                LineAxes::Down { from_right: false } => [left, bottom, right, top],
                LineAxes::Up => [right, bottom, left, top],
            }
        };
        let flow_box = border_box;
        let border_box = match axes {
            LineAxes::Horizontal => flow_box,
            _ => Rect::new(0.0, 0.0, flow_box.height(), flow_box.width()),
        };
        let [margin, border, padding] = [edges(margin), edges(border), edges(padding)];
        let grown = |rect: Rect, [top, right, bottom, left]: [f64; 4], sign: f64| {
            let (x0, y0) = (rect.x0 - left * sign, rect.y0 - top * sign);
            Rect::new(
                x0,
                y0,
                (rect.x1 + right * sign).max(x0),
                (rect.y1 + bottom * sign).max(y0),
            )
        };
        let margin_box = grown(border_box, margin, 1.0);
        let box_of = |shape_box: ShapeBox| match shape_box {
            ShapeBox::MarginBox => margin_box,
            ShapeBox::BorderBox => border_box,
            ShapeBox::PaddingBox => grown(border_box, border, -1.0),
            ShapeBox::ContentBox => grown(grown(border_box, border, -1.0), padding, -1.0),
        };

        let box_styles = styles.get_box();
        let container_width = f64::from(basis.unwrap_or_default());
        let distance = resolve_lp(&box_styles.shape_margin.0, container_width);
        let shape: &ShapeOutside = &box_styles.shape_outside;
        let path = match shape {
            // Images aren't supported.
            GenericShapeOutside::None | GenericShapeOutside::Image(_) => None,
            GenericShapeOutside::Shape(shape, shape_box) => {
                let zoom = f64::from(styles.effective_zoom.value());
                // Shapes without an area leave all of the space to the lines.
                Some(basic_shape_to_path(shape, box_of(*shape_box), zoom).unwrap_or_default())
            }
            GenericShapeOutside::Box(shape_box) => {
                let size = Size::new(border_box.width(), border_box.height());
                let mut radii = box_radii(styles.get_border(), size);
                let change =
                    |radii: &mut [Vec2; 4], change: &dyn Fn(f64, f64) -> f64, edges: [f64; 4]| {
                        let [top, right, bottom, left] = edges;
                        let sides = [(left, top), (right, top), (right, bottom), (left, bottom)];
                        for (radius, (x, y)) in radii.iter_mut().zip(sides) {
                            *radius = Vec2::new(change(radius.x, x), change(radius.y, y));
                        }
                    };
                let shrink = |radius: f64, edge: f64| (radius - edge).max(0.0);
                // https://drafts.csswg.org/css-shapes-1/#shapes-from-box-values
                let grow = |radius: f64, edge: f64| match () {
                    _ if radius <= 0.0 || edge <= 0.0 => shrink(radius, -edge),
                    _ if radius < edge => radius + edge * (1.0 + (radius / edge - 1.0).powi(3)),
                    _ => radius + edge,
                };
                match shape_box {
                    ShapeBox::MarginBox => change(&mut radii, &grow, margin),
                    ShapeBox::BorderBox => {}
                    ShapeBox::PaddingBox => change(&mut radii, &shrink, border),
                    ShapeBox::ContentBox => {
                        change(&mut radii, &shrink, border);
                        change(&mut radii, &shrink, padding);
                    }
                }
                Some(rounded_rect_path(box_of(*shape_box), radii))
            }
        };
        let to_flow = |point: Point| match axes {
            LineAxes::Horizontal => point,
            LineAxes::Down { from_right } => {
                let y = match from_right {
                    true => border_box.x1 - point.x,
                    false => point.x,
                };
                flow_box.origin() + Vec2::new(point.y, y)
            }
            LineAxes::Up => flow_box.origin() + Vec2::new(border_box.y1 - point.y, point.x),
        };
        let margin_box = {
            let (a, b) = (
                margin_box.origin(),
                Point::new(margin_box.x1, margin_box.y1),
            );
            Rect::from_points(to_flow(a), to_flow(b))
        };
        // Shapes without an area don't take up space.
        let has_area = |path: &BezPath| {
            let bounds = path.bounding_box();
            bounds.width() > 0.0 && bounds.height() > 0.0
        };
        let outline = path.map(|path| {
            if distance <= 0.0 && !has_area(&path) {
                return Vec::new();
            }
            let mut lines = Vec::new();
            let (mut start, mut last) = (Point::ZERO, Point::ZERO);
            kurbo::flatten(&path, TOLERANCE, |element| {
                let end = match element {
                    PathEl::MoveTo(point) => {
                        let point = to_flow(point);
                        (start, last) = (point, point);
                        return;
                    }
                    PathEl::LineTo(point) => to_flow(point),
                    _ => start,
                };
                lines.push((last, end));
                last = end;
            });
            lines
        });
        Some(FloatArea {
            is_left,
            margin_box,
            outline,
            distance,
        })
    }
}

impl FloatArea {
    /// Where lines between two heights can start or end next to the float. `None` if it isn't in
    /// their way.
    fn edge(&self, y: f64, bottom: f64) -> Option<f64> {
        let area = self.margin_box;
        let overlaps = |y0: f64, y1: f64| y < y1 && (bottom > y0 || y >= y0);
        if !overlaps(area.y0, area.y1) || area.width() <= 0.0 {
            return None;
        }
        let Some(outline) = &self.outline else {
            return Some(if self.is_left { area.x1 } else { area.x0 });
        };
        // Lines don't touch what is just at their edge.
        let (y, bottom) = match bottom - y {
            height if height > 0.02 => (y + 0.01, bottom - 0.01),
            _ => (y + 0.01, y + 0.01),
        };
        let sign = if self.is_left { 1.0 } else { -1.0 };
        let distance = self.distance;
        let mut edge = f64::NEG_INFINITY;
        for &(a, b) in outline {
            let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
            if b.y < y - distance || a.y > bottom + distance {
                continue;
            }
            let at = |t: f64| a.lerp(b, t);
            let height = b.y - a.y;
            let t_of = |at_y: f64| match height > 0.0 {
                true => ((at_y - a.y) / height).clamp(0.0, 1.0),
                false => 0.0,
            };
            // The part next to the lines is as far away as it gets.
            if b.y >= y && a.y <= bottom {
                let ends = match height > 0.0 {
                    true => [at(t_of(y)), at(t_of(bottom))],
                    false => [a, b],
                };
                for point in ends {
                    edge = edge.max(point.x * sign + distance);
                }
            }
            // Those above and below can still be closer than the distance.
            if distance > 0.0 {
                let mut near = |from: f64, to: f64, edge_y: f64| {
                    const STEPS: u32 = 16;
                    for step in 0..=STEPS {
                        let t = from + (to - from) * f64::from(step) / f64::from(STEPS);
                        let point = match height > 0.0 {
                            true => at(t),
                            false if a.x * sign > b.x * sign => a,
                            false => b,
                        };
                        let dy = (point.y - edge_y).abs();
                        if dy <= distance {
                            let dx = (distance * distance - dy * dy).sqrt();
                            edge = edge.max(point.x * sign + dx);
                        }
                    }
                };
                if a.y < y {
                    near(t_of(y - distance), t_of(y), y);
                }
                if b.y > bottom {
                    near(t_of(bottom), t_of(bottom + distance), bottom);
                }
            }
        }
        // It can't get larger than the margin box.
        let edge = edge * sign;
        edge.is_finite().then(|| edge.clamp(area.x0, area.x1))
    }
}

impl FloatShapes {
    /// The space for lines between two heights
    pub(super) fn find_slot(&self, y: f32, height: f32) -> ContentSlot {
        let (top, bottom) = (f64::from(y), f64::from(y) + f64::from(height));
        let (mut left, mut right) = (self.open.x, self.open.x + self.open.width);
        for float in &self.floats {
            let Some(edge) = float.edge(top, bottom) else {
                continue;
            };
            match float.is_left {
                true => left = left.max(edge as f32),
                false => right = right.min(edge as f32),
            }
        }
        ContentSlot {
            segment_id: self.is_active(y).then_some(0),
            x: left,
            y,
            width: right - left,
            // Lines that are higher can have less space.
            height,
        }
    }

    fn is_active(&self, y: f32) -> bool {
        let mut floats = self.floats.iter();
        floats.any(|float| float.margin_box.y1 > f64::from(y))
    }

    /// Where to break a line of this height again, if it doesn't belong into the slot that it was
    /// broken for. With less space, lines can get lower, and then there can be more space.
    pub(super) fn retry_slot(
        &self,
        slot: &ContentSlot,
        y: f32,
        height: f32,
    ) -> Option<ContentSlot> {
        const TOLERANCE: f32 = 0.01;
        const STEP: f32 = 1.0;
        let is_stepping = self.is_stepping.take();
        let next = if height > slot.height + TOLERANCE {
            let next = self.find_slot(y, height);
            let has_same_space = |next: &ContentSlot| {
                next.x <= slot.x + TOLERANCE && next.width >= slot.width - TOLERANCE
            };
            if has_same_space(&next) {
                return None;
            }
            match is_stepping {
                true => self.find_slot(y, (slot.height + STEP).min(height)),
                false => return Some(next),
            }
        } else if !is_stepping && height < slot.height - TOLERANCE {
            self.find_slot(y, STEP.min(height))
        } else {
            return None;
        };
        self.is_stepping.set(true);
        Some(next)
    }

    /// The next space below `y` for something of this size
    pub(super) fn find_next_slot(&self, y: f32, height: f32, width: f32) -> ContentSlot {
        const EXACT_STEPS: u32 = 1000;
        let bottoms = self.floats.iter().map(|float| float.margin_box.y1);
        let bottom = bottoms.fold(f64::from(y), f64::max) as f32;
        let (mut y, mut step) = (y, 1.0);
        for count in 0.. {
            // Pages can have floats that are millions of pixels high.
            if count >= EXACT_STEPS {
                step *= 2.0;
            }
            let next = (y + step).floor();
            if next <= y || next >= bottom {
                break;
            }
            y = next;
            let slot = self.find_slot(y, height);
            if slot.width >= width {
                return slot;
            }
        }
        self.find_slot(bottom, height)
    }
}
