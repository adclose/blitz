//! Constraint validation of form controls, and the pseudo-classes that depend on the values of
//! form controls: `:valid`, `:user-invalid`, `:in-range`, `:placeholder-shown` and so on.
//!
//! See <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#constraints>

use blitz_traits::events::DomEventData;
use markup5ever::local_name;
use std::cmp::Ordering;
use style_dom::ElementState;

use crate::control_value::{parse_date_or_time, value_format};
use crate::node::{ElementData, parse_number};
use crate::traversal::{AncestorTraverser, TreeTraverser};
use crate::{BaseDocument, FocusSource, NodeId};
use blitz_traits::time::Timestamp;

/// The states that [`BaseDocument::flush_form_states`] keeps up to date.
const FORM_STATES: ElementState = ElementState::VALIDITY_STATES
    .union(ElementState::INRANGE)
    .union(ElementState::OUTOFRANGE)
    .union(ElementState::PLACEHOLDER_SHOWN);

/// Why a form control doesn't satisfy its constraints, as in the DOM interface `ValidityState`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ValidityState {
    pub value_missing: bool,
    pub type_mismatch: bool,
    pub pattern_mismatch: bool,
    pub too_long: bool,
    pub too_short: bool,
    pub range_underflow: bool,
    pub range_overflow: bool,
    pub step_mismatch: bool,
    pub bad_input: bool,
    pub custom_error: bool,
}

impl ValidityState {
    pub fn is_valid(&self) -> bool {
        *self == Self::default()
    }
}

/// What has happened to a form control
#[derive(Debug, Clone, Default)]
pub(crate) struct FormControlStatus {
    /// The message given to `setCustomValidity()`
    custom_error: String,
    /// The user has edited the value, so that its length is checked.
    pub(crate) is_edited: bool,
    /// A script has set the value, so that the attribute no longer does.
    pub(crate) is_value_set: bool,
    /// The same for whether it is checked
    pub(crate) is_checked_set: bool,
    /// The user has finished a change or tried to submit the form, so that `:user-valid` or
    /// `:user-invalid` matches.
    is_user_checked: bool,
}

/// How the value of an `<input>` is compared to its limits
#[derive(Clone, Copy, PartialEq)]
enum InputKind {
    Text,
    Number,
    /// Types with values such as `2026-12-26`, which sort as text
    Date,
    /// Types whose value isn't text
    Other,
}

pub(crate) use crate::node::parse_number as parse_control_number;

pub(crate) fn input_type(element: &ElementData) -> String {
    element
        .attr(local_name!("type"))
        .unwrap_or("text")
        .to_ascii_lowercase()
}

fn input_kind(ty: &str) -> InputKind {
    match ty {
        "number" | "range" => InputKind::Number,
        "date" | "month" | "week" | "time" | "datetime-local" => InputKind::Date,
        "checkbox" | "radio" | "file" | "color" | "hidden" | "submit" | "image" | "reset"
        | "button" => InputKind::Other,
        _ => InputKind::Text,
    }
}

/// See <https://html.spec.whatwg.org/multipage/input.html#valid-e-mail-address>
fn is_email(address: &str) -> bool {
    let Some((name, domain)) = address.split_once('@') else {
        return false;
    };
    let is_name_byte =
        |byte: u8| byte.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&byte);
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    !name.is_empty() && name.bytes().all(is_name_byte) && domain.split('.').all(is_label)
}

#[cfg(feature = "input-pattern")]
fn matches_pattern(pattern: &str, value: &str) -> bool {
    let flags = regress::Flags {
        unicode_sets: true,
        ..Default::default()
    };
    // Invalid patterns are ignored. They have to be valid without the group around them.
    if regress::Regex::with_flags(pattern, flags).is_err() {
        return true;
    }
    regress::Regex::with_flags(&format!("^(?:{pattern})$"), flags)
        .map_or(true, |regex| regex.find(value).is_some())
}

#[cfg(not(feature = "input-pattern"))]
fn matches_pattern(_pattern: &str, _value: &str) -> bool {
    true
}

fn is_step_mismatch(element: &ElementData, value: f64) -> bool {
    let attr = |name| element.attr(name).and_then(parse_number);
    let step = match element.attr(local_name!("step")) {
        Some(step) if step.eq_ignore_ascii_case("any") => return false,
        Some(step) => parse_number(step).filter(|step| *step > 0.0).unwrap_or(1.0),
        None => 1.0,
    };
    let base = attr(local_name!("min"))
        .or(attr(local_name!("value")))
        .unwrap_or(0.0);
    let steps = (value - base) / step;
    // Allow for the error of the binary arithmetic.
    (steps - steps.round()).abs() > 1e-9 * steps.abs().max(1.0)
}

impl BaseDocument {
    /// The text that is in a text control.
    fn text_control_value(&self, node_id: NodeId) -> Option<String> {
        let element = self.get_node(node_id)?.element_data()?;
        match element.text_input_data() {
            Some(input) => Some(input.editor.raw_text().to_string()),
            None => self.control_value(node_id),
        }
    }

    /// Whether the constraints of a form control are checked.
    fn is_validated(&self, node_id: NodeId) -> bool {
        let Some(element) = self.get_node(node_id).and_then(|node| node.element_data()) else {
            return false;
        };
        let is_validated_type = match element.name.local {
            local_name!("input") => {
                !matches!(input_type(element).as_str(), "hidden" | "reset" | "button")
            }
            local_name!("button") => element.attr(local_name!("type")).is_none_or(|ty| {
                !["reset", "button"]
                    .iter()
                    .any(|t| ty.eq_ignore_ascii_case(t))
            }),
            local_name!("select") | local_name!("textarea") => true,
            _ => element.is_form_associated && !element.has_attr(local_name!("readonly")),
        };
        is_validated_type
            && !element.is_disabled()
            && !element.is_read_only_text_control()
            && !AncestorTraverser::new(self, node_id).any(|ancestor| {
                self.nodes[ancestor]
                    .data
                    .is_element_with_tag_name(&local_name!("datalist"))
            })
    }

    /// The constraints that a form control violates, or `None` if its constraints aren't checked.
    pub fn validity(&self, node_id: NodeId) -> Option<ValidityState> {
        if !self.is_validated(node_id) {
            return None;
        }
        if let Some(custom) = self.custom_elements.form_associated.get(&node_id) {
            return Some(custom.validity);
        }
        let element = self.get_node(node_id)?.element_data()?;
        let status = self.form_control_statuses.get(&node_id);
        let is_required = element.has_attr(local_name!("required"));
        let mut validity = ValidityState {
            custom_error: status.is_some_and(|status| !status.custom_error.is_empty()),
            ..Default::default()
        };

        match element.name.local {
            local_name!("select") => {
                validity.value_missing = is_required && self.is_select_value_missing(node_id);
                return Some(validity);
            }
            local_name!("button") => return Some(validity),
            _ => {}
        }

        let is_textarea = element.name.local == local_name!("textarea");
        let ty = if is_textarea {
            "text".to_string()
        } else {
            input_type(element)
        };
        let kind = input_kind(&ty);
        match ty.as_str() {
            "checkbox" => validity.value_missing = is_required && !is_checked(element),
            "radio" => validity.value_missing = self.is_radio_group_missing(node_id),
            #[cfg(feature = "file-input")]
            "file" => {
                validity.value_missing =
                    is_required && element.file_data().is_none_or(|files| files.is_empty());
            }
            _ => {}
        }
        if kind == InputKind::Other {
            return Some(validity);
        }

        let value = self.text_control_value(node_id)?;
        if value.is_empty() {
            validity.value_missing = is_required && ty != "range";
            return Some(validity);
        }

        match ty.as_str() {
            "email" if element.has_attr(local_name!("multiple")) => {
                validity.type_mismatch = !value.split(',').all(|address| is_email(address.trim()));
            }
            "email" => validity.type_mismatch = !is_email(value.trim()),
            "url" => validity.type_mismatch = url::Url::parse(value.trim()).is_err(),
            _ => {}
        }

        if kind == InputKind::Text {
            if !is_textarea && let Some(pattern) = element.attr(local_name!("pattern")) {
                validity.pattern_mismatch = !matches_pattern(pattern, &value);
            }
            if status.is_some_and(|status| status.is_edited) {
                let length = value.encode_utf16().count();
                let limit = |name| element.attr_parsed::<usize>(name);
                validity.too_long =
                    limit(local_name!("maxlength")).is_some_and(|limit| length > limit);
                validity.too_short =
                    limit(local_name!("minlength")).is_some_and(|limit| length < limit);
            }
        }

        if ty == "number" {
            match parse_number(&value) {
                Some(number) => validity.step_mismatch = is_step_mismatch(element, number),
                None => validity.bad_input = true,
            }
        }
        if !is_textarea && value_format(&ty).is_some() {
            validity.bad_input = parse_date_or_time(&ty, &value).is_none();
        }
        if ty != "range" {
            let compare_to = |limit| compare_to_limit(kind, &value, element.attr(limit)?);
            validity.range_underflow = compare_to(local_name!("min")) == Some(Ordering::Less);
            validity.range_overflow = compare_to(local_name!("max")) == Some(Ordering::Greater);
        }
        Some(validity)
    }

    /// The radio buttons in the same group as `node_id`, including itself.
    pub(crate) fn radio_group(&self, node_id: NodeId) -> Vec<NodeId> {
        let group_of = |id: NodeId| {
            let element = self.get_node(id)?.element_data()?;
            let is_radio =
                element.name.local == local_name!("input") && input_type(element) == "radio";
            let name = element.attr(local_name!("name")).filter(|n| !n.is_empty());
            (is_radio).then_some((self.controls_to_form.get(&id), name?))
        };
        match group_of(node_id) {
            Some(group) => TreeTraverser::new(self)
                .filter(|&id| group_of(id) == Some(group))
                .collect(),
            None => vec![node_id],
        }
    }

    fn is_radio_group_missing(&self, node_id: NodeId) -> bool {
        let elements = || {
            let group = self.radio_group(node_id).into_iter();
            group.filter_map(|id| self.nodes[id].element_data())
        };
        elements().any(|element| element.has_attr(local_name!("required")))
            && !elements().any(is_checked)
    }

    /// The message given to `setCustomValidity()`, if it isn't empty.
    pub fn custom_validity(&self, node_id: NodeId) -> Option<&str> {
        self.form_control_statuses
            .get(&node_id)
            .map(|status| status.custom_error.as_str())
            .filter(|message| !message.is_empty())
    }

    pub fn set_custom_validity(&mut self, node_id: NodeId, message: String) {
        if self.nodes.get(node_id).is_none() {
            return;
        }
        let status = self.form_control_statuses.entry(node_id).or_default();
        status.custom_error = message;
        self.mark_form_state_dirty(node_id);
        self.shell_provider.request_redraw();
    }

    /// Note that the states of a form control, or of a form or fieldset, may be outdated.
    /// Returns whether the node is one of those.
    pub(crate) fn mark_form_state_dirty(&mut self, node_id: NodeId) -> bool {
        let has_form_state = self
            .get_node(node_id)
            .and_then(|node| node.element_data())
            .is_some_and(|element| {
                element.is_form_associated
                    || matches!(
                        element.name.local,
                        local_name!("input")
                            | local_name!("textarea")
                            | local_name!("select")
                            | local_name!("button")
                            | local_name!("form")
                            | local_name!("fieldset")
                    )
            });
        if has_form_state {
            self.dirty_form_states.insert(node_id);
        }
        has_form_state
    }

    /// Keep track of what the user did to a form control, given an event that tells about it.
    pub(crate) fn note_form_control_event(&mut self, node_id: NodeId, data: &DomEventData) {
        match data {
            DomEventData::Input(_) => {
                let status = self.form_control_statuses.entry(node_id).or_default();
                status.is_edited = true;
            }
            DomEventData::Change(_) => {
                let status = self.form_control_statuses.entry(node_id).or_default();
                status.is_user_checked = true;
            }
            DomEventData::Submit(_) => {
                for control_id in self.controls_of_form(node_id) {
                    self.show_user_validity(control_id);
                }
            }
            _ => return,
        }
        self.mark_form_state_dirty(node_id);
    }

    /// Let `:user-valid` or `:user-invalid` match from now on.
    pub(crate) fn show_user_validity(&mut self, node_id: NodeId) {
        let status = self.form_control_statuses.entry(node_id).or_default();
        status.is_user_checked = true;
        self.mark_form_state_dirty(node_id);
    }

    /// What to tell the user about the value of a control, if anything is wrong with it
    pub fn validation_message(&self, node_id: NodeId) -> Option<&str> {
        let validity = self.validity(node_id)?;
        if let Some(custom) = self.custom_elements.form_associated.get(&node_id) {
            return (!validity.is_valid()).then_some(&custom.message);
        }
        if let Some(message) = self.custom_validity(node_id) {
            return Some(message);
        }
        let ty = self
            .get_node(node_id)
            .and_then(|node| node.element_data())
            .map(input_type)
            .unwrap_or_default();
        Some(match validity {
            it if it.is_valid() => return None,
            it if it.value_missing => match ty.as_str() {
                "checkbox" => "Please check this box if you want to proceed.",
                "radio" => "Please select one of these options.",
                "file" => "Please select a file.",
                _ => "Please fill out this field.",
            },
            it if it.bad_input && ty == "number" => "Please enter a number.",
            it if it.bad_input => "Please enter a valid value.",
            it if it.type_mismatch && ty == "email" => "Please enter an email address.",
            it if it.type_mismatch && ty == "url" => "Please enter a URL.",
            it if it.pattern_mismatch => "Please match the requested format.",
            it if it.too_long => "Please shorten this text.",
            it if it.too_short => "Please lengthen this text.",
            it if it.range_underflow => "Please select a higher value.",
            it if it.range_overflow => "Please select a lower value.",
            _ => "Please select a valid value.",
        })
    }

    /// Bring the user to a control whose value isn't valid, and say what is wrong.
    pub(crate) fn report_invalid_control(&mut self, node_id: NodeId, timestamp: Timestamp) {
        let Some(message) = self.validation_message(node_id).map(str::to_string) else {
            return;
        };
        self.set_focus_to_with_source_at(node_id, FocusSource::Keyboard, timestamp);
        self.validation_bubble = Some((node_id, message));
        self.has_changes = true;
        self.shell_provider.request_redraw();
    }

    /// For scripts that ask to tell the user
    pub fn show_validation_message(&mut self, node_id: NodeId) {
        self.report_invalid_control(node_id, self.frame_time());
    }

    /// The user does something, so the message has been read.
    pub(crate) fn hide_validation_bubble(&mut self) {
        if self.validation_bubble.take().is_some() {
            self.has_changes = true;
            self.shell_provider.request_redraw();
        }
    }

    /// Forget what the user did to a form control that is reset.
    pub(crate) fn reset_form_control_status(&mut self, node_id: NodeId) {
        if let Some(status) = self.form_control_statuses.get_mut(&node_id) {
            status.is_edited = false;
            status.is_value_set = false;
            status.is_checked_set = false;
            status.is_user_checked = false;
        }
        self.pending_controls.remove(&node_id);
        self.mark_form_state_dirty(node_id);
    }

    pub(crate) fn controls_of_form(&self, form_id: NodeId) -> Vec<NodeId> {
        self.controls_to_form
            .iter()
            .filter_map(|(&id, &owner)| (owner == form_id).then_some(id))
            .filter(|&id| {
                self.get_node(id)
                    .is_some_and(|node| node.flags.is_in_document())
            })
            .collect()
    }

    fn compute_form_state(&self, node_id: NodeId) -> ElementState {
        let mut state = ElementState::empty();
        let Some(element) = self.nodes[node_id].element_data() else {
            return state;
        };
        let is_invalid = |id: NodeId| {
            self.nodes[id].element_data().is_some_and(|element| {
                // Fieldsets are only as invalid as the controls in them.
                element.name.local != local_name!("fieldset")
                    && element.element_state.contains(ElementState::INVALID)
            })
        };
        let is_valid = match element.name.local {
            local_name!("form") => {
                Some(!self.controls_of_form(node_id).into_iter().any(is_invalid))
            }
            local_name!("fieldset") => Some(
                !TreeTraverser::new_with_root(self, node_id)
                    .filter(|&id| id != node_id)
                    .any(is_invalid),
            ),
            _ => self.validity(node_id).map(|validity| validity.is_valid()),
        };
        let is_user_checked = self
            .form_control_statuses
            .get(&node_id)
            .is_some_and(|status| status.is_user_checked);
        match is_valid {
            Some(true) => {
                state |= ElementState::VALID;
                state.set(ElementState::USER_VALID, is_user_checked);
            }
            Some(false) => {
                state |= ElementState::INVALID;
                state.set(ElementState::USER_INVALID, is_user_checked);
            }
            None => {}
        }

        let is_input = element.name.local == local_name!("input");
        let ty = input_type(element);
        let kind = if is_input {
            input_kind(&ty)
        } else {
            InputKind::Other
        };
        if (kind == InputKind::Text
            || ty == "number" && is_input
            || element.name.local == local_name!("textarea"))
            && element
                .attr(local_name!("placeholder"))
                .is_some_and(|placeholder| !placeholder.is_empty())
            && self
                .text_control_value(node_id)
                .is_none_or(|value| value.is_empty())
        {
            state |= ElementState::PLACEHOLDER_SHOWN;
        }

        let has_limits = [local_name!("min"), local_name!("max")]
            .into_iter()
            .filter_map(|name| element.attr(name))
            .any(|limit| compare_to_limit(kind, limit, limit).is_some());
        if (has_limits || (is_input && ty == "range"))
            && let Some(validity) = self.validity(node_id)
        {
            state |= if validity.range_underflow || validity.range_overflow {
                ElementState::OUTOFRANGE
            } else {
                ElementState::INRANGE
            };
        }
        state
    }

    /// Update the states of a node, returning whether its validity changed.
    fn refresh_form_state(&mut self, node_id: NodeId) -> bool {
        let state = self.compute_form_state(node_id);
        let previous = *self.nodes[node_id].element_state() & FORM_STATES;
        let changed = state ^ previous;
        if changed.is_empty() {
            return false;
        }
        self.snapshot_node_and(node_id, changed, |node| {
            if let Some(element) = node.element_data_mut() {
                element.element_state.remove(FORM_STATES);
                element.element_state.insert(state);
            }
            node.mark_ancestors_dirty();
        });
        changed.intersects(ElementState::INVALID)
    }

    /// Update the states of the form controls that changed, and of the forms and fieldsets that
    /// they are in.
    pub fn flush_form_states(&mut self) {
        if self.dirty_form_states.is_empty() {
            return;
        }
        let mut controls = Vec::new();
        let mut groups = Vec::new();
        for node_id in std::mem::take(&mut self.dirty_form_states) {
            let Some(node) = self.get_node(node_id) else {
                self.form_control_statuses.remove(&node_id);
                self.pending_controls.remove(&node_id);
                continue;
            };
            let Some(element) = node.element_data() else {
                continue;
            };
            if matches!(
                element.name.local,
                local_name!("form") | local_name!("fieldset")
            ) {
                groups.push(node_id);
            } else {
                // Which radio button is checked matters to all of the group.
                controls.extend(self.radio_group(node_id));
            }
        }
        controls.sort_unstable();
        controls.dedup();
        for node_id in controls {
            if self.refresh_form_state(node_id) {
                groups.extend(self.groups_of(node_id));
            }
        }
        groups.sort_unstable();
        groups.dedup();
        for node_id in groups {
            if self.get_node(node_id).is_some() {
                self.refresh_form_state(node_id);
            }
        }
    }

    /// The document, once pseudo-classes such as `:invalid` are up to date.
    pub fn up_to_date_form_states(&mut self) -> &Self {
        self.flush_form_states();
        self
    }

    /// The form and fieldsets whose validity depends on that of a control.
    fn groups_of(&self, node_id: NodeId) -> Vec<NodeId> {
        let fieldsets = AncestorTraverser::new(self, node_id).filter(|&ancestor| {
            self.nodes[ancestor]
                .data
                .is_element_with_tag_name(&local_name!("fieldset"))
        });
        fieldsets
            .chain(self.controls_to_form.get(&node_id).copied())
            .collect()
    }

    /// Note that a form control was added to the document or is about to be removed from it.
    pub(crate) fn form_control_changed(&mut self, node_id: NodeId) {
        if !self.mark_form_state_dirty(node_id) {
            return;
        }
        for group in self.groups_of(node_id) {
            self.mark_form_state_dirty(group);
        }
    }
}

fn is_checked(element: &ElementData) -> bool {
    element
        .checkbox_input_checked()
        .unwrap_or_else(|| element.has_attr(local_name!("checked")))
}

/// Compare a value to a limit, if both are valid and of a kind that has limits.
fn compare_to_limit(kind: InputKind, value: &str, limit: &str) -> Option<Ordering> {
    match kind {
        InputKind::Number => parse_number(value)?.partial_cmp(&parse_number(limit)?),
        InputKind::Date => {
            let is_date = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
            (is_date(value) && is_date(limit)).then(|| value.cmp(limit))
        }
        InputKind::Text | InputKind::Other => None,
    }
}
