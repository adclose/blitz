//! Form-control values, text-input selection, and focus.

use super::attributes::{attr_getter, attr_setter, clear_attr, read_attr, write_attr};
use crate::dom::js_str;
use crate::dom::{dom_ctx, this_node_id, to_rust_string};
use blitz_dom::node::ElementData;
use blitz_dom::{BaseDocument, FocusOptions, FocusSource, NodeId};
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
    let value = {
        let doc = ctx.doc.borrow();
        doc.get_node(node_id)
            .and_then(|node| node.element_data())
            .map(|element| match element.text_input_data() {
                Some(input_data) => input_data.editor.raw_text().to_string(),
                None if element.is_range_input() => element
                    .range_input_value()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                None => match &*element.name.local {
                    // It only has an editor once it has been laid out.
                    "textarea" => doc
                        .get_node(node_id)
                        .map(|node| node.text_content())
                        .unwrap_or_default(),
                    "select" => selected_option(&doc, node_id)
                        .map(|option| option_value(&doc, option))
                        .unwrap_or_default(),
                    "option" => option_value(&doc, node_id),
                    _ => attribute(element, "value").unwrap_or_default(),
                },
            })
            .unwrap_or_default()
    };
    Ok(js_str(&value))
}

fn attribute(element: &ElementData, name: &str) -> Option<String> {
    let mut attrs = element.attrs().iter();
    let attr = attrs.find(|attr| &*attr.name.local == name)?;
    Some(attr.value.clone())
}

/// The value of an `<option>`: its attribute or else its text
fn option_value(doc: &BaseDocument, option: NodeId) -> String {
    let Some(node) = doc.get_node(option) else {
        return String::new();
    };
    let value = node.element_data().and_then(|e| attribute(e, "value"));
    value.unwrap_or_else(|| {
        let text = node.text_content();
        text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    })
}

/// The option of a `<select>` that its markup selects, or else the first that isn't disabled
fn selected_option(doc: &BaseDocument, select: NodeId) -> Option<NodeId> {
    let mut first = None;
    let mut selected = None;
    let mut stack = vec![select];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        stack.extend(node.children.iter().rev());
        let Some(option) = node.element_data().filter(|e| &*e.name.local == "option") else {
            continue;
        };
        if attribute(option, "selected").is_some() {
            selected = Some(id);
        } else if first.is_none() && attribute(option, "disabled").is_none() {
            first = Some(id);
        }
    }
    selected.or(first)
}

pub(super) fn set_value(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let is_range_input = ctx
        .doc
        .borrow()
        .get_node(node_id)
        .and_then(|node| node.element_data())
        .is_some_and(|element| element.is_range_input());
    if is_range_input {
        let value = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
        ctx.doc
            .borrow_mut()
            .set_range_input_value(node_id, value.trim().parse().ok());
        return Ok(JsValue::undefined());
    }

    attr_setter("value", this, args, context)
}

pub(super) fn get_checked(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let checked = {
        let doc = ctx.doc.borrow();
        doc.get_node(node_id)
            .and_then(|node| node.element_data())
            .map(|element| {
                element
                    .checkbox_input_checked()
                    .unwrap_or_else(|| element.attr(blitz_dom::local_name!("checked")).is_some())
            })
            .unwrap_or(false)
    };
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
    // blitz-dom's checked handling parses the value as a boolean
    write_attr(
        &ctx,
        node_id,
        "checked",
        if checked { "true" } else { "false" },
    );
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

pub(super) fn get_validity(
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

pub(super) fn get_will_validate(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let will_validate = ctx.doc.borrow().validity(node_id).is_some();
    Ok(will_validate.into())
}

pub(super) fn get_validation_message(
    this: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    let Some(validity) = doc.validity(node_id) else {
        return Ok(js_str(""));
    };
    let message = match doc.custom_validity(node_id) {
        Some(message) => message,
        None if validity.is_valid() => "",
        None if validity.value_missing => "Please fill out this field.",
        None if validity.bad_input => "Please enter a number.",
        None if validity.type_mismatch => "Please enter a valid value of this type.",
        None if validity.pattern_mismatch => "Please match the requested format.",
        None if validity.too_long => "Please shorten this text.",
        None if validity.too_short => "Please lengthen this text.",
        None if validity.range_underflow => "Please select a higher value.",
        None if validity.range_overflow => "Please select a lower value.",
        None => "Please select a valid value.",
    };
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
            .is_some_and(|node| node.accepts_focus());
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
