//! Sizes that Taffy knows nothing about: `calc-size()`, and in `min-*` and `max-*` those that depend
//! on the content or the space for the box. See <https://drafts.csswg.org/css-sizing-4/> and
//! <https://drafts.csswg.org/css-values-5/#calc-size>.
//!
//! Widths are turned into lengths and percentages before the box around them is laid out, see
//! [`LayoutPassState::prepare_used_sizes`]. The height of the content is only known after that has
//! been laid out, so heights are corrected then, see [`LayoutPassState::apply_content_heights`].

use std::sync::Arc;

use blitz_traits::node_id::NodeId;
use style::values::computed::length::{CalcSize, CalcSizeBasis};
use style::values::computed::length_percentage::LengthPercentage;
use style::values::computed::{Inset, Length, MaxSize, Size};
use style::values::generics::NonNegative;
use style::values::generics::calc::MinMaxOp;
use style::values::generics::flex::FlexBasis;
use style::values::generics::length::GenericMargin;
use style::values::generics::position::GenericInset;
use stylo_taffy::{CopyStyleGetters as _, UsedSizes};
use taffy::{
    AvailableSpace, LayoutInput, LayoutOutput, LayoutPartialTree as _, Line, RequestedAxis,
    ResolveOrZero as _, RunMode, Size as TaffySize, SizingMode,
};

use super::{LayoutPassState, resolve_calc_value};

/// A value of any of the size properties
#[derive(Clone)]
enum Wanted {
    /// Taffy can do it.
    Other,
    MinContent,
    MaxContent,
    FitContent,
    FitContentUpTo(LengthPercentage),
    Stretch,
    StretchIn(LengthPercentage),
    CalcSize(CalcSize),
}

macro_rules! wanted {
    ($size:ident, $value:expr) => {
        match $value {
            $size::MinContent => Wanted::MinContent,
            $size::MaxContent => Wanted::MaxContent,
            $size::FitContent => Wanted::FitContent,
            $size::FitContentFunction(limit) => Wanted::FitContentUpTo(limit.0.clone()),
            $size::Stretch | $size::WebkitFillAvailable => Wanted::Stretch,
            $size::StretchFunction(size) => Wanted::StretchIn(size.0.clone()),
            $size::CalcSize(size) => match size.flattened() {
                Some(size) => Wanted::CalcSize(size),
                None => Wanted::Other,
            },
            _ => Wanted::Other,
        }
    };
}

impl Wanted {
    fn is_some(&self) -> bool {
        !matches!(self, Self::Other)
    }

    /// Whether this height depends on that of the content
    fn needs_content(&self) -> bool {
        !matches!(self, Self::Other | Self::Stretch | Self::StretchIn(_))
    }

    /// Only those that Taffy can't do in `width` and `height`
    fn of_size(size: &Size) -> Self {
        match size {
            Size::CalcSize(_) | Size::StretchFunction(_) => wanted!(Size, size),
            _ => Self::Other,
        }
    }

    fn of_min(size: &Size) -> Self {
        match wanted!(Size, size) {
            // Only flex items have an automatic minimum size other than zero, which Taffy finds.
            Self::CalcSize(size) if size.basis == CalcSizeBasis::Auto => Self::CalcSize(CalcSize {
                basis: CalcSizeBasis::LengthPercentage(NonNegative(length(0.0))),
                ..size
            }),
            wanted => wanted,
        }
    }

    fn of_max(size: &MaxSize) -> Self {
        wanted!(MaxSize, size)
    }
}

/// Whether [`Wanted`] would have anything for this style. It is called for all boxes.
fn is_needed(style: &style::properties::ComputedValues) -> bool {
    let it = style.get_position();
    let is_special = |size: &Size| {
        !matches!(
            size,
            Size::Auto | Size::LengthPercentage(_) | Size::AnchorSizeFunction(_)
        )
    };
    let is_special_max =
        |size: &MaxSize| !matches!(size, MaxSize::None | MaxSize::LengthPercentage(_));
    matches!(it.width, Size::CalcSize(_) | Size::StretchFunction(_))
        || matches!(it.height, Size::CalcSize(_) | Size::StretchFunction(_))
        || matches!(&it.flex_basis, FlexBasis::Size(size) if is_special(size))
        || is_special(&it.min_width)
        || is_special(&it.min_height)
        || is_special_max(&it.max_width)
        || is_special_max(&it.max_height)
}

fn length(px: f32) -> LengthPercentage {
    LengthPercentage::new_length(Length::new(px))
}

/// What the sizes of a box in one direction are made from
struct Axis {
    /// The width with all possible breaks in the text and with none, if they have been measured
    min_content: Option<f32>,
    max_content: Option<f32>,
    /// What is left of the space for the box
    margins: Vec<LengthPercentage>,
    /// Whether `auto` fills it
    fills: bool,
}

impl Axis {
    fn stretch(&self, size: Option<&LengthPercentage>) -> LengthPercentage {
        let size = size.cloned().unwrap_or(LengthPercentage::hundred_percent());
        size.minus(&self.margins)
    }

    fn fit_content(&self, space: &LengthPercentage) -> Option<LengthPercentage> {
        let at_least = LengthPercentage::min_max(&length(self.min_content?), space, MinMaxOp::Max);
        let max_content = length(self.max_content?);
        Some(LengthPercentage::min_max(
            &max_content,
            &at_least,
            MinMaxOp::Min,
        ))
    }

    fn basis(&self, basis: &CalcSizeBasis) -> Option<LengthPercentage> {
        Some(match basis {
            CalcSizeBasis::Any => LengthPercentage::new_length(Length::new(0.0)),
            CalcSizeBasis::Auto if self.fills => self.stretch(None),
            CalcSizeBasis::Auto | CalcSizeBasis::FitContent => {
                self.fit_content(&self.stretch(None))?
            }
            CalcSizeBasis::Content | CalcSizeBasis::MaxContent => length(self.max_content?),
            CalcSizeBasis::MinContent => length(self.min_content?),
            CalcSizeBasis::Stretch | CalcSizeBasis::WebkitFillAvailable => self.stretch(None),
            CalcSizeBasis::LengthPercentage(size) => size.0.clone(),
            CalcSizeBasis::CalcSize(_) => return None,
        })
    }

    fn resolve(&self, wanted: &Wanted) -> Option<LengthPercentage> {
        match wanted {
            Wanted::Other => None,
            Wanted::MinContent => self.min_content.map(length),
            Wanted::MaxContent => self.max_content.map(length),
            Wanted::FitContent => self.fit_content(&self.stretch(None)),
            Wanted::FitContentUpTo(limit) => self.fit_content(limit),
            Wanted::Stretch => Some(self.stretch(None)),
            Wanted::StretchIn(size) => Some(self.stretch(Some(size))),
            Wanted::CalcSize(CalcSize { calculation, .. }) if !calculation.0.has_size_keyword() => {
                Some(calculation.0.clone())
            }
            Wanted::CalcSize(CalcSize { basis, calculation }) => {
                calculation.0.with_size(&self.basis(basis)?)
            }
        }
    }
}

impl LayoutPassState<'_> {
    /// Finds the sizes of the boxes in this one, which is about to be laid out.
    pub(super) fn prepare_used_sizes(&mut self, parent_id: NodeId) {
        let children: Vec<NodeId> = {
            let children = self.nodes[parent_id].layout_children.borrow();
            let children = children.iter().flatten().copied();
            children
                .filter(|child_id| {
                    let child = &self.nodes[*child_id];
                    let has_sizes = child
                        .element_data()
                        .is_some_and(|element| element.used_sizes.is_some());
                    has_sizes
                        || child
                            .primary_styles()
                            .is_some_and(|style| is_needed(&style))
                })
                .collect()
        };
        for child_id in children {
            let sizes = self.used_sizes_of(parent_id, child_id);
            let Some(element) = self.nodes[child_id].element_data_mut() else {
                continue;
            };
            if element.used_sizes.as_deref() != sizes.as_ref() {
                element.used_sizes = sizes.map(Arc::new);
            }
        }
    }

    fn used_sizes_of(&mut self, parent_id: NodeId, node_id: NodeId) -> Option<UsedSizes> {
        use style::values::computed::Float;
        use style::values::specified::box_::{DisplayInside, DisplayOutside};

        let node = &self.nodes[node_id];
        let style = node.primary_styles()?;
        if !is_needed(&style) {
            return None;
        }
        let parent_style = self.nodes[parent_id].primary_styles();
        let is_vertical =
            |style: &style::properties::ComputedValues| style.writing_mode.is_vertical();
        let parent_is_vertical = parent_style.as_ref().is_some_and(|it| is_vertical(it));
        if is_vertical(&style) || parent_is_vertical {
            return None;
        }
        let parent_display = parent_style.as_ref().map(|it| it.clone_display().inside());
        let is_row = parent_style.as_ref().is_some_and(|it| {
            use style::properties::longhands::flex_direction::computed_value::T;
            matches!(it.get_position().flex_direction, T::Row | T::RowReverse)
        });
        let is_flex_item = parent_display == Some(DisplayInside::Flex);
        let display = style.clone_display();
        let is_replaced = node
            .element_data()
            .is_some_and(|element| super::replaced::is_replaced_element(&element.name.local));
        let fills = matches!(
            parent_display,
            None | Some(DisplayInside::Flow | DisplayInside::FlowRoot)
        ) && display.outside() == DisplayOutside::Block
            && display.inside() != DisplayInside::Table
            && style.get_box().float == Float::None
            && !node.is_out_of_flow()
            && !is_replaced;

        let it = style.get_position();
        let width = Wanted::of_size(&it.width);
        let min_width = Wanted::of_min(&it.min_width);
        let max_width = Wanted::of_max(&it.max_width);
        let flex_basis = match &it.flex_basis {
            FlexBasis::Size(size) if is_flex_item => Wanted::of_size(size),
            _ => Wanted::Other,
        };
        // The others depend on the height of the content.
        let height = Some(Wanted::of_size(&it.height)).filter(|it| !it.needs_content());
        let min_height = Some(Wanted::of_min(&it.min_height)).filter(|it| !it.needs_content());
        let max_height = Some(Wanted::of_max(&it.max_height)).filter(|it| !it.needs_content());

        let content_box = it.box_sizing
            == style::properties::longhands::box_sizing::computed_value::T::ContentBox;
        let is_out_of_flow = node.is_out_of_flow();
        let edges = |[one, other]: [&GenericMargin<LengthPercentage>; 2],
                     insets: [&Inset; 2],
                     padding: [&NonNegative<LengthPercentage>; 2],
                     border: [f32; 2]| {
            let mut edges = Vec::new();
            for margin in [one, other] {
                if let GenericMargin::LengthPercentage(margin) = margin {
                    edges.push(margin.clone());
                }
            }
            for inset in insets {
                if let (GenericInset::LengthPercentage(inset), true) = (inset, is_out_of_flow) {
                    edges.push(inset.clone());
                }
            }
            if content_box {
                edges.extend(padding.map(|padding| padding.0.clone()));
                edges.extend(border.map(length));
            }
            edges
        };
        let margin = style.get_margin();
        let padding = style.get_padding();
        let border = {
            use taffy::CoreStyle as _;
            let border = node.layout_style().border();
            border.resolve_or_zero(None, resolve_calc_value)
        };
        let horizontal = edges(
            [&margin.margin_left, &margin.margin_right],
            [&it.left, &it.right],
            [&padding.padding_left, &padding.padding_right],
            [border.left, border.right],
        );
        let vertical = edges(
            [&margin.margin_top, &margin.margin_bottom],
            [&it.top, &it.bottom],
            [&padding.padding_top, &padding.padding_bottom],
            [border.top, border.bottom],
        );
        let own_edges = match content_box {
            true => {
                let padding = |padding: &NonNegative<LengthPercentage>| {
                    padding.0.resolve(Length::new(0.0)).px()
                };
                border.left
                    + border.right
                    + padding(&style.get_padding().padding_left)
                    + padding(&style.get_padding().padding_right)
            }
            false => 0.0,
        };
        // Percentages in the content depend on it.
        let vertical_edges = {
            use taffy::CoreStyle as _;
            let padding = node.layout_style().padding();
            let padding = padding.resolve_or_zero(None, resolve_calc_value);
            (padding + border).vertical_axis_sum()
        };
        let own_height = match &it.height {
            Size::LengthPercentage(height) if !height.0.depends_on_percentage() => {
                let edges = vertical_edges;
                let height = height.0.resolve(Length::new(0.0)).px();
                Some(if content_box {
                    height + edges
                } else {
                    height.max(edges)
                })
            }
            _ => None,
        };
        let ratio = {
            use taffy::CoreStyle as _;
            node.layout_style().aspect_ratio()
        };
        drop(style);
        drop(parent_style);

        let needs_width = [&width, &min_width, &max_width, &flex_basis]
            .iter()
            .any(|it| it.is_some());
        let mut measure = |space: AvailableSpace| {
            if let (Some(height), Some(ratio), false) = (own_height, ratio, is_replaced) {
                return match content_box {
                    true => (height - vertical_edges) * ratio,
                    false => height * ratio,
                };
            }
            let output = self.compute_child_layout(
                super::taffy_node_id(node_id),
                LayoutInput {
                    known_dimensions: TaffySize {
                        width: None,
                        height: own_height,
                    },
                    known_dimensions_are_definite: TaffySize {
                        width: true,
                        height: true,
                    },
                    parent_size: TaffySize::NONE,
                    available_space: TaffySize {
                        width: space,
                        height: AvailableSpace::MaxContent,
                    },
                    sizing_mode: SizingMode::ContentSize,
                    axis: RequestedAxis::Horizontal,
                    run_mode: RunMode::ComputeSize,
                    vertical_margins_are_collapsible: Line::FALSE,
                },
            );
            (output.size.width - own_edges).max(0.0)
        };
        let axis = Axis {
            min_content: needs_width.then(|| measure(AvailableSpace::MinContent)),
            max_content: needs_width.then(|| measure(AvailableSpace::MaxContent)),
            margins: horizontal,
            fills,
        };
        let vertical = Axis {
            min_content: None,
            max_content: None,
            margins: vertical,
            fills: false,
        };
        let resolve_height = |height: Option<Wanted>| vertical.resolve(&height?);
        Some(UsedSizes {
            width: axis.resolve(&width),
            min_width: axis.resolve(&min_width),
            max_width: axis.resolve(&max_width),
            flex_basis: match is_row {
                true => axis.resolve(&flex_basis),
                false => vertical.resolve(&flex_basis),
            },
            height: resolve_height(height),
            min_height: resolve_height(min_height),
            max_height: resolve_height(max_height),
        })
    }

    /// Lays out a box whose height depends on that of its content in another way than `auto`.
    pub(super) fn apply_content_heights(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        mut lay_out: impl FnMut(&mut Self, LayoutInput) -> LayoutOutput,
    ) -> Option<LayoutOutput> {
        let node = &self.nodes[node_id];
        let style = node.primary_styles()?;
        if !is_needed(&style) || style.writing_mode.is_vertical() {
            return None;
        }
        let it = style.get_position();
        let height = Wanted::of_size(&it.height);
        let min_height = Wanted::of_min(&it.min_height);
        let max_height = Wanted::of_max(&it.max_height);
        let has_height = inputs.known_dimensions.height.is_some() || !height.needs_content();
        if inputs.sizing_mode == SizingMode::ContentSize && !has_height {
            // Its content is wanted, and not its style.
            return None;
        }
        if has_height && !min_height.needs_content() && !max_height.needs_content() {
            return None;
        }
        let content_box = it.box_sizing
            == style::properties::longhands::box_sizing::computed_value::T::ContentBox;
        drop(style);

        let base = inputs.parent_size;
        let layout_style = self.child_layout_style(&self.nodes[node_id]);
        let edges = {
            use taffy::CoreStyle as _;
            let padding = layout_style
                .padding()
                .resolve_or_zero(base.width, resolve_calc_value);
            let border = layout_style
                .border()
                .resolve_or_zero(base.width, resolve_calc_value);
            (padding + border).vertical_axis_sum()
        };
        let inset = if content_box { edges } else { 0.0 };
        let margin = {
            use taffy::CoreStyle as _;
            let margin = layout_style
                .margin()
                .resolve_or_zero(base.width, resolve_calc_value);
            margin.vertical_axis_sum()
        };
        let limits = {
            use taffy::{CoreStyle as _, MaybeResolve as _};
            let min = layout_style.min_size().height;
            let max = layout_style.max_size().height;
            (
                min.maybe_resolve(base.height, resolve_calc_value),
                max.maybe_resolve(base.height, resolve_calc_value),
            )
        };
        drop(layout_style);

        let first = lay_out(self, inputs);
        let content = lay_out(
            self,
            LayoutInput {
                known_dimensions: TaffySize {
                    width: Some(first.size.width),
                    height: None,
                },
                sizing_mode: SizingMode::ContentSize,
                axis: RequestedAxis::Vertical,
                run_mode: RunMode::ComputeSize,
                available_space: TaffySize {
                    height: AvailableSpace::MaxContent,
                    ..inputs.available_space
                },
                ..inputs
            },
        );
        let content = (content.size.height - inset).max(0.0);
        let resolve =
            |size: &LengthPercentage| size.resolve(Length::new(base.height.unwrap_or(0.0))).px();
        // Percentages of a height that isn't known are the same as `auto`.
        let definite = |size: &LengthPercentage| match base.height {
            None if size.depends_on_percentage() => None,
            _ => Some(resolve(size)),
        };
        let stretch = base.height.map(|height| (height - margin - inset).max(0.0));
        let resolve = |wanted: &Wanted| match wanted {
            Wanted::Other | Wanted::Stretch | Wanted::StretchIn(_) => None,
            Wanted::MinContent
            | Wanted::MaxContent
            | Wanted::FitContent
            | Wanted::FitContentUpTo(_) => Some(content),
            Wanted::CalcSize(CalcSize { basis, calculation }) => {
                let size = match basis {
                    CalcSizeBasis::Any => 0.0,
                    CalcSizeBasis::LengthPercentage(size) => definite(&size.0).unwrap_or(content),
                    CalcSizeBasis::Stretch | CalcSizeBasis::WebkitFillAvailable => {
                        stretch.unwrap_or(content)
                    }
                    _ => content,
                };
                let size = calculation.0.with_size(&length(size))?;
                Some(resolve(&size))
            }
        };

        let mut used = match has_height {
            true => first.size.height,
            false => resolve(&height).map_or(first.size.height, |height| height + inset),
        };
        let max = resolve(&max_height).or(limits.1);
        if let Some(max) = max {
            used = used.min(max + inset);
        }
        let min = resolve(&min_height).or(limits.0);
        if let Some(min) = min {
            used = used.max(min + inset);
        }
        used = used.max(edges);
        if (used - first.size.height).abs() < 0.001 {
            return Some(first);
        }
        if inputs.run_mode == RunMode::ComputeSize {
            let mut output = first;
            output.size.height = used;
            return Some(output);
        }
        Some(lay_out(
            self,
            LayoutInput {
                known_dimensions: TaffySize {
                    width: Some(first.size.width),
                    height: Some(used),
                },
                ..inputs
            },
        ))
    }
}
