//! What the 2D context of a `<canvas>` needs of the document: fonts, text, images, and showing
//! what has been drawn

use std::io::Cursor;
use std::sync::Arc;

use blitz_traits::node_id::NodeId;
use linebender_resource_handle::{Blob, FontData};
use parley::{Layout, PositionedLayoutItem};
use selectors::matching::QuirksMode;
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider as _};
use style::color::ColorSpace;
use style::properties::declaration_block::parse_style_attribute;
use style::properties::{ComputedValues, PropertyDeclarationBlock};
use style::servo_arc::Arc as ServoArc;
use style::shared_lock::StylesheetGuards;
use style::stylesheets::CssRuleType;
use style::values::computed::font::FontStyle;
use style_traits::ToCss as _;
use stylo_taffy::CopyStyleGetters as _;

use crate::layout::damage::ALL_DAMAGE;
use crate::node::{ImageData, RasterImageData, SpecialElementData, TextBrush};
use crate::stylo::BlitzNode;
use crate::text::parley::stylo_to_parley;
use crate::{BaseDocument, local_name};

/// The font of a 2D context
#[derive(Clone)]
pub struct CanvasFont {
    style: ServoArc<ComputedValues>,
    /// How scripts see it
    pub css: Arc<str>,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub is_rtl: bool,
}

/// Glyphs of the same font. Their positions are relative to the start of the baseline.
pub struct CanvasGlyphs {
    pub font: FontData,
    pub size: f32,
    pub coords: Vec<i16>,
    /// In degrees
    pub skew: Option<f32>,
    pub glyphs: Vec<(u32, f32, f32)>,
}

/// A line of text. Lengths up are positive, like in `TextMetrics`.
#[derive(Default)]
pub struct CanvasText {
    pub runs: Vec<CanvasGlyphs>,
    pub width: f32,
    /// Those of the first font
    pub ascent: f32,
    pub descent: f32,
    /// What the glyphs cover, from the left, from the baseline up, to the right, and from the
    /// baseline down
    pub ink: Option<[f32; 4]>,
}

impl BaseDocument {
    /// The font that a value of `font` stands for in the canvas `node`, if it is valid
    pub fn canvas_font(&self, node: Option<NodeId>, font: &str) -> Option<CanvasFont> {
        if font.contains([';', '!']) || !self.css_declaration_is_valid("font", font) {
            return None;
        }
        let keyword = font.trim().to_ascii_lowercase();
        if ["inherit", "initial", "unset", "revert", "revert-layer"].contains(&keyword.as_str()) {
            return None;
        }
        let parse = |css: &str| {
            parse_style_attribute(
                css,
                &self.url.url_extra_data(),
                None,
                QuirksMode::NoQuirks,
                CssRuleType::Style,
            )
        };
        let own = node.and_then(|id| self.get_node(id)?.primary_styles());
        let style = match &own {
            // Relative sizes refer to the canvas.
            Some(style) => self.canvas_style(style, parse(&format!("font: {font}"))),
            None => {
                let default = self.stylist.device().default_computed_values().to_arc();
                let base = self.canvas_style(&default, parse("font: 10px sans-serif"));
                self.canvas_style(&base, parse(&format!("font: {font}")))
            }
        };
        let css = font_to_css(&style);
        Some(CanvasFont {
            style,
            css: css.into(),
            letter_spacing: 0.0,
            word_spacing: 0.0,
            is_rtl: false,
        })
    }

    /// The color that a value of `fillStyle` and the like stands for in the canvas `node`, if it
    /// is valid. The components are red, green, blue and alpha between 0 and 1.
    pub fn canvas_color(&self, node: Option<NodeId>, text: &str) -> Option<[f32; 4]> {
        if text.contains([';', '!', '{', '}']) || !self.css_declaration_is_valid("color", text) {
            return None;
        }
        let keyword = text.trim().to_ascii_lowercase();
        if ["inherit", "initial", "unset", "revert", "revert-layer"].contains(&keyword.as_str())
            || keyword.starts_with("var(")
        {
            return None;
        }
        let block = parse_style_attribute(
            &format!("color: {text}"),
            &self.url.url_extra_data(),
            None,
            QuirksMode::NoQuirks,
            CssRuleType::Style,
        );
        let own = node.and_then(|id| self.get_node(id)?.primary_styles());
        let style = match &own {
            Some(style) => self.canvas_style(style, block),
            None => {
                let default = self.stylist.device().default_computed_values().to_arc();
                self.canvas_style(&default, block)
            }
        };
        let color = style.clone_color().to_color_space(ColorSpace::Srgb);
        let [red, green, blue] = [color.components.0, color.components.1, color.components.2]
            .map(|it| it.clamp(0.0, 1.0));
        Some([red, green, blue, color.alpha.clamp(0.0, 1.0)])
    }

    fn canvas_style(
        &self,
        parent: &ComputedValues,
        block: PropertyDeclarationBlock,
    ) -> ServoArc<ComputedValues> {
        let guard = self.guard.read();
        let guards = StylesheetGuards::same(&guard);
        let block = ServoArc::new(self.guard.wrap(block));
        self.stylist
            .compute_for_declarations::<BlitzNode>(&guards, parent, block)
    }

    /// Shape a line of text.
    pub fn canvas_text(&mut self, font: &CanvasFont, text: &str) -> CanvasText {
        let mut style = stylo_to_parley::style(self.root_node().id, &font.style);
        style.letter_spacing = font.letter_spacing;
        style.word_spacing = font.word_spacing;
        // All white space is a space, and keeps its width.
        let text: String = text
            .chars()
            .map(|it| match it {
                '\t' | '\n' | '\x0c' | '\r' => ' ',
                it => it,
            })
            .collect();
        style.white_space_collapse = parley::WhiteSpaceCollapse::Preserve;
        style.text_wrap_mode = parley::TextWrapMode::NoWrap;
        // An embedding decides the direction that everything else is placed in.
        let mark = if font.is_rtl { "\u{202b}" } else { "" };
        let mut layout: Layout<TextBrush> = Layout::default();
        {
            let mut fonts = self.font_ctx.lock().unwrap();
            let mut builder = self.layout_ctx.tree_builder(&mut fonts, 1.0, false, &style);
            builder.push_text(mark);
            builder.push_text(&text);
            builder.build_into(&mut layout);
        }
        layout.break_all_lines(None);
        let mut result = CanvasText {
            width: layout.full_width(),
            ..CanvasText::default()
        };
        let mut is_first = true;
        for line in layout.lines() {
            let baseline = line.metrics().baseline;
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                if std::mem::take(&mut is_first) {
                    result.ascent = run.font_metrics().ascent;
                    result.descent = run.font_metrics().descent;
                }
                let glyphs: Vec<_> = glyph_run
                    .positioned_glyphs()
                    .map(|glyph| (glyph.id, glyph.x, glyph.y - baseline))
                    .collect();
                let coords = run
                    .normalized_coords()
                    .iter()
                    .map(|it| it.to_bits())
                    .collect::<Vec<i16>>();
                add_ink(
                    &mut result.ink,
                    run.font(),
                    run.font_size(),
                    &coords,
                    &glyphs,
                );
                result.runs.push(CanvasGlyphs {
                    font: run.font().clone(),
                    size: run.font_size(),
                    coords,
                    skew: run.synthesis().skew(),
                    glyphs,
                });
            }
        }
        if is_first {
            // There is no text, but the font has metrics all the same.
            let sample = self.canvas_text(font, "x");
            result.ascent = sample.ascent;
            result.descent = sample.descent;
        }
        result
    }

    /// Show `pixels`, which are premultiplied RGBA, in the `<canvas>` at `node`.
    pub fn set_canvas_image(&mut self, node: NodeId, width: u32, height: u32, pixels: Blob<u8>) {
        let Some(it) = self.nodes.get_mut(node) else {
            return;
        };
        let Some(element) = it.element_data_mut() else {
            return;
        };
        if element.name.local != local_name!("canvas") {
            return;
        }
        let is_same_size = match &element.special_data {
            SpecialElementData::Image(image) => {
                matches!(&**image, ImageData::Raster(it) if (it.width, it.height) == (width, height))
            }
            SpecialElementData::None => false,
            // Something else draws it.
            _ => return,
        };
        let image = RasterImageData {
            is_premultiplied: true,
            ..RasterImageData::from_blob(width, height, pixels)
        };
        element.special_data = SpecialElementData::Image(Box::new(ImageData::Raster(image)));
        if !is_same_size {
            it.clear_layout_cache();
            it.insert_damage(ALL_DAMAGE);
        }
        self.shell_provider.request_redraw();
    }
}

/// Decode an image that isn't part of a document. Only the first frame counts.
pub fn decode_image(bytes: &[u8]) -> Option<RasterImageData> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let image = reader.decode().ok()?;
    let (width, height) = (image.width(), image.height());
    let pixels = image.into_rgba8().into_raw();
    Some(RasterImageData::new(width, height, Arc::new(pixels)))
}

fn add_ink(
    ink: &mut Option<[f32; 4]>,
    font: &FontData,
    size: f32,
    coords: &[i16],
    glyphs: &[(u32, f32, f32)],
) {
    let Ok(font) = FontRef::from_index(font.data.as_ref(), font.index) else {
        return;
    };
    let coords: Vec<_> = coords
        .iter()
        .map(|it| skrifa::instance::NormalizedCoord::from_bits(*it))
        .collect();
    let metrics = font.glyph_metrics(Size::new(size), LocationRef::new(&coords));
    for &(id, x, y) in glyphs {
        let Some(bounds) = metrics.bounds(GlyphId::new(id)) else {
            continue;
        };
        if bounds.x_min == bounds.x_max {
            continue;
        }
        let own = [
            x + bounds.x_min,
            bounds.y_max - y,
            x + bounds.x_max,
            y - bounds.y_min,
        ];
        *ink = Some(match *ink {
            None => own,
            Some([left, top, right, bottom]) => [
                left.min(own[0]),
                top.max(own[1]),
                right.max(own[2]),
                bottom.max(own[3]),
            ],
        });
    }
}

/// <https://html.spec.whatwg.org/#serialising-font-values>
fn font_to_css(style: &ComputedValues) -> String {
    let font = style.get_font();
    let mut css = String::new();
    if font.font_style != FontStyle::NORMAL {
        css += &font.font_style.to_css_string();
        css.push(' ');
    }
    let caps = font.font_variant_caps.to_css_string();
    if caps != "normal" {
        css += &caps;
        css.push(' ');
    }
    let weight = font.font_weight.value();
    if weight == 700.0 {
        css += "bold ";
    } else if weight != 400.0 {
        css += &format!("{weight} ");
    }
    let size = font.font_size.used_size.0.px();
    css += &format!("{size}px {}", font.font_family.to_css_string());
    css
}
