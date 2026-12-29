//! Boxes that are placed on a path. See <https://drafts.fxtf.org/motion-1/>.

use kurbo::{Affine, BezPath, ParamCurve, ParamCurveArclen, ParamCurveDeriv, PathSeg};
use kurbo::{Point, Rect, Size, Vec2};
use style::values::computed::basic_shape::BasicShape;
use style::values::computed::motion::{OffsetPathFunction, RayFunction};
use style::values::computed::{LengthPercentage, Position};
use style::values::generics::basic_shape::{GenericBasicShape, GenericPathOrShapeFunction};
use style::values::generics::motion::{GenericOffsetPath, GenericOffsetPosition, RaySize};
use style::values::generics::position::GenericPositionOrAuto;
use style::values::specified::motion::CoordBox;

use crate::Node;
use crate::node::NodeKind;
use crate::shapes::{basic_shape_to_path, box_radii, resolve_lp, rounded_rect_path};

/// How exact the lengths of curves are, in CSS px
const ACCURACY: f64 = 0.01;

/// A point on a path, and the direction of the path there
struct Place {
    point: Point,
    direction: f64,
}

impl Node {
    /// Where `offset-path` and `offset-position` move the box to. The result is relative to its
    /// border box, and doesn't include what `transform` does.
    pub(crate) fn motion_transform(&self, viewport: Size) -> Option<Affine> {
        let styles = self.primary_styles()?;
        let box_styles = styles.get_box();
        let has_path = !matches!(box_styles.offset_path, GenericOffsetPath::None);
        let position = &box_styles.offset_position;
        if !has_path && !matches!(position, GenericOffsetPosition::Position(_)) {
            return None;
        }

        // The box that establishes the containing block, and where this one is in it
        let layout = self.final_layout();
        let mut own = Vec2::new(layout.location.x.into(), layout.location.y.into());
        let mut container = self.with(self.containing_block()?);
        while container.is_anonymous() {
            let location = container.final_layout().location;
            own += Vec2::new(location.x.into(), location.y.into());
            container = self.with(container.containing_block()?);
        }
        let own = own.to_point();
        let coord_box = match &box_styles.offset_path {
            GenericOffsetPath::OffsetPath { coord_box, .. }
            | GenericOffsetPath::CoordBox(coord_box) => *coord_box,
            GenericOffsetPath::None => CoordBox::BorderBox,
        };
        // The initial containing block is as large as the viewport.
        let is_initial = self.is_out_of_flow() && {
            use style::computed_values::position::T as Position;

            let is_document = |node: &Node| node.data.kind() == NodeKind::Document;
            is_document(container)
                || container
                    .parent
                    .is_some_and(|id| is_document(self.with(id)))
                    && container.position() == Position::Static
        };
        let reference = match is_initial {
            true => viewport.to_rect(),
            false => container.coord_box(coord_box),
        };
        let start = match position {
            GenericOffsetPosition::Normal => None,
            GenericOffsetPosition::Auto => Some(own),
            GenericOffsetPosition::Position(position) => {
                let x = resolve_lp(&position.horizontal, reference.width());
                let y = resolve_lp(&position.vertical, reference.height());
                Some(reference.origin() + Vec2::new(x, y))
            }
        };

        let size = Size::new(layout.size.width.into(), layout.size.height.into());
        let origin = {
            let area = crate::stylo_to_kurbo::css_transform_reference_box(
                layout,
                box_styles.transform_box,
            );
            let area = Rect::from_origin_size(
                (area.origin.x.px() as f64, area.origin.y.px() as f64),
                (area.size.width.px() as f64, area.size.height.px() as f64),
            );
            let origin = &box_styles.transform_origin;
            let x = resolve_lp(&origin.horizontal, area.width());
            let y = resolve_lp(&origin.vertical, area.height());
            area.origin() + Vec2::new(x, y)
        };
        let anchor = match (&box_styles.offset_anchor, start) {
            (GenericPositionOrAuto::Position(position), _) => Point::new(
                resolve_lp(&position.horizontal, size.width),
                resolve_lp(&position.vertical, size.height),
            ),
            (GenericPositionOrAuto::Auto, Some(_))
                if !has_path && let GenericOffsetPosition::Position(position) = position =>
            {
                Point::new(
                    resolve_lp(&position.horizontal, size.width),
                    resolve_lp(&position.vertical, size.height),
                )
            }
            _ => origin,
        };

        let distance = &box_styles.offset_distance;
        let place = match &box_styles.offset_path {
            GenericOffsetPath::None => Place {
                point: start?,
                direction: 0.0,
            },
            GenericOffsetPath::CoordBox(_) => {
                let radii = container.primary_styles().map(|styles| {
                    let size = container.final_layout().size;
                    let size = Size::new(size.width.into(), size.height.into());
                    box_radii(styles.get_border(), size)
                });
                let path = rounded_rect_path(reference, radii.unwrap_or_default());
                place_on_path(&path, distance)?
            }
            GenericOffsetPath::OffsetPath { path, .. } => match &**path {
                OffsetPathFunction::Ray(ray) => place_on_ray(ray, start, reference, size, distance),
                OffsetPathFunction::Shape(shape) => {
                    let zoom = f64::from(styles.effective_zoom.value());
                    let is_path = matches!(
                        shape,
                        GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Path(_))
                    );
                    // Paths start where the box is.
                    let reference = match is_path {
                        true => reference.with_origin(start.unwrap_or(own)),
                        false => reference,
                    };
                    let shape = with_center(shape, start.map(|start| start - reference.origin()));
                    let path = basic_shape_to_path(&shape, reference, zoom);
                    place_on_path(&path.unwrap_or_default(), distance).unwrap_or(Place {
                        point: reference.origin(),
                        direction: 0.0,
                    })
                }
                OffsetPathFunction::Url(url) => {
                    let id = url.url().and_then(|url| url.fragment().map(str::to_owned));
                    let nodes = self.tree();
                    let target = id.and_then(|id| {
                        let mut nodes = nodes.iter().map(|(_, node)| node);
                        nodes.find(|node| {
                            node.flags.is_in_document()
                                && node.attr(markup5ever::local_name!("id")) == Some(&*id)
                        })
                    });
                    #[cfg(feature = "svg")]
                    let path = target.and_then(|node| node.svg_path());
                    #[cfg(not(feature = "svg"))]
                    let path = target.and(None);
                    let place = place_on_path(&path.unwrap_or_default(), distance);
                    let place = place.unwrap_or(Place {
                        point: Point::ZERO,
                        direction: 0.0,
                    });
                    Place {
                        point: start.unwrap_or(own) + place.point.to_vec2(),
                        ..place
                    }
                }
            },
        };

        let rotate = &box_styles.offset_rotate;
        let direction = if rotate.auto { place.direction } else { 0.0 };
        let angle = direction + rotate.angle.radians64();
        let target = place.point - own;
        Some(
            Affine::translate(target)
                * Affine::rotate(angle)
                * Affine::translate(-anchor.to_vec2()),
        )
    }

    /// One of the boxes of an element with a layout, relative to its border box
    fn coord_box(&self, coord_box: CoordBox) -> Rect {
        let layout = self.final_layout();
        let rect = |edges: [taffy::Rect<f32>; 2]| {
            let [a, b] = edges;
            Rect::new(
                (a.left + b.left).into(),
                (a.top + b.top).into(),
                (layout.size.width - a.right - b.right).into(),
                (layout.size.height - a.bottom - b.bottom).into(),
            )
        };
        match coord_box {
            CoordBox::ContentBox | CoordBox::FillBox => rect([layout.border, layout.padding]),
            CoordBox::PaddingBox => rect([layout.border, taffy::Rect::ZERO]),
            _ => rect([taffy::Rect::ZERO; 2]),
        }
    }
}

/// Circles and ellipses without a center are around the start position, if there is one.
fn with_center(shape: &BasicShape, center: Option<Vec2>) -> BasicShape {
    let mut shape = shape.clone();
    let position = match &mut shape {
        GenericBasicShape::Circle(circle) => &mut circle.position,
        GenericBasicShape::Ellipse(ellipse) => &mut ellipse.position,
        _ => return shape,
    };
    if let (GenericPositionOrAuto::Auto, Some(center)) = (&*position, center) {
        let length = |value: f64| {
            LengthPercentage::new_length(style::values::computed::Length::new(value as f32))
        };
        *position =
            GenericPositionOrAuto::Position(Position::new(length(center.x), length(center.y)));
    }
    shape
}

fn place_on_path(path: &BezPath, distance: &LengthPercentage) -> Option<Place> {
    let segments: Vec<PathSeg> = path.segments().collect();
    let lengths: Vec<f64> = segments
        .iter()
        .map(|segment| segment.arclen(ACCURACY))
        .collect();
    let length: f64 = lengths.iter().sum();
    let mut distance = resolve_lp(distance, length);
    let Some(first) = segments.first() else {
        return match path.elements().first() {
            Some(kurbo::PathEl::MoveTo(point)) => Some(Place {
                point: *point,
                direction: 0.0,
            }),
            _ => None,
        };
    };
    let is_closed = matches!(path.elements().last(), Some(kurbo::PathEl::ClosePath));
    if is_closed && length > 0.0 {
        // The end is the start, but its direction is that of the end.
        if distance < 0.0 || distance > length {
            distance = distance.rem_euclid(length);
        }
    } else {
        distance = distance.clamp(0.0, length);
    }

    let mut rest = distance;
    let mut last = None;
    for (segment, length) in segments.iter().zip(&lengths) {
        if *length <= 0.0 {
            continue;
        }
        if rest <= *length {
            let t = segment.inv_arclen(rest, ACCURACY);
            return Some(place_on_segment(segment, t));
        }
        rest -= length;
        last = Some(segment);
    }
    // Rounding errors can leave something, and there may be no length at all.
    Some(match last {
        Some(segment) => place_on_segment(segment, 1.0),
        None => Place {
            point: first.start(),
            direction: 0.0,
        },
    })
}

fn place_on_segment(segment: &PathSeg, t: f64) -> Place {
    let tangent = match segment {
        PathSeg::Line(line) => line.p1 - line.p0,
        PathSeg::Quad(quad) => quad.deriv().eval(t).to_vec2(),
        PathSeg::Cubic(cubic) => cubic.deriv().eval(t).to_vec2(),
    };
    // The derivative is zero at ends with a control point.
    let tangent = match tangent.hypot2() > 1e-12 {
        true => tangent,
        false => segment.eval((t + 1e-3).min(1.0)) - segment.eval((t - 1e-3).max(0.0)),
    };
    Place {
        point: segment.eval(t),
        direction: tangent.atan2(),
    }
}

fn place_on_ray(
    ray: &RayFunction,
    start: Option<Point>,
    reference: Rect,
    size: Size,
    distance: &LengthPercentage,
) -> Place {
    let start = match &ray.position {
        GenericPositionOrAuto::Position(position) => {
            let x = resolve_lp(&position.horizontal, reference.width());
            let y = resolve_lp(&position.vertical, reference.height());
            reference.origin() + Vec2::new(x, y)
        }
        GenericPositionOrAuto::Auto => start.unwrap_or(reference.center()),
    };
    // 0deg is up.
    let angle = ray.angle.radians64() - std::f64::consts::FRAC_PI_2;
    let direction = Vec2::from_angle(angle);
    let dx = [start.x - reference.x0, reference.x1 - start.x];
    let dy = [start.y - reference.y0, reference.y1 - start.y];
    let nearest = |[a, b]: [f64; 2]| a.abs().min(b.abs());
    let farthest = |[a, b]: [f64; 2]| a.abs().max(b.abs());
    let mut length = match ray.size {
        RaySize::ClosestSide => nearest(dx).min(nearest(dy)),
        RaySize::FarthestSide => farthest(dx).max(farthest(dy)),
        RaySize::ClosestCorner => nearest(dx).hypot(nearest(dy)),
        RaySize::FarthestCorner => farthest(dx).hypot(farthest(dy)),
        // To where it leaves the box
        RaySize::Sides if reference.inflate(1e-6, 1e-6).contains(start) => {
            let to_side = |[before, after]: [f64; 2], direction: f64| match direction {
                d if d > 1e-9 => after.max(0.0) / d,
                d if d < -1e-9 => before.max(0.0) / -d,
                _ => f64::INFINITY,
            };
            to_side(dx, direction.x).min(to_side(dy, direction.y))
        }
        RaySize::Sides => 0.0,
    };
    if ray.contain {
        length = (length - size.width.max(size.height) / 2.0).max(0.0);
    }
    Place {
        point: start + direction * resolve_lp(distance, length),
        direction: angle,
    }
}
