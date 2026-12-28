//! An [`anyrender`] [`WindowRenderer`] that only redraws the parts of the window that changed.
//!
//! It records the drawing commands of each frame and compares them to those of the previous one.
//! The parts of the window that differ are drawn with an [`ImageRenderer`] and copied to the
//! window with softbuffer. As this doesn't depend on what caused a frame, it works for
//! animations, hovered links and blinking carets alike.

mod colors;
mod damage;

use anyrender::{
    AntiAliasing, ImageRenderer, PaintScene, RenderContext, RendererConfig, Scene, WindowHandle,
    WindowRenderer,
};
use damage::{Damage, Frame};
use debug_timer::debug_timer;
use kurbo::{Affine, Rect};
use peniko::{Color, Fill};
use raw_window_handle::RawWindowHandle;
use softbuffer::{Context, Surface};
use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::Arc;

/// The number of frames for which to remember what they changed. Windows rarely have more than
/// three buffers.
const HISTORY: usize = 4;

/// Draws scenes to a buffer that still has the content of an earlier frame.
struct PartialPainter<R> {
    renderer: R,
    /// The RGBA pixels of the part of the window that is being drawn
    pixels: Vec<u8>,
    color_filters: colors::ColorFilters,
    previous: Option<Frame>,
    /// What the last frames changed, from the newest to the oldest
    history: VecDeque<Damage>,
}

impl<R: ImageRenderer> PartialPainter<R> {
    fn new() -> Self {
        Self {
            renderer: R::new(0, 0),
            pixels: Vec::new(),
            color_filters: Default::default(),
            previous: None,
            history: VecDeque::new(),
        }
    }

    /// Forget the previous frames, so that the next one is drawn in full.
    fn invalidate(&mut self) {
        self.previous = None;
        self.history.clear();
    }

    /// Update `buffer`, which has the content of the frame `age` frames ago, or undefined content
    /// if that is 0. Returns what differs from the previous frame.
    fn draw(
        &mut self,
        mut scene: Scene,
        width: u32,
        height: u32,
        age: u8,
        buffer: &mut [u32],
    ) -> Damage {
        self.color_filters.apply(&mut scene.commands);
        let frame = Frame::new(scene, width, height);
        let damage = match &self.previous {
            Some(previous) => frame.damage_since(previous),
            None => Damage::all(frame.viewport()),
        };

        let missed_frames = usize::from(age).wrapping_sub(1);
        let outdated = if missed_frames <= self.history.len() && self.previous.is_some() {
            let mut outdated = damage.clone();
            for missed in self.history.iter().take(missed_frames) {
                outdated.add_damage(missed);
            }
            frame.include_whole_layers(&mut outdated);
            outdated
        } else {
            Damage::all(frame.viewport())
        };

        for &rect in outdated.rects() {
            self.draw_rect(&frame, rect, width as usize, buffer);
        }

        self.previous = Some(frame);
        self.history.push_front(damage.clone());
        self.history.truncate(HISTORY);
        damage
    }

    fn draw_rect(&mut self, frame: &Frame, rect: Rect, stride: usize, buffer: &mut [u32]) {
        let (width, height) = (rect.width() as usize, rect.height() as usize);
        self.renderer.resize(width as u32, height as u32);

        // Don't hold on to the memory for a whole window while only small parts of it change.
        let len = width * height * 4;
        self.pixels.truncate(len);
        if self.pixels.capacity() > len.saturating_mul(4) {
            self.pixels.shrink_to(len);
        }
        self.renderer
            .render_to_vec(|painter| frame.draw(painter, rect), &mut self.pixels);
        self.renderer.reset();

        let (x, y) = (rect.x0 as usize, rect.y0 as usize);
        let rows = self.pixels.chunks_exact(width * 4);
        let buffer_rows = buffer.chunks_exact_mut(stride).skip(y);
        for (row, buffer_row) in rows.zip(buffer_rows) {
            let (row, _) = row.as_chunks::<4>();
            for (&[r, g, b, _], pixel) in row.iter().zip(&mut buffer_row[x..x + width]) {
                *pixel = u32::from_be_bytes([0, r, g, b]);
            }
        }
    }
}

struct ActiveState {
    // The surface is dropped before the context.
    surface: Surface<Arc<dyn WindowHandle>, Arc<dyn WindowHandle>>,
    _context: Context<Arc<dyn WindowHandle>>,
    /// Whether the window keeps its content until it's changed. Otherwise parts of it may have
    /// to be copied to it again without anything having changed, for example once a window
    /// in front of it is gone.
    keeps_content: bool,
}

/// A [`WindowRenderer`] that draws the parts of the window that changed with `R`.
pub struct PartialWindowRenderer<R: ImageRenderer> {
    state: Option<ActiveState>,
    painter: PartialPainter<R>,
    base_color: Color,
    width: u32,
    height: u32,
}

impl<R: ImageRenderer> Default for PartialWindowRenderer<R> {
    fn default() -> Self {
        Self::with_options(RendererConfig::default())
    }
}

impl<R: ImageRenderer> PartialWindowRenderer<R> {
    /// Create a renderer with the base color of `config`. Transparent windows aren't supported.
    pub fn with_options(config: RendererConfig) -> Self {
        Self {
            state: None,
            painter: PartialPainter::new(),
            base_color: config.base_color.unwrap_or(Color::WHITE),
            width: 0,
            height: 0,
        }
    }
}

impl<R: ImageRenderer> RenderContext for PartialWindowRenderer<R> {
    fn try_register_custom_resource(
        &mut self,
        resource: Box<dyn std::any::Any>,
    ) -> Result<anyrender::ResourceId, anyrender::RegisterResourceError> {
        self.painter.renderer.try_register_custom_resource(resource)
    }

    fn unregister_resource(&mut self, resource_id: anyrender::ResourceId) {
        self.painter.renderer.unregister_resource(resource_id);
    }

    fn renderer_specific_context(&self) -> Option<Box<dyn std::any::Any>> {
        self.painter.renderer.renderer_specific_context()
    }
}

impl<R: ImageRenderer> WindowRenderer for PartialWindowRenderer<R> {
    type ScenePainter<'a>
        = Scene
    where
        Self: 'a;

    fn resume<F: FnOnce() + 'static>(
        &mut self,
        window: Arc<dyn WindowHandle>,
        width: u32,
        height: u32,
        on_ready: F,
    ) {
        let keeps_content = window
            .window_handle()
            .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
        let context = Context::new(window.clone()).unwrap();
        let surface = Surface::new(&context, window).unwrap();
        self.state = Some(ActiveState {
            surface,
            _context: context,
            keeps_content,
        });
        self.set_size(width, height);
        on_ready();
    }

    fn complete_resume(&mut self) -> bool {
        true
    }

    fn suspend(&mut self) {
        self.state = None;
        self.painter.invalidate();
    }

    fn is_active(&self) -> bool {
        self.state.is_some()
    }

    fn set_size(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.painter.invalidate();
        if let Some(state) = &mut self.state {
            let non_zero = |size: u32| NonZero::new(size.max(1)).unwrap();
            state
                .surface
                .resize(non_zero(width), non_zero(height))
                .unwrap();
        }
    }

    fn render<F: FnOnce(&mut Scene)>(&mut self, draw_fn: F) {
        let Some(state) = &mut self.state else {
            return;
        };
        if self.width == 0 || self.height == 0 {
            return;
        }
        debug_timer!(timer, feature = "log_frame_times");

        let mut scene = Scene::new();
        let window = Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height));
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            self.base_color,
            None,
            &window,
            AntiAliasing::Enabled,
        );
        draw_fn(&mut scene);
        timer.record_time("cmds");

        let Ok(mut buffer) = state.surface.buffer_mut() else {
            self.painter.invalidate();
            return;
        };
        let age = buffer.age();
        timer.record_time("buffer_mut");

        let damage = self
            .painter
            .draw(scene, self.width, self.height, age, &mut buffer);
        timer.record_time("render");

        let result = if state.keeps_content {
            let rects: Vec<softbuffer::Rect> = damage
                .rects()
                .iter()
                .filter_map(|rect| {
                    Some(softbuffer::Rect {
                        x: rect.x0 as u32,
                        y: rect.y0 as u32,
                        width: NonZero::new(rect.width() as u32)?,
                        height: NonZero::new(rect.height() as u32)?,
                    })
                })
                .collect();
            buffer.present_with_damage(&rects)
        } else {
            buffer.present()
        };
        result.unwrap();
        timer.record_time("present");
        timer.print_times("partial: ");
    }
}

#[cfg(test)]
mod tests;
