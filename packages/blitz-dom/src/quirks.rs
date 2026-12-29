//! Quirks mode, in which pages without a doctype are laid out like by the browsers of the
//! nineties. Applications that show HTML of their own don't get it, see
//! [`DocumentConfig::has_quirks_mode`](crate::DocumentConfig::has_quirks_mode).
//!
//! <https://quirks.spec.whatwg.org/>

use std::sync::LazyLock;

use markup5ever::{local_name, ns};
use selectors::matching::QuirksMode;
use style::properties::ComputedValues;
use style::values::computed::{BorderStyle, Display, Margin, Size};
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use stylo_taffy::CopyStyleGetters;

use crate::stylo::user_agent::UserAgentStylesheet;
use crate::{BaseDocument, Node};

/// What the nodes of a document have to know about the mode
#[derive(Debug, Clone, Copy)]
pub(crate) struct Quirks {
    pub(crate) mode: QuirksMode,
    /// In CSS pixels
    pub(crate) viewport_height: f32,
}

impl Default for Quirks {
    fn default() -> Self {
        Self {
            mode: QuirksMode::NoQuirks,
            viewport_height: 0.0,
        }
    }
}

/// What quirks mode adds to the default styles
/// <https://html.spec.whatwg.org/#rendering>
fn stylesheet() -> UserAgentStylesheet {
    const CSS: &str = r#"
        @namespace "http://www.w3.org/1999/xhtml";
        table {
            font-weight: initial; font-style: initial; font-variant: initial; font-size: initial;
            line-height: initial; white-space: initial; text-align: initial;
            color: -moz-inherit-from-body;
        }
        input:not([type=image i], [type=checkbox i], [type=radio i]), textarea { box-sizing: border-box; }
        form { margin-block-end: 1em; }
        img[align=left i] { margin-right: 3px; }
        img[align=right i] { margin-left: 3px; }
    "#;
    static SHEET: LazyLock<UserAgentStylesheet> = LazyLock::new(|| UserAgentStylesheet::parse(CSS));
    SHEET.clone()
}

impl BaseDocument {
    /// The parser has found out in which mode the document is.
    pub fn set_quirks_mode(&mut self, mode: markup5ever::interface::QuirksMode) {
        use markup5ever::interface::QuirksMode as ParserMode;
        let mode = match mode {
            ParserMode::Quirks => QuirksMode::Quirks,
            ParserMode::LimitedQuirks => QuirksMode::LimitedQuirks,
            ParserMode::NoQuirks => QuirksMode::NoQuirks,
        };
        self.is_quirky = mode == QuirksMode::Quirks;
        if !self.has_quirks_mode || self.nodes.quirks.mode == mode {
            return;
        }
        let was_quirky = self.nodes.quirks.mode == QuirksMode::Quirks;
        self.nodes.quirks.mode = mode;
        self.stylist.set_quirks_mode(mode);
        match self.is_quirky {
            true => self.add_user_agent_stylesheet(stylesheet()),
            false if was_quirky => self.remove_user_agent_stylesheet(&stylesheet()),
            false => {}
        }
        self.update_quirks();
    }

    /// The mode that styles and the layout use
    pub fn quirks_mode(&self) -> QuirksMode {
        self.nodes.quirks.mode
    }

    /// The size of the viewport may be another one.
    pub(crate) fn update_quirks(&mut self) {
        let height = self.stylist.device().au_viewport_size().height.to_f32_px();
        let quirks = &mut self.nodes.quirks;
        if quirks.viewport_height == height {
            return;
        }
        quirks.viewport_height = height;
        if quirks.mode == QuirksMode::Quirks {
            for (_, node) in self.nodes.iter_mut() {
                node.clear_layout_cache();
            }
        }
    }
}

/// Heights that differ from those in the styles of an element
#[derive(Default)]
pub(crate) struct QuirkyHeights {
    pub(crate) height: Option<f32>,
    pub(crate) min_height: Option<f32>,
}

/// The space that margins, borders and padding take up above and below the content. Percentages
/// don't count.
struct Edges {
    margin: f32,
    inner: f32,
}

impl Edges {
    fn new(style: &ComputedValues) -> Self {
        let margin = |margin: &Margin| match margin {
            Margin::LengthPercentage(length) => length.to_length().map_or(0.0, |it| it.px()),
            _ => 0.0,
        };
        let padding = |padding: &style::values::computed::NonNegativeLengthPercentage| {
            padding.0.to_length().map_or(0.0, |length| length.px())
        };
        let (margins, paddings) = (style.get_margin(), style.get_padding());
        let border = style.get_border();
        let border_width = |width: app_units::Au, style: BorderStyle| match style {
            BorderStyle::None | BorderStyle::Hidden => 0.0,
            _ => width.to_f32_px(),
        };
        let borders = border_width(border.border_top_width.0, border.border_top_style)
            + border_width(border.border_bottom_width.0, border.border_bottom_style);
        Self {
            margin: margin(&margins.margin_top) + margin(&margins.margin_bottom),
            inner: padding(&paddings.padding_top) + padding(&paddings.padding_bottom) + borders,
        }
    }
}

fn is_block(display: Display) -> bool {
    display.outside() == DisplayOutside::Block
        && matches!(
            display.inside(),
            DisplayInside::Flow | DisplayInside::FlowRoot
        )
}

fn is_in_flow(style: &ComputedValues) -> bool {
    !style.clone_position().is_absolutely_positioned() && !style.clone_float().is_floating()
}

impl Node {
    fn is_quirky(&self) -> bool {
        self.tree().quirks.mode == QuirksMode::Quirks
    }

    fn is_html_or_body(&self) -> Option<bool> {
        let element = self.element_data().filter(|it| it.name.ns == ns!(html))?;
        match element.name.local {
            local_name!("html") => Some(true),
            local_name!("body") => Some(false),
            _ => None,
        }
    }

    pub(crate) fn quirky_heights(&self, style: &ComputedValues) -> QuirkyHeights {
        let mut heights = QuirkyHeights::default();
        if !self.is_quirky() {
            return heights;
        }
        let height = style.get_position().height.clone();
        if matches!(height, Size::Auto) && self.is_html_or_body().is_some() {
            // The root element and the body fill the viewport.
            let has_ratio =
                style.get_position().aspect_ratio != style::values::computed::AspectRatio::auto();
            if style.clone_display().outside() == DisplayOutside::Block
                && is_in_flow(style)
                && !has_ratio
            {
                heights.min_height = self.content_height(style, true).map(|height| {
                    let edges = Edges::new(style);
                    use style::computed_values::box_sizing::T as BoxSizing;
                    match style.clone_box_sizing() {
                        BoxSizing::BorderBox => height + edges.inner,
                        BoxSizing::ContentBox => height,
                    }
                });
            }
        } else if let Some(percentage) = percentage_of(&height) {
            // Percentages don't need a container with a certain height.
            let is_table_part = !matches!(
                style.clone_display().inside(),
                DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::Table
            );
            if is_table_part || style.clone_position().is_absolutely_positioned() {
                return heights;
            }
            heights.height = self
                .quirky_container_height()
                .map(|container| container * percentage);
        }
        heights
    }

    /// The height that percentages of this element refer to, if that is a quirk
    /// <https://quirks.spec.whatwg.org/#the-percentage-height-calculation-quirk>
    fn quirky_container_height(&self) -> Option<f32> {
        let mut parent = self.layout_parent.get();
        while let Some(container) = parent.and_then(|id| self.tree().get(id)) {
            if container.is_anonymous() || container.is_non_atomic_inline() {
                parent = container.layout_parent.get();
                continue;
            }
            let style = container.primary_styles()?;
            return container.content_height(&style, false);
        }
        None
    }

    /// The height of the content of a block, going by those around it if it is `auto`
    fn content_height(&self, style: &ComputedValues, is_own: bool) -> Option<f32> {
        if !is_own
            && !is_block(style.clone_display())
            && !matches!(style.clone_display(), Display::InlineBlock)
        {
            return None;
        }
        let edges = Edges::new(style);
        let height = style.get_position().height.clone();
        match &height {
            Size::Auto => {}
            Size::LengthPercentage(value) => {
                use style::computed_values::box_sizing::T as BoxSizing;
                let height = match value.0.to_length() {
                    Some(length) => length.px(),
                    None => self.quirky_container_height()? * percentage_of(&height)?,
                };
                return Some(match style.clone_box_sizing() {
                    BoxSizing::BorderBox => (height - edges.inner).max(0.0),
                    BoxSizing::ContentBox => height,
                });
            }
            _ => return None,
        }
        if !is_own && !is_in_flow(style) {
            return None;
        }
        let outer = match self.is_html_or_body() {
            Some(true) => self.tree().quirks.viewport_height,
            Some(false) => {
                let html = self.parent_node()?;
                let style = html.primary_styles()?;
                html.content_height(&style, false)?
            }
            None => return self.quirky_container_height(),
        };
        Some((outer - edges.margin - edges.inner).max(0.0))
    }

    /// Whether this is a cell with a `nowrap` attribute, whose width is then also its smallest one
    /// <https://quirks.spec.whatwg.org/#the-table-cell-nowrap-minimum-width-calculation-quirk>
    pub(crate) fn has_quirky_nowrap(&self) -> bool {
        self.is_quirky() && self.attr(local_name!("nowrap")).is_some()
    }

    /// Whether lines in this cell are assumed not to end between images
    /// <https://quirks.spec.whatwg.org/#the-table-cell-width-calculation-quirk>
    pub(crate) fn has_unbroken_images(&self) -> bool {
        self.is_quirky()
            && self.primary_styles().is_some_and(|style| {
                style.clone_display().inside() == DisplayInside::TableCell
                    && matches!(style.get_position().width, Size::Auto)
            })
    }

    /// Whether this is the first thing in `<body>` or a table cell, where its margin at the top is
    /// left out
    /// <https://html.spec.whatwg.org/#margin-collapsing-quirks>
    pub(crate) fn has_quirky_top_margin(&self) -> bool {
        self.has_quirky_margin(false)
    }

    /// The same for the margin at the bottom of the last paragraph in a cell
    pub(crate) fn has_quirky_bottom_margin(&self) -> bool {
        self.data.is_element_with_tag_name(&local_name!("p")) && self.has_quirky_margin(true)
    }

    fn has_quirky_margin(&self, is_last: bool) -> bool {
        const NAMES: &[&str] = &[
            "blockquote",
            "dir",
            "dl",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "listing",
            "menu",
            "ol",
            "p",
            "plaintext",
            "pre",
            "ul",
            "xmp",
        ];
        if !self.is_quirky() {
            return false;
        }
        let is_affected = self.element_data().is_some_and(|element| {
            element.name.ns == ns!(html) && NAMES.contains(&&*element.name.local)
        });
        let Some(parent) = self.parent_node().filter(|_| is_affected) else {
            return false;
        };
        let is_in = |name: &markup5ever::LocalName| parent.data.is_element_with_tag_name(name);
        if !is_in(&local_name!("td"))
            && !is_in(&local_name!("th"))
            && (is_last || !is_in(&local_name!("body")))
        {
            return false;
        }
        let Some(index) = parent.children.iter().position(|id| *id == self.id) else {
            return false;
        };
        let siblings = match is_last {
            true => &parent.children[index + 1..],
            false => &parent.children[..index],
        };
        let is_substantial = |node: &Node| match node.text_data() {
            Some(text) => !text.content.chars().all(|c| c.is_ascii_whitespace()),
            None => node.element_data().is_some(),
        };
        !siblings.iter().any(|id| is_substantial(self.with(*id)))
    }
}

fn percentage_of(size: &Size) -> Option<f32> {
    match size {
        Size::LengthPercentage(value) => value.0.to_percentage().map(|it| it.0),
        _ => None,
    }
}
