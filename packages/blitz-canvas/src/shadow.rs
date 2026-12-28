use std::sync::Arc;

use anyrender::Scene;
use kurbo::{Affine, Rect, Vec2};
use peniko::ImageData;

use crate::{Shadow, render, to_image};

impl Shadow {
    pub(crate) fn is_visible(&self) -> bool {
        self.color.components[3] > 0.0 && (self.blur > 0.0 || self.offset != Vec2::ZERO)
    }

    /// How far the shadow can reach beyond what casts it
    pub(crate) fn reach(&self) -> f64 {
        (self.blur * 1.5).ceil()
    }

    /// Draw the shadow that `content` casts, which is within `bounds`. This returns the part that
    /// can be seen in `visible`, and where it is.
    pub(crate) fn draw(
        &self,
        content: &Scene,
        bounds: Rect,
        visible: Rect,
    ) -> Option<(ImageData, Vec2)> {
        let reach = self.reach();
        let casting = (visible - self.offset).inflate(reach, reach);
        let area = bounds.inflate(1.0, 1.0).intersect(casting).expand();
        if area.is_zero_area() {
            return None;
        }
        let area = area.inflate(reach, reach);
        let (width, height) = (area.width() as usize, area.height() as usize);
        if width > 32767 || height > 32767 {
            return None;
        }
        let origin = area.origin().to_vec2();
        let mut pixels = render(width as u32, height as u32, |painter| {
            use anyrender::PaintScene as _;
            painter.append_scene(content.clone(), Affine::translate(-origin));
        });

        let mut alpha: Vec<f32> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|it| f32::from(it[3]))
            .collect();
        let std_dev = self.blur / 2.0;
        if std_dev > 0.0 {
            blur(&mut alpha, width, height, std_dev);
        }
        let [red, green, blue, opacity] = self.color.components;
        for (pixel, alpha) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
            let alpha = alpha * opacity;
            let scale = |value: f32| (value * alpha + 0.5) as u8;
            *pixel = [scale(red), scale(green), scale(blue), (alpha + 0.5) as u8];
        }
        let image = to_image(Arc::new(pixels), width as u32, height as u32);
        Some((image, origin + self.offset))
    }
}

/// Three box blurs come close to a Gaussian blur.
/// <https://drafts.fxtf.org/filter-effects/#feGaussianBlurElement>
fn blur(alpha: &mut [f32], width: usize, height: usize, std_dev: f64) {
    let size = (std_dev * 3.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0 + 0.5) as usize;
    if size < 2 {
        return;
    }
    // How many values before and after are included. The last box of an even size is larger.
    let half = size / 2;
    let boxes = match size % 2 {
        1 => [(half, half); 3],
        _ => [(half, half - 1), (half - 1, half), (half, half)],
    };
    let mut line = Vec::new();
    let mut blur_line = |values: &mut [f32], start: usize, step: usize, len: usize| {
        for (before, after) in boxes {
            line.clear();
            line.extend((0..len).map(|index| values[start + index * step]));
            let scale = 1.0 / (before + after + 1) as f32;
            let mut sum: f32 = line.iter().take(after).sum();
            for index in 0..len {
                sum += line.get(index + after).unwrap_or(&0.0);
                values[start + index * step] = (sum * scale).max(0.0);
                if let Some(first) = index.checked_sub(before) {
                    sum -= line[first];
                }
            }
        }
    };
    for row in 0..height {
        blur_line(alpha, row * width, 1, width);
    }
    for column in 0..width {
        blur_line(alpha, column, width, height);
    }
}
