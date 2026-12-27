use super::*;
use anyrender::{BoxShadowKind, Glyph, GlyphPixelSnap, MaskMode, NonUniformRoundedRect};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use kurbo::{Circle, RoundedRect, Stroke};
use peniko::{BlendMode, FontData};
use std::sync::OnceLock;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

static FONT: OnceLock<FontData> = OnceLock::new();

struct Random(u64);

impl Random {
    fn below(&mut self, end: u64) -> u64 {
        // xorshift
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % end
    }

    fn rect(&mut self) -> Rect {
        let x = self.below(3000) as f64 / 10.0 - 10.0;
        let y = self.below(2200) as f64 / 10.0 - 10.0;
        let width = self.below(80) as f64 + 1.0;
        let height = self.below(60) as f64 + 1.0;
        Rect::new(x, y, x + width, y + height)
    }

    fn color(&mut self) -> Color {
        Color::from_rgba8(
            self.below(256) as u8,
            self.below(256) as u8,
            self.below(256) as u8,
            [255, 128][self.below(2) as usize],
        )
    }
}

#[derive(Clone, Debug)]
enum Item {
    Fill(Rect, Color),
    Circle(Rect, Color),
    Stroke(Rect, Color),
    Shadow(Rect, Color),
    Text(Rect, Color),
    Layer(LayerKind, Rect, Vec<Item>),
}

#[derive(Clone, Copy, Debug)]
enum LayerKind {
    Clip,
    RoundedClip,
    Opacity(f32),
    Mask,
}

fn random_item(random: &mut Random, depth: u32) -> Item {
    let (rect, color) = (random.rect(), random.color());
    match random.below(if depth < 3 { 8 } else { 5 }) {
        0 => Item::Fill(rect, color),
        1 => Item::Circle(rect, color),
        2 => Item::Stroke(rect, color),
        3 => Item::Shadow(rect, color),
        4 => Item::Text(rect, color),
        _ => {
            let kind = match random.below(4) {
                0 => LayerKind::Clip,
                1 => LayerKind::RoundedClip,
                2 => LayerKind::Opacity(0.5),
                _ => LayerKind::Mask,
            };
            let rect = rect.inflate(40.0, 40.0);
            Item::Layer(kind, rect, random_items(random, depth + 1))
        }
    }
}

fn random_items(random: &mut Random, depth: u32) -> Vec<Item> {
    let count = random.below(6);
    (0..count).map(|_| random_item(random, depth)).collect()
}

fn mutate(random: &mut Random, items: &mut Vec<Item>, depth: u32) {
    if items.is_empty() {
        items.push(random_item(random, depth));
        return;
    }
    let index = random.below(items.len() as u64) as usize;
    if let Item::Layer(kind, rect, content) = &mut items[index]
        && random.below(3) > 0
    {
        match random.below(4) {
            0 => *rect = random.rect().inflate(40.0, 40.0),
            1 => *kind = LayerKind::Opacity(random.below(100) as f32 / 100.0),
            _ => mutate(random, content, depth + 1),
        }
        return;
    }
    match random.below(4) {
        0 => items[index] = random_item(random, depth),
        1 => items.insert(index, random_item(random, depth)),
        2 => drop(items.remove(index)),
        _ => {
            // Move the last items out of the layer, or into it.
            if let Item::Layer(_, _, content) = &mut items[index] {
                let moved: Vec<Item> = content.pop().into_iter().collect();
                items.splice(index + 1..index + 1, moved);
            } else {
                let content = items.split_off(index);
                items.push(Item::Layer(LayerKind::Clip, random.rect(), content));
            }
        }
    }
}

fn paint(items: &[Item], scene: &mut Scene) {
    let id = Affine::IDENTITY;
    let aa = AntiAliasing::Enabled;
    for item in items {
        match item {
            Item::Fill(rect, color) => scene.fill(Fill::NonZero, id, *color, None, rect, aa),
            Item::Circle(rect, color) => {
                let circle = Circle::new(rect.center(), rect.width() / 2.0);
                scene.fill(Fill::NonZero, id, *color, None, &circle, aa);
            }
            Item::Stroke(rect, color) => {
                let path = [rect.origin(), rect.center(), (rect.x1, rect.y0).into()];
                let mut line = kurbo::BezPath::new();
                line.move_to(path[0]);
                line.line_to(path[1]);
                line.line_to(path[2]);
                scene.stroke(&Stroke::new(5.0), id, *color, None, &line, aa);
            }
            Item::Shadow(rect, color) => scene.draw_box_shadow(
                id,
                &NonUniformRoundedRect::from(RoundedRect::from_rect(*rect, 4.0)),
                (3.0, 5.0).into(),
                2.0,
                4.0,
                *color,
                BoxShadowKind::Outset,
            ),
            Item::Text(rect, color) => {
                let font = FONT.get_or_init(|| {
                    let data = include_bytes!("../../blitz-dom/assets/moz-bullet-font.otf");
                    FontData::new(data.to_vec().into(), 0)
                });
                let glyphs = (1..5).map(|id| Glyph {
                    id,
                    x: id as f32 * 12.0,
                    y: 0.0,
                });
                let transform = Affine::translate(rect.origin().to_vec2());
                let transform = transform * Affine::rotate(rect.width() / 40.0);
                scene.draw_glyphs(
                    font,
                    rect.height() as f32,
                    GlyphPixelSnap::default(),
                    &[],
                    (0.0, 0.0).into(),
                    Fill::NonZero,
                    *color,
                    1.0,
                    transform,
                    None,
                    glyphs,
                    aa,
                );
            }
            Item::Layer(kind, rect, content) => {
                match kind {
                    LayerKind::Clip => scene.push_clip_layer(Fill::NonZero, id, rect),
                    LayerKind::RoundedClip => {
                        let clip = RoundedRect::from_rect(*rect, 12.0);
                        scene.push_clip_layer(Fill::NonZero, id, &clip);
                    }
                    LayerKind::Opacity(alpha) => {
                        let blend = BlendMode::default();
                        scene.push_layer(Fill::NonZero, blend, *alpha, id, rect, None, None);
                    }
                    // Like Blitz, with an isolated layer that has the masked content
                    LayerKind::Mask => {
                        let blend = BlendMode::default();
                        scene.push_layer(Fill::NonZero, blend, 1.0, id, rect, None, None);
                        let (masked, mask) = content.split_at(content.len() / 2);
                        paint(masked, scene);
                        scene.push_mask_layer(Fill::NonZero, MaskMode::Alpha, id, rect);
                        paint(mask, scene);
                        scene.pop_layer();
                        scene.pop_layer();
                        continue;
                    }
                }
                paint(content, scene);
                scene.pop_layer();
            }
        }
    }
}

fn scene(items: &[Item]) -> Scene {
    let mut scene = Scene::new();
    let window = Rect::new(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT));
    let aa = AntiAliasing::Enabled;
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::WHITE,
        None,
        &window,
        aa,
    );
    paint(items, &mut scene);
    scene
}

fn draw_in_full(items: &[Item]) -> Vec<u32> {
    let mut buffer = vec![0; (WIDTH * HEIGHT) as usize];
    PartialPainter::<VelloCpuImageRenderer>::new().draw(
        scene(items),
        WIDTH,
        HEIGHT,
        0,
        &mut buffer,
    );
    buffer
}

fn assert_similar(actual: &[u32], expected: &[u32], context: &str) {
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        for (a, b) in actual.to_be_bytes().into_iter().zip(expected.to_be_bytes()) {
            let (x, y) = (index as u32 % WIDTH, index as u32 / WIDTH);
            assert!(
                a.abs_diff(b) <= 2,
                "{context}: {actual:x} != {expected:x} at {x},{y}"
            );
        }
    }
}

/// Whatever changes, a partial redraw has to give the same result as a full one.
#[test]
fn partial_redraws_match_full_ones() {
    let mut partial_area = 0.0;
    let mut frames = 0;
    for seed in 1..=60 {
        let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        // With up to three buffers that are presented in turns
        let buffer_count = 1 + (seed % 3) as usize;
        let mut buffers = vec![vec![0; (WIDTH * HEIGHT) as usize]; buffer_count];
        let mut painter = PartialPainter::<VelloCpuImageRenderer>::new();
        let mut items: Vec<Item> = (0..12).map(|_| random_item(&mut random, 0)).collect();
        for frame in 0..12 {
            let age = if frame < buffer_count {
                0
            } else {
                buffer_count as u8
            };
            let buffer = &mut buffers[frame % buffer_count];
            let damage = painter.draw(scene(&items), WIDTH, HEIGHT, age, buffer);
            assert_similar(
                buffer,
                &draw_in_full(&items),
                &format!("seed {seed}, frame {frame}"),
            );
            partial_area += damage.rects().iter().map(|rect| rect.area()).sum::<f64>();
            frames += 1;
            mutate(&mut random, &mut items, 0);
        }
    }
    // Make sure that this doesn't pass by always drawing everything.
    let share = partial_area / (f64::from(frames) * f64::from(WIDTH * HEIGHT));
    assert!(share < 0.6, "{share}");
}

#[test]
fn unchanged_frames_have_no_damage() {
    let items = [Item::Circle(
        Rect::new(10.0, 10.0, 50.0, 50.0),
        Color::BLACK,
    )];
    let mut buffer = vec![0; (WIDTH * HEIGHT) as usize];
    let mut painter = PartialPainter::<VelloCpuImageRenderer>::new();
    painter.draw(scene(&items), WIDTH, HEIGHT, 0, &mut buffer);
    let damage = painter.draw(scene(&items), WIDTH, HEIGHT, 1, &mut buffer);
    assert!(damage.rects().is_empty());

    // Two far apart changes are drawn separately.
    let far = Item::Fill(Rect::new(300.0, 200.0, 310.0, 210.0), Color::BLACK);
    let near = Item::Fill(Rect::new(1.0, 1.0, 9.0, 9.0), Color::BLACK);
    painter.draw(
        scene(&[far.clone(), near.clone()]),
        WIDTH,
        HEIGHT,
        1,
        &mut buffer,
    );
    let [Item::Fill(far, _), Item::Fill(near, _)] = [far, near] else {
        unreachable!()
    };
    let recolored = [
        Item::Fill(far, Color::WHITE),
        Item::Fill(near, Color::WHITE),
    ];
    let damage = painter.draw(scene(&recolored), WIDTH, HEIGHT, 1, &mut buffer);
    let area: f64 = damage.rects().iter().map(|rect| rect.area()).sum();
    assert!(area < 1000.0, "{damage:?}");
    assert!(far.area() + near.area() < area);
}
