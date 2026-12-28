//! Filters that change colors, like `grayscale()`. vello_cpu doesn't have them, but as they treat
//! every pixel on its own, the colors can be changed before anything is drawn. That isn't exact
//! where translucent content overlaps and the filter cuts off values.

use std::collections::HashMap;
use std::sync::Arc;

use anyrender::Paint;
use anyrender::filters::{Filter, FilterEffect};
use anyrender::recording::RenderCommand;
use peniko::color::{AlphaColor, DynamicColor, Srgb};
use peniko::{Blob, Color, ImageAlphaType, ImageData, ImageFormat};

/// Rows for red, green, blue and alpha, with their factors for these and a constant
type Matrix = [f32; 20];

/// Images whose colors have been changed, which are kept while they are in use
#[derive(Default)]
pub(crate) struct ColorFilters {
    images: HashMap<(u64, Vec<u32>), CachedImage>,
}

struct CachedImage {
    image: ImageData,
    is_used: bool,
}

/// The factor for the alpha, if a matrix changes nothing else
fn opacity(matrix: &Matrix) -> Option<f32> {
    let mut identity = [0.0; 20];
    for channel in 0..4 {
        identity[channel * 6] = 1.0;
    }
    identity[18] = matrix[18];
    (identity == *matrix).then_some(matrix[18])
}

fn change_components(color: [f32; 4], matrices: &[Matrix]) -> [f32; 4] {
    let [r, g, b, a] = color;
    matrices.iter().fold([r, g, b, a], |[r, g, b, a], matrix| {
        std::array::from_fn(|channel| {
            let row = &matrix[channel * 5..][..5];
            let sum = row[0] * r + row[1] * g + row[2] * b + row[3] * a + row[4];
            sum.clamp(0.0, 1.0)
        })
    })
}

fn change_color(color: Color, matrices: &[Matrix]) -> Color {
    Color::new(change_components(color.components, matrices))
}

fn change_image(image: &ImageData, matrices: &[Matrix]) -> ImageData {
    let mut pixels = image.data.as_ref().to_vec();
    let is_bgra = image.format == ImageFormat::Bgra8;
    let is_premultiplied = image.alpha_type == ImageAlphaType::AlphaPremultiplied;
    // Neighbors often have the same color.
    let mut last = None;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if let Some((from, to)) = last
            && from == *pixel
        {
            *pixel = to;
            continue;
        }
        let from = *pixel;
        let [mut r, g, mut b, a] = from.map(|value| f32::from(value) / 255.0);
        if is_bgra {
            (r, b) = (b, r);
        }
        let divisor = if is_premultiplied && a > 0.0 { a } else { 1.0 };
        let color = [r / divisor, g / divisor, b / divisor, a];
        let [r, g, b, a] = change_components(color, matrices);
        *pixel = [r, g, b, a].map(|value| (value * 255.0).round() as u8);
        last = Some((from, *pixel));
    }
    ImageData {
        data: Blob::new(Arc::new(pixels)),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::Alpha,
        ..*image
    }
}

impl ColorFilters {
    /// Replaces the filters that change colors by other colors in the layers with them.
    pub(crate) fn apply(&mut self, commands: &mut [RenderCommand]) {
        // What to do with the colors in each open layer, together with the layers around it
        let mut layers: Vec<Vec<Matrix>> = Vec::new();
        for command in commands {
            let around: &[Matrix] = layers.last().map_or(&[], |matrices| matrices);
            match command {
                RenderCommand::PushLayer(cmd) => {
                    let mut matrices = Vec::new();
                    if let Some(filter) = cmd.filter.take() {
                        let (rest, alpha) = split(&filter, around, &mut matrices);
                        cmd.alpha *= alpha;
                        cmd.filter = match rest {
                            Rest::Unchanged => Some(filter),
                            Rest::None => None,
                            Rest::Some(filter) => Some(filter),
                        };
                    }
                    matrices.extend_from_slice(around);
                    layers.push(matrices);
                }
                RenderCommand::PushClipLayer(_) | RenderCommand::PushMaskLayer(_) => {
                    let matrices = around.to_vec();
                    layers.push(matrices);
                }
                RenderCommand::PopLayer => {
                    layers.pop();
                }
                _ if around.is_empty() => {}
                RenderCommand::Fill(cmd) => self.change_paint(&mut cmd.brush, around),
                RenderCommand::Stroke(cmd) => self.change_paint(&mut cmd.brush, around),
                RenderCommand::GlyphRun(cmd) => self.change_paint(&mut cmd.brush, around),
                RenderCommand::BoxShadow(cmd) => cmd.color = change_color(cmd.color, around),
            }
        }
        self.images
            .retain(|_, cached| std::mem::take(&mut cached.is_used));
    }

    fn change_paint(&mut self, paint: &mut Paint, matrices: &[Matrix]) {
        match paint {
            Paint::Solid(color) => *color = change_color(*color, matrices),
            Paint::Gradient(gradient) => {
                for stop in gradient.stops.iter_mut() {
                    let color: AlphaColor<Srgb> = stop.color.to_alpha_color();
                    stop.color = DynamicColor::from_alpha_color(change_color(color, matrices));
                }
            }
            Paint::Image(brush) => {
                let bits = matrices.iter().flatten().map(|value| value.to_bits());
                let key = (brush.image.data.id(), bits.collect());
                let cached = self.images.entry(key).or_insert_with(|| CachedImage {
                    image: change_image(&brush.image, matrices),
                    is_used: true,
                });
                cached.is_used = true;
                brush.image = cached.image.clone();
            }
            Paint::Resource(_) | Paint::Custom(_) | Paint::Pattern(_) => {}
        }
    }
}

enum Rest {
    Unchanged,
    None,
    Some(Arc<Filter>),
}

/// Takes the changes of colors out of a list of filters. Returns what remains, and the opacity.
fn split(filter: &Filter, around: &[Matrix], matrices: &mut Vec<Matrix>) -> (Rest, f32) {
    let nodes = filter.nodes();
    let mut alpha = 1.0;
    let mut effects: Vec<FilterEffect> = Vec::new();
    for node in nodes {
        let FilterEffect::ColorMatrix(matrix) = &node.effect else {
            effects.push(node.effect.clone());
            continue;
        };
        if let Some(opacity) = opacity(&matrix.0) {
            alpha *= opacity.clamp(0.0, 1.0);
            continue;
        }
        matrices.push(matrix.0);
        change_shadows(&mut effects, &[matrix.0]);
    }
    let has_shadow = effects
        .iter()
        .any(|effect| matches!(effect, FilterEffect::DropShadow(_)));
    if effects.len() == nodes.len() && (around.is_empty() || !has_shadow) {
        return (Rest::Unchanged, alpha);
    }
    change_shadows(&mut effects, around);
    let Some(region) = nodes.first().map(|node| node.region) else {
        return (Rest::None, alpha);
    };
    if effects.is_empty() {
        return (Rest::None, alpha);
    }
    (
        Rest::Some(Arc::new(Filter::linear_list(effects, region))),
        alpha,
    )
}

fn change_shadows(effects: &mut [FilterEffect], matrices: &[Matrix]) {
    for effect in effects {
        if let FilterEffect::DropShadow(shadow) = effect {
            shadow.color = change_color(shadow.color, matrices);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyrender::{AntiAliasing, PaintScene, Scene};
    use kurbo::{Affine, Rect};
    use peniko::{BlendMode, Fill};

    #[test]
    fn colors_are_changed_from_the_inside_out() {
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut scene = Scene::new();
        let mut push = |scene: &mut Scene, effects: Vec<FilterEffect>| {
            let filter = Some(Arc::new(Filter::linear_list(effects, rect)));
            let blend = BlendMode::default();
            scene.push_layer(
                Fill::NonZero,
                blend,
                1.0,
                Affine::IDENTITY,
                &rect,
                filter,
                None,
            );
        };
        push(&mut scene, vec![FilterEffect::invert(1.0)]);
        push(
            &mut scene,
            vec![
                FilterEffect::brightness(0.5),
                FilterEffect::opacity(0.25),
                FilterEffect::blur(2.0),
            ],
        );
        let fill = |scene: &mut Scene| {
            let aliasing = AntiAliasing::Enabled;
            let color = Color::new([1.0, 0.0, 0.0, 1.0]);
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                color,
                None,
                &rect,
                aliasing,
            );
        };
        fill(&mut scene);
        scene.pop_layer();
        scene.pop_layer();
        fill(&mut scene);

        ColorFilters::default().apply(&mut scene.commands);
        let colors: Vec<[f32; 4]> = scene
            .commands
            .iter()
            .filter_map(|command| match command {
                RenderCommand::Fill(cmd) => match &cmd.brush {
                    Paint::Solid(color) => Some(color.components),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(colors, [[0.5, 1.0, 1.0, 1.0], [1.0, 0.0, 0.0, 1.0]]);
        let layers: Vec<(f32, usize)> = scene
            .commands
            .iter()
            .filter_map(|command| match command {
                RenderCommand::PushLayer(cmd) => {
                    let filter = cmd.filter.as_ref();
                    Some((cmd.alpha, filter.map_or(0, |filter| filter.nodes().len())))
                }
                _ => None,
            })
            .collect();
        assert_eq!(layers, [(1.0, 0), (0.25, 1)]);
    }
}
