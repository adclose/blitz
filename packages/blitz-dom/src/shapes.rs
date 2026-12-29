//! The outlines of CSS shapes, for `clip-path`, `shape-outside` and `offset-path`

use kurbo::{Affine, Arc, BezPath, Point, Rect, Size, SvgArc, Vec2};
use style::values::computed::basic_shape::BasicShape;
use style::values::computed::{
    Angle, BorderCornerRadius, BorderRadius, CSSPixelLength, LengthPercentage,
};
use style::values::generics::basic_shape::{
    ArcSize, ArcSweep, AxisEndPoint, CommandEndPoint, ControlPoint, ControlReference,
    GenericBasicShape, GenericPathOrShapeFunction, GenericShapeCommand, GenericShapeRadius,
};
use style::values::generics::position::{GenericPosition, GenericPositionOrAuto};

/// How far curves may be from the outline, in CSS px
const ACCURACY: f64 = 0.01;

/// The outline of a shape. `reference` is the box that it is relative to. Lengths in `path()` don't
/// include the `zoom` of the element. `None` for shapes without an outline.
pub fn basic_shape_to_path(shape: &BasicShape, reference: Rect, zoom: f64) -> Option<BezPath> {
    let (w, h) = (reference.width(), reference.height());
    let (ox, oy) = (reference.x0, reference.y0);
    match shape {
        GenericBasicShape::Circle(circle) => {
            let center = resolve_position(&circle.position, w, h, ox, oy);
            let radius = circle_radius(&circle.radius, center, reference);
            Some(ellipse_path(center.into(), Vec2::new(radius, radius)))
        }
        GenericBasicShape::Ellipse(ellipse) => {
            let center = resolve_position(&ellipse.position, w, h, ox, oy);
            let radii = ellipse_radii(
                [&ellipse.semiaxis_x, &ellipse.semiaxis_y],
                center,
                reference,
            );
            Some(ellipse_path(center.into(), radii))
        }
        GenericBasicShape::Polygon(polygon) => {
            let mut path = BezPath::new();
            for (i, coord) in polygon.coordinates.iter().enumerate() {
                let point = Point::new(ox + resolve_lp(&coord.0, w), oy + resolve_lp(&coord.1, h));
                match i {
                    0 => path.move_to(point),
                    _ => path.line_to(point),
                }
            }
            if path.elements().is_empty() {
                return None;
            }
            path.close_path();
            Some(path)
        }
        GenericBasicShape::Rect(inset_rect) => {
            // inset() function: inset(top right bottom left round border-radius)
            let top = resolve_lp(&inset_rect.rect.0, h);
            let right = resolve_lp(&inset_rect.rect.1, w);
            let bottom = resolve_lp(&inset_rect.rect.2, h);
            let left = resolve_lp(&inset_rect.rect.3, w);
            // Insets that meet or cross leave an empty region, which hides the
            // element. The clamp keeps the rect empty instead of inverted.
            let (x0, y0) = (ox + left, oy + top);
            let (x1, y1) = ((ox + w - right).max(x0), (oy + h - bottom).max(y0));
            let radii = border_radii(&inset_rect.round, reference.size());
            Some(rounded_rect_path(Rect::new(x0, y0, x1, y1), radii))
        }
        GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Path(path)) => {
            let number = |v: &f32| f64::from(*v);
            let mut path = svg_path_to_bezpath(path.commands(), number, number, number)?;
            // path() uses raw CSS pixel numbers. Unlike computed lengths
            // in shape(), these numbers have not been adjusted for CSS zoom.
            path.apply_affine(Affine::translate((ox, oy)) * Affine::scale(zoom));
            Some(path)
        }
        GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Shape(shape)) => {
            let mut path = svg_path_to_bezpath(
                &shape.commands,
                |v: &LengthPercentage| resolve_lp(v, w),
                |v: &LengthPercentage| resolve_lp(v, h),
                |v: &Angle| f64::from(v.degrees()),
            )?;
            path.apply_affine(Affine::translate((ox, oy)));
            Some(path)
        }
    }
}

/// An ellipse from its right end, clockwise
fn ellipse_path(center: Point, radii: Vec2) -> BezPath {
    let mut path = BezPath::new();
    path.move_to(center + Vec2::new(radii.x, 0.0));
    if radii.x > 0.0 && radii.y > 0.0 {
        path.extend(Arc::new(center, radii, 0.0, std::f64::consts::TAU, 0.0).append_iter(ACCURACY));
    }
    path.close_path();
    path
}

/// A rectangle from the end of its top left corner, clockwise. The radii are those of the top left
/// corner and of those that follow it. They get smaller if they overlap.
pub fn rounded_rect_path(rect: Rect, radii: [Vec2; 4]) -> BezPath {
    use std::f64::consts::{FRAC_PI_2, PI};
    let [tl, tr, br, bl] = radii;
    let scale = [
        (rect.width(), tl.x + tr.x),
        (rect.width(), bl.x + br.x),
        (rect.height(), tl.y + bl.y),
        (rect.height(), tr.y + br.y),
    ];
    let scale = scale.into_iter().filter(|(_, radii)| *radii > 0.0);
    let scale = scale.fold(1.0f64, |scale, (side, radii)| scale.min(side / radii));
    let [tl, tr, br, bl] = radii.map(|radii| radii * scale);

    let mut path = BezPath::new();
    path.move_to((rect.x0 + tl.x, rect.y0));
    let mut corner = |radii: Vec2, start: Point, center: Point, angle: f64| {
        path.line_to(start);
        if radii.x > 0.0 && radii.y > 0.0 {
            path.extend(Arc::new(center, radii, angle, FRAC_PI_2, 0.0).append_iter(ACCURACY));
        }
    };
    let Rect { x0, y0, x1, y1 } = rect;
    corner(
        tr,
        Point::new(x1 - tr.x, y0),
        Point::new(x1 - tr.x, y0 + tr.y),
        -FRAC_PI_2,
    );
    corner(
        br,
        Point::new(x1, y1 - br.y),
        Point::new(x1 - br.x, y1 - br.y),
        0.0,
    );
    corner(
        bl,
        Point::new(x0 + bl.x, y1),
        Point::new(x0 + bl.x, y1 - bl.y),
        FRAC_PI_2,
    );
    corner(
        tl,
        Point::new(x0, y0 + tl.y),
        Point::new(x0 + tl.x, y0 + tl.y),
        PI,
    );
    path.close_path();
    path
}

/// Resolve a LengthPercentage value against a basis length
pub fn resolve_lp(lp: &LengthPercentage, basis: f64) -> f64 {
    let basis_css = CSSPixelLength::new(basis as f32);
    lp.resolve(basis_css).px() as f64
}

/// Resolve a position (or auto => center) to absolute coordinates
fn resolve_position(
    position: &GenericPositionOrAuto<style::values::computed::Position>,
    w: f64,
    h: f64,
    ox: f64,
    oy: f64,
) -> (f64, f64) {
    match position {
        GenericPositionOrAuto::Auto => (ox + w / 2.0, oy + h / 2.0),
        GenericPositionOrAuto::Position(pos) => {
            let x = ox + resolve_lp(&pos.horizontal, w);
            let y = oy + resolve_lp(&pos.vertical, h);
            (x, y)
        }
    }
}

/// From the top left corner, clockwise
pub fn border_radii(radius: &BorderRadius, basis: Size) -> [Vec2; 4] {
    let resolve = |corner: &BorderCornerRadius| Vec2 {
        x: resolve_lp(&corner.0.width.0, basis.width),
        y: resolve_lp(&corner.0.height.0, basis.height),
    };
    [
        resolve(&radius.top_left),
        resolve(&radius.top_right),
        resolve(&radius.bottom_right),
        resolve(&radius.bottom_left),
    ]
}

/// The radii of a box, relative to its border box
pub fn box_radii(border: &style::properties::style_structs::Border, basis: Size) -> [Vec2; 4] {
    let radius = BorderRadius {
        top_left: border.border_top_left_radius.clone(),
        top_right: border.border_top_right_radius.clone(),
        bottom_right: border.border_bottom_right_radius.clone(),
        bottom_left: border.border_bottom_left_radius.clone(),
    };
    border_radii(&radius, basis)
}

fn circle_radius(
    radius: &GenericShapeRadius<LengthPercentage>,
    (cx, cy): (f64, f64),
    reference: Rect,
) -> f64 {
    let dx = [(cx - reference.x0).abs(), (reference.x1 - cx).abs()];
    let dy = [(cy - reference.y0).abs(), (reference.y1 - cy).abs()];
    let ([near_x, far_x], [near_y, far_y]) = (sorted(dx), sorted(dy));
    match radius {
        GenericShapeRadius::Length(lp) => {
            let diagonal = reference.width().hypot(reference.height());
            resolve_lp(&lp.0, diagonal / std::f64::consts::SQRT_2)
        }
        GenericShapeRadius::ClosestSide => near_x.min(near_y),
        GenericShapeRadius::FarthestSide => far_x.max(far_y),
        GenericShapeRadius::ClosestCorner => near_x.hypot(near_y),
        GenericShapeRadius::FarthestCorner => far_x.hypot(far_y),
    }
}

fn ellipse_radii(
    [rx, ry]: [&GenericShapeRadius<LengthPercentage>; 2],
    (cx, cy): (f64, f64),
    reference: Rect,
) -> Vec2 {
    let dx = [(cx - reference.x0).abs(), (reference.x1 - cx).abs()];
    let dy = [(cy - reference.y0).abs(), (reference.y1 - cy).abs()];
    let resolve = |radius: &GenericShapeRadius<LengthPercentage>, [near, far]: [f64; 2], basis| {
        match radius {
            GenericShapeRadius::Length(lp) => resolve_lp(&lp.0, basis),
            GenericShapeRadius::ClosestSide => near,
            GenericShapeRadius::FarthestSide => far,
            // The ratio is that of the sides.
            GenericShapeRadius::ClosestCorner => near * std::f64::consts::SQRT_2,
            GenericShapeRadius::FarthestCorner => far * std::f64::consts::SQRT_2,
        }
    };
    Vec2::new(
        resolve(rx, sorted(dx), reference.width()),
        resolve(ry, sorted(dy), reference.height()),
    )
}

fn sorted([a, b]: [f64; 2]) -> [f64; 2] {
    [a.min(b), a.max(b)]
}

type GenericPathCommand<Angle, N> = GenericShapeCommand<Angle, N, GenericPosition<N, N>, N>;

/// Convert an SVG path() to a kurbo BezPath.
/// The returned path is in the path's own coordinate system (origin at 0,0).
/// The caller is responsible for translating it to the reference box origin.
fn svg_path_to_bezpath<Angle: Copy, N>(
    commands: &[GenericPathCommand<Angle, N>],
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
    resolve_angle: impl Fn(&Angle) -> f64,
) -> Option<BezPath> {
    if commands.is_empty() {
        return None;
    }

    let mut bez = BezPath::new();
    let mut cur = Point::ZERO;
    let mut subpath_start = cur;
    // Tracks the last control point for smooth continuation.
    let mut last_control: Option<Point> = None;

    for cmd in commands {
        match &cmd {
            GenericShapeCommand::Close => {
                bez.close_path();
                cur = subpath_start;
                last_control = None;
            }
            GenericShapeCommand::Move { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                bez.move_to(p);
                cur = p;
                subpath_start = p;
                last_control = None;
            }
            GenericShapeCommand::Line { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                bez.line_to(p);
                cur = p;
                last_control = None;
            }
            GenericShapeCommand::HLine { x } => {
                cur.x = resolve_axis_endpoint(x, cur.x, &resolve_x);
                bez.line_to(cur);
                last_control = None;
            }
            GenericShapeCommand::VLine { y } => {
                cur.y = resolve_axis_endpoint(y, cur.y, &resolve_y);
                bez.line_to(cur);
                last_control = None;
            }
            GenericShapeCommand::CubicCurve {
                point,
                control1,
                control2,
            } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = resolve_control_point(control1, cur, p, &resolve_x, &resolve_y);
                let c2 = resolve_control_point(control2, cur, p, &resolve_x, &resolve_y);
                bez.curve_to(c1, c2, p);
                last_control = Some(c2);
                cur = p;
            }
            GenericShapeCommand::QuadCurve { point, control1 } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = resolve_control_point(control1, cur, p, &resolve_x, &resolve_y);
                bez.quad_to(c1, p);
                last_control = Some(c1);
                cur = p;
            }
            GenericShapeCommand::SmoothCubic { point, control2 } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c2 = resolve_control_point(control2, cur, p, &resolve_x, &resolve_y);
                let c1 = reflect_point(last_control, cur);
                bez.curve_to(c1, c2, p);
                last_control = Some(c2);
                cur = p;
            }
            GenericShapeCommand::SmoothQuad { point } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let c1 = reflect_point(last_control, cur);
                bez.quad_to(c1, p);
                last_control = Some(c1);
                cur = p;
            }
            GenericShapeCommand::Arc {
                point,
                radii,
                arc_sweep,
                arc_size,
                rotate,
            } => {
                let p = resolve_endpoint(point, cur, &resolve_x, &resolve_y);
                let svg_arc = SvgArc {
                    from: cur,
                    to: p,
                    radii: Vec2 {
                        x: resolve_x(&radii.rx),
                        y: resolve_y(radii.ry.as_ref().unwrap_or(&radii.rx)),
                    },
                    x_rotation: resolve_angle(rotate),
                    large_arc: match arc_size {
                        ArcSize::Large => true,
                        ArcSize::Small => false,
                    },
                    // The angles of kurbo go clockwise, as y goes down.
                    sweep: match arc_sweep {
                        ArcSweep::Ccw => false,
                        ArcSweep::Cw => true,
                    },
                };
                // Those without radii are lines.
                match Arc::from_svg_arc(&svg_arc) {
                    Some(arc) => bez.extend(arc.append_iter(ACCURACY)),
                    None => bez.line_to(p),
                }
                last_control = None;
                cur = p;
            }
        }
    }

    Some(bez)
}

/// Resolve a CommandEndPoint to an absolute Point.
/// `ToPosition` is absolute; `ByCoordinate` is relative to `cur`.
fn resolve_endpoint<N>(
    endpoint: &CommandEndPoint<GenericPosition<N, N>, N>,
    cur: Point,
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
) -> Point {
    match endpoint {
        CommandEndPoint::ToPosition(pos) => {
            Point::new(resolve_x(&pos.horizontal), resolve_y(&pos.vertical))
        }
        CommandEndPoint::ByCoordinate(coord) => {
            Point::new(cur.x + resolve_x(&coord.x), cur.y + resolve_y(&coord.y))
        }
    }
}

/// Resolve a ControlPoint to an absolute Point.
/// - `Absolute`: uses the position directly.
/// - `Relative`: the coordinate pair is offset from a base point determined by `ControlReference`:
///   - `Start` (default): relative to the command's starting point (`cur`).
///   - `End`: relative to the command's end point (`end`).
///   - `Origin`: relative to the reference box origin (0,0 in path coordinates).
fn resolve_control_point<N>(
    control_point: &ControlPoint<GenericPosition<N, N>, N>,
    cur: Point,
    end: Point,
    resolve_x: impl Fn(&N) -> f64,
    resolve_y: impl Fn(&N) -> f64,
) -> Point {
    match control_point {
        ControlPoint::Absolute(pos) => {
            Point::new(resolve_x(&pos.horizontal), resolve_y(&pos.vertical))
        }
        ControlPoint::Relative(rel) => {
            let base = match rel.reference {
                ControlReference::Start => cur,
                ControlReference::End => end,
                ControlReference::Origin => Point::ZERO,
            };
            Point::new(
                base.x + resolve_x(&rel.coord.x),
                base.y + resolve_y(&rel.coord.y),
            )
        }
    }
}

/// Reflect a previous control point around the current point.
/// If there is no previous control point (previous command wasn't the matching curve type),
/// returns the current point itself.
fn reflect_point(last_control: Option<Point>, cur: Point) -> Point {
    match last_control {
        Some(ctrl) => Point::new(2.0 * cur.x - ctrl.x, 2.0 * cur.y - ctrl.y),
        None => cur,
    }
}

/// Resolve an AxisEndPoint to an absolute value.
/// `ToPosition` is absolute; `ByCoordinate` is relative to `cur_val`.
fn resolve_axis_endpoint<N>(
    endpoint: &AxisEndPoint<N, N>,
    cur_val: f64,
    resolve: impl Fn(&N) -> f64,
) -> f64 {
    match endpoint {
        AxisEndPoint::ToPosition(pos) => resolve(pos),
        AxisEndPoint::ByCoordinate(val) => cur_val + resolve(val),
    }
}
