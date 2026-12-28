use crate::color::{Color, ToColorColor};
use anyrender::{AntiAliasing, GlyphPixelSnap, PaintScene, Scene};
use blitz_dom::node::TextBrush;
use blitz_dom::{BaseDocument, BoundingRect, CopyStyleGetters};
use kurbo::{Affine, Rect, Vec2};
use parley::Layout;
use parley::layout::PositionedLayoutItem;
use peniko::{Fill, color::AlphaColor};

pub(crate) fn build_select_overlay_scenes(
    scenes: &mut std::collections::HashMap<usize, Scene>,
    doc: &mut BaseDocument,
) {
    if let Some((rect, layout)) = doc.validation_bubble() {
        let scale = doc.viewport().scale_f64();
        let mut scene = Scene::new();
        paint_bubble(&mut scene, &rect, &layout, Affine::scale(scale));
        scenes.insert(doc.id(), scene);
    }
    if doc.open_select.is_some() {
        let scale = doc.viewport().scale_f64();
        let mut scene = Scene::new();
        paint_select_overlay(&mut scene, doc, scale);
        scenes.insert(doc.id(), scene);
    }
    for node_id in doc.sub_document_node_ids() {
        if let Some(sub_doc) = doc.get_node_mut(node_id).and_then(|node| node.subdoc_mut()) {
            build_select_overlay_scenes(scenes, &mut sub_doc.inner_mut());
        }
    }
}

fn paint_select_overlay(scene: &mut impl PaintScene, doc: &mut BaseDocument, scale: f64) {
    let Some(overlay) = doc.select_overlay() else {
        return;
    };
    let transform = Affine::scale(scale);
    let frame = Rect::new(
        overlay.rect.x,
        overlay.rect.y,
        overlay.rect.x + overlay.rect.width,
        overlay.rect.y + overlay.rect.height,
    );
    scene.fill(
        Fill::NonZero,
        transform,
        AlphaColor::from_rgba8(0, 0, 0, 35),
        None,
        &(frame + Vec2::new(2.0, 3.0)),
        AntiAliasing::Enabled,
    );
    scene.fill(
        Fill::NonZero,
        transform,
        AlphaColor::from_rgb8(140, 140, 140),
        None,
        &frame,
        AntiAliasing::Enabled,
    );
    scene.fill(
        Fill::NonZero,
        transform,
        AlphaColor::WHITE,
        None,
        &frame.inset(-1.0),
        AntiAliasing::Enabled,
    );
    let color = doc
        .get_node(overlay.select)
        .and_then(|n| n.primary_styles())
        .map(|s| s.clone_color().as_srgb_color())
        .unwrap_or(AlphaColor::BLACK);
    scene.push_clip_layer(Fill::NonZero, transform, &frame.inset(-1.0));
    for row in overlay.rows {
        let rect = Rect::new(
            row.rect.x,
            row.rect.y,
            row.rect.x + row.rect.width,
            row.rect.y + row.rect.height,
        );
        let text_color = if row.disabled && !row.is_heading {
            AlphaColor::from_rgb8(140, 140, 140)
        } else if row.highlighted {
            AlphaColor::WHITE
        } else {
            color
        };
        if row.highlighted {
            scene.fill(
                Fill::NonZero,
                transform,
                AlphaColor::from_rgb8(38, 98, 190),
                None,
                &rect,
                AntiAliasing::Enabled,
            );
        }
        let origin = Vec2::new(
            row.rect.x + 10.0 + row.indent,
            row.rect.y + (row.rect.height - row.layout.height() as f64) / 2.0,
        );
        paint_text(
            scene,
            &row.layout,
            transform * Affine::translate(origin),
            text_color,
        );
    }
    scene.pop_layer();
}

fn paint_bubble(
    scene: &mut impl PaintScene,
    rect: &BoundingRect,
    layout: &Layout<TextBrush>,
    transform: Affine,
) {
    let frame = Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    for (color, shape) in [
        (
            AlphaColor::from_rgba8(0, 0, 0, 35),
            frame + Vec2::new(2.0, 3.0),
        ),
        (AlphaColor::from_rgb8(140, 140, 140), frame),
        (AlphaColor::WHITE, frame.inset(-1.0)),
    ] {
        scene.fill(
            Fill::NonZero,
            transform,
            color,
            None,
            &shape.to_rounded_rect(4.0),
            AntiAliasing::Enabled,
        );
    }
    let origin = Affine::translate((rect.x + 8.0, rect.y + 8.0));
    paint_text(scene, layout, transform * origin, AlphaColor::BLACK);
}

fn paint_text(
    scene: &mut impl PaintScene,
    layout: &Layout<TextBrush>,
    transform: Affine,
    color: Color,
) {
    for line in layout.lines() {
        for item in line.items() {
            if let PositionedLayoutItem::GlyphRun(glyphs) = item {
                let run = glyphs.run();
                scene.draw_glyphs(
                    run.font(),
                    run.font_size(),
                    GlyphPixelSnap::Baseline,
                    bytemuck::cast_slice(run.normalized_coords()),
                    Vec2::ZERO,
                    Fill::NonZero,
                    &anyrender::Paint::from(color),
                    1.0,
                    transform,
                    None,
                    glyphs.positioned_glyphs().map(|glyph| anyrender::Glyph {
                        id: glyph.id as _,
                        x: glyph.x,
                        y: glyph.y,
                    }),
                    AntiAliasing::Enabled,
                );
            }
        }
    }
}
