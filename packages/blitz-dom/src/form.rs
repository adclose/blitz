use blitz_traits::node_id::NodeId;
use markup5ever::{LocalName, local_name};

use crate::csp::Purpose;
use crate::encoding::{Encoding, encode_form_text};
use crate::{
    BaseDocument, CustomElementReaction, ElementData,
    traversal::{AncestorTraverser, TreeTraverser},
};
use blitz_traits::{
    events::{BlitzInvalidEvent, BlitzResetEvent, BlitzSubmitEvent, DomEventData},
    navigation::NavigationOptions,
    net::{Body, Entry, EntryValue, FormData, Method},
    time::Timestamp,
};
use core::str::FromStr;
use encoding_rs::UTF_8;
use std::fmt::Display;
use style_dom::ElementState;

#[cfg(feature = "file-input")]
pub(crate) const EMPTY_FILE_INPUT_LABEL: &str = "No file chosen";

/// https://url.spec.whatwg.org/#default-encode-set
const DEFAULT_ENCODE_SET: percent_encoding::AsciiSet = percent_encoding::CONTROLS
    // Query Set
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    // Path Set
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

impl BaseDocument {
    /// Resets the form owner for a given node by either using an explicit form attribute
    /// or finding the nearest ancestor form element
    ///
    /// # Arguments
    /// * `node_id` - The ID of the node whose form owner needs to be reset
    ///
    /// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#reset-the-form-owner>
    pub fn reset_form_owner(&mut self, node_id: NodeId) {
        let node = &self.nodes[node_id];
        let Some(element) = node
            .element_data()
            .filter(|element| element.name.local != local_name!("form"))
        else {
            return;
        };

        // A connected control's explicit form attribute overrides its ancestor
        // even when it does not identify a form.
        let final_owner_id = if node.flags.is_in_document()
            && let Some(owner) = element.attr(local_name!("form"))
        {
            self.get_element_by_id(owner).filter(|owner_id| {
                self.get_node(*owner_id)
                    .is_some_and(|node| node.data.is_element_with_tag_name(&local_name!("form")))
            })
        } else {
            let mut ancestors = AncestorTraverser::new(self, node_id);
            let ancestor = ancestors.find(|ancestor_id| {
                self.nodes[*ancestor_id]
                    .data
                    .is_element_with_tag_name(&local_name!("form"))
            });
            self.parsed_form_owner(node_id).or(ancestor)
        };

        if let Some(final_owner_id) = final_owner_id {
            self.controls_to_form.insert(node_id, final_owner_id);
        } else {
            self.controls_to_form.remove(&node_id);
        }
        self.note_form_owner(node_id);
    }

    /// For the HTML parser
    pub fn set_parsed_form_owner(&mut self, node_id: NodeId, form_id: NodeId) {
        self.parsed_form_owners.insert(node_id, form_id);
    }

    /// The form that the parser has associated a control with, as long as both are in the same
    /// tree and no attribute says something else
    pub fn parsed_form_owner(&self, node_id: NodeId) -> Option<NodeId> {
        let form_id = *self.parsed_form_owners.get(&node_id)?;
        let element = self.get_node(node_id)?.element_data()?;
        let is_owner = !element.has_attr(local_name!("form"))
            && self.get_node(form_id).is_some()
            && self.tree_root(node_id) == self.tree_root(form_id);
        is_owner.then_some(form_id)
    }

    /// Whether the parser has associated controls outside of a form with it
    pub fn has_parsed_controls(&self, form_id: NodeId) -> bool {
        self.parsed_form_owners.iter().any(|(control, form)| {
            *form == form_id && !self.is_inclusive_ancestor(form_id, *control)
        })
    }

    pub(crate) fn queue_submit_form(
        &mut self,
        form_id: NodeId,
        submitter_id: Option<NodeId>,
        timestamp: Timestamp,
    ) {
        if !self.check_before_submitting(form_id, submitter_id, timestamp) {
            return;
        }
        self.queue_ua_event(
            form_id,
            DomEventData::Submit(BlitzSubmitEvent {
                submitter: submitter_id,
            }),
            timestamp,
        );
    }

    /// Whether submitting a form closes the dialog that it is in.
    pub(crate) fn is_dialog_form(&self, form_id: NodeId, submitter_id: NodeId) -> bool {
        let form = self.get_node(form_id).and_then(|node| node.element_data());
        form.and_then(|form| {
            get_form_attr(
                self,
                form,
                local_name!("method"),
                submitter_id,
                local_name!("formmethod"),
            )
        })
        .is_some_and(|method| method.eq_ignore_ascii_case("dialog"))
    }

    /// The user has tried to submit a form, so that its controls match `:user-invalid`.
    pub fn show_validity_of_form(&mut self, form_id: NodeId) {
        for control in self.controls_of_form(form_id) {
            self.show_user_validity(control);
        }
    }

    /// Whether the controls of a form have valid values. If not, the user is told so.
    fn check_before_submitting(
        &mut self,
        form_id: NodeId,
        submitter_id: Option<NodeId>,
        timestamp: Timestamp,
    ) -> bool {
        let has_attr = |id: NodeId, name: LocalName| {
            self.get_node(id)
                .and_then(|node| node.element_data())
                .is_some_and(|element| element.has_attr(name))
        };
        if has_attr(form_id, local_name!("novalidate"))
            || submitter_id.is_some_and(|id| has_attr(id, local_name!("formnovalidate")))
        {
            return true;
        }
        let is_invalid = |id: &NodeId| {
            self.controls_to_form.get(id) == Some(&form_id)
                && self
                    .validity(*id)
                    .is_some_and(|validity| !validity.is_valid())
        };
        let invalid: Vec<_> = TreeTraverser::new(self).filter(is_invalid).collect();
        self.show_validity_of_form(form_id);
        for (index, &control) in invalid.iter().enumerate() {
            let event = BlitzInvalidEvent {
                is_reported: index == 0,
            };
            self.queue_ua_event(control, DomEventData::Invalid(event), timestamp);
        }
        invalid.is_empty()
    }

    pub(crate) fn queue_reset_form(&mut self, form_id: NodeId, timestamp: Timestamp) {
        self.queue_ua_event(form_id, DomEventData::Reset(BlitzResetEvent), timestamp);
    }

    /// Restore the default values of the controls owned by this form.
    pub fn reset_form(&mut self, form_id: NodeId) {
        if !self
            .get_node(form_id)
            .is_some_and(|node| node.data.is_element_with_tag_name(&local_name!("form")))
        {
            return;
        }

        let controls: Vec<_> = self
            .controls_to_form
            .iter()
            .filter_map(|(&id, &owner)| (owner == form_id).then_some(id))
            .collect();
        let mut changed = false;
        for &id in &controls {
            self.reset_form_control_status(id);
            let Some(node) = self.get_node(id).filter(|node| node.flags.is_in_document()) else {
                continue;
            };
            let Some(element) = node.element_data() else {
                continue;
            };
            if let Some(input) = element.text_input_data() {
                let value = if element.name.local == local_name!("textarea") {
                    node.text_content()
                } else {
                    element.attr(local_name!("value")).unwrap_or("").to_string()
                };
                if input.editor.raw_text() != value {
                    let input = self.nodes[id]
                        .element_data_mut()
                        .unwrap()
                        .text_input_data_mut()
                        .unwrap();
                    let previous = input.selection_endpoints();
                    input.set_text(
                        &mut self.font_ctx.lock().unwrap(),
                        &mut self.layout_ctx,
                        &value,
                    );
                    if input.selection_endpoints() != previous {
                        self.queue_selectionchange(id, self.frame_time());
                    }
                    if self.focus_node_id == Some(id) {
                        self.focused_input_committed_value = Some(value);
                    }
                    self.clamp_text_input_scroll(id);
                    changed = true;
                }
            } else if let Some(checked) = element.checkbox_input_checked() {
                let default_checked = element.has_attr(local_name!("checked"));
                if checked != default_checked {
                    self.snapshot_node_and(id, ElementState::CHECKED, |node| {
                        node.element_data_mut()
                            .unwrap()
                            .set_checkbox_input_checked(default_checked);
                        node.mark_ancestors_dirty();
                    });
                    changed = true;
                }
            }

            if self.reset_select(id) {
                changed = true;
            }

            if self.nodes[id]
                .element_data_mut()
                .is_some_and(|element| element.reset_range_input_value())
            {
                changed = true;
            }

            #[cfg(feature = "file-input")]
            if self.nodes[id]
                .element_data()
                .is_some_and(|element| element.file_data().is_some())
            {
                let label_text = self.nodes[id]
                    .children
                    .get(1)
                    .and_then(|&label_id| self.nodes[label_id].children.first())
                    .copied();
                self.nodes[id].element_data_mut().unwrap().special_data =
                    crate::node::SpecialElementData::None;
                let mut mutator = self.mutate();
                mutator.clear_attribute(id, crate::qual_name!("value", html));
                if let Some(text_id) = label_text {
                    mutator.set_node_text(text_id, EMPTY_FILE_INPUT_LABEL);
                }
                changed = true;
            }
        }
        // They hear of it once the others have their values.
        let mut custom = self.form_associated_elements();
        custom.retain(|id| controls.contains(id));
        let in_order = TreeTraverser::new(self).filter(|id| custom.contains(id));
        for id in in_order.collect::<Vec<_>>() {
            self.note_form_reaction(id, CustomElementReaction::FormReset);
        }
        if changed {
            self.shell_provider.request_redraw();
        }
    }

    /// Construct the form data entry list for `form_id`.
    pub fn construct_form_entry_list(
        &self,
        form_id: NodeId,
        submitter_id: Option<NodeId>,
    ) -> FormData {
        construct_entry_list(
            self,
            form_id,
            submitter_id.unwrap_or(form_id),
            self.encoding().output_encoding(),
        )
    }

    /// Submits a form with the given form node ID and submitter node ID
    ///
    /// # Arguments
    /// * `node_id` - The ID of the form node to submit
    /// * `submitter_id` - The ID of the node that triggered the submission
    ///
    /// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#form-submission-algorithm>
    pub fn submit_form(&self, node_id: NodeId, submitter_id: NodeId) {
        let Some(node) = self.get_node(node_id) else {
            return;
        };
        let Some(element) = node.element_data() else {
            return;
        };

        if self.frame().is_some_and(|it| !it.sandbox.allows_forms) {
            return;
        }

        // The first encoding that the form accepts and that exists, or else that of the document
        let labels = element
            .attr(local_name!("accept-charset"))
            .unwrap_or_default();
        let mut labels = labels.split_ascii_whitespace();
        let encoding = labels.find_map(|label| Encoding::for_label(label.as_bytes()));
        let encoding = encoding.unwrap_or(self.encoding()).output_encoding();

        let entry = construct_entry_list(self, node_id, submitter_id, encoding);

        let method = get_form_attr(
            self,
            element,
            local_name!("method"),
            submitter_id,
            local_name!("formmethod"),
        )
        .and_then(|method| method.parse::<FormMethod>().ok())
        .unwrap_or(FormMethod::Get);

        let action = get_form_attr(
            self,
            element,
            local_name!("action"),
            submitter_id,
            local_name!("formaction"),
        )
        .unwrap_or_default();

        let Some(mut parsed_action) = self.resolve_url(action) else {
            return;
        };

        self.policies().upgrade(&mut parsed_action);
        let purpose = Purpose {
            element: Some(node_id),
            ..Purpose::new("form-action")
        };
        if !self.policies().allows_url(&parsed_action, &purpose) {
            return;
        }
        let scheme = parsed_action.scheme();

        let enctype = get_form_attr(
            self,
            element,
            local_name!("enctype"),
            submitter_id,
            local_name!("formenctype"),
        )
        .and_then(|enctype| enctype.parse::<RequestContentType>().ok())
        .unwrap_or(RequestContentType::FormUrlEncoded);

        let mut post_resource = Body::Empty;

        match (scheme, method) {
            ("http" | "https" | "data" | "mailto", FormMethod::Get) => {
                let pairs = convert_to_list_of_name_value_pairs(entry);
                let mut query = encode_pairs(&pairs, encoding);
                // HTML's "mail with headers" uses %20 for spaces. Literal plus
                // signs have already been escaped as %2B by the serializer.
                if scheme == "mailto" {
                    query = query.replace('+', "%20");
                }
                parsed_action.set_query(Some(&query));
            }
            ("http" | "https", FormMethod::Post)
                if matches!(enctype, RequestContentType::FormUrlEncoded) && encoding != UTF_8 =>
            {
                let pairs = convert_to_list_of_name_value_pairs(entry);
                post_resource = Body::Bytes(encode_pairs(&pairs, encoding).into());
            }
            ("http" | "https", FormMethod::Post) => post_resource = Body::Form(entry),
            ("mailto", FormMethod::Post) => {
                let pairs = convert_to_list_of_name_value_pairs(entry);
                let body = match enctype {
                    RequestContentType::TextPlain => {
                        let body = encode_text_plain(&pairs);
                        percent_encoding::utf8_percent_encode(&body, &DEFAULT_ENCODE_SET)
                            .to_string()
                    }
                    _ => encode_pairs(&pairs, encoding),
                };
                let mut query = if let Some(query) = parsed_action.query() {
                    let mut query = query.to_string();
                    query.push('&');
                    query
                } else {
                    String::new()
                };
                query.push_str("body=");
                query.push_str(&body);
                parsed_action.set_query(Some(&query));
            }
            ("javascript", _) => {
                let event = crate::document::DocumentEvent::ScriptUrl(parsed_action);
                let _ = self.tx.send(event);
                self.shell_provider.request_redraw();
                return;
            }
            _ => {
                #[cfg(feature = "tracing")]
                tracing::warn!(
                    "Scheme {} with method {:?} is not implemented",
                    scheme,
                    method
                );
                return;
            }
        }

        let method = method.try_into().unwrap_or_default();

        let navigation_options =
            NavigationOptions::new(parsed_action, Some(enctype.to_string()), self.id())
                .with_source(self.navigation_source())
                .with_document_resource(post_resource)
                .with_method(method);

        let target = get_form_attr(
            self,
            element,
            local_name!("target"),
            submitter_id,
            local_name!("formtarget"),
        );
        if let Some(iframe) = target.and_then(|name| self.iframe_with_name(name)) {
            let _ = self
                .tx
                .send(crate::document::DocumentEvent::NavigateIframe {
                    node_id: iframe,
                    options: Box::new(navigation_options),
                });
            self.shell_provider.request_redraw();
            return;
        }
        let target = target.map(blitz_traits::navigation::NavigationTarget::from_attr);
        self.navigation_provider
            .navigate_to(navigation_options.with_target(target.unwrap_or_default()))
    }
}

/// `application/x-www-form-urlencoded`
fn encode_pairs(pairs: &[(String, String)], encoding: &'static Encoding) -> String {
    let encode = |text: &str| encode_form_text(text, encoding);
    let pairs = pairs.iter();
    let pairs: Vec<String> = pairs
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    pairs.join("&")
}

/// Constructs a list of form entries from form controls
///
/// # Arguments
/// * `doc` - Reference to the base document
/// * `form_id` - ID of the form element
/// * `submitter_id` - ID of the element that triggered form submission
///
/// # Returns
/// Returns an EntryList containing all valid form control entries
///
/// https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#constructing-the-form-data-set
fn construct_entry_list(
    doc: &BaseDocument,
    form_id: NodeId,
    submitter_id: NodeId,
    encoding: &'static Encoding,
) -> FormData {
    let mut entry_list = FormData::new();

    let mut create_entry = |name: &str, value: EntryValue| {
        entry_list.0.push(Entry {
            name: name.to_string(),
            value,
        });
    };

    fn datalist_ancestor(doc: &BaseDocument, node_id: NodeId) -> bool {
        AncestorTraverser::new(doc, node_id).any(|node_id| {
            doc.nodes[node_id]
                .data
                .is_element_with_tag_name(&local_name!("datalist"))
        })
    }

    // For each element field in controls, in tree order:
    for control_id in TreeTraverser::new(doc) {
        let Some(node) = doc.get_node(control_id) else {
            continue;
        };
        let Some(element) = node.element_data() else {
            continue;
        };

        // Check if the form owner is same as form_id
        if doc
            .controls_to_form
            .get(&control_id)
            .map(|owner_id| *owner_id != form_id)
            .unwrap_or(true)
        {
            continue;
        }

        let element_type = element.attr(local_name!("type"));

        //  If any of the following are true:
        //   field has a datalist element ancestor;
        //   field is disabled;
        //   field is a button but it is not submitter;
        //   field is an input element whose type attribute is in the Checkbox state and whose checkedness is false; or
        //   field is an input element whose type attribute is in the Radio Button state and whose checkedness is false,
        //  then continue.
        if datalist_ancestor(doc, node.id)
            || element.is_disabled()
            || element.is_reset_button()
            || (element.name.local == local_name!("button") && node.id != submitter_id)
            || element.name.local == local_name!("input")
                && ((matches!(element_type, Some("checkbox" | "radio"))
                    && !element.checkbox_input_checked().unwrap_or(false))
                    || element_type == Some("button")
                    || (element.is_submit_button() && node.id != submitter_id))
        {
            continue;
        }

        // If the field element is an input element whose type attribute is in the Image Button state, then:
        if element_type == Some("image") {
            // If the field element is not submitter, then continue.
            if node.id != submitter_id {
                continue;
            }
            // TODO: If the field element has a name attribute specified and its value is not the empty string, let name be that value followed by U+002E (.). Otherwise, let name be the empty string.
            //   Let namex be the concatenation of name and U+0078 (x).
            //   Let namey be the concatenation of name and U+0079 (y).
            //   Let (x, y) be the selected coordinate.
            //   Create an entry with namex and x, and append it to entry list.
            //   Create an entry with namey and y, and append it to entry list.
            //   Continue.
            continue;
        }

        if let Some(custom) = doc.custom_elements.form_associated.get(&control_id) {
            let own_name = element.attr(local_name!("name"));
            let own_name = own_name.filter(|name| !name.is_empty());
            for (name, value) in &custom.entries {
                if let Some(name) = name.as_deref().or(own_name) {
                    create_entry(name, value.clone());
                }
            }
            continue;
        }

        // If either the field element does not have a name attribute specified, or its name attribute's value is the empty string, then continue.
        // Let name be the value of the field element's name attribute.
        let Some(name) = element
            .attr(local_name!("name"))
            .filter(|str| !str.is_empty())
        else {
            continue;
        };

        if element.name.local == local_name!("select") {
            for option in doc.selected_options(control_id) {
                if !doc.option_disabled(option) {
                    create_entry(name, EntryValue::String(doc.option_value(option)));
                }
            }
            continue;
        }

        // Otherwise, if the field element is an input element whose type attribute is in the Checkbox state or the Radio Button state, then:
        if element.name.local == local_name!("input")
            && matches!(element_type, Some("checkbox" | "radio"))
        {
            // If the field element has a value attribute specified, then let value be the value of that attribute; otherwise, let value be the string "on".
            let value = element.attr(local_name!("value")).unwrap_or("on");
            // Create an entry with name and value, and append it to entry list.
            create_entry(name, value.into());
            continue;
        }
        // Otherwise, if the field element is an input element whose type attribute is in the File Upload state, then:
        #[cfg(feature = "file-input")]
        if element.name.local == local_name!("input") && matches!(element_type, Some("file")) {
            // If there are no selected files, then create an entry with name and a new File object with an empty name, application/octet-stream as type, and an empty body, and append it to entry list.
            let Some(files) = element.file_data() else {
                create_entry(name, EntryValue::EmptyFile);
                continue;
            };
            if files.is_empty() {
                create_entry(name, EntryValue::EmptyFile);
            }
            // Otherwise, for each file in selected files, create an entry with name and a File object representing the file, and append it to entry list.
            else {
                for path_buf in files.iter() {
                    create_entry(name, path_buf.clone().into());
                }
            }
            continue;
        }
        //Otherwise, if the field element is an input element whose type attribute is in the Hidden state and name is an ASCII case-insensitive match for "_charset_":
        if element.name.local == local_name!("input")
            && element_type == Some("hidden")
            && name.eq_ignore_ascii_case("_charset_")
        {
            // Let charset be the name of encoding.
            let charset = encoding.name();
            // Create an entry with name and charset, and append it to entry list.
            create_entry(name, charset.into());
        }
        // Otherwise, create an entry with name and the value of the field element, and append it to entry list.
        else {
            let value = doc.control_value(control_id).unwrap_or_else(|| {
                let value = element.attr(local_name!("value"));
                value.unwrap_or_default().to_string()
            });
            create_entry(name, value.as_str().into());
        }
    }
    entry_list
}

fn get_form_attr<'a>(
    doc: &'a BaseDocument,
    form: &'a ElementData,
    form_local: impl PartialEq<LocalName>,
    submitter_id: NodeId,
    submitter_local: impl PartialEq<LocalName>,
) -> Option<&'a str> {
    get_submitter_attr(doc, submitter_id, submitter_local).or_else(|| form.attr(form_local))
}

fn get_submitter_attr(
    doc: &BaseDocument,
    submitter_id: NodeId,
    local_name: impl PartialEq<LocalName>,
) -> Option<&str> {
    doc.get_node(submitter_id)
        .and_then(|node| node.element_data())
        .filter(|element_data| element_data.is_submit_button())
        .and_then(|element_data| element_data.attr(local_name))
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum FormMethod {
    Get,
    Post,
    Dialog,
}
impl FromStr for FormMethod {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.to_lowercase().as_str() {
            "get" => FormMethod::Get,
            "post" => FormMethod::Post,
            "dialog" => FormMethod::Dialog,
            _ => return Err(()),
        })
    }
}
impl TryFrom<FormMethod> for Method {
    type Error = &'static str;
    fn try_from(method: FormMethod) -> Result<Self, Self::Error> {
        Ok(match method {
            FormMethod::Get => Method::GET,
            FormMethod::Post => Method::POST,
            FormMethod::Dialog => return Err("Dialog is not an HTTP method"),
        })
    }
}
/// Supported content types for HTTP requests
#[derive(Debug, Clone)]
pub enum RequestContentType {
    /// application/x-www-form-urlencoded
    FormUrlEncoded,
    /// multipart/form-data
    MultipartFormData,
    /// text/plain
    TextPlain,
}

impl FromStr for RequestContentType {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "application/x-www-form-urlencoded" => RequestContentType::FormUrlEncoded,
            "multipart/form-data" => RequestContentType::MultipartFormData,
            "text/plain" => RequestContentType::TextPlain,
            _ => return Err(()),
        })
    }
}

impl Display for RequestContentType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestContentType::FormUrlEncoded => write!(f, "application/x-www-form-urlencoded"),
            RequestContentType::MultipartFormData => write!(f, "multipart/form-data"),
            RequestContentType::TextPlain => write!(f, "text/plain"),
        }
    }
}

/// Converts the entry list to a vector of name-value pairs with normalized line endings
/// https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#converting-an-entry-list-to-a-list-of-name-value-pairs
fn convert_to_list_of_name_value_pairs(form_data: FormData) -> Vec<(String, String)> {
    form_data
        .iter()
        .map(|Entry { name, value }| {
            let name = normalize_line_endings(name.as_ref());
            let value = normalize_line_endings(value.as_ref());
            (name, value)
        })
        .collect()
}

/// Normalizes line endings in a string according to HTML spec
/// Converts single CR or LF to CRLF pairs according to HTML form submission requirements
fn normalize_line_endings(input: &str) -> String {
    // Replace every occurrence of U+000D (CR) not followed by U+000A (LF),
    // and every occurrence of U+000A (LF) not preceded by U+000D (CR),
    // in value, by a string consisting of U+000D (CR) and U+000A (LF).

    let mut result = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(current) = chars.next() {
        match (current, chars.peek()) {
            ('\r', Some('\n')) => {
                result.push_str("\r\n");
                chars.next();
            }
            ('\r' | '\n', _) => {
                result.push_str("\r\n");
            }
            _ => result.push(current),
        }
    }

    result
}

/// Encodes form data as text/plain according to HTML spec given an slice of name-value pairs
/// https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#text/plain-encoding-algorithm
fn encode_text_plain<T: AsRef<str>, U: AsRef<str>>(input: &[(T, U)]) -> String {
    let mut out = String::new();
    for (name, value) in input {
        out.push_str(name.as_ref());
        out.push('=');
        out.push_str(value.as_ref());
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::construct_entry_list;
    use crate::{Attribute, BaseDocument, DocumentConfig, qual_name};

    #[test]
    fn submission_excludes_controls_without_a_form_owner() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let root = doc.root_node().id;
        let attr = |name, value: &str| Attribute {
            name,
            value: value.to_owned(),
        };
        let mut edit = doc.mutate();
        let html = edit.create_element(qual_name!("html"), vec![]);
        let form = edit.create_element(qual_name!("form"), vec![attr(qual_name!("id"), "owner")]);
        let mut hidden_input = |name: &str, form: Option<&str>| {
            let mut attrs = vec![
                attr(qual_name!("type"), "hidden"),
                attr(qual_name!("name"), name),
                attr(qual_name!("value"), name),
            ];
            attrs.extend(form.map(|id| attr(qual_name!("form"), id)));
            edit.create_element(qual_name!("input"), attrs)
        };
        let invalid = hidden_input("invalid", Some("missing"));
        let moved = hidden_input("moved", None);
        let explicit = hidden_input("explicit", Some("owner"));
        let nested = hidden_input("nested", None);
        edit.append_children(form, &[invalid, moved, nested]);
        edit.append_children(html, &[form, explicit]);
        edit.append_children(root, &[html]);
        drop(edit);

        let mut edit = doc.mutate();
        edit.remove_node(moved);
        edit.append_children(html, &[moved]);
        drop(edit);

        let entries = construct_entry_list(&doc, form, form, doc.encoding());
        let names: Vec<_> = entries.0.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["nested", "explicit"]);
    }
}
