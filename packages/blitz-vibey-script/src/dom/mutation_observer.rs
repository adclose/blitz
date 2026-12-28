//! What `bootstrap/mutation_observer.js` is built on. It identifies observers by numbers.

use blitz_dom::{
    LocalName, MutationObserverOptions, NodeId, ObservedMutation, ObservedMutationKind,
};
use boa_engine::job::PromiseJob;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

use super::{dom_ctx, dom_list, js_str, node_id_of_value, node_wrapper, to_rust_string};
use crate::runtime::{dispatch_slotchange, report_js_error};
use crate::state::DomCtx;

/// Queue a microtask that notifies the observers, if there is something to tell them.
pub(crate) fn queue_notification(context: &mut Context) {
    // This runs after every call into the DOM, so it doesn't clone the `DomCtx`.
    let Some(ctx) = context.get_data::<DomCtx>() else {
        return;
    };
    // The document may be in use if a script runs while the engine changes it. The records aren't
    // lost then: `ScriptRuntime::run_jobs` looks for them.
    if !matches!(ctx.doc.try_borrow(), Ok(doc) if doc.has_pending_mutation_observers() || doc.has_slot_changes())
    {
        return;
    }
    let was_queued = std::mem::replace(
        &mut ctx.state.borrow_mut().is_mutation_notification_queued,
        true,
    );
    if !was_queued {
        let realm = context.realm().clone();
        let job = PromiseJob::with_realm(
            |context| {
                notify(&dom_ctx(context)?, context);
                Ok(JsValue::undefined())
            },
            realm,
        );
        context.enqueue_job(job.into());
    }
}

/// Call the observers that something has been recorded for. Returns whether there were any.
pub(crate) fn notify(ctx: &DomCtx, context: &mut Context) -> bool {
    let callback = {
        let mut state = ctx.state.borrow_mut();
        state.is_mutation_notification_queued = false;
        state.mutation_callback.clone()
    };
    let observers = ctx.doc.borrow_mut().take_pending_mutation_observers();
    let has_observers = !observers.is_empty() && callback.is_some();
    for observer in observers {
        let Some(callback) = &callback else { break };
        let args = [JsValue::from(observer as f64)];
        if let Err(error) = callback.call(&JsValue::undefined(), &args, context) {
            report_js_error(ctx, context, "mutation observer", &error);
        }
    }
    let has_slot_changes = ctx.doc.borrow().has_slot_changes();
    let has_told_slots = has_slot_changes && dispatch_slotchange(ctx, context);
    has_observers || has_told_slots
}

fn observer_id(args: &[JsValue]) -> u64 {
    args.get_or_undefined(0).as_number().unwrap_or_default() as u64
}

/// `__blitz_observe_mutations(id, node, [childList, attributes, characterData, subtree,
/// attributeOldValue, characterDataOldValue], attributeFilter)`
pub(crate) fn observe(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = node_id_of_value(args.get_or_undefined(1))
        .ok_or_else(|| JsNativeError::typ().with_message("the first argument must be a node"))?;
    let flags = JsArray::from_object(args.get_or_undefined(2).to_object(context)?)?;
    let mut flag = |index: u32| -> JsResult<bool> { Ok(flags.get(index, context)?.to_boolean()) };
    let mut options = MutationObserverOptions {
        child_list: flag(0)?,
        attributes: flag(1)?,
        character_data: flag(2)?,
        subtree: flag(3)?,
        attribute_old_value: flag(4)?,
        character_data_old_value: flag(5)?,
        attribute_filter: None,
    };
    if let Some(filter) = args.get_or_undefined(3).as_object() {
        let filter = JsArray::from_object(filter)?;
        let names = (0..filter.length(context)?).map(|index| {
            let name = filter.get(index, context)?;
            Ok(LocalName::from(to_rust_string(&name, context)?))
        });
        options.attribute_filter = Some(names.collect::<JsResult<_>>()?);
    }
    let mut doc = ctx.doc.borrow_mut();
    doc.observe_mutations(observer_id(args), node_id, options);
    Ok(JsValue::undefined())
}

/// `__blitz_disconnect_mutation_observer(id)`
pub(crate) fn disconnect(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut doc = ctx.doc.borrow_mut();
    doc.disconnect_mutation_observer(observer_id(args));
    Ok(JsValue::undefined())
}

/// `__blitz_take_mutation_records(id, isNotified)`: an array of `[type, target, addedNodes,
/// removedNodes, previousSibling, nextSibling, attributeName, attributeNamespace, oldValue]`
pub(crate) fn take_records(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let is_notified = args.get_or_undefined(1).to_boolean();
    let records = {
        let mut doc = ctx.doc.borrow_mut();
        doc.take_mutation_records(observer_id(args), is_notified)
    };
    let records: Vec<JsValue> = records
        .into_iter()
        .map(|record| record_to_js(&ctx, record, context))
        .collect();
    Ok(JsArray::from_iter(records, context).into())
}

fn record_to_js(ctx: &DomCtx, record: ObservedMutation, context: &mut Context) -> JsValue {
    let node = |id: Option<NodeId>, context: &mut Context| match id {
        Some(id) => node_wrapper(ctx, id, context).into(),
        None => JsValue::null(),
    };
    let list = |ids: Vec<NodeId>, context: &mut Context| {
        let nodes = ids.into_iter().map(|id| node(Some(id), context)).collect();
        dom_list(nodes, context)
    };
    let text = |text: Option<String>| text.map_or(JsValue::null(), |text| js_str(&text));
    let none = JsValue::null;
    let target = node(Some(record.target), context);
    let (added, removed) = match &record.kind {
        ObservedMutationKind::ChildList { added, removed, .. } => (added.clone(), removed.clone()),
        _ => Default::default(),
    };
    let added = list(added, context);
    let removed = list(removed, context);
    let fields = match record.kind {
        ObservedMutationKind::ChildList {
            previous_sibling,
            next_sibling,
            ..
        } => {
            let previous = node(previous_sibling, context);
            let next = node(next_sibling, context);
            let kind = js_str("childList");
            [
                kind,
                target,
                added,
                removed,
                previous,
                next,
                none(),
                none(),
                none(),
            ]
        }
        ObservedMutationKind::Attribute { name, old_value } => {
            let kind = js_str("attributes");
            let namespace = text((!name.ns.is_empty()).then(|| name.ns.to_string()));
            let name = js_str(&name.local);
            let old = text(old_value);
            [
                kind,
                target,
                added,
                removed,
                none(),
                none(),
                name,
                namespace,
                old,
            ]
        }
        ObservedMutationKind::CharacterData { old_value } => {
            let kind = js_str("characterData");
            let old = text(old_value);
            [
                kind,
                target,
                added,
                removed,
                none(),
                none(),
                none(),
                none(),
                old,
            ]
        }
    };
    JsArray::from_iter(fields, context).into()
}
