use std::f64::consts::TAU;

use kurbo::{Affine, Arc, BezPath, ParamCurveNearest as _, PathEl, Point, Rect, Shape as _, Vec2};

/// How far curves may be away from arcs, in pixels of the canvas
const TOLERANCE: f64 = 0.05;

/// A path that is being built, as [`CanvasPath`](https://html.spec.whatwg.org/#canvaspath)
/// describes it. Points are transformed when they are added.
#[derive(Clone, Debug, Default)]
pub struct PathBuilder {
    path: BezPath,
    /// Where the current subpath starts and ends, before they are transformed
    ends: Option<(Point, Point)>,
    /// Whether the current subpath has been closed, so that something else starts a new one
    is_closed: bool,
}

impl PathBuilder {
    pub fn path(&self) -> &BezPath {
        &self.path
    }

    pub fn from_path(path: BezPath) -> Self {
        let mut builder = Self::default();
        builder.append(&path, Affine::IDENTITY);
        builder
    }

    /// Add the subpaths of `path`.
    pub fn append(&mut self, path: &BezPath, transform: Affine) {
        for element in path.elements() {
            match *element {
                PathEl::MoveTo(point) => {
                    self.ends = Some((point, point));
                    self.is_closed = false;
                }
                PathEl::LineTo(point) | PathEl::QuadTo(_, point) | PathEl::CurveTo(_, _, point) => {
                    if let Some((_, end)) = &mut self.ends {
                        *end = point;
                    }
                }
                PathEl::ClosePath => self.is_closed = true,
            }
            self.path.push(transform * *element);
        }
    }

    fn start(&mut self, point: Point, transform: Affine) {
        self.path.move_to(transform * point);
        self.ends = Some((point, point));
        self.is_closed = false;
    }

    /// Make sure that there is a subpath, and return where it ends.
    fn need(&mut self, otherwise: Point, transform: Affine) -> Point {
        match self.ends {
            None => {
                self.start(otherwise, transform);
                otherwise
            }
            Some((start, _)) if self.is_closed => {
                self.start(start, transform);
                start
            }
            Some((_, end)) => end,
        }
    }

    fn set_end(&mut self, point: Point) {
        if let Some((_, end)) = &mut self.ends {
            *end = point;
        }
    }

    pub fn close(&mut self) {
        if !self.is_closed && self.ends.is_some_and(|_| self.has_segments()) {
            self.path.close_path();
            self.is_closed = true;
        }
    }

    fn has_segments(&self) -> bool {
        !matches!(self.path.elements().last(), None | Some(PathEl::MoveTo(_)))
    }

    pub fn move_to(&mut self, point: Point, transform: Affine) {
        self.start(point, transform);
    }

    pub fn line_to(&mut self, point: Point, transform: Affine) {
        if self.ends.is_none() {
            return self.start(point, transform);
        }
        self.need(point, transform);
        self.path.line_to(transform * point);
        self.set_end(point);
    }

    pub fn quad_to(&mut self, control: Point, point: Point, transform: Affine) {
        self.need(control, transform);
        self.path.quad_to(transform * control, transform * point);
        self.set_end(point);
    }

    pub fn curve_to(&mut self, first: Point, second: Point, point: Point, transform: Affine) {
        self.need(first, transform);
        self.path
            .curve_to(transform * first, transform * second, transform * point);
        self.set_end(point);
    }

    /// An arc that touches the lines from the current point to `corner` and on to `point`
    pub fn arc_to(&mut self, corner: Point, point: Point, radius: f64, transform: Affine) {
        let from = self.need(corner, transform);
        let (a, b) = (from - corner, point - corner);
        let cross = a.cross(b);
        if from == corner || corner == point || radius == 0.0 || cross.abs() < 1e-12 {
            return self.line_to(corner, transform);
        }
        let (a, b) = (a.normalize(), b.normalize());
        // The distance from the corner to where the arc touches the lines
        let half_angle = a.dot(b).clamp(-1.0, 1.0).acos() / 2.0;
        let distance = radius / half_angle.tan();
        let (start, end) = (corner + a * distance, corner + b * distance);
        let center = corner + (a + b).normalize() * (radius / half_angle.sin());
        self.line_to(start, transform);
        let angle = |point: Point| (point - center).atan2();
        let mut sweep = (angle(end) - angle(start)) % TAU;
        // This is always the short way around.
        if sweep > TAU / 2.0 {
            sweep -= TAU;
        } else if sweep < -TAU / 2.0 {
            sweep += TAU;
        }
        self.add_arc(
            center,
            Vec2::new(radius, radius),
            0.0,
            angle(start),
            sweep,
            transform,
        );
        self.set_end(end);
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "these are the arguments of `ellipse()`"
    )]
    pub fn ellipse(
        &mut self,
        center: Point,
        radii: Vec2,
        rotation: f64,
        start_angle: f64,
        end_angle: f64,
        is_counterclockwise: bool,
        transform: Affine,
    ) {
        let difference = match is_counterclockwise {
            false => end_angle - start_angle,
            true => start_angle - end_angle,
        };
        let sweep = if difference >= TAU {
            TAU
        } else {
            difference.rem_euclid(TAU)
        };
        let sweep = if is_counterclockwise { -sweep } else { sweep };
        let at = |angle: f64| {
            let offset = Point::new(radii.x * angle.cos(), radii.y * angle.sin());
            center + (Affine::rotate(rotation) * offset).to_vec2()
        };
        self.line_to(at(start_angle), transform);
        self.add_arc(center, radii, rotation, start_angle, sweep, transform);
        self.set_end(at(start_angle + sweep));
    }

    fn add_arc(
        &mut self,
        center: Point,
        radii: Vec2,
        rotation: f64,
        start_angle: f64,
        sweep_angle: f64,
        transform: Affine,
    ) {
        if sweep_angle == 0.0 {
            return;
        }
        let arc = Arc {
            center,
            radii,
            start_angle,
            sweep_angle,
            x_rotation: rotation,
        };
        let scale = transform.determinant().abs().sqrt().clamp(1e-3, 1e3);
        for element in arc.append_iter(TOLERANCE / scale) {
            self.path.push(transform * element);
        }
    }

    pub fn rect(&mut self, rect: Rect, transform: Affine) {
        let Rect { x0, y0, x1, y1 } = rect;
        self.start(Point::new(x0, y0), transform);
        for (x, y) in [(x1, y0), (x1, y1), (x0, y1)] {
            self.path.line_to(transform * Point::new(x, y));
        }
        self.path.close_path();
        self.start(Point::new(x0, y0), transform);
    }

    /// `radii` are those of the corners in the usual order. The size of `rect` can be negative.
    pub fn round_rect(&mut self, rect: Rect, mut radii: [Vec2; 4], transform: Affine) {
        let origin = rect.origin();
        let (width, height) = (rect.x1 - rect.x0, rect.y1 - rect.y0);
        let size = Vec2::new(width.abs(), height.abs());
        // The first corner is the one at the origin.
        let flip = Vec2::new(width.signum(), height.signum());
        let mut scale: f64 = 1.0;
        for (length, sum) in [
            (size.x, radii[0].x + radii[1].x),
            (size.y, radii[1].y + radii[2].y),
            (size.x, radii[2].x + radii[3].x),
            (size.y, radii[3].y + radii[0].y),
        ] {
            if sum > length {
                scale = scale.min(length / sum);
            }
        }
        for radius in &mut radii {
            *radius *= scale;
        }
        let at = |x: f64, y: f64| Point::new(origin.x + x * flip.x, origin.y + y * flip.y);
        // How far the control points of a quarter of a circle are from its ends
        const KAPPA: f64 = 0.552_284_749_830_793_4;
        let away = 1.0 - KAPPA;
        let [a, b, c, d] = radii;
        self.start(at(a.x, 0.0), transform);
        self.line_to(at(size.x - b.x, 0.0), transform);
        self.curve_to(
            at(size.x - b.x * away, 0.0),
            at(size.x, b.y * away),
            at(size.x, b.y),
            transform,
        );
        self.line_to(at(size.x, size.y - c.y), transform);
        self.curve_to(
            at(size.x, size.y - c.y * away),
            at(size.x - c.x * away, size.y),
            at(size.x - c.x, size.y),
            transform,
        );
        self.line_to(at(d.x, size.y), transform);
        self.curve_to(
            at(d.x * away, size.y),
            at(0.0, size.y - d.y * away),
            at(0.0, size.y - d.y),
            transform,
        );
        self.line_to(at(0.0, a.y), transform);
        self.curve_to(
            at(0.0, a.y * away),
            at(a.x * away, 0.0),
            at(a.x, 0.0),
            transform,
        );
        self.close();
        self.start(origin, transform);
    }
}

/// Whether filling `path` paints `point`. Points on the edge count as painted.
pub fn contains(path: &BezPath, point: Point, is_even_odd: bool) -> bool {
    if !point.is_finite() {
        return false;
    }
    let mut winding = 0;
    for subpath in path.elements().subpaths() {
        let mut subpath = BezPath::from_vec(subpath.to_vec());
        subpath.close_path();
        let is_on_edge = subpath
            .segments()
            .any(|segment| segment.nearest(point, 1e-6).distance_sq < 1e-9);
        if is_on_edge {
            return true;
        }
        winding += subpath.winding(point);
    }
    match is_even_odd {
        true => winding % 2 != 0,
        false => winding != 0,
    }
}

trait Subpaths {
    /// The parts that start with a point to move to
    fn subpaths(&self) -> impl Iterator<Item = &[PathEl]>;
}

impl Subpaths for [PathEl] {
    fn subpaths(&self) -> impl Iterator<Item = &[PathEl]> {
        self.chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_)))
    }
}
