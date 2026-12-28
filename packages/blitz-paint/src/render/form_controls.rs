use super::ElementCx;
use crate::color::{Color, ToColorColor as _};
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::ControlPart;
use blitz_dom::CopyStyleGetters;
use blitz_dom::local_name;
use blitz_dom::node::{Gauge, GaugeQuality};
use kurbo::{Affine, BezPath, Cap, Circle, Join, Point, Rect, RoundedRect, Shape, Stroke, Vec2};
use peniko::Fill;
use style::computed_values::direction::T as Direction;
use style::selector_parser::PseudoElement;
use style::values::computed::{BorderSideWidth, BorderStyle};
use style::values::specified::Appearance;

impl ElementCx<'_, '_> {
    pub(super) fn draw_input(&self, scene: &mut impl PaintScene) {
        if self.element.name.ns == blitz_dom::ns!(html)
            && matches!(
                self.element.special_data,
                blitz_dom::node::SpecialElementData::Select(_)
            )
        {
            if self.style.slow_clone_appearance() == style::values::specified::Appearance::None {
                return;
            }
            let frame = self.frame.border_box;
            let font_size = self
                .style
                .get_font()
                .slow_clone_font_size()
                .used_size()
                .px() as f64;
            let width = font_size * self.scale * 0.3;
            let x = frame.x1 - 12.0 * self.scale;
            let y = frame.center().y;
            let mut path = BezPath::new();
            path.move_to((x - width / 2.0, y - width / 4.0));
            path.line_to((x, y + width / 4.0));
            path.line_to((x + width / 2.0, y - width / 4.0));
            scene.stroke(
                &Stroke::new(font_size * self.scale * 0.08),
                self.transform,
                self.style.clone_color().as_srgb_color(),
                None,
                &path,
                AntiAliasing::Enabled,
            );
            return;
        }
        if let Some(gauge) = self.element.gauge() {
            self.draw_gauge(scene, gauge);
            return;
        }
        if self.element.name.local != local_name!("input") {
            return;
        }
        // Pages that draw these themselves turn this off.
        let is_plain =
            self.style.slow_clone_appearance() == style::values::specified::Appearance::None;
        if is_plain && self.element.checkbox_input_checked().is_some() {
            return;
        }
        if let Some(fraction) = self.element.range_input_fraction() {
            self.draw_range_input(scene, fraction);
            return;
        }
        if self
            .node
            .attr(local_name!("type"))
            .is_some_and(|ty| ty.eq_ignore_ascii_case("color"))
        {
            let value = self.context.dom.control_value(self.node.id);
            let color = value.and_then(|value| {
                let value = u32::from_str_radix(value.strip_prefix('#')?, 16).ok()?;
                let [_, r, g, b] = value.to_be_bytes();
                Some(Color::from_rgb8(r, g, b))
            });
            scene.fill(
                Fill::NonZero,
                self.transform,
                color.unwrap_or(Color::BLACK),
                None,
                &self.frame.content_box(),
                AntiAliasing::Enabled,
            );
            return;
        }
        let Some(checked) = self.element.checkbox_input_checked() else {
            return;
        };

        let type_attr = self.node.attr(local_name!("type"));
        let disabled = self.node.attr(local_name!("disabled")).is_some();

        // TODO this should be coming from css accent-color, but I couldn't find how to retrieve it
        let accent_color = if disabled {
            Color::from_rgba8(209, 209, 209, 255)
        } else {
            self.style.clone_color().as_srgb_color()
        };

        let width = self.frame.border_box.width();
        let height = self.frame.border_box.height();
        let min_dimension = width.min(height);
        let scale = (min_dimension - 4.0).max(0.0) / 16.0;

        let frame = self.frame.border_box.to_rounded_rect(scale * 2.0);

        match type_attr {
            Some("checkbox") => {
                draw_checkbox(
                    scene,
                    checked,
                    self.element.checkbox_indeterminate(),
                    frame,
                    self.transform,
                    accent_color,
                    scale,
                );
            }
            Some("radio") => {
                let center = frame.center();
                draw_radio_button(scene, checked, center, self.transform, accent_color, scale);
            }
            _ => {}
        }
    }
}

impl ElementCx<'_, '_> {
    /// Draws the track, the part of it up to the value, and the thumb.
    fn draw_range_input(&self, scene: &mut impl PaintScene, fraction: f64) {
        const ACCENT: Color = Color::from_rgb8(0, 117, 255);
        const TRACK: Color = Color::from_rgb8(239, 239, 239);
        const TRACK_BORDER: Color = Color::from_rgb8(178, 178, 178);
        const DISABLED: Color = Color::from_rgb8(203, 203, 203);

        let content_box = self.frame.content_box();
        if content_box.width() <= 0.0 || content_box.height() <= 0.0 {
            return;
        }
        let accent = if self.element.is_disabled() {
            DISABLED
        } else {
            ACCENT
        };
        let is_rtl = self.style.clone_direction() == Direction::Rtl;
        let fraction = if is_rtl { 1.0 - fraction } else { fraction };

        let center_y = content_box.center().y;
        let dom = self.context.dom;
        let (thumb_width, thumb_height) = dom.range_thumb_size(self.node.id);
        let radius = thumb_width.min(thumb_height) / 2.0 * self.scale;
        let half_width = thumb_width / 2.0 * self.scale;
        let thumb_x =
            content_box.x0 + half_width + fraction * (content_box.width() - 2.0 * half_width);

        // What the page draws itself
        let is_plain = self.style.slow_clone_appearance() == Appearance::None;
        let part = |pseudo| {
            is_plain
                .then(|| dom.control_part(self.node.id, &pseudo))
                .flatten()
        };
        let own_track = part(PseudoElement::SliderTrack);
        let own_thumb = part(PseudoElement::SliderThumb);
        let own_fill = part(PseudoElement::SliderFill);
        let mut track_height = None;
        if let Some(track) = &own_track {
            let height = track.height.map(|height| height * self.scale);
            let height = height.unwrap_or(content_box.height());
            track_height = Some(height);
            let (x0, x1) = (content_box.x0, content_box.x1);
            let y0 = center_y - height / 2.0;
            self.draw_part(scene, track, Rect::new(x0, y0, x1, y0 + height));
        }
        if let Some(fill) = &own_fill {
            let height = fill.height.map(|height| height * self.scale);
            let height = height.or(track_height).unwrap_or(content_box.height());
            let (x0, x1) = match is_rtl {
                true => (thumb_x, content_box.x1),
                false => (content_box.x0, thumb_x),
            };
            let y0 = center_y - height / 2.0;
            self.draw_part(scene, fill, Rect::new(x0, y0, x1, y0 + height));
        }
        let half_track = radius * 0.375;
        let track = |x0: f64, x1: f64| {
            Rect::new(x0, center_y - half_track, x1, center_y + half_track)
                .to_rounded_rect(half_track)
        };
        let whole = track(content_box.x0, content_box.x1);
        let filled = if is_rtl {
            track(thumb_x, content_box.x1)
        } else {
            track(content_box.x0, thumb_x)
        };

        let mut fill = |color: Color, shape: &dyn Fn() -> BezPath| {
            scene.fill(
                Fill::NonZero,
                self.transform,
                color,
                None,
                &shape(),
                AntiAliasing::Enabled,
            );
        };
        if own_track.is_none() && !is_plain {
            fill(TRACK_BORDER, &|| whole.to_path(0.1));
            fill(TRACK, &|| {
                whole
                    .rect()
                    .inset(-self.scale)
                    .to_rounded_rect(half_track - self.scale)
                    .to_path(0.1)
            });
            fill(accent, &|| filled.to_path(0.1));
        }
        match own_thumb {
            Some(thumb) => {
                let half_height = thumb_height / 2.0 * self.scale;
                let rect = Rect::new(
                    thumb_x - half_width,
                    center_y - half_height,
                    thumb_x + half_width,
                    center_y + half_height,
                );
                self.draw_part(scene, &thumb, rect);
            }
            None => fill(accent, &|| {
                Circle::new((thumb_x, center_y), radius).to_path(0.1)
            }),
        }
    }
}

impl ElementCx<'_, '_> {
    /// Draws the box of a part of a control, which has rules of its own.
    fn draw_part(&self, scene: &mut impl PaintScene, part: &ControlPart, rect: Rect) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let css = |length: f64| (length / self.scale) as f32;
        let border = part.style.get_border();
        let side = |style: BorderStyle, width: &BorderSideWidth| match style.none_or_hidden() {
            true => 0.0,
            false => width.0.to_f32_px(),
        };
        let layout = taffy::Layout {
            size: taffy::Size {
                width: css(rect.width()),
                height: css(rect.height()),
            },
            border: taffy::Rect {
                left: side(border.border_left_style, &border.border_left_width),
                right: side(border.border_right_style, &border.border_right_width),
                top: side(border.border_top_style, &border.border_top_width),
                bottom: side(border.border_bottom_style, &border.border_bottom_width),
            },
            ..taffy::Layout::new()
        };
        let transform = self.transform * Affine::translate((rect.x0, rect.y0));
        let mut cx = self.context.element_cx(self.node, layout, transform, None);
        cx.frame = super::create_css_rect(&part.style, &layout, self.scale);
        cx.style = part.style.clone();
        cx.draw_outset_box_shadow(scene);
        cx.draw_background(scene);
        cx.draw_inset_box_shadow(scene);
        cx.draw_border(scene);
    }

    /// Draws a `<progress>` or `<meter>`: the track and how much of it is filled.
    fn draw_gauge(&self, scene: &mut impl PaintScene, gauge: Gauge) {
        const TRACK: Color = Color::from_rgb8(239, 239, 239);
        const TRACK_BORDER: Color = Color::from_rgb8(178, 178, 178);

        let content_box = self.frame.content_box();
        if content_box.width() <= 0.0 || content_box.height() <= 0.0 {
            return;
        }
        let part = |pseudo| self.context.dom.control_part(self.node.id, &pseudo);
        let own_track = part(PseudoElement::SliderTrack);
        if let Some(track) = &own_track {
            self.draw_part(scene, track, content_box);
        }
        // Pages that style it have a track of their own. This fills that.
        let has_own_track = own_track.is_some()
            || self.style.get_background().background_color
                != style::values::computed::Color::TRANSPARENT_BLACK;
        let half_height = content_box.height() * if has_own_track { 0.5 } else { 0.3 };
        let center_y = content_box.center().y;
        let track = Rect::new(
            content_box.x0,
            center_y - half_height,
            content_box.x1,
            center_y + half_height,
        );
        let color = match gauge.quality {
            GaugeQuality::Progress => Color::from_rgb8(0, 117, 255),
            GaugeQuality::Optimum => Color::from_rgb8(16, 124, 16),
            GaugeQuality::Suboptimum => Color::from_rgb8(255, 185, 0),
            GaugeQuality::EvenLessGood => Color::from_rgb8(216, 59, 1),
        };
        let is_rtl = self.style.clone_direction() == Direction::Rtl;
        // A `<progress>` without a value only says that something is happening.
        let (start, end) = match gauge.fraction {
            Some(fraction) if is_rtl => (1.0 - fraction, 1.0),
            Some(fraction) => (0.0, fraction),
            None => (0.3, 0.7),
        };
        let filled = Rect::new(
            track.x0 + start * track.width(),
            track.y0,
            track.x0 + end * track.width(),
            track.y1,
        );
        let own_value = part(PseudoElement::MozProgressBar);
        if let Some(value) = own_value.filter(|_| gauge.quality == GaugeQuality::Progress) {
            let filled = Rect::new(filled.x0, content_box.y0, filled.x1, content_box.y1);
            self.draw_part(scene, &value, filled);
            return;
        }
        let mut fill = |color: Color, rect: Rect, radius: f64| {
            scene.fill(
                Fill::NonZero,
                self.transform,
                color,
                None,
                &rect.to_rounded_rect(radius),
                AntiAliasing::Enabled,
            );
        };
        if !has_own_track {
            fill(TRACK_BORDER, track, half_height);
            fill(TRACK, track.inset(-self.scale), half_height - self.scale);
        }
        if filled.width() > 0.0 {
            let radius = if has_own_track { 0.0 } else { half_height };
            fill(color, filled, radius.min(filled.width() / 2.0));
        }
    }
}

fn draw_checkbox(
    scene: &mut impl PaintScene,
    checked: bool,
    mixed: bool,
    frame: RoundedRect,
    transform: Affine,
    accent_color: Color,
    scale: f64,
) {
    if checked || mixed {
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
        //Tick code derived from masonry
        let mut path = BezPath::new();
        if mixed {
            path.move_to((3.0, 9.0));
            path.line_to((13.0, 9.0));
        } else {
            path.move_to((2.0, 9.0));
            path.line_to((6.0, 13.0));
            path.line_to((14.0, 2.0));
        }
        path.apply_affine(Affine::translate(Vec2 { x: 2.0, y: 1.0 }).then_scale(scale));

        let style = Stroke {
            width: 2.0 * scale,
            join: Join::Round,
            miter_limit: 10.0,
            start_cap: Cap::Round,
            end_cap: Cap::Round,
            dash_pattern: Default::default(),
            dash_offset: 0.0,
        };

        scene.stroke(
            &style,
            transform,
            Color::WHITE,
            None,
            &path,
            AntiAliasing::Enabled,
        );
    } else {
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
        scene.stroke(
            &Stroke::default(),
            transform,
            accent_color,
            None,
            &frame,
            AntiAliasing::Enabled,
        );
    }
}

fn draw_radio_button(
    scene: &mut impl PaintScene,
    checked: bool,
    center: Point,
    transform: Affine,
    accent_color: Color,
    scale: f64,
) {
    let outer_ring = Circle::new(center, 8.0 * scale);
    let gap = Circle::new(center, 6.0 * scale);
    let inner_circle = Circle::new(center, 4.0 * scale);
    if checked {
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &outer_ring,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &gap,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            accent_color,
            None,
            &inner_circle,
            AntiAliasing::Enabled,
        );
    } else {
        const GRAY: Color = color::palette::css::GRAY;
        scene.fill(
            Fill::NonZero,
            transform,
            GRAY,
            None,
            &outer_ring,
            AntiAliasing::Enabled,
        );
        scene.fill(
            Fill::NonZero,
            transform,
            Color::WHITE,
            None,
            &gap,
            AntiAliasing::Enabled,
        );
    }
}
