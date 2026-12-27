//! The value of `<input type="range">`.
//!
//! See <https://html.spec.whatwg.org/multipage/input.html#range-state-(type=range)>

use markup5ever::local_name;

use super::{ElementData, SpecialElementData};

/// The attributes that constrain the value of a range input.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RangeLimits {
    min: f64,
    max: f64,
    /// The distance between allowed values, or `None` for `step="any"`
    step: Option<f64>,
    /// A value that is allowed, which the others are a multiple of the step away from
    step_base: f64,
    /// The number of decimal places that every allowed value fits in
    decimals: usize,
}

/// Parse a [valid floating-point number](https://html.spec.whatwg.org/#valid-floating-point-number).
pub(crate) fn parse_number(value: &str) -> Option<f64> {
    // Rust also accepts "inf", "nan" and a leading "+".
    let is_valid = value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'+' | b'e' | b'E'))
        && !value.starts_with('+');
    is_valid
        .then(|| value.parse::<f64>().ok())
        .flatten()
        .filter(|number| number.is_finite())
}

fn decimal_places(value: &str) -> usize {
    let (number, exponent) = value.split_once(['e', 'E']).unwrap_or((value, "0"));
    let fraction = number.split_once('.').map_or(0, |(_, digits)| digits.len());
    let exponent: i64 = exponent.parse().unwrap_or(0);
    // More digits than this are beyond the precision of a double anyway.
    (fraction as i64).saturating_sub(exponent).clamp(0, 17) as usize
}

impl RangeLimits {
    fn new(element: &ElementData) -> Self {
        let number = |attr: Option<&str>| {
            attr.and_then(|value| Some((parse_number(value)?, decimal_places(value))))
        };
        let min = number(element.attr(local_name!("min")));
        let max = number(element.attr(local_name!("max")));
        let value = number(element.attr(local_name!("value")));
        let step_attr = element.attr(local_name!("step"));
        let step = number(step_attr).filter(|(step, _)| *step > 0.0);

        let (step_base, base_decimals) = min.or(value).unwrap_or((0.0, 0));
        let min = min.map_or(0.0, |(min, _)| min);
        Self {
            min,
            // A maximum below the minimum leaves only the minimum.
            max: max.map_or(100.0, |(max, _)| max).max(min),
            step: match step {
                Some((step, _)) => Some(step),
                None if step_attr.is_some_and(|step| step.eq_ignore_ascii_case("any")) => None,
                None => Some(1.0),
            },
            step_base,
            decimals: step.map_or(0, |(_, decimals)| decimals).max(base_decimals),
        }
    }

    /// The allowed value that is closest to `value`.
    fn sanitize(&self, value: f64) -> f64 {
        let value = value.clamp(self.min, self.max);
        let Some(step) = self.step else {
            return value;
        };
        // Round halfway cases up.
        let steps = ((value - self.step_base) / step + 0.5).floor();
        let first = ((self.min - self.step_base) / step).ceil();
        let last = ((self.max - self.step_base) / step + 1e-9).floor();
        if last < first {
            // No allowed value is within the limits.
            return self.min;
        }
        let value = self.step_base + steps.clamp(first, last) * step;
        // Drop the error of the binary arithmetic: 3 steps of 0.1 are 0.3.
        format!("{value:.*}", self.decimals)
            .parse()
            .unwrap_or(value)
    }
}

impl ElementData {
    pub fn is_range_input(&self) -> bool {
        self.name.local == local_name!("input")
            && self
                .attr(local_name!("type"))
                .is_some_and(|ty| ty.eq_ignore_ascii_case("range"))
    }

    /// The value of an `<input type="range">`, or `None` for other elements
    pub fn range_input_value(&self) -> Option<f64> {
        if !self.is_range_input() {
            return None;
        }
        let limits = RangeLimits::new(self);
        let value = match self.special_data {
            SpecialElementData::RangeInput(value) => Some(value),
            _ => self.attr(local_name!("value")).and_then(parse_number),
        };
        Some(limits.sanitize(value.unwrap_or(limits.min + (limits.max - limits.min) / 2.0)))
    }

    /// How far the value of an `<input type="range">` is between its limits, from 0 to 1
    pub fn range_input_fraction(&self) -> Option<f64> {
        let value = self.range_input_value()?;
        let RangeLimits { min, max, .. } = RangeLimits::new(self);
        Some(if max > min {
            (value - min) / (max - min)
        } else {
            0.0
        })
    }

    /// The minimum, the maximum and the step (unless any value is allowed) of an
    /// `<input type="range">`
    pub fn range_input_limits(&self) -> Option<(f64, f64, Option<f64>)> {
        self.is_range_input().then(|| {
            let limits = RangeLimits::new(self);
            (limits.min, limits.max, limits.step)
        })
    }

    /// Set the value of an `<input type="range">` to the closest allowed one. Returns whether
    /// that changed it.
    pub fn set_range_input_value(&mut self, value: f64) -> bool {
        let Some(previous) = self.range_input_value() else {
            return false;
        };
        let value = RangeLimits::new(self).sanitize(value);
        self.special_data = SpecialElementData::RangeInput(value);
        value != previous
    }

    /// Go back to the value that the `value` attribute gives an `<input type="range">`. Returns
    /// whether that changed it.
    pub fn reset_range_input_value(&mut self) -> bool {
        let previous = self.range_input_value();
        if let SpecialElementData::RangeInput(_) = self.special_data {
            self.special_data = SpecialElementData::None;
        }
        self.range_input_value() != previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Attribute, qual_name};

    fn range(attrs: &[(&str, &str)]) -> ElementData {
        let attrs = [("type", "range")].iter().chain(attrs);
        ElementData::new(
            qual_name!("input", html),
            attrs
                .map(|(name, value)| Attribute {
                    name: markup5ever::QualName::new(None, markup5ever::ns!(), (*name).into()),
                    value: value.to_string(),
                })
                .collect(),
        )
    }

    #[test]
    fn values_follow_the_attributes() {
        for (attrs, value) in [
            (&[][..], 50.0),
            (&[("value", "20")], 20.0),
            (&[("value", "x")], 50.0),
            (&[("value", "inf")], 50.0),
            (&[("value", "500")], 100.0),
            (&[("min", "10"), ("max", "20")], 15.0),
            (&[("min", "10"), ("max", "0")], 10.0),
            (&[("min", "200")], 200.0),
            (&[("min", "0"), ("max", "10"), ("step", "3")], 6.0),
            (
                &[("value", "10"), ("max", "10"), ("step", "3"), ("min", "0")],
                9.0,
            ),
            (
                &[
                    ("min", "0"),
                    ("max", "1"),
                    ("step", "0.1"),
                    ("value", "0.32"),
                ],
                0.3,
            ),
            // Without a minimum, steps are counted from the value attribute.
            (&[("max", "1"), ("step", "0.1"), ("value", "0.32")], 0.32),
            (&[("max", "1"), ("step", "any"), ("value", "0.123")], 0.123),
            (&[("min", "0"), ("step", "0"), ("value", "1.4")], 1.0),
            (&[("min", "0.5"), ("max", "0.7"), ("step", "5")], 0.5),
        ] {
            assert_eq!(range(attrs).range_input_value(), Some(value), "{attrs:?}");
        }
    }

    #[test]
    fn set_values_are_rounded_to_a_step() {
        let mut element = range(&[("min", "0"), ("max", "1"), ("step", "0.1")]);
        assert!(element.set_range_input_value(0.31));
        assert_eq!(element.range_input_value(), Some(0.3));
        assert!(!element.set_range_input_value(0.29));
        assert!(element.set_range_input_value(f64::MAX));
        assert_eq!(element.range_input_value(), Some(1.0));
        assert_eq!(element.range_input_fraction(), Some(1.0));
        assert!(element.reset_range_input_value());
        assert_eq!(element.range_input_value(), Some(0.5));
        assert_eq!(
            ElementData::new(qual_name!("input", html), vec![]).range_input_value(),
            None
        );
    }
}
