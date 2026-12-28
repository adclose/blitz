//! The values and checkedness of `<input>` and `<textarea>` as scripts set them.
//!
//! In HTML the `value` and `checked` attributes are only the defaults. Once the user or a script
//! has changed a control, its attributes no longer change what it holds.

use crate::node::SpecialElementData;
use crate::validity::{input_type, parse_control_number};
use crate::{BaseDocument, ElementData, NodeId, local_name};
use style_dom::ElementState;

/// What a script put in a control that has nowhere else to keep it yet: a text control has an
/// editor only once it is laid out.
#[derive(Default)]
pub(crate) struct PendingControl {
    pub value: Option<String>,
    pub checked: Option<bool>,
}

fn has_attribute_value(element: &ElementData) -> bool {
    matches!(
        input_type(element).as_str(),
        "hidden" | "submit" | "image" | "reset" | "button" | "checkbox" | "radio" | "file"
    )
}

/// Whether an `<input>` with this `type` attribute is a box with text in it. Types that aren't known
/// are, too.
pub(crate) fn is_text_type(ty: Option<&str>) -> bool {
    const OTHER_TYPES: &[&str] = &[
        "hidden", "range", "color", "checkbox", "radio", "file", "submit", "image", "reset",
        "button",
    ];
    ty.is_none_or(|ty| {
        !OTHER_TYPES
            .iter()
            .any(|other| ty.eq_ignore_ascii_case(other))
    })
}

/// How the value of a type looks that has to be in one format
pub(crate) fn value_format(ty: &str) -> Option<&'static str> {
    const FORMATS: &[(&str, &str)] = &[
        ("date", "yyyy-mm-dd"),
        ("time", "hh:mm"),
        ("datetime-local", "yyyy-mm-dd hh:mm"),
        ("month", "yyyy-mm"),
        ("week", "yyyy-Www"),
    ];
    let mut formats = FORMATS.iter();
    formats
        .find(|(other, _)| ty.eq_ignore_ascii_case(other))
        .map(|(_, format)| *format)
}

/// A value of digits in the format of `pattern`, with a year that can have more of them
fn numbers_in(value: &str, separators: &[char]) -> Option<Vec<u32>> {
    let parts = value.split(separators);
    parts
        .map(|part| {
            let is_number = part.len() >= 2 && part.bytes().all(|byte| byte.is_ascii_digit());
            is_number.then(|| part.parse().ok())?
        })
        .collect()
}

fn is_month(value: &str) -> bool {
    matches!(numbers_in(value, &['-']).as_deref(), Some(&[year, 1..=12]) if year > 0)
        && value.len() >= 7
}

fn is_date(value: &str) -> bool {
    let Some(&[year, month @ 1..=12, day @ 1..=31]) = numbers_in(value, &['-']).as_deref() else {
        return false;
    };
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    year > 0 && day <= days && value.len() >= 10
}

fn is_time(value: &str) -> bool {
    let (value, fraction) = value
        .split_once('.')
        .map_or((value, None), |(value, fraction)| (value, Some(fraction)));
    let is_fraction = |digits: &str| {
        (1..=3).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    match numbers_in(value, &[':']).as_deref() {
        Some(&[0..=23, 0..=59]) => value.len() == 5 && fraction.is_none(),
        Some(&[0..=23, 0..=59, 0..=59]) => value.len() == 8 && fraction.is_none_or(is_fraction),
        _ => false,
    }
}

fn is_week(value: &str) -> bool {
    let week = value.split_once("-W");
    week.is_some_and(|(year, week)| {
        year.len() >= 4
            && week.len() == 2
            && matches!(numbers_in(year, &[]).as_deref(), Some(&[1..=u32::MAX]))
            && matches!(week.parse(), Ok(1_u32..=53))
    })
}

/// The value that text in a date or time input stands for, or `None` if it isn't one
pub(crate) fn parse_date_or_time(ty: &str, text: &str) -> Option<String> {
    let text = text.trim_ascii();
    let is_valid = match ty {
        "date" => is_date(text),
        "month" => is_month(text),
        "week" => is_week(text),
        "time" => is_time(text),
        "datetime-local" => {
            let (date, time) = text.split_once(['T', ' '])?;
            return (is_date(date) && is_time(time)).then(|| format!("{date}T{time}"));
        }
        _ => true,
    };
    is_valid.then(|| text.to_string())
}

fn is_color(value: &str) -> bool {
    let digits = value.strip_prefix('#');
    digits.is_some_and(|it| it.len() == 6 && it.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// <https://html.spec.whatwg.org/multipage/input.html#value-sanitization-algorithm>
fn sanitize_value(element: &ElementData, value: &str) -> String {
    if element.name.local == local_name!("textarea") {
        return value.replace("\r\n", "\n").replace('\r', "\n");
    }
    let without_breaks = || value.replace(['\n', '\r'], "");
    match input_type(element).as_str() {
        "text" | "search" | "tel" | "password" => without_breaks(),
        "url" => without_breaks().trim_ascii().to_string(),
        "email" if element.has_attr(local_name!("multiple")) => {
            let addresses: Vec<_> = value.split(',').map(str::trim_ascii).collect();
            addresses.join(",")
        }
        "email" => without_breaks().trim_ascii().to_string(),
        "number" => match parse_control_number(value) {
            Some(_) => value.to_string(),
            None => String::new(),
        },
        "color" if is_color(value) => value.to_ascii_lowercase(),
        "color" => "#000000".to_string(),
        ty if value_format(ty).is_some() => parse_date_or_time(ty, value).unwrap_or_default(),
        _ => value.to_string(),
    }
}

impl BaseDocument {
    /// Whether the `value` or `checked` attribute still decides what a control holds
    pub(crate) fn attribute_sets_value(&self, node_id: NodeId) -> bool {
        self.attributes_set_control_state
            || !self
                .form_control_statuses
                .get(&node_id)
                .is_some_and(|status| status.is_edited || status.is_value_set)
    }

    pub(crate) fn attribute_sets_checked(&self, node_id: NodeId) -> bool {
        self.attributes_set_control_state
            || !self
                .form_control_statuses
                .get(&node_id)
                .is_some_and(|status| status.is_edited || status.is_checked_set)
    }

    /// The value of an `<input>` or `<textarea>`
    pub fn control_value(&self, node_id: NodeId) -> Option<String> {
        let node = self.get_node(node_id)?;
        let element = node.element_data()?;
        if let Some(input) = element.text_input_data() {
            let text = input.editor.raw_text().to_string();
            // This may be something that the user hasn't finished typing.
            let ty = input_type(element);
            let is_formatted = ty == "number" || value_format(&ty).is_some();
            return Some(
                if is_formatted && element.name.local == local_name!("input") {
                    sanitize_value(element, &text)
                } else {
                    text
                },
            );
        }
        if let Some(value) = element.range_input_value() {
            return Some(value.to_string());
        }
        let pending = self
            .pending_controls
            .get(&node_id)
            .and_then(|pending| pending.value.clone());
        if element.name.local == local_name!("textarea") {
            return Some(pending.unwrap_or_else(|| node.text_content()));
        }
        if element.name.local != local_name!("input") {
            return None;
        }
        let attribute = element.attr(local_name!("value"));
        Some(match input_type(element).as_str() {
            "checkbox" | "radio" => attribute.unwrap_or("on").to_string(),
            // Pages don't get to know where files are.
            #[cfg(feature = "file-input")]
            "file" => element
                .file_data()
                .and_then(|files| files.0.first()?.file_name())
                .map(|name| format!("C:\\fakepath\\{}", name.to_string_lossy()))
                .unwrap_or_default(),
            #[cfg(not(feature = "file-input"))]
            "file" => String::new(),
            _ if has_attribute_value(element) => attribute.unwrap_or_default().to_string(),
            _ => pending.unwrap_or_else(|| sanitize_value(element, attribute.unwrap_or_default())),
        })
    }

    /// Set the value of an `<input>` or `<textarea>`, as scripts do. Returns whether the value
    /// isn't its `value` attribute instead.
    pub fn set_control_value(&mut self, node_id: NodeId, value: &str) -> bool {
        let Some(element) = self.get_node(node_id).and_then(|node| node.element_data()) else {
            return false;
        };
        if element.is_range_input() {
            self.set_range_input_value(node_id, value.trim().parse().ok());
            return true;
        }
        let is_input = element.name.local == local_name!("input");
        if !(is_input || element.name.local == local_name!("textarea"))
            || (is_input && has_attribute_value(element))
        {
            return false;
        }
        let value = sanitize_value(element, value);
        let status = self.form_control_statuses.entry(node_id).or_default();
        status.is_value_set = true;
        // The limits on the length are only for what the user types.
        status.is_edited = false;
        self.set_displayed_value(node_id, &value);
        self.mark_form_state_dirty(node_id);
        true
    }

    /// Put text into the editor of a text control, or keep it until there is one.
    pub(crate) fn set_displayed_value(&mut self, node_id: NodeId, value: &str) {
        let Some(input) = self
            .nodes
            .get_mut(node_id)
            .and_then(|node| node.element_data_mut())
            .and_then(|element| element.text_input_data_mut())
        else {
            let pending = self.pending_controls.entry(node_id).or_default();
            pending.value = Some(value.to_string());
            return;
        };
        if input.editor.raw_text() == value {
            return;
        }
        let previous = input.selection_endpoints();
        input.set_text(
            &mut self.font_ctx.lock().unwrap(),
            &mut self.layout_ctx,
            value,
        );
        let selection_changed = input.selection_endpoints() != previous;
        if self.focus_node_id == Some(node_id) {
            self.focused_input_committed_value = Some(value.to_string());
        }
        if selection_changed {
            self.queue_selectionchange(node_id, self.frame_time());
        }
        self.clamp_text_input_scroll(node_id);
        self.has_changes = true;
        self.shell_provider.request_redraw();
    }

    /// Whether an `<input>` is checked
    pub fn control_checked(&self, node_id: NodeId) -> bool {
        let Some(element) = self.get_node(node_id).and_then(|node| node.element_data()) else {
            return false;
        };
        let pending = || self.pending_controls.get(&node_id)?.checked;
        element
            .checkbox_input_checked()
            .or_else(pending)
            .unwrap_or_else(|| element.has_attr(local_name!("checked")))
    }

    /// Check or uncheck an `<input>`, as scripts do.
    pub fn set_control_checked(&mut self, node_id: NodeId, checked: bool) {
        let Some(element) = self.get_node(node_id).and_then(|node| node.element_data()) else {
            return;
        };
        let is_radio = input_type(element) == "radio";
        let has_state = element.checkbox_input_checked().is_some();
        let can_have_state = is_radio || input_type(element) == "checkbox";
        let status = self.form_control_statuses.entry(node_id).or_default();
        status.is_checked_set = true;

        if !has_state && !can_have_state {
            self.pending_controls.entry(node_id).or_default().checked = Some(checked);
            return;
        }
        if !has_state && let Some(element) = self.nodes[node_id].element_data_mut() {
            element.special_data = SpecialElementData::CheckboxInput(checked);
        }
        self.show_checked(node_id, checked);
        if is_radio && checked {
            for other in self.radio_group(node_id) {
                if other != node_id && self.control_checked(other) {
                    self.show_checked(other, false);
                }
            }
        }
        self.has_changes = true;
        self.shell_provider.request_redraw();
    }

    fn show_checked(&mut self, node_id: NodeId, checked: bool) {
        self.snapshot_node_and(node_id, ElementState::CHECKED, |node| {
            if let Some(element) = node.element_data_mut() {
                element.set_checkbox_input_checked(checked);
            }
            node.mark_ancestors_dirty();
        });
        self.mark_form_state_dirty(node_id);
    }

    /// Make a copy of an element hold what the original does.
    pub fn copy_control_state(&mut self, from: NodeId, to: NodeId) {
        if let Some(status) = self.form_control_statuses.get(&from) {
            let (is_value_set, is_checked_set) = (
                status.is_value_set || status.is_edited,
                status.is_checked_set || status.is_edited,
            );
            let element = self.nodes[from].element_data();
            let has_text = element.is_some_and(|element| {
                element.text_input_data().is_some()
                    || (element.checkbox_input_checked().is_none() && !element.is_range_input())
            });
            let value = self
                .control_value(from)
                .filter(|_| is_value_set && has_text);
            let status = self.form_control_statuses.entry(to).or_default();
            status.is_value_set = is_value_set;
            status.is_checked_set = is_checked_set;
            let checked = is_checked_set.then(|| self.control_checked(from));
            if value.is_some() || checked.is_some() {
                let pending = self.pending_controls.entry(to).or_default();
                (pending.value, pending.checked) = (value, checked);
            }
        }
    }
}
