//! What `bootstrap/animation.js` is built on. It identifies animations by numbers.

use blitz_dom::BaseDocument;
use blitz_dom::web_animations::{
    Action, Animation, AnimationId, EffectTiming, Error, EventKind, Keyframe, KeyframeEffect,
    PlayState, ReplaceState,
};
use boa_engine::object::builtins::JsArray;
use boa_engine::value::JsValue;
use boa_engine::{Context, JsNativeError, JsResult};
use style::properties::PropertyDeclarationBlock;
use style::properties::declaration_block::Importance;
use style::values::specified::animation::{
    AnimationComposition, AnimationDirection, AnimationFillMode,
};

use super::{dom_ctx, dom_exception, js_str, node_id_of_value, to_rust_string};

fn time_value(time: Option<f64>) -> JsValue {
    time.map_or(JsValue::null(), JsValue::from)
}

fn time_arg(value: Option<&JsValue>) -> Option<f64> {
    value.and_then(|value| value.as_number())
}

fn element(value: &JsValue, index: u32, context: &mut Context) -> JsResult<JsValue> {
    match value.as_object() {
        Some(object) => object.get(index, context),
        None => Ok(JsValue::undefined()),
    }
}

fn length(value: &JsValue, context: &mut Context) -> JsResult<u32> {
    match value.as_object() {
        Some(object) => Ok(object
            .get(boa_engine::js_string!("length"), context)?
            .to_u32(context)?),
        None => Ok(0),
    }
}

fn composite(name: &str) -> AnimationComposition {
    match name {
        "add" => AnimationComposition::Add,
        "accumulate" => AnimationComposition::Accumulate,
        _ => AnimationComposition::Replace,
    }
}

/// Reads the timing array that `animation.js` builds.
fn effect_timing(
    doc: &BaseDocument,
    timing: &JsValue,
    context: &mut Context,
) -> JsResult<EffectTiming> {
    let mut number =
        |index| -> JsResult<f64> { element(timing, index, context)?.to_number(context) };
    let delay = number(0)?;
    let end_delay = number(1)?;
    let iteration_start = number(3)?;
    let iterations = number(4)?;
    let duration = number(5)?;
    let mut string = |index| -> JsResult<String> {
        let value = element(timing, index, context)?;
        to_rust_string(&value, context)
    };
    let fill = match string(2)?.as_str() {
        "forwards" => AnimationFillMode::Forwards,
        "backwards" => AnimationFillMode::Backwards,
        "both" => AnimationFillMode::Both,
        _ => AnimationFillMode::None,
    };
    let direction = match string(6)?.as_str() {
        "reverse" => AnimationDirection::Reverse,
        "alternate" => AnimationDirection::Alternate,
        "alternate-reverse" => AnimationDirection::AlternateReverse,
        _ => AnimationDirection::Normal,
    };
    let easing = doc
        .parse_easing(&string(7)?)
        .unwrap_or_else(|| doc.parse_easing("linear").expect("linear is an easing"));
    Ok(EffectTiming {
        delay,
        end_delay,
        fill,
        iteration_start,
        iterations,
        duration,
        direction,
        easing,
    })
}

/// Reads `[timing, keyframes]` as `animation.js` builds it.
fn effect_options(
    doc: &BaseDocument,
    spec: &JsValue,
    context: &mut Context,
) -> JsResult<KeyframeEffect> {
    let timing_spec = element(spec, 0, context)?;
    let timing = effect_timing(doc, &timing_spec, context)?;
    let linear = || doc.parse_easing("linear").expect("linear is an easing");
    let mut string = |index| -> JsResult<String> {
        let value = element(&timing_spec, index, context)?;
        to_rust_string(&value, context)
    };
    let effect_composite = composite(&string(8)?);
    let is_accumulating = string(9)? == "accumulate";

    let keyframe_specs = element(spec, 1, context)?;
    let mut keyframes = Vec::new();
    for index in 0..length(&keyframe_specs, context)? {
        let keyframe = element(&keyframe_specs, index, context)?;
        let offset = element(&keyframe, 0, context)?.to_number(context)?;
        let easing = element(&keyframe, 1, context)?;
        let easing = doc
            .parse_easing(&to_rust_string(&easing, context)?)
            .unwrap_or_else(linear);
        let keyframe_composite = element(&keyframe, 2, context)?;
        let keyframe_composite = match keyframe_composite.is_null_or_undefined() {
            true => None,
            false => Some(composite(&to_rust_string(&keyframe_composite, context)?)),
        };
        let properties = element(&keyframe, 3, context)?;
        let mut declarations = PropertyDeclarationBlock::new();
        for index in (0..length(&properties, context)?).step_by(2) {
            let name = element(&properties, index, context)?;
            let name = to_rust_string(&name, context)?;
            let value = element(&properties, index + 1, context)?;
            let value = to_rust_string(&value, context)?;
            if let Some(block) = doc.parse_keyframe_declaration(&name, &value) {
                for declaration in block.declarations() {
                    declarations.push(declaration.clone(), Importance::Normal);
                }
            }
        }
        keyframes.push(Keyframe {
            offset,
            easing,
            composite: keyframe_composite,
            declarations,
        });
    }

    Ok(KeyframeEffect {
        timing,
        composite: effect_composite,
        is_accumulating,
        keyframes,
    })
}

fn play_state(state: PlayState) -> &'static str {
    match state {
        PlayState::Idle => "idle",
        PlayState::Running => "running",
        PlayState::Paused => "paused",
        PlayState::Finished => "finished",
    }
}

fn error(context: &mut Context, error: Error) -> boa_engine::JsError {
    match error {
        Error::InvalidState => dom_exception(context, "InvalidStateError", "Invalid state"),
        Error::Type => JsNativeError::typ().with_message("Invalid time").into(),
    }
}

/// `__blitz_animation(operation, id, ...args)`
pub(crate) fn operate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let op = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let id = args
        .get(1)
        .and_then(|value| value.as_number())
        .map(|id| id as AnimationId);
    let arg = args.get(2);

    // Operations on the state machine of one animation
    type Update<'a> =
        Box<dyn FnOnce(&mut Animation, Option<f64>, &mut Vec<Action>) -> Result<(), Error> + 'a>;
    let update: Option<Update> = match op.as_str() {
        "play" => Some(Box::new(|a, t, actions| a.play(true, t, actions))),
        "pause" => Some(Box::new(|a, t, actions| a.pause(t, actions))),
        "finish" => Some(Box::new(|a, t, actions| a.finish(t, actions))),
        "reverse" => Some(Box::new(|a, t, actions| a.reverse(t, actions))),
        "cancel" => Some(Box::new(|a, t, actions| {
            a.cancel(t, actions);
            Ok(())
        })),
        "finishNotification" => Some(Box::new(|a, t, actions| {
            a.run_finish_notification(t, actions);
            Ok(())
        })),
        "setCurrentTime" => {
            let time = time_arg(arg);
            Some(Box::new(move |a, t, actions| {
                a.set_current_time(time, t, actions)
            }))
        }
        "setStartTime" => {
            let time = time_arg(arg);
            Some(Box::new(move |a, t, actions| {
                a.set_start_time(time, t, actions);
                Ok(())
            }))
        }
        "setPlaybackRate" => {
            let rate = time_arg(arg).unwrap_or(1.);
            Some(Box::new(move |a, t, actions| {
                a.set_playback_rate(rate, t, actions);
                Ok(())
            }))
        }
        "updatePlaybackRate" => {
            let rate = time_arg(arg).unwrap_or(1.);
            Some(Box::new(move |a, t, actions| {
                a.update_playback_rate(rate, t, actions);
                Ok(())
            }))
        }
        _ => None,
    };
    if let (Some(update), Some(id)) = (update, id) {
        let result = ctx
            .doc
            .borrow_mut()
            .script_animations_mut()
            .update(id, update);
        return match result {
            Some(Err(e)) => Err(error(context, e)),
            _ => Ok(JsValue::undefined()),
        };
    }

    match (op.as_str(), id) {
        ("create", _) => {
            let id = ctx.doc.borrow_mut().script_animations_mut().create();
            Ok(JsValue::from(id as f64))
        }
        ("release", Some(id)) => {
            ctx.doc.borrow_mut().script_animations_mut().release(id);
            Ok(JsValue::undefined())
        }
        ("setEffect", Some(id)) => {
            // The boxes of pseudo-elements aren't animated, but the time passes.
            let has_pseudo = args.get(3).is_some_and(|it| !it.is_null_or_undefined());
            let node = arg.and_then(node_id_of_value).filter(|_| !has_pseudo);
            let spec = args.get(4).cloned().unwrap_or_default();
            let effect = match spec.is_null_or_undefined() {
                true => None,
                false => Some(effect_options(&ctx.doc.borrow(), &spec, context)?),
            };
            ctx.doc
                .borrow_mut()
                .script_animations_mut()
                .set_effect(id, node, effect);
            Ok(JsValue::undefined())
        }
        ("stylesToCommit", Some(id)) => {
            ctx.doc.borrow_mut().resolve_at_frame_time();
            let declarations = ctx.doc.borrow().styles_to_commit(id);
            let Some(declarations) = declarations else {
                return Ok(js_str("InvalidStateError"));
            };
            let values = declarations
                .into_iter()
                .flat_map(|(name, value)| [js_str(&name), js_str(&value)]);
            Ok(JsArray::from_iter(values, context).into())
        }
        ("replaceState", Some(id)) => {
            let state = ctx.doc.borrow().script_animations().replace_state(id);
            Ok(js_str(match state {
                Some(ReplaceState::Removed) => "removed",
                Some(ReplaceState::Persisted) => "persisted",
                _ => "active",
            }))
        }
        ("persist", Some(id)) => {
            ctx.doc.borrow_mut().script_animations_mut().persist(id);
            Ok(JsValue::undefined())
        }
        ("setTimeline", Some(id)) => {
            let has_timeline = arg.is_some_and(|value| value.to_boolean());
            let mut doc = ctx.doc.borrow_mut();
            let animations = doc.script_animations_mut();
            animations.set_has_timeline(id, has_timeline);
            Ok(JsValue::undefined())
        }
        ("state", Some(id)) => {
            let values = {
                let doc = ctx.doc.borrow();
                let Some((animation, time)) = doc.script_animations().get(id) else {
                    return Ok(JsValue::null());
                };
                [
                    time_value(animation.current_time(time)),
                    time_value(animation.start_time()),
                    JsValue::from(animation.playback_rate()),
                    js_str(play_state(animation.play_state(time))),
                    JsValue::from(animation.pending()),
                ]
            };
            Ok(JsArray::from_iter(values, context).into())
        }
        ("computedTiming", Some(id)) => {
            let timing = ctx.doc.borrow().script_animations().computed_timing(id);
            let Some(timing) = timing else {
                return Ok(JsValue::null());
            };
            let values = [
                time_value(timing.progress),
                time_value(timing.current_iteration),
            ];
            Ok(JsArray::from_iter(values, context).into())
        }
        ("isRelevant", Some(id)) => {
            let is_relevant = ctx.doc.borrow().script_animations().is_relevant(id);
            Ok(JsValue::from(is_relevant))
        }
        ("timelineTime", _) => Ok(JsValue::from(
            ctx.doc.borrow().script_animations().timeline_time(),
        )),
        ("takeActions", _) => {
            let actions = ctx.doc.borrow_mut().script_animations_mut().take_actions();
            let mut result = Vec::with_capacity(actions.len());
            for (id, action) in actions {
                let (name, current_time, timeline_time) = match action {
                    Action::ReplaceReadyPromise => ("replaceReady", None, None),
                    Action::ResolveReadyPromise => ("resolveReady", None, None),
                    Action::AbortReadyPromise => ("abortReady", None, None),
                    Action::ReplaceFinishedPromise => ("replaceFinished", None, None),
                    Action::ResolveFinishedPromise => ("resolveFinished", None, None),
                    Action::AbortFinishedPromise => ("abortFinished", None, None),
                    Action::QueueFinishNotification => ("finishNotification", None, None),
                    Action::QueueEvent {
                        kind,
                        current_time,
                        timeline_time,
                    } => (
                        match kind {
                            EventKind::Finish => "finish",
                            EventKind::Cancel => "cancel",
                            EventKind::Remove => "remove",
                        },
                        current_time,
                        timeline_time,
                    ),
                };
                let values = [
                    JsValue::from(id as f64),
                    js_str(name),
                    time_value(current_time),
                    time_value(timeline_time),
                ];
                result.push(JsValue::from(JsArray::from_iter(values, context)));
            }
            Ok(JsArray::from_iter(result, context).into())
        }
        ("getAnimations", _) => {
            let Some(root) = arg.and_then(node_id_of_value) else {
                return Ok(JsValue::undefined());
            };
            let has_descendants = args.get(3).is_some_and(|value| value.to_boolean());
            ctx.doc.borrow_mut().resolve_at_frame_time();
            let ids = ctx.doc.borrow().animations_of(root, has_descendants);
            let ids = ids.into_iter().map(|id| JsValue::from(id as f64));
            Ok(JsArray::from_iter(ids, context).into())
        }
        ("isEasing", _) => {
            let easing = to_rust_string(arg.unwrap_or(&JsValue::undefined()), context)?;
            Ok(JsValue::from(
                ctx.doc.borrow().parse_easing(&easing).is_some(),
            ))
        }
        ("isAnimatable", _) => {
            let property = to_rust_string(arg.unwrap_or(&JsValue::undefined()), context)?;
            Ok(JsValue::from(BaseDocument::is_animatable_property(
                &property,
            )))
        }
        _ => Ok(JsValue::undefined()),
    }
}
