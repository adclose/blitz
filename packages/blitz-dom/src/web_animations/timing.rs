//! How far through its keyframes an effect is
//!
//! <https://drafts.csswg.org/web-animations-1/#calculating-the-iteration-progress>

use style::values::computed::easing::TimingFunction;
use style::values::generics::easing::BeforeFlag;
use style::values::specified::animation::{AnimationDirection, AnimationFillMode};

/// The timing of an effect, in milliseconds
#[derive(Clone, Debug)]
pub struct EffectTiming {
    pub delay: f64,
    pub end_delay: f64,
    pub fill: AnimationFillMode,
    pub iteration_start: f64,
    pub iterations: f64,
    pub duration: f64,
    pub direction: AnimationDirection,
    pub easing: TimingFunction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    Before,
    Active,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedTiming {
    pub(super) phase: Phase,
    /// The progress within the current iteration, unless the effect has none
    pub progress: Option<f64>,
    pub current_iteration: Option<f64>,
    /// See <https://drafts.csswg.org/css-easing/#before-flag>
    pub(super) is_before: bool,
}

impl EffectTiming {
    pub fn active_duration(&self) -> f64 {
        // An endless effect that takes no time takes no time.
        if self.duration == 0.0 || self.iterations == 0.0 {
            return 0.0;
        }
        self.duration * self.iterations
    }

    pub fn end_time(&self) -> f64 {
        (self.delay + self.active_duration() + self.end_delay).max(0.0)
    }

    /// The state at `local_time`, which an animation that isn't idle has
    pub fn at(&self, local_time: f64, playback_rate: f64) -> ComputedTiming {
        let is_backwards = playback_rate < 0.0;
        let active_duration = self.active_duration();
        let end_time = self.end_time();
        let active_start = self.delay.min(end_time).max(0.0);
        let active_end = (self.delay + active_duration).min(end_time).max(0.0);
        let phase = if local_time < active_start || (is_backwards && local_time == active_start) {
            Phase::Before
        } else if local_time > active_end || (!is_backwards && local_time == active_end) {
            Phase::After
        } else {
            Phase::Active
        };

        use AnimationFillMode::{Backwards, Both, Forwards};
        let elapsed = local_time - self.delay;
        let active_time = match phase {
            Phase::Before => matches!(self.fill, Backwards | Both).then(|| elapsed.max(0.0)),
            Phase::Active => Some(elapsed),
            Phase::After => {
                matches!(self.fill, Forwards | Both).then(|| elapsed.min(active_duration).max(0.0))
            }
        };
        let Some(active_time) = active_time else {
            return ComputedTiming {
                phase,
                progress: None,
                current_iteration: None,
                is_before: false,
            };
        };

        let iterations_done = match phase {
            _ if self.duration > 0.0 => active_time / self.duration,
            Phase::Before => 0.0,
            _ => self.iterations,
        };
        let overall = iterations_done + self.iteration_start;
        let mut simple = if overall.is_infinite() {
            self.iteration_start % 1.0
        } else {
            overall % 1.0
        };
        // The end of the last iteration isn't the start of another one.
        if simple == 0.0
            && phase != Phase::Before
            && active_time == active_duration
            && self.iterations != 0.0
        {
            simple = 1.0;
        }
        let current_iteration = if phase == Phase::After && self.iterations.is_infinite() {
            f64::INFINITY
        } else if simple == 1.0 {
            overall.floor() - 1.0
        } else {
            overall.floor()
        };

        let is_even = current_iteration.is_infinite() || current_iteration % 2.0 == 0.0;
        let is_reversed = match self.direction {
            AnimationDirection::Normal => false,
            AnimationDirection::Reverse => true,
            AnimationDirection::Alternate => !is_even,
            AnimationDirection::AlternateReverse => is_even,
        };
        let directed = if is_reversed { 1.0 - simple } else { simple };
        let is_before = match phase {
            Phase::Before => !is_reversed,
            Phase::After => is_reversed,
            Phase::Active => false,
        };
        ComputedTiming {
            phase,
            progress: Some(ease(&self.easing, directed, is_before, self.duration)),
            current_iteration: Some(current_iteration),
            is_before,
        }
    }
}

/// Apply an easing function that covers `duration` milliseconds.
pub(super) fn ease(easing: &TimingFunction, progress: f64, is_before: bool, duration: f64) -> f64 {
    let flag = if is_before {
        BeforeFlag::Set
    } else {
        BeforeFlag::Unset
    };
    // As precise as Stylo is for CSS animations
    let epsilon = 1.0 / (200.0 * (duration / 1000.0).clamp(0.001, 100.0));
    easing.calculate_output(progress, flag, epsilon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use style::values::generics::easing::TimingKeyword;

    fn timing(duration: f64, iterations: f64) -> EffectTiming {
        EffectTiming {
            delay: 0.0,
            end_delay: 0.0,
            fill: AnimationFillMode::None,
            iteration_start: 0.0,
            iterations,
            duration,
            direction: AnimationDirection::Normal,
            easing: TimingFunction::Keyword(TimingKeyword::Linear),
        }
    }

    #[test]
    fn progress_stays_within_iterations() {
        let timing = timing(100.0, 2.0);
        let at = |time| timing.at(time, 1.0);
        assert_eq!(at(0.0).progress, Some(0.0));
        assert_eq!(at(50.0).progress, Some(0.5));
        assert_eq!(at(150.0).progress, Some(0.5));
        assert_eq!(at(150.0).current_iteration, Some(1.0));
        assert_eq!(at(200.0).progress, None);
        assert_eq!(at(-1.0).progress, None);
        // Playing backwards, the end is included, and the start isn't.
        assert_eq!(timing.at(200.0, -1.0).progress, Some(1.0));
        assert_eq!(timing.at(0.0, -1.0).progress, None);
    }

    #[test]
    fn fills_and_directions() {
        let mut timing = timing(100.0, 2.0);
        timing.delay = 10.0;
        timing.fill = AnimationFillMode::Both;
        timing.direction = AnimationDirection::Alternate;
        assert_eq!(timing.at(0.0, 1.0).progress, Some(0.0));
        assert_eq!(timing.at(135.0, 1.0).progress, Some(0.75));
        assert_eq!(timing.at(500.0, 1.0).progress, Some(0.0));
        assert_eq!(timing.at(500.0, 1.0).current_iteration, Some(1.0));
        assert_eq!(timing.end_time(), 210.0);
    }

    #[test]
    fn endless_effects() {
        let endless = timing(100.0, f64::INFINITY);
        assert_eq!(endless.at(1e9 + 25.0, 1.0).progress, Some(0.25));
        let mut instant = timing(0.0, f64::INFINITY);
        instant.fill = AnimationFillMode::Forwards;
        assert_eq!(instant.at(0.0, 1.0).current_iteration, Some(f64::INFINITY));
    }
}
