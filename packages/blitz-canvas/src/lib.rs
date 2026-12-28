//! The drawing operations of the HTML canvas:
//! <https://html.spec.whatwg.org/#2dcontext>
//!
//! Operations are only recorded at first. They are drawn together once somebody looks at the
//! pixels, which is once for each frame in most cases.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use anyrender::{AntiAliasing, GlyphPixelSnap, ImageRenderer as _, Paint, PaintScene as _, Scene};
use anyrender_vello_cpu::{VelloCpuImageRenderer, VelloCpuScenePainter};
use kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Shape as _, Stroke, Vec2};
use peniko::{
    BlendMode, Blob, Color, ColorStop, Compose, Extend, Fill, FontData, Gradient, ImageAlphaType,
    ImageBrush, ImageData, ImageFormat, ImageQuality, ImageSampler, InterpolationAlphaSpace, Mix,
    StyleRef,
};

mod path;
mod shadow;

pub use anyrender::Glyph;
pub use kurbo;
pub use path::{PathBuilder, contains};
pub use peniko;

/// The longest side that a canvas can have, and the most pixels
const MAX_SIDE: u32 = 32767;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Drawing starts at the latest after this many recorded operations, so that they don't use up the
/// memory.
const MAX_COMMANDS: usize = 20_000;
const TOLERANCE: f64 = 0.1;

thread_local! {
    /// This has caches, and maybe threads. All canvases take turns.
    static RENDERER: RefCell<Option<VelloCpuImageRenderer>> = const { RefCell::new(None) };
}

/// The kind of a gradient. Radii and angles are as scripts give them.
#[derive(Clone, Copy, Debug)]
pub enum GradientShape {
    Linear(Point, Point),
    Radial(Point, f64, Point, f64),
    Conic(Point, f64),
}

/// A gradient, which can get more colors after it has been chosen as a style
#[derive(Clone, Debug)]
pub struct CanvasGradient(Rc<RefCell<GradientData>>);

/// The colors are in the order of their offsets.
type GradientData = (GradientShape, Vec<(f32, Color)>);

impl CanvasGradient {
    pub fn new(shape: GradientShape) -> Self {
        Self(Rc::new(RefCell::new((shape, Vec::new()))))
    }

    pub fn add_stop(&self, offset: f32, color: Color) {
        let stops = &mut self.0.borrow_mut().1;
        let index = stops.partition_point(|(other, _)| *other <= offset);
        stops.insert(index, (offset, color));
    }

    fn transform(&self) -> Affine {
        match self.0.borrow().0 {
            GradientShape::Conic(center, angle) => Affine::rotate_about(angle, center),
            _ => Affine::IDENTITY,
        }
    }

    /// Returns `None` if this paints nothing.
    fn brush(&self, alpha: f32) -> Option<Paint> {
        let (shape, stops) = &*self.0.borrow();
        if stops.is_empty() {
            return None;
        }
        let gradient = match *shape {
            GradientShape::Linear(start, end) if start == end => return None,
            GradientShape::Linear(start, end) => Gradient::new_linear(start, end),
            GradientShape::Radial(a, r, b, s) if a == b && r == s => return None,
            GradientShape::Radial(start, start_radius, end, end_radius) => {
                Gradient::new_two_point_radial(start, start_radius as f32, end, end_radius as f32)
            }
            // The caller rotates it.
            GradientShape::Conic(center, _) => {
                Gradient::new_sweep(center, 0.0, std::f32::consts::TAU)
            }
        };
        let stops: Vec<ColorStop> = stops
            .iter()
            .map(|(offset, color)| ColorStop::from((*offset, color.multiply_alpha(alpha))))
            .collect();
        let mut gradient = gradient.with_stops(&stops[..]);
        gradient.interpolation_alpha_space = InterpolationAlphaSpace::Unpremultiplied;
        Some(Paint::Gradient(gradient))
    }
}

/// An image that is repeated
#[derive(Clone, Debug)]
pub struct CanvasPattern {
    pub image: ImageData,
    pub repeats_x: bool,
    pub repeats_y: bool,
    pub transform: Affine,
}

#[derive(Clone, Debug)]
pub enum Style {
    Color(Color),
    Gradient(CanvasGradient),
    Pattern(Rc<RefCell<CanvasPattern>>),
}

#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    pub color: Color,
    pub offset: Vec2,
    pub blur: f64,
}

/// What `save()` saves
#[derive(Clone, Debug)]
pub struct State {
    pub transform: Affine,
    /// Each clips what the ones before let through. The paths are transformed already.
    clips: Rc<Vec<(BezPath, Fill)>>,
    pub fill: Style,
    pub stroke: Style,
    pub line: Stroke,
    pub alpha: f32,
    pub operation: BlendMode,
    pub shadow: Shadow,
    /// `None` if images aren't smoothed
    pub smoothing: Option<ImageQuality>,
}

impl Default for State {
    fn default() -> Self {
        let line = Stroke::new(1.0)
            .with_caps(Cap::Butt)
            .with_join(Join::Miter)
            .with_miter_limit(10.0);
        Self {
            transform: Affine::IDENTITY,
            clips: Rc::default(),
            fill: Style::Color(Color::BLACK),
            stroke: Style::Color(Color::BLACK),
            line,
            alpha: 1.0,
            operation: BlendMode::default(),
            shadow: Shadow {
                color: Color::TRANSPARENT,
                offset: Vec2::ZERO,
                blur: 0.0,
            },
            smoothing: Some(ImageQuality::Medium),
        }
    }
}

/// Glyphs of the same font
#[derive(Clone, Debug)]
pub struct GlyphRun {
    pub font: FontData,
    pub size: f32,
    pub coords: Vec<i16>,
    pub skew: Option<Affine>,
    pub embolden: Vec2,
    pub glyphs: Vec<Glyph>,
}

/// The drawing surface of a canvas, and what a 2D context does with it
pub struct Canvas {
    width: u32,
    height: u32,
    /// Premultiplied RGBA, or `None` if nothing has been drawn yet
    pixels: Option<Arc<Vec<u8>>>,
    /// The pixels as an image, once somebody has asked for that
    image: Option<ImageData>,
    scene: Scene,
    /// The clips that are open at the end of `scene`
    open: Rc<Vec<(BezPath, Fill)>>,
    pub state: State,
    pub path: PathBuilder,
    /// Whether every pixel is opaque
    is_opaque: bool,
    /// Counts the changes
    generation: u64,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: None,
            image: None,
            scene: Scene::new(),
            open: Rc::default(),
            state: State::default(),
            path: PathBuilder::default(),
            is_opaque: false,
            generation: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Changes with every operation that could change pixels
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn set_opaque(&mut self) {
        self.is_opaque = true;
        self.clear();
    }

    /// Set the size, which also removes everything.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.reset();
    }

    pub fn reset(&mut self) {
        self.state = State::default();
        self.path = PathBuilder::default();
        self.clear();
    }

    /// Remove what has been drawn, but nothing else.
    pub fn erase(&mut self) {
        self.clear();
    }

    /// Whether there are any pixels
    pub fn has_pixels(&self) -> bool {
        let pixels = u64::from(self.width) * u64::from(self.height);
        self.width <= MAX_SIDE && self.height <= MAX_SIDE && pixels > 0 && pixels <= MAX_PIXELS
    }

    fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height))
    }

    fn clear(&mut self) {
        self.scene = Scene::new();
        self.open = Rc::default();
        self.pixels = None;
        self.image = None;
        self.generation += 1;
        if self.is_opaque && self.has_pixels() {
            let len = self.width as usize * self.height as usize;
            self.pixels = Some(Arc::new([0, 0, 0, 255].repeat(len)));
        }
    }

    fn close_clips(&mut self) {
        for _ in 0..self.open.len() {
            self.scene.pop_layer();
        }
        self.open = Rc::default();
    }

    fn open_clips(&mut self) {
        if Rc::ptr_eq(&self.open, &self.state.clips) {
            return;
        }
        self.close_clips();
        for (path, fill) in self.state.clips.iter() {
            self.scene.push_clip_layer(*fill, Affine::IDENTITY, path);
        }
        self.open = Rc::clone(&self.state.clips);
    }

    /// Whether the operation also changes pixels that nothing is drawn to
    fn is_unbounded(&self) -> bool {
        matches!(
            self.state.operation.compose,
            Compose::Copy | Compose::SrcIn | Compose::SrcOut | Compose::DestIn | Compose::DestAtop
        )
    }

    /// Let `draw` draw something with the operation, the clips and the shadow of the state.
    /// `bounds` is what it draws to at most, in pixels.
    fn draw(&mut self, bounds: Rect, draw: impl FnOnce(&mut Scene)) {
        if !self.has_pixels() {
            return;
        }
        self.image = None;
        self.generation += 1;
        let shadow = self.state.shadow;
        let operation = self.state.operation;
        if !shadow.is_visible() {
            self.compose(bounds, operation, draw);
        } else {
            let mut content = Scene::new();
            draw(&mut content);
            let cast = shadow.draw(&content, bounds, self.bounds());
            let reach = shadow.reach() + 1.0;
            let shadow_bounds = (bounds + shadow.offset).inflate(reach, reach);
            self.compose(shadow_bounds, operation, |scene| {
                if let Some((image, position)) = cast {
                    let sampler = ImageSampler::default();
                    let brush = ImageBrush { image, sampler };
                    scene.draw_image(brush.as_ref(), Affine::translate(position));
                }
            });
            self.compose(bounds, operation, |scene| {
                scene.append_scene(content, Affine::IDENTITY);
            });
        }
        if self.scene.commands.len() > MAX_COMMANDS {
            self.flush();
        }
    }

    /// Let `draw` draw something with `operation` and the clips.
    fn compose(&mut self, bounds: Rect, operation: BlendMode, draw: impl FnOnce(&mut Scene)) {
        if operation == BlendMode::default() {
            self.open_clips();
            return draw(&mut self.scene);
        }
        let area = match self.is_unbounded() {
            true => self.bounds(),
            false => bounds.inflate(1.0, 1.0).intersect(self.bounds()).expand(),
        };
        if area.is_zero_area() {
            return;
        }
        // Inside of the layer of a clip, this wouldn't affect what is there already.
        self.close_clips();
        let clips = Rc::clone(&self.state.clips);
        let scene = &mut self.scene;
        let transform = Affine::IDENTITY;
        let mut clips = clips.iter();
        let (area, fill) = match clips.next() {
            Some((path, fill)) => (path.clone(), *fill),
            None => (area.to_path(TOLERANCE), Fill::NonZero),
        };
        scene.push_layer(fill, operation, 1.0, transform, &area, None, None);
        let mut layers = 1;
        for (path, fill) in clips {
            scene.push_clip_layer(*fill, transform, path);
            layers += 1;
        }
        draw(scene);
        for _ in 0..layers {
            scene.pop_layer();
        }
    }

    /// Draw what has been recorded.
    fn flush(&mut self) {
        self.close_clips();
        if self.scene.commands.is_empty() || !self.has_pixels() {
            return;
        }
        let scene = std::mem::replace(&mut self.scene, Scene::new());
        let (width, height) = (self.width, self.height);
        let background = self
            .pixels
            .take()
            .map(|pixels| to_image(pixels, width, height));
        let mut buffer = render(width, height, |painter| {
            use anyrender::PaintScene as _;
            if let Some(image) = background {
                let sampler = ImageSampler {
                    quality: ImageQuality::Low,
                    ..Default::default()
                };
                let brush = ImageBrush { image, sampler };
                painter.draw_image(brush.as_ref(), Affine::IDENTITY);
            }
            painter.append_scene(scene, Affine::IDENTITY);
        });
        if self.is_opaque {
            for pixel in buffer.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        self.pixels = Some(Arc::new(buffer));
    }

    /// What has been drawn so far
    pub fn image(&mut self) -> Option<ImageData> {
        if !self.has_pixels() {
            return None;
        }
        self.flush();
        if self.image.is_none() {
            let len = self.width as usize * self.height as usize * 4;
            let pixels = self.pixels.get_or_insert_with(|| Arc::new(vec![0; len]));
            self.image = Some(to_image(Arc::clone(pixels), self.width, self.height));
        }
        self.image.clone()
    }

    fn brush(&self, style: &Style) -> Option<(Paint, Option<Affine>)> {
        let State {
            alpha, transform, ..
        } = self.state;
        Some(match style {
            Style::Color(color) => (Paint::Solid(color.multiply_alpha(alpha)), None),
            Style::Gradient(gradient) => (
                gradient.brush(alpha)?,
                Some(transform * gradient.transform()),
            ),
            Style::Pattern(pattern) => {
                let pattern = pattern.borrow();
                let extend = |repeats| if repeats { Extend::Repeat } else { Extend::Pad };
                let sampler = ImageSampler {
                    x_extend: extend(pattern.repeats_x),
                    y_extend: extend(pattern.repeats_y),
                    quality: self.state.smoothing.unwrap_or(ImageQuality::Low),
                    alpha,
                };
                let image = ImageBrush {
                    image: pattern.image.clone(),
                    sampler,
                };
                (Paint::Image(image), Some(transform * pattern.transform))
            }
        })
    }

    /// Outside of this a pattern paints nothing.
    fn limit_of(&self, style: &Style) -> Option<(Affine, Rect)> {
        let Style::Pattern(pattern) = style else {
            return None;
        };
        let pattern = pattern.borrow();
        if pattern.repeats_x && pattern.repeats_y {
            return None;
        }
        const FAR: f64 = 1e6;
        let range = |repeats, size: u32| match repeats {
            true => (-FAR, FAR),
            false => (0.0, f64::from(size)),
        };
        let (x0, x1) = range(pattern.repeats_x, pattern.image.width);
        let (y0, y1) = range(pattern.repeats_y, pattern.image.height);
        let transform = self.state.transform * pattern.transform;
        Some((transform, Rect::new(x0, y0, x1, y1)))
    }

    /// `path` is transformed already.
    fn fill_shape(&mut self, path: &BezPath, fill: Fill) {
        let style = self.state.fill.clone();
        let Some((brush, brush_transform)) = self.brush(&style) else {
            return;
        };
        let limit = self.limit_of(&style);
        self.draw(path.bounding_box(), |scene| {
            if let Some((transform, rect)) = &limit {
                scene.push_clip_layer(Fill::NonZero, *transform, rect);
            }
            scene.fill(
                fill,
                Affine::IDENTITY,
                brush.as_ref(),
                brush_transform,
                path,
                AntiAliasing::Enabled,
            );
            if limit.is_some() {
                scene.pop_layer();
            }
        });
    }

    /// `path` is transformed already, unlike the line.
    fn stroke_shape(&mut self, path: &BezPath) {
        let transform = self.state.transform;
        if !is_invertible(transform) {
            return;
        }
        let style = self.state.stroke.clone();
        let Some((brush, brush_transform)) = self.brush(&style) else {
            return;
        };
        let inverse = transform.inverse();
        // The brush is transformed together with the shape.
        let brush_transform = brush_transform.map(|it| inverse * it);
        let limit = self.limit_of(&style);
        let line = self.state.line.clone();
        let shape = inverse * path.clone();
        let reach = line.width * line.miter_limit.max(1.5);
        let bounds = shape.bounding_box().inflate(reach, reach);
        self.draw(transform.transform_rect_bbox(bounds), |scene| {
            if let Some((transform, rect)) = &limit {
                scene.push_clip_layer(Fill::NonZero, *transform, rect);
            }
            scene.stroke(
                &line,
                transform,
                brush.as_ref(),
                brush_transform,
                &shape,
                AntiAliasing::Enabled,
            );
            if limit.is_some() {
                scene.pop_layer();
            }
        });
    }

    /// Fill `path`, or else the current path.
    pub fn fill(&mut self, path: Option<&BezPath>, fill: Fill) {
        let path = match path {
            Some(path) => self.state.transform * path.clone(),
            None => self.path.path().clone(),
        };
        self.fill_shape(&path, fill);
    }

    pub fn stroke(&mut self, path: Option<&BezPath>) {
        let path = match path {
            Some(path) => self.state.transform * path.clone(),
            None => self.path.path().clone(),
        };
        self.stroke_shape(&path);
    }

    pub fn clip(&mut self, path: Option<&BezPath>, fill: Fill) {
        let path = match path {
            Some(path) => self.state.transform * path.clone(),
            None => self.path.path().clone(),
        };
        let mut clips = self.state.clips.to_vec();
        clips.push((path, fill));
        self.state.clips = Rc::new(clips);
    }

    /// `point` is in pixels.
    pub fn is_in_path(&self, path: Option<&BezPath>, point: Point, is_even_odd: bool) -> bool {
        match path {
            Some(path) => {
                let path = self.state.transform * path.clone();
                contains(&path, point, is_even_odd)
            }
            None => contains(self.path.path(), point, is_even_odd),
        }
    }

    /// `point` is in pixels.
    pub fn is_in_stroke(&self, path: Option<&BezPath>, point: Point) -> bool {
        let transform = self.state.transform;
        if !is_invertible(transform) {
            return false;
        }
        let path = match path {
            Some(path) => path.clone(),
            None => transform.inverse() * self.path.path().clone(),
        };
        let options = kurbo::StrokeOpts::default();
        let outline = kurbo::stroke(path, &self.state.line, &options, TOLERANCE);
        contains(&outline, transform.inverse() * point, false)
    }

    /// Whether `rect` covers everything, and nothing keeps it from being drawn
    fn covers_all(&self, rect: Rect) -> bool {
        let [_, b, c, _, _, _] = self.state.transform.as_coeffs();
        let rect = self.state.transform.transform_rect_bbox(rect.abs());
        b == 0.0 && c == 0.0 && self.state.clips.is_empty() && rect.contains_rect(self.bounds())
    }

    pub fn clear_rect(&mut self, rect: Rect) {
        if self.covers_all(rect) {
            return self.clear();
        }
        let path = self.state.transform * rect.to_path(TOLERANCE);
        // This isn't affected by the style, the shadow and the operation.
        let State {
            operation, shadow, ..
        } = self.state.clone();
        self.state.operation = BlendMode::new(Mix::Normal, Compose::DestOut);
        self.state.shadow.color = Color::TRANSPARENT;
        self.draw(path.bounding_box(), |scene| {
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Color::BLACK,
                None,
                &path,
                AntiAliasing::Enabled,
            );
        });
        self.state.operation = operation;
        self.state.shadow = shadow;
    }

    pub fn fill_rect(&mut self, rect: Rect) {
        if let Style::Color(color) = &self.state.fill
            && color.components[3] >= 1.0
            && self.state.alpha >= 1.0
            && self.state.operation == BlendMode::default()
            && self.covers_all(rect)
        {
            // Nothing is left of what was there before.
            self.clear();
        }
        let path = self.state.transform * rect.to_path(TOLERANCE);
        self.fill_shape(&path, Fill::NonZero);
    }

    pub fn stroke_rect(&mut self, rect: Rect) {
        let path = if rect.width() == 0.0 || rect.height() == 0.0 {
            // A line, which has no corners
            let mut path = BezPath::new();
            path.move_to(rect.origin());
            path.line_to(Point::new(rect.x1, rect.y1));
            path
        } else {
            rect.to_path(TOLERANCE)
        };
        let path = self.state.transform * path;
        self.stroke_shape(&path);
    }

    /// Draw the part `source` of an image to `target`.
    pub fn draw_image(&mut self, image: ImageData, source: Rect, target: Rect) {
        let sampler = ImageSampler {
            quality: self.state.smoothing.unwrap_or(ImageQuality::Low),
            alpha: self.state.alpha,
            ..Default::default()
        };
        let transform = self.state.transform;
        let brush_transform = Affine::translate(target.origin().to_vec2())
            * Affine::scale_non_uniform(
                target.width() / source.width(),
                target.height() / source.height(),
            )
            * Affine::translate(-source.origin().to_vec2());
        // Only what is in the image is drawn.
        let all = Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height));
        let target = brush_transform.transform_rect_bbox(source.abs().intersect(all));
        if target.is_zero_area() {
            return;
        }
        let brush = ImageBrush { image, sampler };
        self.draw(transform.transform_rect_bbox(target), |scene| {
            scene.fill(
                Fill::NonZero,
                transform,
                brush.as_ref(),
                Some(brush_transform),
                &target,
                AntiAliasing::Enabled,
            );
        });
    }

    /// Draw text. `bounds` is where its glyphs are, before `placement` is applied to them.
    pub fn draw_glyphs(
        &mut self,
        runs: &[GlyphRun],
        placement: Affine,
        bounds: Rect,
        is_stroke: bool,
    ) {
        let style = match is_stroke {
            true => self.state.stroke.clone(),
            false => self.state.fill.clone(),
        };
        let Some((brush, _)) = self.brush(&style) else {
            return;
        };
        let transform = self.state.transform * placement;
        if !is_invertible(transform) {
            return;
        }
        // The brush doesn't move with the text, which the scene has no parameter for. So the brush
        // fills a rectangle that the text cuts out.
        let is_solid = matches!(brush, Paint::Solid(_));
        let line = self.state.line.clone();
        let reach = if is_stroke { line.width * 2.0 } else { 0.0 };
        let bounds = bounds.inflate(reach, reach);
        let area = transform.transform_rect_bbox(bounds);
        let own_transform = self.state.transform;
        let brush_transform = match &style {
            Style::Pattern(pattern) => Some(own_transform * pattern.borrow().transform),
            Style::Gradient(gradient) => Some(own_transform * gradient.transform()),
            Style::Color(_) => None,
        };
        self.draw(area, |scene| {
            let draw = |scene: &mut Scene, brush: &Paint| {
                for run in runs {
                    let style = match is_stroke {
                        true => StyleRef::Stroke(&line),
                        false => StyleRef::Fill(Fill::NonZero),
                    };
                    scene.draw_glyphs(
                        &run.font,
                        run.size,
                        GlyphPixelSnap::None,
                        &run.coords,
                        run.embolden,
                        style,
                        brush.as_ref(),
                        1.0,
                        transform,
                        run.skew,
                        run.glyphs.iter().copied(),
                        AntiAliasing::Enabled,
                    );
                }
            };
            if is_solid {
                return draw(scene, &brush);
            }
            let identity = Affine::IDENTITY;
            let normal = BlendMode::default();
            scene.push_layer(Fill::NonZero, normal, 1.0, identity, &area, None, None);
            draw(scene, &Paint::Solid(Color::BLACK));
            let inside = BlendMode::new(Mix::Normal, Compose::SrcIn);
            scene.push_layer(Fill::NonZero, inside, 1.0, identity, &area, None, None);
            scene.fill(
                Fill::NonZero,
                identity,
                brush.as_ref(),
                brush_transform,
                &area,
                AntiAliasing::Enabled,
            );
            scene.pop_layer();
            scene.pop_layer();
        });
    }

    /// The pixels of an area as RGBA that isn't premultiplied. Those outside are transparent.
    pub fn read(&mut self, x: i32, y: i32, width: u32, height: u32) -> Vec<u8> {
        let mut result = vec![0; width as usize * height as usize * 4];
        if self.image().is_none() {
            return result;
        }
        let Some(pixels) = &self.pixels else {
            return result;
        };
        let own_width = self.width as usize;
        for (from, to, len) in self.shared_rows(x, y, width, height) {
            let from = &pixels[(from.1 * own_width + from.0) * 4..][..len * 4];
            let to = &mut result[(to.1 * width as usize + to.0) * 4..][..len * 4];
            for (from, to) in from
                .as_chunks::<4>()
                .0
                .iter()
                .zip(to.as_chunks_mut::<4>().0)
            {
                *to = unpremultiply(*from);
            }
        }
        result
    }

    /// The parts of rows that an area has in common with the canvas: where they start in both,
    /// and how long they are
    fn shared_rows(
        &self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> impl Iterator<Item = ((usize, usize), (usize, usize), usize)> + use<> {
        let (x, y) = (i64::from(x), i64::from(y));
        let x0 = x.max(0);
        let x1 = (x + i64::from(width)).min(i64::from(self.width));
        let y0 = y.max(0);
        let y1 = (y + i64::from(height)).min(i64::from(self.height));
        let rows = if x0 < x1 { y0..y1 } else { 0..0 };
        rows.map(move |row| {
            let own = (x0 as usize, row as usize);
            let other = ((x0 - x) as usize, (row - y) as usize);
            (own, other, (x1 - x0) as usize)
        })
    }

    /// Replace the pixels of the area `part` of `data`, which is placed at `x` and `y`. `data` is
    /// RGBA that isn't premultiplied.
    pub fn write(&mut self, data: &[u8], width: u32, x: i32, y: i32, part: [i32; 4]) {
        if self.image().is_none() {
            return;
        }
        let [left, top, part_width, part_height] = part;
        if part_width <= 0 || part_height <= 0 {
            return;
        }
        let rows = self.shared_rows(
            x.saturating_add(left),
            y.saturating_add(top),
            part_width as u32,
            part_height as u32,
        );
        self.image = None;
        self.generation += 1;
        let is_opaque = self.is_opaque;
        let own_width = self.width as usize;
        let Some(pixels) = &mut self.pixels else {
            return;
        };
        let pixels = Arc::make_mut(pixels);
        for (own, other, len) in rows {
            let from = (other.1 + top as usize) * width as usize + other.0 + left as usize;
            let Some(from) = data.get(from * 4..(from + len) * 4) else {
                return;
            };
            let to = &mut pixels[(own.1 * own_width + own.0) * 4..][..len * 4];
            for (from, to) in from
                .as_chunks::<4>()
                .0
                .iter()
                .zip(to.as_chunks_mut::<4>().0)
            {
                *to = premultiply(*from);
                if is_opaque {
                    to[3] = 255;
                }
            }
        }
    }
}

fn is_invertible(transform: Affine) -> bool {
    let determinant = transform.determinant();
    determinant.is_finite() && determinant != 0.0
}

fn to_image(pixels: Arc<Vec<u8>>, width: u32, height: u32) -> ImageData {
    ImageData {
        data: Blob::new(pixels),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width,
        height,
    }
}

/// Draw something on nothing. The result is premultiplied RGBA.
fn render(width: u32, height: u32, draw: impl FnOnce(&mut VelloCpuScenePainter)) -> Vec<u8> {
    let mut buffer = vec![0; width as usize * height as usize * 4];
    RENDERER.with_borrow_mut(|renderer| {
        let renderer = renderer.get_or_insert_with(|| VelloCpuImageRenderer::new(width, height));
        renderer.resize(width, height);
        renderer.render(draw, &mut buffer);
    });
    buffer
}

pub fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 255 {
        return [r, g, b, a];
    }
    let scale = |value: u8| ((u32::from(value) * u32::from(a) + 127) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

pub fn unpremultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    match a {
        255 => [r, g, b, a],
        0 => [0; 4],
        _ => {
            let alpha = u32::from(a);
            let scale = |value: u8| ((u32::from(value) * 255 + alpha / 2) / alpha).min(255) as u8;
            [scale(r), scale(g), scale(b), a]
        }
    }
}

/// The pixels of an SVG image, which is stretched to the given size
pub fn draw_svg(tree: &anyrender_svg::usvg::Tree, width: f32, height: f32) -> Option<ImageData> {
    let (pixel_width, pixel_height) = (width.ceil() as u32, height.ceil() as u32);
    if !Canvas::new(pixel_width, pixel_height).has_pixels() {
        return None;
    }
    let size = tree.size();
    let scale = Affine::scale_non_uniform(
        f64::from(width / size.width()),
        f64::from(height / size.height()),
    );
    let pixels = render(pixel_width, pixel_height, |painter| {
        anyrender_svg::render_svg_tree(painter, tree, scale);
    });
    Some(to_image(Arc::new(pixels), pixel_width, pixel_height))
}

/// `pixels` are RGBA that isn't premultiplied.
pub fn encode_png(pixels: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    use image::ImageEncoder as _;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let mut data = Vec::new();
    PngEncoder::new_with_quality(&mut data, CompressionType::Fast, FilterType::Adaptive)
        .write_image(pixels, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(data)
}

/// `pixels` are RGBA that isn't premultiplied, and drawn on black. `quality` is between 0 and 1.
pub fn encode_jpeg(pixels: &[u8], width: u32, height: u32, quality: f64) -> Option<Vec<u8>> {
    let pixels = pixels.as_chunks::<4>().0.iter();
    let pixels: Vec<u8> = pixels
        .flat_map(|pixel| {
            let [r, g, b, _] = premultiply(*pixel);
            [r, g, b]
        })
        .collect();
    let quality = (quality * 100.0).round().clamp(1.0, 100.0) as u8;
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality)
        .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(data)
}

/// The operation that a value of `globalCompositeOperation` stands for, if it is valid
pub fn parse_operation(name: &str) -> Option<BlendMode> {
    let compose = |compose| BlendMode::new(Mix::Normal, compose);
    let mix = |mix| BlendMode::new(mix, Compose::SrcOver);
    Some(match name {
        "source-over" => compose(Compose::SrcOver),
        "source-in" => compose(Compose::SrcIn),
        "source-out" => compose(Compose::SrcOut),
        "source-atop" => compose(Compose::SrcAtop),
        "destination-over" => compose(Compose::DestOver),
        "destination-in" => compose(Compose::DestIn),
        "destination-out" => compose(Compose::DestOut),
        "destination-atop" => compose(Compose::DestAtop),
        "lighter" => compose(Compose::Plus),
        "copy" => compose(Compose::Copy),
        "xor" => compose(Compose::Xor),
        "multiply" => mix(Mix::Multiply),
        "screen" => mix(Mix::Screen),
        "overlay" => mix(Mix::Overlay),
        "darken" => mix(Mix::Darken),
        "lighten" => mix(Mix::Lighten),
        "color-dodge" => mix(Mix::ColorDodge),
        "color-burn" => mix(Mix::ColorBurn),
        "hard-light" => mix(Mix::HardLight),
        "soft-light" => mix(Mix::SoftLight),
        "difference" => mix(Mix::Difference),
        "exclusion" => mix(Mix::Exclusion),
        "hue" => mix(Mix::Hue),
        "saturation" => mix(Mix::Saturation),
        "color" => mix(Mix::Color),
        "luminosity" => mix(Mix::Luminosity),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
