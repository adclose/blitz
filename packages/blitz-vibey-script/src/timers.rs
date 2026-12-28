//! Timer support (`setTimeout` / `setInterval` / `requestAnimationFrame`)

use blitz_traits::time::Timestamp;
use boa_engine::JsValue;
use boa_engine::object::JsObject;
use web_time::Duration;

pub(crate) struct Timer {
    pub id: u64,
    pub deadline: Timestamp,
    /// `Some` for `setInterval` timers, which reschedule themselves.
    pub interval: Option<Duration>,
    pub callback: JsObject,
    pub args: Vec<JsValue>,
    /// Whether it gets the time as an argument
    pub is_animation_frame: bool,
}

#[derive(Default)]
pub(crate) struct TimerQueue {
    next_id: u64,
    timers: Vec<Timer>,
    /// The one whose callback is called, if it hasn't been cleared
    running: Option<u64>,
}

impl TimerQueue {
    pub fn add(
        &mut self,
        now: Timestamp,
        delay: Duration,
        interval: Option<Duration>,
        callback: JsObject,
        args: Vec<JsValue>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.timers.push(Timer {
            id,
            deadline: now + delay,
            interval,
            callback,
            args,
            is_animation_frame: false,
        });
        id
    }

    pub fn add_frame(&mut self, now: Timestamp, delay: Duration, callback: JsObject) -> u64 {
        let id = self.add(now, delay, None, callback, Vec::new());
        if let Some(timer) = self.timers.last_mut() {
            timer.is_animation_frame = true;
        }
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.timers.retain(|timer| timer.id != id);
        self.running = self.running.filter(|running| *running != id);
    }

    /// The deadline of the timer which is due soonest (if any)
    pub fn next_deadline(&self) -> Option<Timestamp> {
        self.timers.iter().map(|timer| timer.deadline).min()
    }

    /// The timers that are due at `now`, soonest first
    pub fn due(&self, now: Timestamp) -> Vec<u64> {
        let due = self.timers.iter().filter(|timer| timer.deadline <= now);
        let mut due: Vec<_> = due.map(|timer| (timer.deadline, timer.id)).collect();
        due.sort_unstable();
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// Remove and return a timer that is going to run, unless another one has cleared it.
    pub fn start(&mut self, id: u64) -> Option<Timer> {
        let index = self.timers.iter().position(|timer| timer.id == id)?;
        self.running = Some(id);
        Some(self.timers.swap_remove(index))
    }

    /// Schedule an interval timer that has run again, unless it has been cleared.
    pub fn finish(&mut self, timer: Timer, now: Timestamp) {
        let is_kept = self.running.take() == Some(timer.id);
        if let Some(interval) = timer.interval.filter(|_| is_kept) {
            self.timers.push(Timer {
                deadline: now + interval.max(Duration::from_millis(1)),
                ..timer
            });
        }
    }
}
