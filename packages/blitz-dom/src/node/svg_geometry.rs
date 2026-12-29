//! Where the elements within an inline `<svg>` are, and which of them is at a point.
//!
//! These elements have no boxes, as usvg turns the whole `<svg>` into a picture. Their geometry
//! comes from their attributes, except for text, which usvg lays out.

use euclid::{Point2D, Rect as EuclidRect, Size2D};
use kurbo::{
    Affine, BezPath, Circle, Ellipse, Line, ParamCurveArclen, ParamCurveNearest, Point, Rect,
    RoundedRect, RoundedRectRadii, Shape, Size, Vec2,
};
use markup5ever::{local_name, ns};
use style::values::computed::CSSPixelLength;
use style::values::generics::svg::SVGPaintKind;
use stylo_taffy::CopyStyleGetters;
use svgtypes::{Length, LengthUnit};

use super::Node;

/// Curves are flattened to within this distance for measuring.
const ACCURACY: f64 = 0.01;
/// References can form cycles.
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
    /// Lengths that are in no direction, like radii
    Other,
}

impl Node {
    fn svg_attr(&self, name: &str) -> Option<&str> {
        self.element_data()?
            .attrs()
            .iter()
            .find(|attr| attr.name.ns == ns!() && *attr.name.local == *name)
            .map(|attr| attr.value.as_str())
    }

    fn svg_tag(&self) -> Option<&str> {
        let element = self.element_data()?;
        (element.name.ns == ns!(svg)).then(|| element.name.local.as_ref())
    }

    fn svg_parent(&self) -> Option<&Node> {
        self.tree()
            .get(self.parent?)
            .filter(|parent| parent.svg_tag().is_some())
    }

    /// Whether this is an `<svg>` element that isn't in another one, so that it has a box
    pub fn is_outermost_svg(&self) -> bool {
        self.svg_tag() == Some("svg")
            && self
                .svg_parent()
                .is_none_or(|parent| parent.svg_tag() == Some("foreignObject"))
    }

    /// The outermost `<svg>` element that an SVG element is in
    pub fn outermost_svg(&self) -> Option<&Node> {
        let mut node = self;
        while !node.is_outermost_svg() {
            node = node.svg_parent()?;
        }
        Some(node)
    }

    /// The nearest `<svg>` element around this one
    fn svg_viewport(&self) -> Option<&Node> {
        let mut node = self.svg_parent()?;
        while node.svg_tag() != Some("svg") {
            node = node.svg_parent()?;
        }
        Some(node)
    }

    fn svg_view_box(&self) -> Option<Rect> {
        let mut numbers = svgtypes::NumberListParser::from(self.svg_attr("viewBox")?);
        let mut next = || numbers.next()?.ok();
        let (x, y, width, height) = (next()?, next()?, next()?, next()?);
        (width > 0.0 && height > 0.0)
            .then(|| Rect::from_origin_size((x, y), Size::new(width, height)))
    }

    /// The size that percentages of the elements in an `<svg>` refer to
    fn svg_viewport_size(&self) -> Size {
        if let Some(view_box) = self.svg_view_box() {
            return view_box.size();
        }
        if self.is_outermost_svg() {
            let size = self.final_layout().content_box_size();
            return Size::new(size.width.into(), size.height.into());
        }
        Size::new(
            self.svg_length_or("width", Axis::X, "100%"),
            self.svg_length_or("height", Axis::Y, "100%"),
        )
    }

    fn svg_length_or(&self, name: &str, axis: Axis, default: &str) -> f64 {
        self.svg_length(name, axis)
            .or_else(|| self.resolve_svg_length(default.parse().ok()?, axis))
            .unwrap_or_default()
    }

    fn svg_length(&self, name: &str, axis: Axis) -> Option<f64> {
        self.resolve_svg_length(self.svg_attr(name)?.trim().parse().ok()?, axis)
    }

    fn resolve_svg_length(&self, length: Length, axis: Axis) -> Option<f64> {
        let font_size = || {
            let style = self.primary_styles();
            style.map_or(16.0, |style| {
                f64::from(style.get_font().font_size.computed_size().px())
            })
        };
        let number = length.number;
        Some(match length.unit {
            LengthUnit::None | LengthUnit::Px => number,
            LengthUnit::Em => number * font_size(),
            LengthUnit::Ex => number * font_size() / 2.0,
            LengthUnit::In => number * 96.0,
            LengthUnit::Cm => number * 96.0 / 2.54,
            LengthUnit::Mm => number * 96.0 / 25.4,
            LengthUnit::Pt => number * 96.0 / 72.0,
            LengthUnit::Pc => number * 16.0,
            LengthUnit::Percent => {
                let size = self.svg_viewport()?.svg_viewport_size();
                let whole = match axis {
                    Axis::X => size.width,
                    Axis::Y => size.height,
                    Axis::Other => (size.to_vec2().hypot2() / 2.0).sqrt(),
                };
                number * whole / 100.0
            }
        })
    }

    fn svg_rect(&self) -> Rect {
        let get = |name, axis| self.svg_length(name, axis).unwrap_or_default();
        Rect::from_origin_size(
            (get("x", Axis::X), get("y", Axis::Y)),
            Size::new(
                get("width", Axis::X).max(0.0),
                get("height", Axis::Y).max(0.0),
            ),
        )
    }

    /// The outline of a basic shape or path
    pub fn svg_path(&self) -> Option<BezPath> {
        let get = |name, axis| self.svg_length(name, axis);
        let or_zero = |name, axis| get(name, axis).unwrap_or_default();
        Some(match self.svg_tag()? {
            "path" => {
                let data = self.svg_attr("d")?;
                // Up to the first error
                let mut path = BezPath::new();
                for segment in svgtypes::SimplifyingPathParser::from(data) {
                    use svgtypes::SimplePathSegment as Segment;
                    match segment {
                        Ok(Segment::MoveTo { x, y }) => path.move_to((x, y)),
                        Ok(Segment::LineTo { x, y }) => path.line_to((x, y)),
                        Ok(Segment::Quadratic { x1, y1, x, y }) => path.quad_to((x1, y1), (x, y)),
                        Ok(Segment::CurveTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        }) => path.curve_to((x1, y1), (x2, y2), (x, y)),
                        Ok(Segment::ClosePath) => path.close_path(),
                        Err(_) => break,
                    }
                }
                path
            }
            "rect" => {
                let rect = self.svg_rect();
                let (rx, ry) = (get("rx", Axis::X), get("ry", Axis::Y));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                if rx > 0.0 && ry > 0.0 {
                    // Corners are usually round
                    let radius = rx.min(ry);
                    RoundedRect::from_rect(rect, RoundedRectRadii::from_single_radius(radius))
                        .to_path(ACCURACY)
                } else {
                    rect.to_path(ACCURACY)
                }
            }
            "circle" => {
                let center = (or_zero("cx", Axis::X), or_zero("cy", Axis::Y));
                Circle::new(center, or_zero("r", Axis::Other).max(0.0)).to_path(ACCURACY)
            }
            "ellipse" => {
                let center = (or_zero("cx", Axis::X), or_zero("cy", Axis::Y));
                let (rx, ry) = (get("rx", Axis::X), get("ry", Axis::Y));
                let radii = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
                Ellipse::new(center, radii, 0.0).to_path(ACCURACY)
            }
            "line" => Line::new(
                (or_zero("x1", Axis::X), or_zero("y1", Axis::Y)),
                (or_zero("x2", Axis::X), or_zero("y2", Axis::Y)),
            )
            .to_path(ACCURACY),
            tag @ ("polyline" | "polygon") => {
                let points = svgtypes::PointsParser::from(self.svg_attr("points")?);
                let mut path = BezPath::new();
                for (index, point) in points.enumerate() {
                    if index == 0 {
                        path.move_to(point);
                    } else {
                        path.line_to(point);
                    }
                }
                if tag == "polygon" && !path.is_empty() {
                    path.close_path();
                }
                path
            }
            _ => return None,
        })
    }

    /// The box of the text that usvg laid out
    fn svg_text_box(&self) -> Option<Rect> {
        let mut text = self;
        while text.svg_tag()? != "text" {
            text = text.svg_parent()?;
        }
        let svg = self.outermost_svg()?.element_data()?.svg_image_data()?;
        svg.text_boxes.get(text.svg_text_id().as_ref()).copied()
    }

    /// The `id` that a `<text>` element has in the source for usvg
    pub(super) fn svg_text_id(&self) -> std::borrow::Cow<'_, str> {
        match self.svg_attr("id") {
            Some(id) if !id.is_empty() => id.into(),
            _ => format!("text {:?}", self.id).into(),
        }
    }

    /// What a `<use>` element shows
    fn svg_use_target(&self) -> Option<&Node> {
        let element = self.element_data()?;
        let href = element
            .attrs()
            .iter()
            .filter(|attr| attr.name.local == local_name!("href"))
            .min_by_key(|attr| attr.name.ns != ns!())?;
        let id = href.value.strip_prefix('#')?;
        // Usually it is in the same `<svg>`, but it can be anywhere in the document.
        let mut root = self.outermost_svg()?;
        while let Some(parent) = root.parent.and_then(|id| root.tree().get(id)) {
            root = parent;
        }
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.svg_attr("id") == Some(id) {
                return Some(node);
            }
            stack.extend(node.children.iter().filter_map(|id| node.tree().get(*id)));
        }
        None
    }

    /// The bounding box of an SVG element in its own coordinates, without strokes.
    /// This is what `getBBox()` gives.
    pub fn svg_bounding_box(&self) -> Option<Rect> {
        self.svg_bounding_box_inner(0)
    }

    fn svg_bounding_box_inner(&self, depth: usize) -> Option<Rect> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.svg_tag()? {
            "text" | "tspan" | "textPath" => self.svg_text_box(),
            "rect" | "image" | "foreignObject" => Some(self.svg_rect()),
            "use" => {
                let target = self.svg_use_target()?;
                let offset = Vec2::new(
                    self.svg_length("x", Axis::X).unwrap_or_default(),
                    self.svg_length("y", Axis::Y).unwrap_or_default(),
                );
                let bounds = target.svg_bounding_box_inner(depth + 1)?;
                Some(target.svg_transform().transform_rect_bbox(bounds) + offset)
            }
            "svg" | "g" | "a" | "switch" | "symbol" | "defs" | "marker" | "clipPath" | "mask"
            | "pattern" => {
                let children = self.children.iter().filter_map(|id| self.tree().get(*id));
                children
                    .filter(|child| {
                        child.is_drawn_svg_element()
                            && child
                                .primary_styles()
                                .is_none_or(|style| !style.clone_display().is_none())
                    })
                    .filter_map(|child| {
                        let bounds = child.svg_bounding_box_inner(depth + 1)?;
                        Some(child.svg_transform().transform_rect_bbox(bounds))
                    })
                    .reduce(|a, b| a.union(b))
            }
            _ => {
                let path = self.svg_path()?;
                (!path.is_empty()).then(|| path.bounding_box())
            }
        }
    }

    /// The transform of an element, if it isn't just that of its `transform` attribute
    pub(super) fn svg_css_transform(&self) -> Option<Affine> {
        let transform = self.svg_computed_transform()?;
        let from_attribute = self
            .svg_attr("transform")
            .map_or(Affine::IDENTITY, parse_transform);
        let is_same = transform
            .as_coeffs()
            .iter()
            .zip(from_attribute.as_coeffs())
            .all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(1.0));
        (!is_same).then_some(transform)
    }

    fn svg_computed_transform(&self) -> Option<Affine> {
        use style::values::computed::TransformBox;

        let style = self.primary_styles()?;
        let style = style.get_box();
        let has_transform = !style.transform.0.is_empty()
            || !matches!(
                style.translate,
                style::values::generics::transform::Translate::None
            )
            || !matches!(
                style.rotate,
                style::values::generics::transform::Rotate::None
            )
            || !matches!(style.scale, style::values::generics::transform::Scale::None);
        if !has_transform {
            return Some(Affine::IDENTITY);
        }
        let bounds = match style.transform_box {
            TransformBox::FillBox
            | TransformBox::ContentBox
            | TransformBox::StrokeBox
            | TransformBox::BorderBox => self.svg_bounding_box().unwrap_or_default(),
            _ => {
                let size = self.svg_viewport().map(Node::svg_viewport_size);
                Rect::from_origin_size(Point::ZERO, size.unwrap_or_default())
            }
        };
        let px = |value: f64| CSSPixelLength::new(value as f32);
        let bounds = EuclidRect::new(
            Point2D::new(px(bounds.x0), px(bounds.y0)),
            Size2D::new(px(bounds.width()), px(bounds.height())),
        );
        Some(crate::resolve_2d_transform(style, bounds, None).unwrap_or(Affine::IDENTITY))
    }

    /// The transform from the coordinates of an element within an `<svg>` to those of its parent
    fn svg_transform(&self) -> Affine {
        let own = self.svg_computed_transform().unwrap_or_else(|| {
            self.svg_attr("transform")
                .map_or(Affine::IDENTITY, parse_transform)
        });
        if self.svg_tag() != Some("svg") {
            return own;
        }
        // A viewport within the picture
        let origin = Vec2::new(
            self.svg_length("x", Axis::X).unwrap_or_default(),
            self.svg_length("y", Axis::Y).unwrap_or_default(),
        );
        let size = Size::new(
            self.svg_length_or("width", Axis::X, "100%"),
            self.svg_length_or("height", Axis::Y, "100%"),
        );
        own * Affine::translate(origin) * self.svg_view_box_transform(size)
    }

    fn svg_view_box_transform(&self, size: Size) -> Affine {
        let Some(view_box) = self.svg_view_box().and_then(|it| {
            usvg::NonZeroRect::from_xywh(
                it.x0 as f32,
                it.y0 as f32,
                it.width() as f32,
                it.height() as f32,
            )
        }) else {
            return Affine::IDENTITY;
        };
        let aspect = self
            .svg_attr("preserveAspectRatio")
            .and_then(|value| value.parse().ok())
            .unwrap_or_default();
        let t =
            super::svg::view_box_transform(view_box, aspect, size.width as f32, size.height as f32);
        Affine::new([t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
    }

    /// The transform from the coordinates in the outermost `<svg>` to its content box
    fn svg_content_transform(&self) -> Affine {
        let size = self.final_layout().content_box_size();
        let size = Size::new(size.width.into(), size.height.into());
        if self.svg_view_box().is_some() {
            return self.svg_view_box_transform(size);
        }
        // The picture is stretched to the box, as it is when painting.
        match self
            .element_data()
            .and_then(|element| element.svg_image_data())
        {
            Some(svg) => {
                let natural = svg.tree.size();
                Affine::scale_non_uniform(
                    size.width / f64::from(natural.width()),
                    size.height / f64::from(natural.height()),
                )
            }
            None => Affine::IDENTITY,
        }
    }

    /// The transform from the coordinates of an element to the box of the nearest `<svg>`
    /// (`getCTM()`), or to the content box of the outermost one
    pub fn svg_matrix(&self, to_outermost: bool) -> Option<Affine> {
        let mut node = self;
        let mut matrix = Affine::IDENTITY;
        loop {
            if node.is_outermost_svg() {
                return Some(node.svg_content_transform() * matrix);
            }
            matrix = node.svg_transform() * matrix;
            if node.svg_tag() == Some("svg") && !to_outermost {
                return Some(matrix);
            }
            node = node.svg_parent()?;
        }
    }

    /// The length of the outline
    pub fn svg_total_length(&self) -> Option<f64> {
        Some(
            self.svg_path()?
                .segments()
                .map(|segment| segment.arclen(ACCURACY))
                .sum(),
        )
    }

    /// The point at some distance along the outline
    pub fn svg_point_at_length(&self, distance: f64) -> Option<Point> {
        use kurbo::ParamCurve;

        let path = self.svg_path()?;
        let mut rest = distance.max(0.0);
        let mut end = None;
        for segment in path.segments() {
            let length = segment.arclen(ACCURACY);
            if rest <= length {
                return Some(segment.eval(segment.inv_arclen(rest, ACCURACY)));
            }
            rest -= length;
            end = Some(segment.end());
        }
        end.or_else(|| match path.elements().first()? {
            kurbo::PathEl::MoveTo(point) => Some(*point),
            _ => None,
        })
    }

    /// The topmost element of an outermost `<svg>` at a point relative to its content box
    pub(crate) fn svg_element_at(&self, x: f64, y: f64) -> Option<&Node> {
        let point = self.svg_content_transform().inverse() * Point::new(x, y);
        if !point.is_finite() {
            return None;
        }
        self.svg_child_at(point, 0)
    }

    fn svg_child_at(&self, point: Point, depth: usize) -> Option<&Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        let children = self.children.iter().rev();
        children
            .filter_map(|id| self.tree().get(*id))
            .find_map(|child| child.svg_hit(point, depth + 1))
    }

    fn svg_hit(&self, point: Point, depth: usize) -> Option<&Node> {
        use style::computed_values::pointer_events::T as PointerEvents;
        use style::computed_values::visibility::T as Visibility;

        if !self.is_drawn_svg_element() {
            return None;
        }
        let style = self.primary_styles()?;
        if style.clone_display().is_none() {
            return None;
        }
        let point = self.svg_transform().inverse() * point;
        if !point.is_finite() {
            return None;
        }
        let tag = self.svg_tag()?;
        if matches!(tag, "svg" | "g" | "a" | "switch") {
            return self.svg_child_at(point, depth);
        }
        if style.clone_pointer_events() == PointerEvents::None
            || style.clone_visibility() != Visibility::Visible
        {
            return None;
        }
        let paint = style.get_inherited_svg();
        let is_hit = match tag {
            "text" | "tspan" | "textPath" | "image" | "use" => {
                self.svg_bounding_box().is_some_and(|it| it.contains(point))
            }
            _ => {
                let path = self.svg_path()?;
                let has_stroke = !matches!(paint.stroke.kind, SVGPaintKind::None);
                let reach = if has_stroke {
                    self.svg_stroke_width() / 2.0
                } else {
                    0.0
                };
                if !path.control_box().inflate(reach, reach).contains(point) && !path.is_empty() {
                    return None;
                }
                let is_in_fill = || {
                    use style::computed_values::fill_rule::T as FillRule;
                    let winding = path.winding(point);
                    match paint.fill_rule {
                        FillRule::Nonzero => winding != 0,
                        FillRule::Evenodd => winding % 2 != 0,
                    }
                };
                let is_on_stroke = || {
                    path.segments().any(|segment| {
                        segment.nearest(point, ACCURACY).distance_sq <= reach * reach
                    })
                };
                (!matches!(paint.fill.kind, SVGPaintKind::None) && is_in_fill())
                    || (has_stroke && is_on_stroke())
            }
        };
        is_hit.then_some(self)
    }

    fn svg_stroke_width(&self) -> f64 {
        use style::properties::{LonghandId, PropertyDeclarationId};

        let Some(style) = self.primary_styles() else {
            return 1.0;
        };
        let width = style
            .computed_value_to_string(PropertyDeclarationId::Longhand(LonghandId::StrokeWidth));
        let width = width.parse().ok();
        width
            .and_then(|width| self.resolve_svg_length(width, Axis::Other))
            .unwrap_or(1.0)
    }
}

fn parse_transform(value: &str) -> Affine {
    match value.parse::<svgtypes::Transform>() {
        Ok(t) => Affine::new([t.a, t.b, t.c, t.d, t.e, t.f]),
        Err(_) => Affine::IDENTITY,
    }
}
