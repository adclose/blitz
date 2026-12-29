//! Timer bindings and delivery of due callbacks.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction, Source};
use web_time::Duration;

use super::{ScriptRuntime, events::report_js_error};
use crate::dom::{dom_ctx, intersection_observer, resize_observer};

/// The interval between frames, as far as scripts can tell: the delay of a
/// `requestAnimationFrame` callback, and how often an animating document wants a frame.
pub(crate) const FRAME_INTERVAL: Duration = Duration::from_millis(16);

impl ScriptRuntime {
    /// Run all timers that are currently due. Returns `true` if any JavaScript was run.
    pub fn run_due_timers(&mut self) -> bool {
        let (due, now) = {
            let state = self.ctx.state.borrow();
            let now = state.clock.now();
            (state.timers.due(now), now)
        };
        if due.is_empty() {
            return false;
        }
        let time = JsValue::from(self.ctx.state.borrow().script_time());
        for id in due {
            let timer = self.ctx.state.borrow_mut().timers.start(id);
            let Some(timer) = timer else {
                continue;
            };
            let args = match timer.is_animation_frame {
                true => std::slice::from_ref(&time),
                false => &timer.args,
            };
            let this = JsValue::undefined();
            if let Err(error) = timer.callback.call(&this, args, &mut self.context) {
                report_js_error(&self.ctx, &mut self.context, "timer callback", &error);
            }
            self.ctx.state.borrow_mut().timers.finish(timer, now);
            // What promises do comes before the next timer.
            self.run_jobs("timer microtasks");
        }
        true
    }
}

fn timer_args(
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<Option<(JsObject, Duration, Vec<JsValue>)>> {
    let callback = args.first().and_then(|value| value.as_object());
    let callback = match callback.filter(|callback| callback.is_callable()) {
        Some(callback) => callback,
        // Old pages have code in strings.
        None => {
            let code = args
                .first()
                .cloned()
                .unwrap_or_default()
                .to_string(context)?;
            let code = code.to_std_string_lossy();
            let policies = std::sync::Arc::clone(dom_ctx(context)?.doc.borrow().policies());
            if !policies.allows_eval(&code) {
                return Ok(None);
            }
            let run = NativeFunction::from_copy_closure_with_captures(
                |_, _, code, context| context.eval(Source::from_bytes(&code.to_std_string_lossy())),
                JsString::from(code),
            );
            FunctionObjectBuilder::new(context.realm(), run)
                .build()
                .into()
        }
    };
    let delay_ms = match args.get(1) {
        Some(value) => value.to_number(context)?,
        None => 0.0,
    };
    let delay_ms = if delay_ms.is_finite() && delay_ms > 0.0 {
        delay_ms
    } else {
        0.0
    };
    let rest: Vec<JsValue> = args.iter().skip(2).cloned().collect();
    Ok(Some((
        callback,
        Duration::from_secs_f64(delay_ms / 1000.0),
        rest,
    )))
}

pub(super) fn set_timeout(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, delay, None, callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn set_interval(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, delay, Some(delay), callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn request_animation_frame(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(JsValue::from(0));
    };
    // Approximate the next frame as ~16ms away
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add_frame(now, FRAME_INTERVAL, callback);
    Ok(JsValue::from(id as f64))
}

pub(super) fn now(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let time = dom_ctx(context)?.state.borrow().script_time();
    Ok(JsValue::from(time))
}

impl ScriptRuntime {
    /// Tell scripts what other documents have changed in the storage. Returns whether there was
    /// something.
    pub fn report_storage_changes(&mut self) -> bool {
        let (changes, callback) = {
            let state = self.ctx.state.borrow();
            (state.storage_inbox.take(), state.storage_callback.clone())
        };
        let Some(callback) = callback.filter(|_| !changes.is_empty()) else {
            return false;
        };
        let context = &mut self.context;
        let text = |text: Option<JsString>| text.map_or(JsValue::null(), JsValue::from);
        let mut list = Vec::new();
        for change in changes {
            let change = [
                text(change.key),
                text(change.old),
                text(change.new),
                JsString::from(change.url).into(),
                change.is_local.into(),
            ];
            list.push(JsArray::from_iter(change, context).into());
        }
        let list = JsArray::from_iter(list, context).into();
        if let Err(error) = callback.call(&JsValue::undefined(), &[list], context) {
            report_js_error(&self.ctx, &mut self.context, "storage event", &error);
        }
        self.run_jobs("storage event");
        true
    }

    /// Pass on the messages that have arrived. Returns whether there were any.
    pub fn deliver_messages(&mut self) -> bool {
        // Those that are sent in the meantime have to wait.
        let count = {
            let mut state = self.ctx.state.borrow_mut();
            let broadcast = state.channel_inbox.take();
            state.messages.extend(broadcast);
            state.messages.len()
        };
        for _ in 0..count {
            let ctx = self.ctx.clone();
            ctx.deliver_message(&mut self.context);
            self.run_jobs("message");
        }
        count > 0
    }

    /// Whether scripts have to be told something about the last frame
    pub fn has_frame_reports(&self) -> bool {
        let doc = self.ctx.doc.borrow();
        !self.ctx.state.borrow().resized.is_empty()
            || doc.script_animations().has_actions()
            || doc.intersection_observers().has_changes()
    }

    /// Tell scripts what the last frame has done to elements that they observe or animate. Returns
    /// whether there was something.
    pub fn report_frame(&mut self) -> bool {
        if !self.has_frame_reports() {
            return false;
        }
        let (on_animation, on_resize, resized) = {
            let mut state = self.ctx.state.borrow_mut();
            let resized = std::mem::take(&mut state.resized);
            let callbacks = (&state.animation_callback, &state.resize_callback);
            (callbacks.0.clone(), callbacks.1.clone(), resized)
        };
        let mut calls = vec![(on_animation, Vec::new())];
        if !resized.is_empty() {
            let sizes = resize_observer::describe(&self.ctx, resized, &mut self.context);
            calls.push((on_resize, vec![sizes]));
        }
        let changes = {
            let mut doc = self.ctx.doc.borrow_mut();
            doc.intersection_observers_mut().take_changes()
        };
        if !changes.is_empty() {
            let on_intersection = self.ctx.state.borrow().intersection_callback.clone();
            let changes = intersection_observer::describe(&self.ctx, changes, &mut self.context);
            calls.push((on_intersection, vec![changes]));
        }
        for (callback, args) in calls {
            let Some(callback) = callback else { continue };
            let result = callback.call(&JsValue::undefined(), &args, &mut self.context);
            if let Err(error) = result {
                report_js_error(&self.ctx, &mut self.context, "frame", &error);
            }
            self.run_jobs("frame microtasks");
        }
        self.ctx.doc.borrow().shell_provider.request_redraw();
        true
    }
}

pub(super) fn clear_timer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = match args.first() {
        Some(value) => value.to_number(context)?,
        None => return Ok(JsValue::undefined()),
    };
    if id.is_finite() && id >= 0.0 {
        ctx.state.borrow_mut().timers.remove(id as u64);
    }
    Ok(JsValue::undefined())
}
