//! Finds the parts of the window that differ between two scenes.

use anyrender::recording::RenderCommand;
use anyrender::{BoxShadowKind, Paint, PaintScene, Scene};
use kurbo::{Affine, BezPath, Join, PathEl, Point, Rect, Shape, Stroke};
use peniko::{BlendMode, Compose, Style};
use skrifa::MetadataProvider;

/// Damaged rects are aligned to this many pixels. Rasterizers work with tiles of this size, so
/// that a partial redraw divides shapes in the same way as a full one.
const ALIGNMENT: f64 = 4.0;

/// How many pixels may be redrawn needlessly to save redrawing a rect separately.
const MERGE_WASTE: f64 = 16384.0;

const MAX_RECTS: usize = 8;

/// Above this share of the window, everything is redrawn.
const MAX_SHARE: f64 = 0.6;

/// A recorded scene, with the part of the window that each of its commands can affect.
pub(crate) struct Frame {
    commands: Vec<RenderCommand>,
    /// For a command that opens a layer, the part that its content affects
    bounds: Vec<Rect>,
    /// For a command that opens a layer, the index of the command that closes it
    ends: Vec<usize>,
    /// The bounds of layers that can only be drawn as a whole, as pixels in them depend on others
    indivisible: Vec<Rect>,
    /// The clips with a filter in them, in ascending order. vello_cpu cuts the content of filters
    /// in the wrong place if a clip around them is a rect.
    clips_with_filters: Vec<usize>,
    viewport: Rect,
}

struct OpenLayer {
    index: usize,
    /// What the content is clipped to
    clip: Rect,
    /// The union of the bounds of the content so far
    content: Rect,
    /// The bounds of the layer, if they don't follow from its content
    fixed_bounds: Option<Rect>,
}

/// An empty rect which is ignored by unions.
const EMPTY: Rect = Rect::new(
    f64::INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
);

fn is_empty(rect: Rect) -> bool {
    // Also true if any coordinate isn't a number
    !(rect.x1 > rect.x0 && rect.y1 > rect.y0)
}

fn union(a: Rect, b: Rect) -> Rect {
    match (is_empty(a), is_empty(b)) {
        (true, _) => b,
        (_, true) => a,
        _ => a.union(b),
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    if is_empty(a) || is_empty(b) || !a.overlaps(b) {
        EMPTY
    } else {
        a.intersect(b)
    }
}

impl Frame {
    pub(crate) fn new(scene: Scene, width: u32, height: u32) -> Self {
        let commands = scene.commands;
        let viewport = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
        let mut frame = Self {
            bounds: vec![EMPTY; commands.len()],
            ends: Vec::new(),
            indivisible: Vec::new(),
            clips_with_filters: Vec::new(),
            commands,
            viewport,
        };
        frame.ends = (0..frame.commands.len()).collect();

        let mut layers: Vec<OpenLayer> = Vec::new();
        for index in 0..frame.commands.len() {
            let clip = layers.last().map_or(viewport, |layer| layer.clip);
            if let RenderCommand::PushLayer(cmd) = &frame.commands[index]
                && cmd.filter.is_some()
            {
                let around = layers.iter().map(|layer| layer.index);
                frame.clips_with_filters.extend(around);
            }
            let mut open = |own_clip: Rect, fixed_bounds: Option<Rect>| {
                layers.push(OpenLayer {
                    index,
                    clip: intersect(clip, own_clip),
                    content: EMPTY,
                    fixed_bounds,
                });
            };
            match &frame.commands[index] {
                RenderCommand::PushLayer(cmd) => {
                    let own_clip = path_bounds(cmd.transform, &cmd.clip);
                    if cmd.filter.is_some() || cmd.backdrop_filter.is_some() {
                        // Filters can move content, also out of the clip of the layer.
                        frame.indivisible.push(clip);
                        open(clip, Some(clip));
                    } else if affects_only_its_content(cmd.blend) {
                        open(own_clip, None);
                    } else {
                        // How far such a layer reaches depends on the renderer.
                        frame.indivisible.push(clip);
                        open(own_clip, Some(clip));
                    }
                }
                RenderCommand::PushClipLayer(cmd) => {
                    open(path_bounds(cmd.transform, &cmd.clip), None);
                }
                // This also removes what is outside of the clip.
                RenderCommand::PushMaskLayer(cmd) => {
                    open(path_bounds(cmd.transform, &cmd.clip), Some(clip));
                }
                RenderCommand::PopLayer => {
                    if let Some(layer) = layers.pop() {
                        frame.close(layer, index, &mut layers);
                    }
                }
                command => {
                    let bounds = intersect(clip, draw_bounds(command));
                    frame.bounds[index] = bounds;
                    if let Some(layer) = layers.last_mut() {
                        layer.content = union(layer.content, bounds);
                    }
                }
            }
        }
        while let Some(layer) = layers.pop() {
            let end = frame.commands.len() - 1;
            frame.close(layer, end, &mut layers);
        }
        frame.clips_with_filters.sort_unstable();
        frame.clips_with_filters.dedup();
        frame
    }

    fn close(&mut self, layer: OpenLayer, end: usize, parents: &mut [OpenLayer]) {
        let bounds = layer.fixed_bounds.unwrap_or(layer.content);
        self.bounds[layer.index] = bounds;
        self.ends[layer.index] = end;
        if let Some(parent) = parents.last_mut() {
            parent.content = union(parent.content, bounds);
        }
    }

    pub(crate) fn viewport(&self) -> Rect {
        self.viewport
    }

    /// The parts of the window that differ from `previous`.
    pub(crate) fn damage_since(&self, previous: &Self) -> Damage {
        let mut damage = Damage::none(self.viewport);
        if self.viewport != previous.viewport {
            damage.add_all();
            return damage;
        }

        let (old, new) = (&previous.commands, &self.commands);
        let start = old
            .iter()
            .zip(new)
            .take_while(|(old, new)| is_same(old, new))
            .count();
        let same_at_end = old[start..]
            .iter()
            .rev()
            .zip(new[start..].iter().rev())
            .take_while(|(old, new)| is_same(old, new))
            .count();
        let old_range = start..old.len() - same_at_end;
        let new_range = start..new.len() - same_at_end;

        let same_structure = old_range.len() == new_range.len()
            && old_range
                .clone()
                .zip(new_range.clone())
                .all(|(a, b)| nesting(&old[a]) == nesting(&new[b]));
        if same_structure {
            for (a, b) in old_range.zip(new_range) {
                if !is_same(&old[a], &new[b]) {
                    damage.add(previous.bounds[a]);
                    damage.add(self.bounds[b]);
                }
            }
        } else if layers_after(&old[old_range.clone()]) == layers_after(&new[new_range.clone()]) {
            for index in old_range {
                damage.add(previous.bounds[index]);
            }
            for index in new_range {
                damage.add(self.bounds[index]);
            }
        } else {
            // The commands at the end are in other layers than before.
            damage.add_all();
        }

        damage.include_whole(&previous.indivisible);
        damage.include_whole(&self.indivisible);
        damage
    }

    /// Make sure that layers that can only be drawn as a whole aren't drawn in part.
    pub(crate) fn include_whole_layers(&self, damage: &mut Damage) {
        damage.include_whole(&self.indivisible);
    }

    /// Draw the commands that affect `rect`, which ends up at the origin of `painter`.
    pub(crate) fn draw(&self, painter: &mut impl PaintScene, rect: Rect) {
        let offset = Affine::translate(-rect.origin().to_vec2());
        let mut index = 0;
        while index < self.commands.len() {
            let command = &self.commands[index];
            if is_empty(intersect(self.bounds[index], rect))
                && !matches!(command, RenderCommand::PopLayer)
            {
                index = self.ends[index] + 1;
                continue;
            }
            let has_filter = self.clips_with_filters.binary_search(&index).is_ok();
            draw_command(painter, command, offset, !has_filter);
            index += 1;
        }
    }
}

/// How `command` changes the depth of the layers.
fn nesting(command: &RenderCommand) -> i32 {
    match command {
        RenderCommand::PushLayer(_)
        | RenderCommand::PushClipLayer(_)
        | RenderCommand::PushMaskLayer(_) => 1,
        RenderCommand::PopLayer => -1,
        _ => 0,
    }
}

/// How many of the layers that are open before `commands` are closed after them, and how many
/// others are open then.
fn layers_after(commands: &[RenderCommand]) -> (i32, i32) {
    let mut depth = 0;
    let mut closed = 0;
    for command in commands {
        depth += nesting(command);
        closed = closed.max(-depth);
    }
    (closed, depth + closed)
}

fn is_same(a: &RenderCommand, b: &RenderCommand) -> bool {
    if let (RenderCommand::Fill(a), RenderCommand::Fill(b)) = (a, b)
        && let (Paint::Pattern(a_pattern), Paint::Pattern(b_pattern)) = (&a.brush, &b.brush)
    {
        // Patterns that were created separately are never equal, whatever they contain.
        return a.fill == b.fill
            && a.transform == b.transform
            && a.brush_transform == b.brush_transform
            && a.anti_aliasing == b.anti_aliasing
            && a.shape == b.shape
            && a_pattern.tile() == b_pattern.tile()
            && a_pattern.scene() == b_pattern.scene();
    }
    // Resources can change without their id changing.
    if has_resource(a) {
        return false;
    }
    a == b
}

fn has_resource(command: &RenderCommand) -> bool {
    let brush = match command {
        RenderCommand::Fill(cmd) => &cmd.brush,
        RenderCommand::Stroke(cmd) => &cmd.brush,
        RenderCommand::GlyphRun(cmd) => &cmd.brush,
        _ => return false,
    };
    matches!(brush, Paint::Resource(_) | Paint::Custom(_))
}

fn affects_only_its_content(blend: BlendMode) -> bool {
    matches!(
        blend.compose,
        Compose::SrcOver
            | Compose::DestOver
            | Compose::SrcAtop
            | Compose::Plus
            | Compose::PlusLighter
    )
}

/// The bounds of `rect` once transformed, with a margin for anti-aliased edges.
fn transformed(transform: Affine, rect: Rect) -> Rect {
    let bounds = transform.transform_rect_bbox(rect).inflate(1.0, 1.0);
    if bounds.is_finite() {
        bounds
    } else {
        Rect::new(-1e9, -1e9, 1e9, 1e9)
    }
}

fn path_bounds(transform: Affine, path: &BezPath) -> Rect {
    if path.elements().is_empty() {
        return EMPTY;
    }
    transformed(transform, path.control_box())
}

/// How far a stroke reaches from the line itself.
fn stroke_reach(style: &Stroke) -> f64 {
    let half = style.width / 2.0;
    match style.join {
        Join::Miter => half * style.miter_limit.max(std::f64::consts::SQRT_2),
        _ => half * std::f64::consts::SQRT_2,
    }
}

fn draw_bounds(command: &RenderCommand) -> Rect {
    match command {
        RenderCommand::Fill(cmd) => path_bounds(cmd.transform, &cmd.shape),
        RenderCommand::Stroke(cmd) => {
            if cmd.shape.elements().is_empty() {
                return EMPTY;
            }
            let reach = stroke_reach(&cmd.style);
            let bounds = cmd.shape.control_box().inflate(reach, reach);
            transformed(cmd.transform, bounds)
        }
        RenderCommand::GlyphRun(cmd) => {
            let mut origins: Option<Rect> = None;
            for glyph in &cmd.glyphs {
                let origin = Point::new(f64::from(glyph.x), f64::from(glyph.y));
                origins = Some(match origins {
                    Some(origins) => origins.union_pt(origin),
                    None => Rect::from_points(origin, origin),
                });
            }
            let Some(origins) = origins else {
                return EMPTY;
            };

            let size = f64::from(cmd.font_size);
            // Fonts can have glyphs that are larger than they say.
            let mut glyph = Rect::new(-size, -1.5 * size, 2.0 * size, size);
            let font =
                skrifa::FontRef::from_index(cmd.font_data.data.as_ref(), cmd.font_data.index);
            if let Ok(font) = font {
                let metrics = font.metrics(
                    skrifa::instance::Size::new(cmd.font_size),
                    skrifa::instance::LocationRef::default(),
                );
                if let Some(bounds) = metrics.bounds {
                    glyph = glyph.union(Rect::new(
                        f64::from(bounds.x_min),
                        -f64::from(bounds.y_max),
                        f64::from(bounds.x_max),
                        -f64::from(bounds.y_min),
                    ));
                }
            }
            let mut reach = cmd.embolden.x.abs().max(cmd.embolden.y.abs()) + 1.0;
            if let Style::Stroke(style) = &cmd.style {
                reach += stroke_reach(style);
            }
            let glyph = glyph.inflate(reach, reach);
            let glyph = cmd
                .glyph_transform
                .map_or(glyph, |transform| transform.transform_rect_bbox(glyph));
            let bounds = Rect::new(
                origins.x0 + glyph.x0,
                origins.y0 + glyph.y0,
                origins.x1 + glyph.x1,
                origins.y1 + glyph.y1,
            );
            transformed(cmd.transform, bounds)
        }
        RenderCommand::BoxShadow(cmd) => {
            let shape = cmd.box_shape.bounding_box();
            let bounds = if matches!(cmd.kind, BoxShadowKind::Inset) {
                shape
            } else {
                // A gaussian is negligible beyond three standard deviations.
                let reach = (cmd.spread + 3.0 * cmd.std_dev.abs()).max(0.0) + 1.0;
                shape.union((shape + cmd.offset).inflate(reach, reach))
            };
            transformed(cmd.transform, bounds)
        }
        RenderCommand::PushLayer(_)
        | RenderCommand::PushClipLayer(_)
        | RenderCommand::PushMaskLayer(_)
        | RenderCommand::PopLayer => EMPTY,
    }
}

/// The rect that `path` consists of, if it is one. Recording turns shapes into paths, but
/// rasterizers are faster with rects.
fn as_rect(path: &BezPath) -> Option<Rect> {
    let [
        PathEl::MoveTo(a),
        PathEl::LineTo(b),
        PathEl::LineTo(c),
        PathEl::LineTo(d),
        PathEl::ClosePath,
    ] = *path.elements()
    else {
        return None;
    };
    (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x && a.x <= b.x && a.y <= d.y)
        .then(|| Rect::new(a.x, a.y, c.x, c.y))
}

fn draw_command(
    painter: &mut impl PaintScene,
    command: &RenderCommand,
    offset: Affine,
    can_clip_to_rect: bool,
) {
    match command {
        RenderCommand::PushLayer(cmd) => painter.push_layer(
            cmd.fill,
            cmd.blend,
            cmd.alpha,
            offset * cmd.transform,
            &cmd.clip,
            cmd.filter.clone(),
            cmd.backdrop_filter.clone(),
        ),
        RenderCommand::PushClipLayer(cmd) => {
            match as_rect(&cmd.clip).filter(|_| can_clip_to_rect) {
                Some(rect) => painter.push_clip_layer(cmd.fill, offset * cmd.transform, &rect),
                None => painter.push_clip_layer(cmd.fill, offset * cmd.transform, &cmd.clip),
            }
        }
        RenderCommand::PushMaskLayer(cmd) => match as_rect(&cmd.clip) {
            Some(rect) => {
                painter.push_mask_layer(cmd.fill, cmd.mode, offset * cmd.transform, &rect)
            }
            None => painter.push_mask_layer(cmd.fill, cmd.mode, offset * cmd.transform, &cmd.clip),
        },
        RenderCommand::PopLayer => painter.pop_layer(),
        RenderCommand::Fill(cmd) => {
            let transform = offset * cmd.transform;
            match as_rect(&cmd.shape) {
                Some(rect) => painter.fill(
                    cmd.fill,
                    transform,
                    cmd.brush.as_ref(),
                    cmd.brush_transform,
                    &rect,
                    cmd.anti_aliasing,
                ),
                None => painter.fill(
                    cmd.fill,
                    transform,
                    cmd.brush.as_ref(),
                    cmd.brush_transform,
                    &cmd.shape,
                    cmd.anti_aliasing,
                ),
            }
        }
        RenderCommand::Stroke(cmd) => painter.stroke(
            &cmd.style,
            offset * cmd.transform,
            cmd.brush.as_ref(),
            cmd.brush_transform,
            &cmd.shape,
            cmd.anti_aliasing,
        ),
        RenderCommand::GlyphRun(cmd) => painter.draw_glyphs(
            &cmd.font_data,
            cmd.font_size,
            cmd.pixel_snap,
            &cmd.normalized_coords,
            cmd.embolden,
            &cmd.style,
            cmd.brush.as_ref(),
            cmd.brush_alpha,
            offset * cmd.transform,
            cmd.glyph_transform,
            cmd.glyphs.iter().copied(),
            cmd.anti_aliasing,
        ),
        RenderCommand::BoxShadow(cmd) => painter.draw_box_shadow(
            offset * cmd.transform,
            &cmd.box_shape,
            cmd.offset,
            cmd.spread,
            cmd.std_dev,
            cmd.color,
            cmd.kind,
        ),
    }
}

/// A few rects, in whole pixels, that cover what needs to be redrawn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Damage {
    rects: Vec<Rect>,
    viewport: Rect,
}

impl Damage {
    pub(crate) fn none(viewport: Rect) -> Self {
        Self {
            rects: Vec::new(),
            viewport,
        }
    }

    pub(crate) fn all(viewport: Rect) -> Self {
        let mut damage = Self::none(viewport);
        damage.add_all();
        damage
    }

    pub(crate) fn rects(&self) -> &[Rect] {
        &self.rects
    }

    fn add_all(&mut self) {
        self.rects.clear();
        if !is_empty(self.viewport) {
            self.rects.push(self.viewport);
        }
    }

    pub(crate) fn add(&mut self, rect: Rect) {
        let rect = intersect(rect, self.viewport);
        if is_empty(rect) {
            return;
        }
        let align_down = |value: f64| (value / ALIGNMENT).floor() * ALIGNMENT;
        let align_up = |value: f64| (value / ALIGNMENT).ceil() * ALIGNMENT;
        let mut rect = intersect(
            Rect::new(
                align_down(rect.x0),
                align_down(rect.y0),
                align_up(rect.x1),
                align_up(rect.y1),
            ),
            self.viewport,
        );

        // Merge it with the others, as long as that is worthwhile.
        loop {
            let waste = |other: &Rect| {
                let overlap = intersect(rect, *other);
                let overlap = if is_empty(overlap) {
                    0.0
                } else {
                    overlap.area()
                };
                rect.union(*other).area() - (rect.area() + other.area() - overlap)
            };
            let best = (0..self.rects.len())
                .map(|index| (index, waste(&self.rects[index])))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match best {
                Some((index, waste)) if waste <= MERGE_WASTE || self.rects.len() >= MAX_RECTS => {
                    rect = rect.union(self.rects.swap_remove(index));
                }
                _ => break,
            }
        }
        self.rects.push(rect);

        let area: f64 = self.rects.iter().map(|rect| rect.area()).sum();
        if area > MAX_SHARE * self.viewport.area() {
            self.add_all();
        }
    }

    pub(crate) fn add_damage(&mut self, other: &Self) {
        for &rect in &other.rects {
            self.add(rect);
        }
    }

    /// Grow the rects so that they contain all of any of the `layers` that they overlap.
    fn include_whole(&mut self, layers: &[Rect]) {
        loop {
            let missing = layers.iter().copied().find(|&layer| {
                self.rects.iter().any(|rect| rect.overlaps(layer))
                    && !self.rects.iter().any(|rect| {
                        is_empty(intersect(layer, self.viewport))
                            || rect.contains_rect(intersect(layer, self.viewport))
                    })
            });
            let Some(mut layer) = missing else {
                return;
            };
            // Merge everything that overlaps it, whatever that wastes.
            self.rects.retain(|rect| {
                let overlaps = rect.overlaps(layer);
                if overlaps {
                    layer = layer.union(*rect);
                }
                !overlaps
            });
            self.add(layer);
        }
    }
}
