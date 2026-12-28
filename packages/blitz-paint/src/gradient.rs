use crate::color::ToColorColor;
use kurbo::{self, Affine, Point, Rect, Vec2};
use peniko::{
    self, ColorStop, Gradient, LinearGradientPosition, RadialGradientPosition,
    SweepGradientPosition,
};
use style::color::mix::{ColorInterpolationMethod, ColorMixItem, mix_many};
use style::color::{AbsoluteColor, ColorSpace};
use style::values::generics::color::ColorMixKind;
use style::{
    OwnedSlice,
    values::{
        computed::{
            Angle, AngleOrPercentage, CSSPixelLength, Gradient as StyloGradient, LengthPercentage,
            LineDirection, Percentage,
        },
        generics::{
            NonNegative,
            color::GenericColor,
            image::{
                EndingShape, GenericCircle, GenericEllipse, GenericEndingShape, GenericGradient,
                GenericGradientItem, GradientFlags, ShapeExtent,
            },
            position::GenericPosition,
        },
        specified::{
            percentage::ToPercentage,
            position::{HorizontalPositionKeyword, VerticalPositionKeyword},
        },
    },
};

type GradientItem<T> = GenericGradientItem<GenericColor<Percentage>, T>;
type LinearGradient<'a> = (
    &'a LineDirection,
    &'a [GradientItem<LengthPercentage>],
    GradientFlags,
);
type RadialGradient<'a> = (
    &'a EndingShape<NonNegative<CSSPixelLength>, NonNegative<LengthPercentage>>,
    &'a GenericPosition<LengthPercentage, LengthPercentage>,
    &'a OwnedSlice<GenericGradientItem<GenericColor<Percentage>, LengthPercentage>>,
    GradientFlags,
);
type ConicGradient<'a> = (
    &'a Angle,
    &'a GenericPosition<LengthPercentage, LengthPercentage>,
    &'a OwnedSlice<GenericGradientItem<GenericColor<Percentage>, AngleOrPercentage>>,
    GradientFlags,
);

pub(crate) fn to_peniko_gradient(
    gradient: &StyloGradient,
    origin_rect: Rect,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    match gradient {
        // https://developer.mozilla.org/en-US/docs/Web/CSS/gradient/linear-gradient
        GenericGradient::Linear {
            direction,
            items,
            color_interpolation_method,
            flags,
            // compat_mode,
            ..
        } => linear_gradient(
            (direction, items, *flags),
            color_interpolation_method,
            origin_rect,
            scale,
            current_color,
        ),
        GenericGradient::Radial {
            shape,
            position,
            items,
            color_interpolation_method,
            flags,
            // compat_mode,
            ..
        } => radial_gradient(
            (shape, position, items, *flags),
            color_interpolation_method,
            origin_rect,
            scale,
            current_color,
        ),
        GenericGradient::Conic {
            angle,
            position,
            items,
            color_interpolation_method,
            flags,
            ..
        } => conic_gradient(
            (angle, position, items, *flags),
            color_interpolation_method,
            origin_rect,
            scale,
            current_color,
        ),
    }
}

fn linear_gradient(
    gradient: LinearGradient,
    method: &ColorInterpolationMethod,
    rect: Rect,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (direction, items, flags) = gradient;

    let center = rect.center();
    // The perpendicular at each end goes through a corner.
    let line = |direction: Vec2| {
        let half = (rect.width() * direction.x.abs() + rect.height() * direction.y.abs()) / 2.0;
        (center - direction * half, center + direction * half)
    };
    let (start, end) = match direction {
        LineDirection::Angle(angle) => {
            line(Vec2::new(angle.radians64().sin(), -angle.radians64().cos()))
        }
        LineDirection::Horizontal(horizontal) => {
            let start = Point::new(rect.x0, rect.y0 + rect.height() / 2.0);
            let end = Point::new(rect.x1, rect.y0 + rect.height() / 2.0);
            match horizontal {
                HorizontalPositionKeyword::Right => (start, end),
                HorizontalPositionKeyword::Left => (end, start),
            }
        }
        LineDirection::Vertical(vertical) => {
            let start = Point::new(rect.x0 + rect.width() / 2.0, rect.y0);
            let end = Point::new(rect.x0 + rect.width() / 2.0, rect.y1);
            match vertical {
                VerticalPositionKeyword::Top => (end, start),
                VerticalPositionKeyword::Bottom => (start, end),
            }
        }
        LineDirection::Corner(horizontal, vertical) => {
            // The color in the middle also goes through the other two corners.
            let x = match horizontal {
                HorizontalPositionKeyword::Right => rect.height(),
                HorizontalPositionKeyword::Left => -rect.height(),
            };
            let y = match vertical {
                VerticalPositionKeyword::Top => -rect.width(),
                VerticalPositionKeyword::Bottom => rect.width(),
            };
            let direction = Vec2::new(x, y);
            line(direction / direction.hypot().max(f64::MIN_POSITIVE))
        }
    };

    let gradient_length = CSSPixelLength::new((start.distance(end) / scale) as f32);
    let repeating = flags.contains(GradientFlags::REPEATING);

    let mut gradient = peniko::Gradient::new_linear(start, end).with_extend(if repeating {
        peniko::Extend::Repeat
    } else {
        peniko::Extend::Pad
    });

    let (first_offset, last_offset) = resolve_length_color_stops(
        current_color,
        items,
        method,
        gradient_length,
        &mut gradient,
        repeating,
    );
    if repeating && gradient.stops.len() > 1 {
        gradient.kind = peniko::GradientKind::Linear(LinearGradientPosition {
            start: start + (end - start) * first_offset as f64,
            end: end + (start - end) * (1.0 - last_offset) as f64,
        });
    }

    (gradient, None)
}

fn radial_gradient(
    gradient: RadialGradient,
    method: &ColorInterpolationMethod,
    rect: Rect,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (shape, position, items, flags) = gradient;
    let repeating = flags.contains(GradientFlags::REPEATING);

    let mut gradient = peniko::Gradient::new_radial((0.0, 0.0), 1.0).with_extend(if repeating {
        peniko::Extend::Repeat
    } else {
        peniko::Extend::Pad
    });

    let (width_px, height_px) = (
        resolve_gradient_length(&position.horizontal, rect.width(), scale),
        resolve_gradient_length(&position.vertical, rect.height(), scale),
    );

    let gradient_scale: Option<Vec2> = match shape {
        GenericEndingShape::Circle(circle) => {
            let radius = match circle {
                GenericCircle::Extent(extent) => match extent {
                    ShapeExtent::FarthestSide => width_px
                        .max(rect.width() - width_px)
                        .max(height_px.max(rect.height() - height_px)),
                    ShapeExtent::ClosestSide => width_px
                        .min(rect.width() - width_px)
                        .min(height_px.min(rect.height() - height_px)),
                    ShapeExtent::FarthestCorner => width_px
                        .abs()
                        .max((rect.width() - width_px).abs())
                        .hypot(height_px.abs().max((rect.height() - height_px).abs())),
                    ShapeExtent::ClosestCorner => width_px
                        .abs()
                        .min((rect.width() - width_px).abs())
                        .hypot(height_px.abs().min((rect.height() - height_px).abs())),
                    _ => 0.0,
                },
                GenericCircle::Radius(radius) => radius.0.px() as f64 * scale,
            };
            Some(Vec2::new(radius, radius))
        }
        GenericEndingShape::Ellipse(ellipse) => match ellipse {
            GenericEllipse::Extent(extent) => match extent {
                ShapeExtent::FarthestCorner | ShapeExtent::FarthestSide => {
                    let mut scale = Vec2::new(
                        width_px.max(rect.width() - width_px),
                        height_px.max(rect.height() - height_px),
                    );
                    if *extent == ShapeExtent::FarthestCorner {
                        scale *= 2.0_f64.sqrt();
                    }
                    Some(scale)
                }
                ShapeExtent::ClosestCorner | ShapeExtent::ClosestSide => {
                    let mut scale = Vec2::new(
                        width_px.min(rect.width() - width_px),
                        height_px.min(rect.height() - height_px),
                    );
                    if *extent == ShapeExtent::ClosestCorner {
                        scale *= 2.0_f64.sqrt();
                    }
                    Some(scale)
                }
                _ => None,
            },
            GenericEllipse::Radii(x, y) => Some(Vec2::new(
                resolve_gradient_length(&x.0, rect.width(), scale),
                resolve_gradient_length(&y.0, rect.height(), scale),
            )),
        },
    };

    let gradient_transform = {
        // If the gradient has no valid scale, we don't need to calculate the color stops
        if let Some(gradient_scale) = gradient_scale {
            let (first_offset, last_offset) = resolve_length_color_stops(
                current_color,
                items,
                method,
                CSSPixelLength::new((gradient_scale.x / scale) as f32),
                &mut gradient,
                repeating,
            );
            if repeating && gradient.stops.len() >= 2 {
                // There are no circles with a negative size, but the colors are the same after
                // each round.
                let length = last_offset - first_offset;
                let start = first_offset.rem_euclid(length.max(f32::MIN_POSITIVE));
                gradient.kind = peniko::GradientKind::Radial(RadialGradientPosition {
                    start_center: Point::ZERO,
                    start_radius: start,
                    end_center: Point::ZERO,
                    end_radius: start + length,
                });
            }
            Some(
                Affine::scale_non_uniform(gradient_scale.x, gradient_scale.y)
                    .then_translate(get_translation(position, rect, scale)),
            )
        } else {
            None
        }
    };

    (gradient, gradient_transform)
}

fn conic_gradient(
    gradient: ConicGradient,
    method: &ColorInterpolationMethod,
    rect: Rect,
    scale: f64,
    current_color: &AbsoluteColor,
) -> (peniko::Gradient, Option<Affine>) {
    let (angle, position, items, flags) = gradient;

    let repeating = flags.contains(GradientFlags::REPEATING);
    let mut gradient = peniko::Gradient::new_sweep((0.0, 0.0), 0.0, std::f32::consts::PI * 2.0)
        .with_extend(if repeating {
            peniko::Extend::Repeat
        } else {
            peniko::Extend::Pad
        });

    let (first_offset, last_offset) = resolve_angle_color_stops(
        current_color,
        items,
        method,
        CSSPixelLength::new(1.0),
        &mut gradient,
        repeating,
    );
    if repeating && gradient.stops.len() >= 2 {
        gradient.kind = peniko::GradientKind::Sweep(SweepGradientPosition {
            center: Point::new(0.0, 0.0),
            start_angle: std::f32::consts::PI * 2.0 * first_offset,
            end_angle: std::f32::consts::PI * 2.0 * last_offset,
        });
    }

    let gradient_transform = Some(
        Affine::rotate(angle.radians() as f64 - std::f64::consts::PI / 2.0)
            .then_translate(get_translation(position, rect, scale)),
    );

    (gradient, gradient_transform)
}

#[inline]
fn resolve_length_color_stops(
    current_color: &AbsoluteColor,
    items: &[GradientItem<LengthPercentage>],
    method: &ColorInterpolationMethod,
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
) -> (f32, f32) {
    resolve_color_stops(
        current_color,
        items,
        method,
        gradient_length,
        gradient,
        repeating,
        |gradient_length: CSSPixelLength, position: &LengthPercentage| -> Option<f32> {
            position
                .to_percentage_of(gradient_length)
                .map(|percentage| percentage.to_percentage().unwrap_or(0.0))
        },
    )
}

/// How many colors are computed between two stops if the renderer can't do it
const STEPS: u8 = 24;

/// A color or a hint, and where it is
struct Item {
    /// `None` for a hint, which is where the color between its neighbors is
    color: Option<AbsoluteColor>,
    offset: f32,
}

/// Gives every item a position that isn't before the one in front of it.
/// <https://drafts.csswg.org/css-images-4/#color-stop-fixup>
fn position_items(items: Vec<(Option<AbsoluteColor>, Option<f32>)>) -> Vec<Item> {
    let count = items.len();
    let mut result: Vec<Item> = Vec::with_capacity(count);
    // Where the last item with a position is
    let mut last_known = 0;
    let mut highest = f32::NEG_INFINITY;
    for (index, (color, offset)) in items.into_iter().enumerate() {
        let offset = match offset {
            None if index == 0 => Some(0.0),
            None if index + 1 == count => Some(1.0),
            offset => offset,
        };
        let offset = offset.map(|offset| offset.max(highest));
        result.push(Item {
            color,
            offset: offset.unwrap_or(0.0),
        });
        let Some(offset) = offset else {
            continue;
        };
        // Those without a position are spread evenly.
        let start = result[last_known].offset;
        let gap = (index - last_known) as f32;
        for (between, item) in result[last_known..index].iter_mut().enumerate().skip(1) {
            item.offset = start + (offset - start) * between as f32 / gap;
        }
        highest = offset;
        last_known = index;
    }
    result
}

fn mix(
    method: ColorInterpolationMethod,
    left: &AbsoluteColor,
    right: &AbsoluteColor,
    part: f32,
) -> AbsoluteColor {
    let items = [
        ColorMixItem::new(*left, 1.0 - part),
        ColorMixItem::new(*right, part),
    ];
    mix_many(method, &items, ColorMixKind::Css)
}

#[inline]
fn resolve_color_stops<T>(
    current_color: &AbsoluteColor,
    items: &[GradientItem<T>],
    method: &ColorInterpolationMethod,
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
    item_resolver: impl Fn(CSSPixelLength, &T) -> Option<f32>,
) -> (f32, f32) {
    let resolve = |position: &T| item_resolver(gradient_length, position);
    let items = items.iter().map(|item| match item {
        GenericGradientItem::SimpleColorStop(color) => {
            (Some(color.resolve_to_absolute(current_color)), None)
        }
        GenericGradientItem::ComplexColorStop { color, position } => (
            Some(color.resolve_to_absolute(current_color)),
            resolve(position),
        ),
        GenericGradientItem::InterpolationHint(position) => (None, resolve(position)),
    });
    let items = position_items(items.collect());

    // Other spaces have to be approximated by more stops.
    let is_srgb = method.space == ColorSpace::Srgb;
    let mut stops: Vec<(AbsoluteColor, f32)> = Vec::new();
    let mut hint = None;
    for item in items {
        let Some(color) = item.color else {
            hint = Some(item.offset);
            continue;
        };
        if let Some((last, start)) = stops.last().copied() {
            let length = item.offset - start;
            let hint = hint.take();
            // Where the color in the middle is
            let middle = hint.map_or(0.5, |hint| (hint - start) / length);
            if length > 0.0 && (!is_srgb || middle != 0.5) {
                if middle <= 0.0 {
                    stops.push((color, start));
                } else if middle >= 1.0 {
                    stops.push((last, item.offset));
                } else {
                    let exponent = 0.5_f32.log(middle);
                    for step in 1..STEPS {
                        let part = f32::from(step) / f32::from(STEPS);
                        let color = mix(*method, &last, &color, part.powf(exponent));
                        stops.push((color, start + length * part));
                    }
                }
            }
        }
        stops.push((color, item.offset));
    }
    let (Some((first, first_offset)), Some((last, last_offset))) =
        (stops.first().copied(), stops.last().copied())
    else {
        return (0.0, 1.0);
    };
    let stop = |color: &AbsoluteColor, offset: f32| ColorStop {
        color: color.as_dynamic_color(),
        offset,
    };

    if repeating && last_offset > first_offset {
        let length = last_offset - first_offset;
        let relative = |offset: f32| ((offset - first_offset) / length).clamp(0.0, 1.0);
        let stops = stops.iter();
        gradient
            .stops
            .extend(stops.map(|(color, offset)| stop(color, relative(*offset))));
        return (first_offset, last_offset);
    }
    if repeating {
        // The period has no length, which is as if there was only the last color.
        gradient.stops.push(stop(&last, 0.0));
        gradient.stops.push(stop(&last, 1.0));
        return (0.0, 1.0);
    }

    // Only what is between 0 and 1 counts.
    if first_offset > 0.0 {
        gradient.stops.push(stop(&first, 0.0));
    }
    let color_at = |(left, start): (AbsoluteColor, f32), (right, end): (AbsoluteColor, f32), at| {
        let part = (at - start) / (end - start);
        mix(ColorInterpolationMethod::srgb(), &left, &right, part)
    };
    let mut previous: Option<(AbsoluteColor, f32)> = None;
    for (color, offset) in stops {
        if let Some(previous) = previous {
            for edge in [0.0, 1.0] {
                if previous.1 < edge && offset > edge {
                    let color = color_at(previous, (color, offset), edge);
                    gradient.stops.push(stop(&color, edge));
                }
            }
        }
        if (0.0..=1.0).contains(&offset) {
            gradient.stops.push(stop(&color, offset));
        }
        previous = Some((color, offset));
    }
    if last_offset < 0.0 {
        gradient.stops.push(stop(&last, 0.0));
    }
    if last_offset < 1.0 {
        gradient.stops.push(stop(&last, 1.0));
    }
    if gradient.stops.is_empty() {
        gradient.stops.push(stop(&first, 0.0));
        gradient.stops.push(stop(&first, 1.0));
    }
    (0.0, 1.0)
}

#[inline]
fn resolve_angle_color_stops(
    current_color: &AbsoluteColor,
    items: &[GradientItem<AngleOrPercentage>],
    method: &ColorInterpolationMethod,
    gradient_length: CSSPixelLength,
    gradient: &mut Gradient,
    repeating: bool,
) -> (f32, f32) {
    resolve_color_stops(
        current_color,
        items,
        method,
        gradient_length,
        gradient,
        repeating,
        |_gradient_length: CSSPixelLength, position: &AngleOrPercentage| -> Option<f32> {
            match position {
                AngleOrPercentage::Angle(angle) => {
                    Some(angle.radians() / (std::f64::consts::PI * 2.0) as f32)
                }
                AngleOrPercentage::Percentage(percentage) => {
                    Some(percentage.to_percentage().unwrap_or(0.0))
                }
            }
        },
    )
}

#[inline]
fn resolve_gradient_length(value: &LengthPercentage, basis: f64, scale: f64) -> f64 {
    // Percentage resolution can overflow even though computed lengths are finite.
    let length = value.resolve(CSSPixelLength::new((basis / scale) as f32));
    length.px().clamp(f32::MIN, f32::MAX) as f64 * scale
}

#[inline]
fn get_translation(
    position: &GenericPosition<LengthPercentage, LengthPercentage>,
    rect: Rect,
    scale: f64,
) -> Vec2 {
    Vec2::new(
        rect.x0 + resolve_gradient_length(&position.horizontal, rect.width(), scale),
        rect.y0 + resolve_gradient_length(&position.vertical, rect.height(), scale),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_completed_and_sorted() {
        let color = || Some(AbsoluteColor::BLACK);
        let positions = |offsets: &[Option<f32>]| -> Vec<f32> {
            let items = offsets.iter().map(|offset| (color(), *offset)).collect();
            position_items(items).iter().map(|it| it.offset).collect()
        };
        assert_eq!(positions(&[None, None, None]), [0.0, 0.5, 1.0]);
        let mixed = [Some(0.2), None, None, Some(0.5), Some(0.1), None];
        let expected = [0.2, 0.3, 0.4, 0.5, 0.5, 1.0];
        for (position, expected) in positions(&mixed).iter().zip(expected) {
            assert!((position - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn gradient_percentage_overflow_is_clamped() {
        for percentage in [f32::MAX, f32::MIN] {
            let value = LengthPercentage::new_percent(Percentage(percentage));
            assert_eq!(
                resolve_gradient_length(&value, 300.0, 1.0),
                percentage as f64
            );
        }
    }

    #[test]
    fn finite_gradient_lengths_are_preserved() {
        let length = LengthPercentage::new_length(CSSPixelLength::new(-12.0));
        let percentage = LengthPercentage::new_percent(Percentage(-0.5));
        assert_eq!(resolve_gradient_length(&length, 300.0, 1.0), -12.0);
        assert_eq!(resolve_gradient_length(&length, 600.0, 2.0), -24.0);
        assert_eq!(resolve_gradient_length(&percentage, 300.0, 1.0), -150.0);
        assert_eq!(resolve_gradient_length(&percentage, 600.0, 2.0), -300.0);
    }
}
