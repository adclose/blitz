//! Which file an `<img>` shows, out of those in its `srcset` attribute and in the `<source>`
//! elements next to it in a `<picture>`.
//!
//! See <https://html.spec.whatwg.org/multipage/images.html#updating-the-image-data>

use app_units::Au;
use cssparser::Parser;
use style::stylesheets::CssRuleType;
use style::values::specified::source_size_list::SourceSizeList;

use crate::{BaseDocument, NodeId, local_name};

/// A file that an image can show
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageSource {
    pub url: url::Url,
    /// How many pixels of the file there are for each CSS pixel, as far as the page tells
    pub density: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Descriptor {
    Density(f32),
    Width(f32),
}

/// <https://html.spec.whatwg.org/multipage/images.html#parsing-a-srcset-attribute>
fn parse_srcset(srcset: &str) -> Vec<(&str, Descriptor)> {
    let is_space = |c: char| c.is_ascii_whitespace();
    let mut candidates = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c| is_space(c) || c == ',');
        if rest.is_empty() {
            return candidates;
        }
        let end = rest.find(is_space).unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        if url.ends_with(',') {
            candidates.push((url.trim_end_matches(','), Descriptor::Density(1.0)));
            rest = after;
            continue;
        }

        // Commas in parentheses don't end the descriptors.
        let mut depth = 0_usize;
        let end = after.find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            c == ',' && depth == 0
        });
        let (descriptors, after) = after.split_at(end.unwrap_or(after.len()));
        rest = after;
        let mut descriptor = Some(Descriptor::Density(1.0));
        for text in descriptors.split_ascii_whitespace() {
            let number = |suffix| {
                let number = text.strip_suffix(suffix)?.parse::<f32>().ok();
                number.filter(|number| number.is_finite() && *number >= 0.0)
            };
            descriptor = if let Some(width) = number('w').filter(|width| *width > 0.0) {
                Some(Descriptor::Width(width))
            } else if let Some(density) = number('x') {
                Some(Descriptor::Density(density))
            } else if number('h').is_some() {
                descriptor
            } else {
                None
            };
            if descriptor.is_none() {
                break;
            }
        }
        candidates.extend(descriptor.map(|descriptor| (url, descriptor)));
    }
}

/// The types of images that can be shown
fn is_supported_type(ty: &str) -> bool {
    let ty = ty.split(';').next().unwrap_or_default().trim();
    let is_any = |types: &[&str]| types.iter().any(|other| ty.eq_ignore_ascii_case(other));
    is_any(&[
        "",
        "image/png",
        "image/jpeg",
        "image/jpg",
        "image/gif",
        "image/bmp",
        "image/x-icon",
        "image/vnd.microsoft.icon",
    ]) || (cfg!(feature = "svg") && is_any(&["image/svg+xml"]))
        || (image::ImageFormat::WebP.reading_enabled() && is_any(&["image/webp"]))
        || (image::ImageFormat::Avif.reading_enabled() && is_any(&["image/avif"]))
}

impl BaseDocument {
    /// How wide an image is going to be, according to its `sizes` attribute
    fn image_slot_width(&mut self, sizes: &str) -> f32 {
        let list = {
            let context = self.stylo_parser_context(CssRuleType::Style);
            SourceSizeList::parse(&context, &mut Parser::new(sizes))
        };
        let quirks_mode = self.stylist.quirks_mode();
        let width: Au = list.evaluate(self.stylist_device(), quirks_mode);
        width.to_f32_px()
    }

    fn choose_candidate(&mut self, srcset: &str, sizes: &str) -> Option<(String, f32)> {
        let candidates = parse_srcset(srcset);
        let has_widths = candidates
            .iter()
            .any(|(_, descriptor)| matches!(descriptor, Descriptor::Width(_)));
        let slot = has_widths.then(|| self.image_slot_width(sizes).max(0.01));
        let mut candidates: Vec<_> = candidates
            .into_iter()
            .filter(|(url, _)| !url.is_empty())
            .map(|(url, descriptor)| {
                let density = match descriptor {
                    Descriptor::Density(density) => density,
                    Descriptor::Width(width) => width / slot.unwrap_or(1.0),
                };
                (url, density)
            })
            .collect();
        candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
        // The smallest one that is sharp enough
        let wanted = self.viewport.scale();
        let chosen = candidates
            .iter()
            .find(|(_, density)| *density >= wanted - 0.01)
            .or(candidates.last())?;
        Some((chosen.0.to_string(), chosen.1))
    }

    /// What an `<img>` or an SVG `<image>` should show now
    pub(crate) fn select_image_source(&mut self, node_id: NodeId) -> Option<ImageSource> {
        let node = self.get_node(node_id)?;
        let element = node.element_data()?;
        let src = element
            .image_source_attr()
            .filter(|src| !src.trim().is_empty())
            .map(str::to_string);
        if !element.is_html_img() {
            let url = self.resolve_url(&src?)?;
            return Some(ImageSource { url, density: 1.0 });
        }

        let attribute = |id: NodeId, name| {
            let element = self.get_node(id)?.element_data()?;
            element.attr(name).map(str::to_string)
        };
        // Its own attributes, and those of the elements before it in a `<picture>`
        let mut sets = Vec::new();
        let picture = node.parent.and_then(|parent| self.get_node(parent));
        let picture = picture.filter(|parent| {
            parent
                .data
                .is_element_with_tag_name(&local_name!("picture"))
        });
        for &sibling in picture
            .map(|picture| &picture.children[..])
            .unwrap_or_default()
        {
            if sibling == node_id {
                break;
            }
            let is_source = self
                .get_node(sibling)
                .is_some_and(|node| node.data.is_element_with_tag_name(&local_name!("source")));
            if !is_source
                || !is_supported_type(&attribute(sibling, local_name!("type")).unwrap_or_default())
            {
                continue;
            }
            let Some(srcset) = attribute(sibling, local_name!("srcset")) else {
                continue;
            };
            let media = attribute(sibling, local_name!("media"));
            sets.push((srcset, attribute(sibling, local_name!("sizes")), media));
        }
        let own = attribute(node_id, local_name!("srcset")).unwrap_or_default();
        sets.push((own, attribute(node_id, local_name!("sizes")), None));

        for (srcset, sizes, media) in sets {
            if media.is_some_and(|media| !self.media_matches(&media)) {
                continue;
            }
            let chosen = self.choose_candidate(&srcset, &sizes.unwrap_or_default());
            if let Some((url, density)) = chosen
                && let Some(url) = self.resolve_url(&url)
            {
                let density = if density > 0.0 { density } else { 1.0 };
                return Some(ImageSource { url, density });
            }
        }
        let url = self.resolve_url(&src?)?;
        Some(ImageSource { url, density: 1.0 })
    }

    /// Whether an `<img>` is done loading, its natural size in CSS pixels, and the file that it shows
    pub fn image_state(&self, node_id: NodeId) -> (bool, f32, f32, Option<&str>) {
        let source = self.image_sources.get(&node_id);
        let url = source.map(|source| source.url.as_str());
        let image = self
            .get_node(node_id)
            .and_then(|node| node.element_data())
            .and_then(|element| element.image_data());
        let density = source.map_or(1.0, |source| source.density);
        match image {
            Some(crate::node::ImageData::Raster(image)) => {
                let (width, height) = (image.width as f32, image.height as f32);
                (true, width / density, height / density, url)
            }
            #[cfg(feature = "svg")]
            Some(crate::node::ImageData::Svg(svg)) => {
                let size = svg.tree.size();
                let width = svg.intrinsic_width().unwrap_or(size.width());
                let height = svg.intrinsic_height().unwrap_or(size.height());
                (true, width / density, height / density, url)
            }
            _ => {
                let waiting = (node_id, crate::util::ImageType::Image);
                let is_loading = self
                    .pending_images
                    .values()
                    .any(|pending| pending.waiters.contains(&waiting));
                (!is_loading, 0.0, 0.0, url)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Descriptor::{Density, Width};

    #[test]
    fn srcset_has_candidates() {
        for (srcset, expected) in [
            ("a.png", vec![("a.png", Density(1.0))]),
            (
                " a.png 1x, b.png 2x ,c.png 1.5x",
                vec![
                    ("a.png", Density(1.0)),
                    ("b.png", Density(2.0)),
                    ("c.png", Density(1.5)),
                ],
            ),
            (
                "a,b.png 100w 50h,\n c.png 200w",
                vec![("a,b.png", Width(100.0)), ("c.png", Width(200.0))],
            ),
            (
                "a.png, b.png 2x",
                vec![("a.png", Density(1.0)), ("b.png", Density(2.0))],
            ),
            ("a.png nonsense, b.png -2x, c.png 0w", vec![]),
            (
                "data:image/png;base64,AA== 2x",
                vec![("data:image/png;base64,AA==", Density(2.0))],
            ),
            (",, ,", vec![]),
        ] {
            assert_eq!(parse_srcset(srcset), expected, "{srcset}");
        }
    }
}
