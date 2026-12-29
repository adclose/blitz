use anyrender::{AntiAliasing, GlyphPixelSnap, PaintScene};
use blitz_dom::CopyStyleGetters;
use blitz_dom::node::{InlineEdge, InlineEdgeLengths, TextBrush};
use blitz_dom::{BaseDocument, NodeId};
use kurbo::{Affine, Rect, RoundedRect, RoundedRectRadii, Shape};
use parley::{Affinity, Cursor, GlyphRun, Layout, Line, PositionedLayoutItem, Selection};
use peniko::Fill;
use smallvec::SmallVec;
use std::sync::Arc;
use style::computed_values::white_space_collapse::T as WhiteSpaceCollapse;
use style::properties::ComputedValues;
use style::values::computed::{
    BorderCornerRadius, BorderSideWidth, BorderStyle, CSSPixelLength, Color as StyloColor,
    NonNegativeLengthPercentage,
};

use crate::color::{Color, ToColorColor as _};
use crate::text_decorations::{
    DecorationRunGeometry, DecorationStackEntry, LineDecoration, ResolvedDecoration,
    ResolvedTextShadow, WinAscentCache, draw_line_text_shadows, flush_line_decorations,
    resolve_decoration_entry, text_fill_color,
};
use crate::{FONT_EMBOLDEN_ENABLED, SELECTION_COLOR};

/// The part of an inline element that is in one line
struct InlineFragment {
    node_id: NodeId,
    /// How many inline elements are around it
    depth: usize,
    x0: f64,
    x1: f64,
    /// The top and bottom of its text
    y: Option<(f64, f64)>,
    /// Whether that is text right in it
    has_own_text: bool,
    has_start: bool,
    has_end: bool,
    /// Whether the borders of the element are drawn
    has_borders: bool,
}

/// Draw the backgrounds and borders of inline elements (e.g. `<span style="background: ...">`).
///
/// Each glyph run carries the node id of the innermost inline element it belongs to (via its
/// brush), and the starts and ends of elements are boxes. What belongs to an element in a line
/// makes up a rectangle, which has the height of its font.
///
/// The inline root's own background is painted separately (as a normal block box).
///
/// `draw_background` draws those that have images or are clipped to text.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_inline_backgrounds<'a, S: PaintScene>(
    scene: &mut S,
    lines: impl Iterator<Item = Line<'a, TextBrush>>,
    doc: &BaseDocument,
    transform: Affine,
    scale: f64,
    inline_root_id: NodeId,
    text_layout: &blitz_dom::node::TextLayout,
    draw_background: impl Fn(&mut S, &InlineBox),
) {
    let has_borders = !text_layout.is_bidi;
    let mut fragments: Vec<InlineFragment> = Vec::new();
    for line in lines {
        fragments.clear();
        let mut line_end = LineEnd::default();
        let mut edges: SmallVec<[(NodeId, InlineEdge); 4]> = SmallVec::new();
        // Adds something to the elements that it is in.
        let mut add = |innermost: NodeId, x0: f64, x1: f64, y: Option<(f64, f64)>| {
            let mut chain: SmallVec<[NodeId; 4]> = SmallVec::new();
            let mut next = Some(innermost);
            while let Some(id) = next.filter(|id| *id != inline_root_id) {
                chain.push(id);
                next = doc.get_node(id).and_then(|node| node.flat_parent());
            }
            for (index, node_id) in chain.iter().copied().enumerate() {
                if !doc
                    .get_node(node_id)
                    .is_some_and(|it| has_inline_decoration(it, has_borders))
                {
                    continue;
                }
                let fragment = match fragments.iter_mut().find(|it| it.node_id == node_id) {
                    Some(fragment) => fragment,
                    None => {
                        fragments.push(InlineFragment {
                            node_id,
                            depth: chain.len() - index,
                            x0,
                            x1,
                            y: None,
                            has_own_text: false,
                            has_start: false,
                            has_end: false,
                            has_borders,
                        });
                        fragments.last_mut().unwrap()
                    }
                };
                fragment.x0 = fragment.x0.min(x0);
                fragment.x1 = fragment.x1.max(x1);
                // Its own text counts, and that of others only if it has none.
                if index == 0 || fragment.y.is_none() {
                    let height =
                        |y: Option<(f64, f64)>| y.map_or(0.0, |(top, bottom)| bottom - top);
                    // Small capitals don't make it less tall.
                    if index > 0 || !fragment.has_own_text || height(y) > height(fragment.y) {
                        fragment.y = y.or(fragment.y);
                    }
                    fragment.has_own_text |= index == 0 && y.is_some();
                }
            }
        };
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(run) => {
                    let metrics = run.run().font_metrics();
                    let baseline = f64::from(run.baseline());
                    let y = (
                        baseline - f64::from(metrics.ascent),
                        baseline + f64::from(metrics.descent),
                    );
                    let (x0, x1) = line_end.add(&run);
                    add(run.style().brush.id, x0, x1, Some(y));
                }
                PositionedLayoutItem::InlineBox(inline_box) => {
                    let (x0, x1) = (
                        f64::from(inline_box.x),
                        f64::from(inline_box.x + inline_box.width),
                    );
                    match InlineEdge::of_box(inline_box.id) {
                        Some((node_id, edge)) => {
                            let node = doc.get_node(node_id);
                            let style = node.and_then(|node| node.primary_styles());
                            let lengths = style.map(|style| InlineEdgeLengths::new(&style, edge));
                            let margin = f64::from(lengths.unwrap_or_default().margin.max(0.0));
                            let margin = (margin * scale).min(x1 - x0);
                            let is_start = edge == InlineEdge::Start;
                            if is_start {
                                add(node_id, x0 + margin, x1, None);
                            } else {
                                add(node_id, x0, x1 - margin, None);
                            }
                            if let Some(parent) = node.and_then(|node| node.flat_parent()) {
                                add(parent, x0, x1, None);
                            }
                            edges.push((node_id, edge));
                        }
                        None => {
                            let node = doc.get_node(NodeId::from_u64(inline_box.id));
                            if let Some(parent) = node.and_then(|node| node.flat_parent()) {
                                add(parent, x0, x1, None);
                            }
                        }
                    }
                }
            }
        }
        for (node_id, edge) in edges {
            if let Some(fragment) = fragments.iter_mut().find(|it| it.node_id == node_id) {
                fragment.has_start |= edge == InlineEdge::Start;
                fragment.has_end |= edge == InlineEdge::End;
            }
        }
        fragments.sort_by_key(|fragment| fragment.depth);
        let line_metrics = line.metrics();
        let line_y = (
            f64::from(line_metrics.block_min_coord),
            f64::from(line_metrics.block_max_coord),
        );
        for fragment in &mut fragments {
            line_end.cut(doc, &text_layout.text, &line, fragment.x0, &mut fragment.x1);
        }
        for fragment in &fragments {
            let (y0, y1) = fragment.y.unwrap_or(line_y);
            let content = Rect::new(fragment.x0, y0, fragment.x1, y1);
            let node = doc.get_node(fragment.node_id);
            let shift = node.map_or(taffy::Point::ZERO, |node| text_layout.shift_of(node));
            let shift = kurbo::Vec2::new(f64::from(shift.x), f64::from(shift.y)) * scale;
            let content = content + shift;
            draw_inline_fragment(
                scene,
                doc,
                transform,
                scale,
                inline_root_id,
                fragment,
                content,
                &draw_background,
            );
        }
    }
}

/// The part of an inline element in one line
pub(crate) struct InlineBox {
    pub(crate) node_id: NodeId,
    /// The border box in device pixels
    pub(crate) outer: Rect,
    pub(crate) border: kurbo::Insets,
    pub(crate) radii: crate::kurbo_css::NonUniformRoundedRectRadii,
    pub(crate) opacity: f32,
}

/// Whether a background is more than a color
fn has_special_background(style: &style::properties::ComputedValues) -> bool {
    use style::computed_values::background_clip::single_value::T as BackgroundClip;
    use style::values::generics::image::GenericImage;

    let background = style.get_background();
    let images = &background.background_image.0;
    let clips = &background.background_clip.0;
    images
        .iter()
        .any(|image| !matches!(image, GenericImage::None))
        || clips.contains(&BackgroundClip::Text)
}

/// Blocks draw their own, also if the text is in an anonymous box inside of them.
fn has_inline_decoration(node: &blitz_dom::Node, has_borders: bool) -> bool {
    node.is_non_atomic_inline()
        && node.primary_styles().is_some_and(|style| {
            let border = style.get_border();
            style.get_background().background_color != StyloColor::TRANSPARENT_BLACK
                || has_special_background(&style)
                || has_borders
                    && [
                        (border.border_top_style, &border.border_top_width),
                        (border.border_right_style, &border.border_right_width),
                        (border.border_bottom_style, &border.border_bottom_width),
                        (border.border_left_style, &border.border_left_width),
                    ]
                    .iter()
                    .any(|(style, width)| !style.none_or_hidden() && width.0.to_f32_px() > 0.0)
        })
}

/// `content` goes from the left to the right border, but only has the height of the text.
#[allow(clippy::too_many_arguments)]
fn draw_inline_fragment<S: PaintScene>(
    scene: &mut S,
    doc: &BaseDocument,
    transform: Affine,
    scale: f64,
    inline_root_id: NodeId,
    fragment: &InlineFragment,
    content: Rect,
    draw_background: &impl Fn(&mut S, &InlineBox),
) {
    use style::computed_values::visibility::T as Visibility;

    let styles = doc.get_node(fragment.node_id);
    let Some(styles) = styles.and_then(|node| node.primary_styles()) else {
        return;
    };
    if styles.clone_visibility() != Visibility::Visible {
        return;
    }
    let current_color = styles.clone_color();
    let opacity = inline_opacity(doc, fragment.node_id, inline_root_id);
    let resolve = |color: &StyloColor| {
        let color = color.resolve_to_absolute(&current_color).as_srgb_color();
        color.multiply_alpha(opacity)
    };

    let border = styles.get_border();
    let zero = CSSPixelLength::new(0.0);
    let padding = |length: &NonNegativeLengthPercentage| f64::from(length.0.resolve(zero).px());
    // Only the first fragment of an element has a border at its start, and the last at its end.
    let is_ltr = styles.writing_mode.is_bidi_ltr();
    let (has_left, has_right) = if is_ltr {
        (fragment.has_start, fragment.has_end)
    } else {
        (fragment.has_end, fragment.has_start)
    };
    let width = |style: BorderStyle, au: &BorderSideWidth, is_shown: bool| {
        let is_shown = is_shown && fragment.has_borders && !style.none_or_hidden();
        if is_shown {
            f64::from(au.0.to_f32_px()) * scale
        } else {
            0.0
        }
    };
    let top = width(border.border_top_style, &border.border_top_width, true);
    let bottom = width(
        border.border_bottom_style,
        &border.border_bottom_width,
        true,
    );
    let left = width(
        border.border_left_style,
        &border.border_left_width,
        has_left,
    );
    let right = width(
        border.border_right_style,
        &border.border_right_width,
        has_right,
    );
    let outer = Rect::new(
        content.x0,
        content.y0 - padding(&styles.get_padding().padding_top) * scale - top,
        content.x1,
        content.y1 + padding(&styles.get_padding().padding_bottom) * scale + bottom,
    );
    if outer.width() <= 0.0 || outer.height() <= 0.0 {
        return;
    }

    let resolve_width = CSSPixelLength::new((outer.width() / scale) as f32);
    let max_radius = outer.width().min(outer.height()) / 2.0;
    let radius = |radius: &BorderCornerRadius, is_shown: bool| {
        if is_shown {
            let radius = f64::from(radius.0.width.0.resolve(resolve_width).px());
            (radius * scale).min(max_radius)
        } else {
            0.0
        }
    };
    let radii = RoundedRectRadii::new(
        radius(&border.border_top_left_radius, has_left),
        radius(&border.border_top_right_radius, has_right),
        radius(&border.border_bottom_right_radius, has_right),
        radius(&border.border_bottom_left_radius, has_left),
    );
    let shape = RoundedRect::from_rect(outer, radii);

    let background = resolve(&styles.get_background().background_color);
    if has_special_background(&styles) {
        let border = kurbo::Insets::new(left, top, right, bottom);
        let radii = crate::kurbo_css::NonUniformRoundedRectRadii {
            top_left: kurbo::Vec2::new(radii.top_left, radii.top_left),
            top_right: kurbo::Vec2::new(radii.top_right, radii.top_right),
            bottom_right: kurbo::Vec2::new(radii.bottom_right, radii.bottom_right),
            bottom_left: kurbo::Vec2::new(radii.bottom_left, radii.bottom_left),
        };
        let inline_box = InlineBox {
            node_id: fragment.node_id,
            outer,
            border,
            radii,
            opacity,
        };
        draw_background(scene, &inline_box);
    } else if background.components[3] > 0.0 {
        let aa = AntiAliasing::Enabled;
        scene.fill(Fill::NonZero, transform, background, None, &shape, aa);
    }

    let sides = [
        (top, &border.border_top_color),
        (right, &border.border_right_color),
        (bottom, &border.border_bottom_color),
        (left, &border.border_left_color),
    ]
    .map(|(width, color)| (width > 0.0, resolve(color)));
    let inner = Rect::new(
        outer.x0 + left,
        outer.y0 + top,
        outer.x1 - right,
        outer.y1 - bottom,
    );
    if sides.iter().all(|side| *side == sides[0]) {
        if !sides[0].0 {
            return;
        }
        // All around in one color
        let shrink = |radius: f64, by: f64| (radius - by).max(0.0);
        let inner_radii = RoundedRectRadii::new(
            shrink(radii.top_left, top.max(left)),
            shrink(radii.top_right, top.max(right)),
            shrink(radii.bottom_right, bottom.max(right)),
            shrink(radii.bottom_left, bottom.max(left)),
        );
        let mut path = shape.to_path(0.1);
        path.extend(RoundedRect::from_rect(inner, inner_radii).to_path(0.1));
        let aa = AntiAliasing::Enabled;
        scene.fill(Fill::EvenOdd, transform, sides[0].1, None, &path, aa);
        return;
    }
    let areas = [
        Rect::new(outer.x0, outer.y0, outer.x1, inner.y0),
        Rect::new(inner.x1, inner.y0, outer.x1, inner.y1),
        Rect::new(outer.x0, inner.y1, outer.x1, outer.y1),
        Rect::new(outer.x0, inner.y0, inner.x0, inner.y1),
    ];
    for ((is_drawn, color), area) in sides.into_iter().zip(areas) {
        if is_drawn && color.components[3] > 0.0 {
            let aa = AntiAliasing::Enabled;
            scene.fill(Fill::NonZero, transform, color, None, &area, aa);
        }
    }
}

/// The combined `opacity` of `node_id` and its inline ancestors, without the inline
/// root, whose opacity is a paint layer.
fn inline_opacity(doc: &BaseDocument, node_id: NodeId, inline_root_id: NodeId) -> f32 {
    let mut opacity = 1.0;
    let mut walk_id = Some(node_id);
    while let Some(id) = walk_id.filter(|&id| id != inline_root_id) {
        let Some(node) = doc.get_node(id) else { break };
        if let Some(styles) = node.primary_styles() {
            opacity *= styles.get_effects().opacity;
        }
        walk_id = node.flat_parent();
    }
    opacity
}

/// Per glyph run values recorded while walking a line, so the line can be painted in
/// passes (shadows beneath, then glyphs) without re-resolving styles.
pub(crate) struct RunRecord {
    pub(crate) fill_color: Color,
    pub(crate) shadows: Option<Arc<[ResolvedTextShadow]>>,
    /// How far `position: relative` moves it
    pub(crate) shift: kurbo::Vec2,
}

/// Reusable scratch storage for drawing text across all inline formatting contexts in a
/// document. The vectors are cleared between uses without releasing their allocations.
#[derive(Default)]
pub(crate) struct DrawTextContext {
    stack: Vec<DecorationStackEntry>,
    path_scratch: Vec<NodeId>,
    deco_boxes: Vec<LineDecoration>,
    run_records: Vec<RunRecord>,
    win_ascent_ratios: WinAscentCache,
}

#[derive(Clone, Copy)]
pub(crate) struct TextPaintOptions<'a> {
    /// The text of the layout, to find lines that end with a soft hyphen
    pub text: &'a str,
    /// The elements that `position: relative` moves, and how far in CSS pixels
    pub shifts: &'a [(NodeId, taffy::Point<f32>)],
    pub scale: f64,
    pub brush_override: Option<Color>,
    pub hint: bool,
    pub ellipsis: Option<EllipsisOptions>,
    /// The style of the first line, if it has another one
    pub first_line: Option<&'a ComputedValues>,
}

/// Which lines of a text end with an ellipsis
#[derive(Clone, Copy)]
pub(crate) struct EllipsisOptions {
    /// The room for each line, in device pixels
    pub width: f64,
    /// Whether that is about all lines that don't fit
    pub is_on_overflow: bool,
    /// The last line that is shown, although there are more
    pub last_line: Option<usize>,
}

pub(crate) fn stroke_text<'a>(
    scene: &mut impl PaintScene,
    lines: impl Iterator<Item = Line<'a, TextBrush>>,
    doc: &BaseDocument,
    transform: Affine,
    options: TextPaintOptions,
    inline_root_id: NodeId,
    context: &mut DrawTextContext,
) {
    let TextPaintOptions {
        scale,
        brush_override,
        hint,
        ellipsis,
        shifts,
        text,
        first_line,
    } = options;
    let DrawTextContext {
        stack,
        path_scratch,
        deco_boxes,
        run_records,
        win_ascent_ratios,
    } = context;
    stack.clear();
    path_scratch.clear();
    deco_boxes.clear();
    run_records.clear();

    // Persistent stack mirroring the ancestor path (inline root -> current run's
    // node) as we walk the runs. The `text-decoration-*` properties are *not*
    // inherited; instead a decoration set on an ancestor is propagated to the
    // descendant text it wraps. Rather than re-resolving styles for the whole
    // ancestor chain on every run, we cache each node's resolved values here and,
    // for each run, only resolve styles for the nodes newly descended into (popping
    // as we ascend). `path_scratch` is a reusable buffer for the run's node path.
    for (line_index, line) in lines.enumerate() {
        let is_last_shown = ellipsis.is_some_and(|it| it.last_line == Some(line_index));
        if line_index > 0 && ellipsis.is_some_and(|it| it.last_line == Some(line_index - 1)) {
            break;
        }
        // Decorations accumulated for this line, keyed by decorating box, so each box is
        // painted once (spanning all its runs) using its own font — matching Firefox, which
        // draws one decoration per box rather than one stepped segment per differently-sized
        // run. Clearing preserves the allocation for the next line and inline context.
        let mut line_end = LineEnd::default();
        deco_boxes.clear();
        run_records.clear();
        let mut line_has_shadows = false;
        // The underline of the text an input method is composing on this line, spanning its runs.
        let mut composing: Option<LineDecoration> = None;

        // Pass 1: resolve styles for every glyph run on the line (recording the values
        // needed to paint it) and accumulate decorations. Painting is deferred so text
        // shadows can be drawn beneath *all* of the line's text and decorations.
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let font = run.font();
            let font_size = run.font_size();
            let metrics = run.font_metrics();
            let style = glyph_run.style();

            let css_font_size = font_size as f64 / scale;

            // Reconcile the stack with this run's ancestor path. Build the path
            // (inline root -> run node), keep the shared prefix already on the stack,
            // pop the rest, and resolve styles only for the newly-descended nodes.
            path_scratch.clear();
            let mut walk_id = Some(style.brush.id);
            while let Some(node_id) = walk_id {
                path_scratch.push(node_id);
                if node_id == inline_root_id {
                    break;
                }
                walk_id = doc.get_node(node_id).and_then(|node| node.flat_parent());
            }
            path_scratch.reverse();

            let shared = stack
                .iter()
                .zip(path_scratch.iter())
                .take_while(|(entry, node_id)| entry.node_id == **node_id)
                .count();
            stack.truncate(shared);
            for &node_id in &path_scratch[shared..] {
                let mut entry = resolve_decoration_entry(doc, node_id, stack.last(), scale);
                entry.opacity = match stack.last() {
                    _ if node_id == inline_root_id => 1.0,
                    Some(parent) => parent.opacity * entry.opacity,
                    None => entry.opacity,
                };
                entry.shift = match shifts.iter().find(|(id, _)| *id == node_id) {
                    Some((_, shift)) => {
                        kurbo::Vec2::new(f64::from(shift.x), f64::from(shift.y)) * scale
                    }
                    None => stack
                        .last()
                        .map_or(kurbo::Vec2::ZERO, |parent| parent.shift),
                };
                if entry.opacity < 1.0 {
                    entry.fill_color = entry.fill_color.multiply_alpha(entry.opacity);
                    if let Some(deco) = entry.decoration.as_mut() {
                        deco.color = deco.color.multiply_alpha(entry.opacity);
                    }
                    if let Some(shadows) = &entry.text_shadows {
                        entry.text_shadows =
                            Some(ResolvedTextShadow::with_opacity(shadows, entry.opacity));
                    }
                }
                stack.push(entry);
            }

            // The glyph colour and `text-shadow` come from the run's own node (the stack
            // top): both inherit, so the innermost inline element already carries the
            // right values. Shadows are not part of a `background-clip: text` mask, so
            // they are dropped when the brush is overridden.
            let (fill_color, shadows, shift) = stack
                .last()
                .map(|e| (e.fill_color, e.text_shadows.clone(), e.shift))
                .unwrap_or((Color::BLACK, None, kurbo::Vec2::ZERO));
            let first_line_color = first_line.filter(|_| line_index == 0).and_then(|style| {
                // What has a color of its own doesn't inherit that of the line.
                let inherits = stack
                    .first()
                    .is_some_and(|root| root.fill_color == fill_color);
                inherits.then(|| text_fill_color(style))
            });
            let fill_color = brush_override.or(first_line_color).unwrap_or(fill_color);
            let shadows = shadows.filter(|_| brush_override.is_none());
            line_has_shadows |= shadows.is_some();
            run_records.push(RunRecord {
                fill_color,
                shadows,
                shift,
            });

            // Accumulate this run's contribution to each decorating box on its ancestor
            // path. The decoration is drawn once per box after the whole line has been
            // walked (see `flush_line_decorations`), so mixed font sizes within a box
            // produce a single straight line rather than one stepped segment per run.
            let geometry = DecorationRunGeometry {
                baseline: glyph_run.baseline(),
                ascent: metrics.ascent,
                descent: metrics.descent,
                underline_offset: metrics.underline_offset,
                underline_size: metrics.underline_size,
                strikethrough_size: metrics.strikethrough_size,
                font: font.clone(),
                font_size,
                css_font_size,
            };
            let run_node_id = style.brush.id;
            let (run_x0, run_x1) = line_end.add(&glyph_run);

            for entry in stack.iter() {
                if entry.decoration.is_none() {
                    continue;
                }
                let idx = match deco_boxes.iter().position(|d| d.node_id == entry.node_id) {
                    Some(idx) => idx,
                    None => {
                        deco_boxes.push(LineDecoration {
                            node_id: entry.node_id,
                            deco: entry.decoration.clone().unwrap(),
                            shift: entry.shift,
                            min_x: f64::INFINITY,
                            max_x: f64::NEG_INFINITY,
                            own: None,
                            first: None,
                        });
                        deco_boxes.len() - 1
                    }
                };
                let acc = &mut deco_boxes[idx];
                acc.min_x = acc.min_x.min(run_x0);
                acc.max_x = acc.max_x.max(run_x1);
                if acc.first.is_none() {
                    acc.first = Some(geometry.clone());
                }
                // A run whose innermost node is the box itself is the box's own text, so
                // its font is the one Firefox positions and sizes the decoration with.
                let is_smaller = |own: &DecorationRunGeometry| font_size < own.font_size;
                if entry.node_id == run_node_id && !acc.own.as_ref().is_some_and(is_smaller) {
                    acc.own = Some(geometry.clone());
                }
            }

            // A text input's editor underlines the text an input method is composing.
            if style.underline.is_some() {
                let acc = composing.get_or_insert_with(|| LineDecoration {
                    node_id: run_node_id,
                    deco: ResolvedDecoration::composition_underline(fill_color),
                    shift,
                    min_x: f64::INFINITY,
                    max_x: f64::NEG_INFINITY,
                    own: None,
                    first: None,
                });
                acc.min_x = acc.min_x.min(run_x0);
                acc.max_x = acc.max_x.max(run_x1);
                acc.first.get_or_insert(geometry);
            }
        }

        for decoration in deco_boxes.iter_mut() {
            line_end.cut(
                doc,
                options.text,
                &line,
                decoration.min_x,
                &mut decoration.max_x,
            );
        }

        // Pass 2: text shadows, beneath all of the line's text and decorations.
        if line_has_shadows {
            draw_line_text_shadows(
                scene,
                &line,
                run_records,
                deco_boxes,
                win_ascent_ratios,
                transform,
                options,
                inline_root_id,
            );
        }

        // Pass 3: the glyphs themselves.
        let max_x = ellipsis.and_then(|ellipsis| {
            let metrics = line.metrics();
            let end = f64::from(metrics.offset + metrics.advance);
            // Some leeway for rounding
            let is_too_long = ellipsis.is_on_overflow && end > ellipsis.width + 0.5;
            (is_too_long || is_last_shown).then_some(ellipsis.width)
        });
        if let Some(max_x) = max_x {
            draw_with_ellipsis(scene, &line, run_records, transform, hint, max_x);
        } else {
            for (glyph_run, record) in glyph_runs(&line).zip(run_records.iter()) {
                let transform = transform.pre_translate(record.shift);
                draw_glyph_run(scene, &glyph_run, record.fill_color, transform, hint);
            }
        }

        let is_hyphenated = text
            .get(..line.text_range().end)
            .is_some_and(|text| text.ends_with('\u{ad}'));
        if is_hyphenated
            && let Some((glyph_run, record)) = glyph_runs(&line).zip(run_records.iter()).last()
        {
            let mut x = glyph_run.offset() + glyph_run.advance();
            let y = glyph_run.baseline();
            let glyphs = glyphs_of(&glyph_run, '-', 1);
            let glyphs = glyphs.into_iter().map(|(id, advance)| {
                let glyph = anyrender::Glyph { id, x, y };
                x += advance;
                glyph
            });
            let glyphs: SmallVec<[anyrender::Glyph; 3]> = glyphs.collect();
            let transform = transform.pre_translate(record.shift);
            let color = record.fill_color;
            draw_glyphs(
                scene,
                &glyph_run,
                glyphs.into_iter(),
                color,
                transform,
                hint,
            );
        }

        // Pass 4: decorations, on top of the glyphs.
        flush_line_decorations(
            scene,
            transform,
            options,
            deco_boxes,
            win_ascent_ratios,
            inline_root_id,
            line.metrics().baseline,
            None,
        );
        if let Some(composing) = composing {
            flush_line_decorations(
                scene,
                transform,
                options,
                std::slice::from_ref(&composing),
                win_ascent_ratios,
                inline_root_id,
                line.metrics().baseline,
                None,
            );
        }
    }
}

/// The glyph runs of a line, in order (matching the order of the recorded `RunRecord`s).
pub(crate) fn glyph_runs<'a, 'b>(
    line: &'b Line<'a, TextBrush>,
) -> impl Iterator<Item = GlyphRun<'a, TextBrush>> + 'b {
    line.items().filter_map(|item| match item {
        PositionedLayoutItem::GlyphRun(glyph_run) => Some(glyph_run),
        PositionedLayoutItem::InlineBox(_) => None,
    })
}

/// Draws what fits of a line, followed by an ellipsis.
fn draw_with_ellipsis(
    scene: &mut impl PaintScene,
    line: &Line<'_, TextBrush>,
    records: &[RunRecord],
    transform: Affine,
    hint: bool,
    max_x: f64,
) {
    let mut last = None;
    for (glyph_run, record) in glyph_runs(line).zip(records) {
        let color = record.fill_color;
        let transform = transform.pre_translate(record.shift);
        let ellipsis = ellipsis_glyphs(&glyph_run);
        let width: f32 = ellipsis.iter().map(|(_, advance)| advance).sum();
        let limit = max_x as f32 - width;
        let mut end = glyph_run.offset();
        let mut shown = Vec::new();
        let mut is_whole = true;
        for glyph in glyph_run.positioned_glyphs() {
            // The first character of a line stays in any case.
            let is_first = last.is_none() && shown.is_empty();
            if glyph.x + glyph.advance > limit && !is_first {
                is_whole = false;
                break;
            }
            end = glyph.x + glyph.advance;
            shown.push(anyrender::Glyph {
                id: glyph.id as _,
                x: glyph.x,
                y: glyph.y,
            });
        }
        if is_whole {
            draw_glyph_run(scene, &glyph_run, color, transform, hint);
            last = Some((glyph_run, color, end, transform));
            continue;
        }
        draw_glyphs(scene, &glyph_run, shown.into_iter(), color, transform, hint);
        last = Some((glyph_run, color, end, transform));
        break;
    }
    let Some((glyph_run, color, mut x, transform)) = last else {
        return;
    };
    // It isn't after the space at the end of a line.
    let metrics = line.metrics();
    x = x.min(metrics.offset + metrics.advance - metrics.hanging_advance);
    let y = glyph_run.baseline();
    let mut glyphs: SmallVec<[anyrender::Glyph; 3]> = SmallVec::new();
    for (id, advance) in ellipsis_glyphs(&glyph_run) {
        glyphs.push(anyrender::Glyph { id, x, y });
        x += advance;
    }
    draw_glyphs(
        scene,
        &glyph_run,
        glyphs.into_iter(),
        color,
        transform,
        hint,
    );
}

/// The glyphs of an ellipsis, or of three dots, in the font of a run, and their advances
fn ellipsis_glyphs(glyph_run: &GlyphRun<'_, TextBrush>) -> SmallVec<[(u32, f32); 3]> {
    let ellipsis = glyphs_of(glyph_run, '\u{2026}', 1);
    if ellipsis.is_empty() {
        glyphs_of(glyph_run, '.', 3)
    } else {
        ellipsis
    }
}

/// The glyph of a character in the font of a run, several times. None if the font lacks it
fn glyphs_of(
    glyph_run: &GlyphRun<'_, TextBrush>,
    character: char,
    count: usize,
) -> SmallVec<[(u32, f32); 3]> {
    use skrifa::MetadataProvider as _;
    use skrifa::instance::{LocationRef, Size};

    let run = glyph_run.run();
    let font = run.font();
    let Ok(font) = skrifa::FontRef::from_index(font.data.as_ref(), font.index) else {
        return SmallVec::new();
    };
    let Some(glyph) = font.charmap().map(character) else {
        return SmallVec::new();
    };
    let metrics = font.glyph_metrics(Size::new(run.font_size()), LocationRef::default());
    let advance = metrics.advance_width(glyph).unwrap_or_default();
    std::iter::repeat_n((glyph.to_u32(), advance), count).collect()
}

/// Draw a glyph run's glyphs in a single colour.
pub(crate) fn draw_glyph_run(
    scene: &mut impl PaintScene,
    glyph_run: &GlyphRun<'_, TextBrush>,
    color: Color,
    transform: Affine,
    hint: bool,
) {
    let glyphs = glyph_run.positioned_glyphs().map(|glyph| anyrender::Glyph {
        id: glyph.id as _,
        x: glyph.x,
        y: glyph.y,
    });
    draw_glyphs(scene, glyph_run, glyphs, color, transform, hint);
}

/// Draw glyphs in the font of a run.
fn draw_glyphs(
    scene: &mut impl PaintScene,
    glyph_run: &GlyphRun<'_, TextBrush>,
    glyphs: impl Iterator<Item = anyrender::Glyph> + Clone,
    color: Color,
    transform: Affine,
    hint: bool,
) {
    let run = glyph_run.run();
    let font_size = run.font_size();
    // Zero-size text is invisible, but hinting can give its glyphs ink. Fully
    // transparent text is skipped too: backends draw color (emoji) glyphs opaque.
    if font_size <= 0.0 || color.components[3] <= 0.0 {
        return;
    }
    let glyph_xform = run
        .synthesis()
        .skew()
        .map(|angle| Affine::skew(-angle.to_radians().tan() as f64, 0.0));

    let embolden = if FONT_EMBOLDEN_ENABLED {
        font_embolden(font_size as f64, color, transform)
    } else {
        kurbo::Vec2::default()
    };

    let pixel_snap = if !hint {
        GlyphPixelSnap::None
    } else if FONT_EMBOLDEN_ENABLED {
        GlyphPixelSnap::Baseline
    } else {
        GlyphPixelSnap::Hinted
    };

    let normalized_coords: &[i16] = bytemuck::cast_slice(run.normalized_coords());
    scene.draw_glyphs(
        run.font(),
        font_size,
        pixel_snap,
        normalized_coords,
        embolden,
        Fill::NonZero,
        &anyrender::Paint::from(color),
        1.0,
        transform,
        glyph_xform,
        glyphs,
        AntiAliasing::Enabled,
    );
}

/// The layout-space box covered by a glyph run: its advance horizontally and the font's
/// ascent/descent vertically.
pub(crate) fn glyph_run_rect(glyph_run: &GlyphRun<'_, TextBrush>) -> Rect {
    let metrics = glyph_run.run().font_metrics();
    let x0 = glyph_run.offset() as f64;
    let x1 = x0 + glyph_run.advance() as f64;
    let baseline = glyph_run.baseline() as f64;
    let y0 = baseline - metrics.ascent as f64;
    let y1 = baseline + metrics.descent as f64;
    Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

/// Draw selection highlight rectangles for the given byte range in a layout.
/// Uses Parley's Selection type for accurate geometry calculation.
pub(crate) fn draw_text_selection(
    scene: &mut impl PaintScene,
    layout: &Layout<TextBrush>,
    transform: Affine,
    selection_start: usize,
    selection_end: usize,
) {
    let anchor = Cursor::from_byte_index(layout, selection_start, Affinity::Downstream);
    let focus = Cursor::from_byte_index(layout, selection_end, Affinity::Downstream);
    let selection = Selection::new(anchor, focus);

    selection.geometry_with(layout, |rect, _line_idx| {
        let rect = kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1);
        scene.fill(
            Fill::NonZero,
            transform,
            SELECTION_COLOR,
            None,
            &rect,
            AntiAliasing::Enabled,
        );
    });
}

pub(crate) fn draw_caret(
    scene: &mut impl PaintScene,
    layout: &Layout<TextBrush>,
    transform: Affine,
    offset: usize,
    color: Color,
) {
    let caret = Cursor::from_byte_index(layout, offset, Affinity::Downstream);
    let rect = caret.geometry(layout, 1.5);
    let rect = kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1);
    scene.fill(
        Fill::NonZero,
        transform,
        color,
        None,
        &rect,
        AntiAliasing::Enabled,
    );
}

/// Approximates macOS font smoothing (stem dilation). CoreGraphics dilates each side by an amount
/// in device pixels that grows with the device ppem up to 0.3px (fitted to Safari's ink at 9-72px
/// and 1x-3x scale), and keeps dilating at large sizes, so there is no ppem cutoff. glifo applies
/// the embolden in user units, so the device amounts are divided by the transform's scale.
fn font_embolden(font_size: f64, color: Color, transform: Affine) -> kurbo::Vec2 {
    const MAX_DEVICE_EMBOLDEN: f64 = 0.3;
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let (scale_x, scale_y) = (a.hypot(b), c.hypot(d));
    let device_ppem = font_size * (a * d - b * c).abs().sqrt();
    if scale_x == 0.0 || scale_y == 0.0 || !device_ppem.is_finite() {
        return kurbo::Vec2::default();
    }
    let fs = device_ppem * embolden_scale(color);
    kurbo::Vec2::new(
        (0.0121 * fs).min(MAX_DEVICE_EMBOLDEN) / scale_x,
        (0.015125 * fs).min(MAX_DEVICE_EMBOLDEN) / scale_y,
    )
}

/// Scales Pathfinder's stem-darkening factors by the text's relative luminance. CoreText
/// dilates light text more than dark text; the points are fitted to Safari's ink for text
/// colours from black to white on black and white backgrounds.
fn embolden_scale(color: Color) -> f64 {
    const POINTS: [(f64, f64); 4] = [(0.1, 0.5), (0.125, 0.72), (0.35, 0.72), (1.0, 1.3)];
    let lum = color.discard_alpha().relative_luminance() as f64;
    let mut prev = POINTS[0];
    if lum <= prev.0 {
        return prev.1;
    }
    for point in &POINTS[1..] {
        if lum <= point.0 {
            return prev.1 + (point.1 - prev.1) * (lum - prev.0) / (point.0 - prev.0);
        }
        prev = *point;
    }
    prev.1
}

/// Finds out where the last letter of a line ends. The space after it isn't underlined.
#[derive(Default)]
struct LineEnd {
    end: f64,
    is_rtl: bool,
    /// The element whose text is last
    node_id: NodeId,
}

impl LineEnd {
    /// Adds a part of the line. Returns where it starts and ends.
    fn add(&mut self, run: &parley::GlyphRun<'_, TextBrush>) -> (f64, f64) {
        let start = f64::from(run.offset());
        let end = start + f64::from(run.advance());
        if end > self.end {
            self.end = end;
            self.is_rtl = run.run().is_rtl();
            self.node_id = run.style().brush.id;
        }
        (start, end)
    }

    /// Cuts something in the line that starts and ends at these positions.
    fn cut(
        &self,
        doc: &BaseDocument,
        text: &str,
        line: &Line<'_, TextBrush>,
        start: f64,
        end: &mut f64,
    ) {
        let hanging = line.metrics().hanging_advance;
        if hanging <= 0.0 || self.is_rtl {
            return;
        }
        // Other space, like that of `white-space: pre-wrap`, is still there.
        let is_collapsed = text
            .get(line.text_range())
            .is_some_and(|text| text.ends_with(' '))
            && doc.get_node(self.node_id).is_some_and(|node| {
                let style = node.primary_styles();
                let parent = || {
                    node.flat_parent()
                        .and_then(|id| doc.get_node(id)?.primary_styles())
                };
                style.or_else(parent).is_some_and(|style| {
                    style.clone_white_space_collapse() == WhiteSpaceCollapse::Collapse
                })
            });
        if is_collapsed {
            let line_end = self.end - f64::from(hanging);
            *end = end.min(line_end.max(start));
        }
    }
}
