//! Form-control values, text-input selection, and focus.

use super::attributes::{attr_getter, attr_setter, clear_attr, read_attr, write_attr};
use crate::dom::js_str;
use crate::dom::{dom_ctx, this_node_id, to_rust_string};
use blitz_dom::{FocusOptions, FocusSource, NodeId};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsResult, JsString, JsValue, js_string};

pub(super) fn get_placeholder(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let _ = args;
    attr_getter("placeholder", this, context)
}
pub(super) fn set_placeholder(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    attr_setter("placeholder", this, args, context)
}

pub(super) fn get_type(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let _ = args;
    attr_getter("type", this, context)
}
pub(super) fn set_type(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    attr_setter("type", this, args, context)
}

pub(super) fn get_autofocus(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    Ok(JsValue::from(
        read_attr(&ctx, node_id, "autofocus").is_some(),
    ))
}
pub(super) fn set_autofocus(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = args.first().map(JsValue::to_boolean).unwrap_or(false);
    if value {
        write_attr(&ctx, node_id, "autofocus", "true");
    } else {
        clear_attr(&ctx, node_id, "autofocus");
    }
    Ok(JsValue::undefined())
}

pub(super) fn get_value(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let Some(element) = doc.get_node(node_id).and_then(|node| node.element_data()) else {
        return Ok(js_str(""));
    };
    let value = match &*element.name.local {
        "select" => doc.select_value(node_id),
        "option" => doc.option_value(node_id),
        _ => doc.control_value(node_id).unwrap_or_else(|| {
            let value = element.attr(blitz_dom::local_name!("value"));
            value.unwrap_or_default().to_string()
        }),
    };
    Ok(js_str(&value))
}

pub(super) fn set_value(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = args.first().cloned().unwrap_or_default();
    let name = {
        let doc = ctx.doc.borrow();
        let element = doc.get_node(node_id).and_then(|node| node.element_data());
        element.map(|element| element.name.local.clone())
    };
    // `null` clears text.
    let is_text = name
        .as_ref()
        .is_some_and(|name| matches!(&**name, "input" | "textarea"));
    let value = if is_text && value.is_null() {
        String::new()
    } else {
        to_rust_string(&value, context)?
    };
    let mut doc = ctx.doc.borrow_mut();
    if name.is_some_and(|name| &*name == "select") {
        let option = doc
            .select_options(node_id)
            .into_iter()
            .find(|&option| doc.option_value(option) == value);
        doc.set_selected_option(node_id, option);
        return Ok(JsValue::undefined());
    }
    if doc.set_control_value(node_id, &value) {
        return Ok(JsValue::undefined());
    }
    drop(doc);
    write_attr(&ctx, node_id, "value", &value);
    Ok(JsValue::undefined())
}

pub(super) fn get_checked(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let checked = ctx.doc.borrow().control_checked(node_id);
    Ok(JsValue::from(checked))
}

pub(super) fn set_checked(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let checked = args.first().map(JsValue::to_boolean).unwrap_or(false);
    ctx.doc.borrow_mut().set_control_checked(node_id, checked);
    Ok(JsValue::undefined())
}

// === Text input selection (`selectionStart`/`selectionEnd`) ===
//
// Backed by the text input's real editor selection. Offsets are in UTF-16 code
// units, per spec. Returns null for elements without a text editor. React
// snapshots these around controlled-input re-renders and restores the caret
// via `setSelectionRange()`.

/// Convert a byte offset in `text` to a UTF-16 code-unit offset
fn byte_to_utf16(text: &str, byte_offset: usize) -> usize {
    text[..byte_offset.min(text.len())]
        .chars()
        .map(char::len_utf16)
        .sum()
}

/// Convert a UTF-16 code-unit offset to a byte offset in `text` (clamped)
fn utf16_to_byte(text: &str, utf16_offset: usize) -> usize {
    let mut units = 0;
    for (byte_offset, ch) in text.char_indices() {
        if units >= utf16_offset {
            return byte_offset;
        }
        units += ch.len_utf16();
    }
    text.len()
}

/// The current selection of the node's text editor as UTF-16 offsets
fn selection_utf16_range(doc: &blitz_dom::BaseDocument, node_id: NodeId) -> Option<(usize, usize)> {
    let input = doc.get_node(node_id)?.element_data()?.text_input_data()?;
    let text = input.editor.raw_text();
    let range = input.editor.selection_range();
    Some((
        byte_to_utf16(text, range.start),
        byte_to_utf16(text, range.end),
    ))
}

/// Set the node's text editor selection from UTF-16 offsets
fn set_selection_utf16_range(
    doc: &mut blitz_dom::BaseDocument,
    node_id: NodeId,
    start: usize,
    end: usize,
) {
    doc.with_text_input(node_id, |mut driver| {
        let text = driver.editor().raw_text().to_string();
        let start_byte = utf16_to_byte(&text, start);
        let end_byte = utf16_to_byte(&text, start.max(end));
        driver.select_byte_range(start_byte, end_byte);
    });
}

pub(super) fn get_selection_start(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut doc = ctx.doc.borrow_mut();
    // The text editor is created during layout construction
    doc.resolve_at_frame_time();
    Ok(match selection_utf16_range(&doc, node_id) {
        Some((start, _)) => JsValue::from(start as u32),
        None => JsValue::null(),
    })
}

pub(super) fn get_selection_end(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut doc = ctx.doc.borrow_mut();
    // The text editor is created during layout construction
    doc.resolve_at_frame_time();
    Ok(match selection_utf16_range(&doc, node_id) {
        Some((_, end)) => JsValue::from(end as u32),
        None => JsValue::null(),
    })
}

pub(super) fn set_selection_start(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let start = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_number(context)?
        .max(0.0) as usize;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    if let Some((_, end)) = selection_utf16_range(&doc, node_id) {
        set_selection_utf16_range(&mut doc, node_id, start, end.max(start));
    }
    Ok(JsValue::undefined())
}

pub(super) fn set_selection_end(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let end = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_number(context)?
        .max(0.0) as usize;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    if let Some((start, _)) = selection_utf16_range(&doc, node_id) {
        set_selection_utf16_range(&mut doc, node_id, start.min(end), end);
    }
    Ok(JsValue::undefined())
}

pub(super) fn set_selection_range(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let start = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .to_number(context)?
        .max(0.0) as usize;
    let end = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .to_number(context)?
        .max(0.0) as usize;
    let mut doc = ctx.doc.borrow_mut();
    doc.resolve_at_frame_time();
    set_selection_utf16_range(&mut doc, node_id, start, end);
    Ok(JsValue::undefined())
}

// === Constraint validation ===

pub(crate) fn get_validity(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let validity = ctx.doc.borrow().validity(node_id).unwrap_or_default();
    let mut object = ObjectInitializer::new(context);
    for (name, value) in [
        ("valueMissing", validity.value_missing),
        ("typeMismatch", validity.type_mismatch),
        ("patternMismatch", validity.pattern_mismatch),
        ("tooLong", validity.too_long),
        ("tooShort", validity.too_short),
        ("rangeUnderflow", validity.range_underflow),
        ("rangeOverflow", validity.range_overflow),
        ("stepMismatch", validity.step_mismatch),
        ("badInput", validity.bad_input),
        ("customError", validity.custom_error),
        ("valid", validity.is_valid()),
    ] {
        object.property(JsString::from(name), value, Attribute::all());
    }
    Ok(object.build().into())
}

pub(crate) fn get_will_validate(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let will_validate = ctx.doc.borrow().validity(node_id).is_some();
    Ok(will_validate.into())
}

pub(crate) fn get_validation_message(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let message = doc.validation_message(node_id).unwrap_or_default();
    Ok(js_str(message))
}

pub(super) fn set_custom_validity(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let message = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    ctx.doc.borrow_mut().set_custom_validity(node_id, message);
    Ok(JsValue::undefined())
}

pub(super) fn get_indeterminate(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let element = doc.get_node(node_id).and_then(|node| node.element_data());
    Ok(element
        .is_some_and(|element| element.checkbox_indeterminate())
        .into())
}

pub(super) fn set_indeterminate(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = args.first().is_some_and(JsValue::to_boolean);
    ctx.doc
        .borrow_mut()
        .set_checkbox_indeterminate(node_id, value);
    Ok(JsValue::undefined())
}

// === Focus ===

pub(super) fn focus(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut options = FocusOptions::default();
    if let Some(object) = args.first().and_then(JsValue::as_object) {
        options.prevent_scroll = object
            .get(js_string!("preventScroll"), context)?
            .to_boolean();
        let focus_visible = object.get(js_string!("focusVisible"), context)?;
        options.focus_visible = (!focus_visible.is_undefined()).then(|| focus_visible.to_boolean());
    }
    let mut doc = ctx.doc.borrow_mut();
    let target = if doc.delegates_focus(node_id) {
        if doc.has_focus_in_shadow_tree(node_id) {
            return Ok(JsValue::undefined());
        }
        doc.focus_delegate(node_id)
    } else {
        let accepts_focus = doc
            .get_node(node_id)
            .is_some_and(|node| node.accepts_focus())
            && !doc.is_in_skipped_content(node_id);
        accepts_focus.then_some(node_id)
    };
    if let Some(target) = target {
        doc.set_focus_to_with_options(target, FocusSource::Script, options);
    }
    Ok(JsValue::undefined())
}

pub(super) fn blur(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let mut doc = ctx.doc.borrow_mut();
    let delegates = doc.delegates_focus(node_id) && doc.has_focus_in_shadow_tree(node_id);
    if delegates || doc.get_focussed_node_id() == Some(node_id) {
        doc.clear_focus();
    }
    Ok(JsValue::undefined())
}
