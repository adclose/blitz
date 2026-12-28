//! The values of `<progress>` and `<meter>`.

use markup5ever::{LocalName, local_name, ns};

use super::ElementData;

/// What a `<progress>` or `<meter>` shows
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gauge {
    /// How much of it is filled, unless that isn't known
    pub fraction: Option<f64>,
    pub quality: GaugeQuality,
}

/// How good the value of a gauge is
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaugeQuality {
    Progress,
    Optimum,
    Suboptimum,
    EvenLessGood,
}

/// The numbers of a `<meter>`, clamped to each other as HTML asks for
///
/// <https://html.spec.whatwg.org/multipage/form-elements.html#the-meter-element>
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterValues {
    pub min: f64,
    pub max: f64,
    pub low: f64,
    pub high: f64,
    pub optimum: f64,
    pub value: f64,
}

impl ElementData {
    fn number_attr(&self, name: LocalName) -> Option<f64> {
        let value = self
            .attr(name)?
            .trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
        let is_number_char =
            |c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E');
        let mut end = value.find(|c| !is_number_char(c)).unwrap_or(value.len());
        // Take the longest prefix that is a number.
        while end > 0 {
            if let Ok(number) = value[..end].parse::<f64>() {
                return Some(number).filter(|number| number.is_finite());
            }
            end -= 1;
        }
        None
    }

    /// The highest value of a `<progress>`
    pub fn progress_max(&self) -> f64 {
        self.number_attr(local_name!("max"))
            .filter(|max| *max > 0.0)
            .unwrap_or(1.0)
    }

    /// The value of a `<progress>`, or `None` if it is indeterminate
    pub fn progress_value(&self) -> Option<f64> {
        self.attr(local_name!("value"))?;
        let value = self.number_attr(local_name!("value")).unwrap_or(0.0);
        Some(value.clamp(0.0, self.progress_max()))
    }

    pub fn meter_values(&self) -> MeterValues {
        let min = self.number_attr(local_name!("min")).unwrap_or(0.0);
        let max = self.number_attr(local_name!("max")).unwrap_or(1.0).max(min);
        let within = |name: LocalName, default: f64, min: f64| {
            self.number_attr(name).unwrap_or(default).clamp(min, max)
        };
        let low = within(local_name!("low"), min, min);
        MeterValues {
            min,
            max,
            low,
            high: within(local_name!("high"), max, low),
            optimum: within(local_name!("optimum"), (min + max) / 2.0, min),
            value: within(local_name!("value"), 0.0, min),
        }
    }

    pub fn is_gauge(&self) -> bool {
        self.name.ns == ns!(html)
            && matches!(
                self.name.local,
                local_name!("progress") | local_name!("meter")
            )
    }

    /// What to show for a `<progress>` or `<meter>`
    pub fn gauge(&self) -> Option<Gauge> {
        if !self.is_gauge() {
            return None;
        }
        if self.name.local == local_name!("progress") {
            return Some(Gauge {
                fraction: self
                    .progress_value()
                    .map(|value| value / self.progress_max()),
                quality: GaugeQuality::Progress,
            });
        }

        let meter = self.meter_values();
        let range = meter.max - meter.min;
        let fraction = if range > 0.0 {
            (meter.value - meter.min) / range
        } else {
            0.0
        };
        // The three regions, from the one that the optimum is in
        let region = |value: f64| {
            if value < meter.low {
                0_i32
            } else if value > meter.high {
                2
            } else {
                1
            }
        };
        let quality = match (region(meter.optimum) - region(meter.value)).abs() {
            0 => GaugeQuality::Optimum,
            1 => GaugeQuality::Suboptimum,
            _ => GaugeQuality::EvenLessGood,
        };
        Some(Gauge {
            fraction: Some(fraction),
            quality,
        })
    }
}
