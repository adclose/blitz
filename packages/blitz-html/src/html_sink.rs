//! An implementation for Html5ever's sink trait, allowing us to parse HTML into a DOM.

use html5ever::ParseOpts;
use html5ever::tokenizer::TokenizerOpts;
use html5ever::tree_builder::TreeBuilderOpts;
use std::borrow::Cow;
use std::cell::{Cell, Ref, RefCell, RefMut};

use blitz_dom::node::{Attribute, DoctypeData};
use blitz_dom::{DocumentMutator, HtmlParserProvider, NodeId, ShadowRootOptions};
use html5ever::{
    QualName,
    tendril::{StrTendril, TendrilSink},
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink},
};

/// How deeply the parser nests elements
const MAX_DEPTH: usize = 512;

/// Convert an html5ever Attribute which uses tendril for its value to a blitz Attribute
/// which uses String.
fn html5ever_to_blitz_attr(attr: html5ever::Attribute) -> Attribute {
    Attribute {
        name: attr.name,
        value: attr.value.to_string(),
    }
}

#[derive(Copy, Clone, Default, Debug)]
pub struct HtmlProvider;

impl HtmlParserProvider for HtmlProvider {
    fn parse_inner_html<'m2, 'doc2>(
        &self,
        mutr: &'m2 mut DocumentMutator<'doc2>,
        element_id: NodeId,
        html: &str,
    ) {
        DocumentHtmlParser::parse_inner_html_into_mutator(mutr, element_id, html);
    }

    fn parse_document(
        &self,
        html: &str,
        config: blitz_dom::DocumentConfig,
    ) -> Box<dyn blitz_dom::Document> {
        Box::new(crate::HtmlDocument::from_markup(html, config))
    }
}

pub struct DocumentHtmlParser<'m, 'doc> {
    document_mutator: RefCell<&'m mut DocumentMutator<'doc>>,
    document_id: NodeId,

    /// Errors that occurred during parsing.
    pub errors: RefCell<Vec<Cow<'static, str>>>,

    /// The document's quirks mode.
    pub quirks_mode: Cell<QuirksMode>,
    pub is_xml: bool,
    /// Whether `<template shadowrootmode>` creates a shadow root
    allows_shadow_roots: bool,
    /// The templates that did, which don't get into the document
    shadow_templates: RefCell<Vec<NodeId>>,
    /// The last element that something was appended to, and the one that it went into instead
    last_parent: Cell<Option<(NodeId, NodeId)>>,
}

impl<'m, 'doc> DocumentHtmlParser<'m, 'doc> {
    #[track_caller]
    /// Get a mutable borrow of the DocumentMutator
    fn mutr(&self) -> RefMut<'_, &'m mut DocumentMutator<'doc>> {
        self.document_mutator.borrow_mut()
    }
}

impl<'m, 'doc> DocumentHtmlParser<'m, 'doc> {
    pub fn new(mutr: &'m mut DocumentMutator<'doc>) -> DocumentHtmlParser<'m, 'doc> {
        let document_id = mutr.doc.root_node().id;
        Self::with_document(mutr, document_id)
    }

    fn with_document(
        mutr: &'m mut DocumentMutator<'doc>,
        document_id: NodeId,
    ) -> DocumentHtmlParser<'m, 'doc> {
        DocumentHtmlParser {
            document_mutator: RefCell::new(mutr),
            document_id,
            errors: RefCell::new(Vec::new()),
            quirks_mode: Cell::new(QuirksMode::NoQuirks),
            is_xml: false,
            allows_shadow_roots: false,
            shadow_templates: RefCell::new(Vec::new()),
            last_parent: Cell::new(None),
        }
    }

    /// Where an element goes that belongs into `parent_id`: next to it if that is nested very deeply,
    /// as in other browsers. Pages with many unclosed tags stay readable this way.
    fn parent_for(&self, parent_id: NodeId) -> NodeId {
        if let Some((last, target)) = self.last_parent.get()
            && last == parent_id
        {
            return target;
        }
        let mutr = self.mutr();
        let parent_of = |id: &NodeId| mutr.doc.get_node(*id)?.parent;
        let mut ancestors = std::iter::successors(parent_of(&parent_id), parent_of);
        let target = match ancestors.nth(MAX_DEPTH) {
            Some(_) => parent_of(&parent_id).unwrap_or(parent_id),
            None => parent_id,
        };
        self.last_parent.set(Some((parent_id, target)));
        target
    }

    /// Detects documents without an XML or DOCTYPE declaration whose root `<html>` element
    /// declares the XHTML namespace (e.g. `<html xmlns="http://www.w3.org/1999/xhtml">`)
    fn root_element_has_xhtml_namespace(html: &str) -> bool {
        let rest = html.trim_start_matches('\u{feff}').trim_start();
        let Some(rest) = rest.strip_prefix("<html") else {
            return false;
        };
        let Some(tag_end) = rest.find('>') else {
            return false;
        };
        rest[..tag_end].contains("xmlns=\"http://www.w3.org/1999/xhtml\"")
            || rest[..tag_end].contains("xmlns='http://www.w3.org/1999/xhtml'")
    }

    /// Parse the input as HTML, without sniffing for XML/XHTML.
    ///
    /// Always uses the HTML parser regardless of DOCTYPE, `<?xml` prefix, or root
    /// `xmlns`. For XML (XHTML) documents use
    /// [`parse_xml_into_mutator`](Self::parse_xml_into_mutator), or use
    /// [`parse_markup_into_mutator`](Self::parse_markup_into_mutator) to sniff the
    /// content and choose between HTML and XML parsing automatically.
    pub fn parse_into_mutator<'a, 'd>(mutr: &'a mut DocumentMutator<'d>, html: &str) {
        let mut sink = DocumentHtmlParser::new(mutr);
        sink.is_xml = false;
        sink.allows_shadow_roots = true;
        let opts = ParseOpts {
            tokenizer: TokenizerOpts::default(),
            tree_builder: TreeBuilderOpts {
                exact_errors: false,
                scripting_enabled: false, // Enables parsing of <noscript> tags
                iframe_srcdoc: false,
                drop_doctype: false,
                quirks_mode: QuirksMode::NoQuirks,
            },
        };
        html5ever::parse_document(sink, opts)
            .from_utf8()
            .read_from(&mut html.as_bytes())
            .unwrap();
    }

    /// Parse the input as XML (XHTML), regardless of its content.
    ///
    /// Callers which know the document is XHTML from out-of-band information (a
    /// `Content-Type` header or an `.xht`/`.xhtml` file extension) should use this
    /// method rather than [`parse_markup_into_mutator`](Self::parse_markup_into_mutator),
    /// as content sniffing cannot detect all XHTML documents (e.g. ones with a plain
    /// `<!DOCTYPE html>` doctype).
    pub fn parse_xml_into_mutator<'a, 'd>(mutr: &'a mut DocumentMutator<'d>, xml: &str) {
        let mut sink = DocumentHtmlParser::new(mutr);
        sink.is_xml = true;
        xml5ever::driver::parse_document(sink, Default::default())
            .from_utf8()
            .read_from(&mut xml.as_bytes())
            .unwrap();
    }

    /// Parse the input as HTML or XML (XHTML), sniffing the content to decide which
    /// parser to use.
    ///
    /// Callers which know the document type from out-of-band information should use
    /// [`parse_into_mutator`](Self::parse_into_mutator) or
    /// [`parse_xml_into_mutator`](Self::parse_xml_into_mutator) instead.
    pub fn parse_markup_into_mutator<'a, 'd>(mutr: &'a mut DocumentMutator<'d>, markup: &str) {
        let is_xhtml_doc = markup.starts_with("<?xml")
            || markup.starts_with("<!DOCTYPE") && {
                let first_line = markup.lines().next().unwrap();
                first_line.contains("XHTML") || first_line.contains("xhtml")
            }
            || Self::root_element_has_xhtml_namespace(markup);

        if is_xhtml_doc {
            Self::parse_xml_into_mutator(mutr, markup);
        } else {
            Self::parse_into_mutator(mutr, markup);
        }
    }

    /// Parse HTML or XML into `document_id`, a document that is not the main one of the mutator.
    /// Returns the errors.
    pub fn parse_into_document<'a, 'd>(
        mutr: &'a mut DocumentMutator<'d>,
        document_id: NodeId,
        markup: &str,
        is_xml: bool,
    ) -> Vec<Cow<'static, str>> {
        let mut sink = DocumentHtmlParser::with_document(mutr, document_id);
        sink.is_xml = is_xml;
        let mut markup = markup.as_bytes();
        let errors = if is_xml {
            xml5ever::driver::parse_document(sink, Default::default())
                .from_utf8()
                .read_from(&mut markup)
        } else {
            let opts = ParseOpts {
                tree_builder: TreeBuilderOpts {
                    scripting_enabled: false,
                    ..Default::default()
                },
                ..Default::default()
            };
            html5ever::parse_document(sink, opts)
                .from_utf8()
                .read_from(&mut markup)
        };
        // Reading from memory doesn't fail.
        errors.unwrap_or_default()
    }

    pub fn parse_inner_html_into_mutator<'a, 'd>(
        mutr: &'a mut DocumentMutator<'d>,
        element_id: NodeId,
        html: &str,
    ) {
        let fragment_doc_id = mutr.create_comment_node("");
        let sink = DocumentHtmlParser::with_document(mutr, fragment_doc_id);

        let opts = ParseOpts {
            tokenizer: TokenizerOpts::default(),
            tree_builder: TreeBuilderOpts {
                exact_errors: false,
                scripting_enabled: false, // Enables parsing of <noscript> tags
                iframe_srcdoc: false,
                drop_doctype: true,
                quirks_mode: QuirksMode::NoQuirks,
            },
        };
        html5ever::driver::parse_fragment_for_element(sink, opts, element_id, false, None)
            .from_utf8()
            .read_from(&mut html.as_bytes())
            .unwrap();

        if let Some(fragment_root_id) = mutr.last_child_id(fragment_doc_id) {
            let child_ids = mutr.child_ids(fragment_root_id);
            mutr.append_children(element_id, &child_ids);
        }
        mutr.remove_and_drop_node(fragment_doc_id);
    }
}

impl<'m, 'doc> TreeSink for DocumentHtmlParser<'m, 'doc> {
    /// The errors that occurred
    type Output = Vec<Cow<'static, str>>;

    // we use the ID of the nodes in the tree as the handle
    type Handle = NodeId;

    type ElemName<'a>
        = Ref<'a, QualName>
    where
        Self: 'a;

    fn finish(self) -> Self::Output {
        #[cfg(feature = "tracing")]
        for error in self.errors.borrow().iter() {
            tracing::error!("{error}");
        }
        for template in self.shadow_templates.take() {
            self.mutr().remove_and_drop_node(template);
        }
        self.errors.into_inner()
    }

    fn parse_error(&self, msg: Cow<'static, str>) {
        self.errors.borrow_mut().push(msg);
    }

    fn get_document(&self) -> Self::Handle {
        self.document_id
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        Ref::map(self.document_mutator.borrow(), |docm| {
            docm.element_name(*target)
                .expect("TreeSink::elem_name called on a node which is not an element!")
        })
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<html5ever::Attribute>,
        _flags: ElementFlags,
    ) -> Self::Handle {
        let attrs = attrs.into_iter().map(html5ever_to_blitz_attr).collect();
        self.mutr().create_element(name, attrs)
    }

    fn create_comment(&self, text: StrTendril) -> Self::Handle {
        self.mutr().create_comment_node(&text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Self::Handle {
        self.mutr().create_processing_instruction(&target, &data)
    }

    fn append(&self, parent_id: &Self::Handle, child: NodeOrText<Self::Handle>) {
        match child {
            NodeOrText::AppendNode(id) => {
                let parent_id = self.parent_for(*parent_id);
                self.mutr().append_children(parent_id, &[id])
            }
            // If content to append is text, first attempt to append it to the last child of parent.
            // Else create a new text node and append it to the parent
            NodeOrText::AppendText(text) => {
                let last_child_id = self.mutr().last_child_id(*parent_id);
                let has_appended = if let Some(id) = last_child_id {
                    self.mutr().append_text_to_node(id, &text).is_ok()
                } else {
                    false
                };
                if !has_appended {
                    let new_child_id = self.mutr().create_text_node(&text);
                    self.mutr().append_children(*parent_id, &[new_child_id]);
                }
            }
        }
    }

    // Note: The tree builder promises we won't have a text node after the insertion point.
    // https://github.com/servo/html5ever/blob/main/rcdom/lib.rs#L338
    fn append_before_sibling(&self, sibling_id: &Self::Handle, new_node: NodeOrText<Self::Handle>) {
        match new_node {
            NodeOrText::AppendNode(id) => self.mutr().insert_nodes_before(*sibling_id, &[id]),
            // If content to append is text, first attempt to append it to the node before sibling_node
            // Else create a new text node and insert it before sibling_node
            NodeOrText::AppendText(text) => {
                let previous_sibling_id = self.mutr().previous_sibling_id(*sibling_id);
                let has_appended = if let Some(id) = previous_sibling_id {
                    self.mutr().append_text_to_node(id, &text).is_ok()
                } else {
                    false
                };
                if !has_appended {
                    let new_child_id = self.mutr().create_text_node(&text);
                    self.mutr()
                        .insert_nodes_before(*sibling_id, &[new_child_id]);
                }
            }
        };
    }

    fn append_based_on_parent_node(
        &self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        if self.mutr().node_has_parent(*element) {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        let mut mutr = self.mutr();
        let doctype = mutr.create_doctype(DoctypeData {
            name: name.to_string(),
            public_id: public_id.to_string(),
            system_id: system_id.to_string(),
        });
        mutr.append_children(self.document_id, &[doctype]);
    }

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        // Parse a template element's children into its (detached, inert)
        // "template contents" fragment node rather than into the element itself
        self.mutr().template_contents(*target)
    }

    fn allow_declarative_shadow_roots(&self, _intended_parent: &Self::Handle) -> bool {
        self.allows_shadow_roots
    }

    fn attach_declarative_shadow(
        &self,
        host: &Self::Handle,
        template: &Self::Handle,
        attrs: &[html5ever::Attribute],
    ) -> bool {
        let attr = |name: &str| {
            let attr = attrs.iter().find(|attr| &*attr.name.local == name);
            attr.map(|attr| &*attr.value)
        };
        let options = ShadowRootOptions {
            is_open: attr("shadowrootmode").is_some_and(|mode| mode.eq_ignore_ascii_case("open")),
            delegates_focus: attr("shadowrootdelegatesfocus").is_some(),
            has_manual_slots: attr("shadowrootslotassignment")
                .is_some_and(|value| value.eq_ignore_ascii_case("manual")),
        };
        let mut mutr = self.mutr();
        let can_have_root = mutr.doc.get_node(*host).is_some_and(|node| {
            node.shadow_root().is_none()
                && node
                    .element_data()
                    .is_some_and(|element| element.can_have_shadow_root())
        });
        if !can_have_root {
            return false;
        }
        // What the parser puts into the template gets into the shadow root.
        let root = mutr.doc.attach_shadow(*host, options);
        mutr.doc.set_shadow_root_is_declarative(root, true);
        mutr.set_template_contents(*template, root);
        self.shadow_templates.borrow_mut().push(*template);
        true
    }

    /// Pages with a `<form>` in a `<table>` have it end up without the controls in it.
    fn associate_with_form(
        &self,
        target: &Self::Handle,
        form: &Self::Handle,
        _: (&Self::Handle, Option<&Self::Handle>),
    ) {
        self.mutr().doc.set_parsed_form_owner(*target, *form);
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.quirks_mode.set(mode);
        // Other documents, such as those of a `DOMParser`, aren't shown.
        let mut mutator = self.mutr();
        if self.document_id == mutator.doc.root_node().id {
            mutator.doc.set_quirks_mode(mode);
        } else if mode != QuirksMode::NoQuirks {
            let document_id = self.document_id;
            mutator.doc.other_quirks_modes.insert(document_id, mode);
        }
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<html5ever::Attribute>) {
        let attrs = attrs.into_iter().map(html5ever_to_blitz_attr).collect();
        self.mutr().add_attrs_if_missing(*target, attrs);
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        self.last_parent.set(None);
        self.mutr().remove_node(*target);
    }

    fn reparent_children(&self, old_parent_id: &Self::Handle, new_parent_id: &Self::Handle) {
        self.last_parent.set(None);
        self.mutr()
            .reparent_children(*old_parent_id, *new_parent_id);
    }
}

#[test]
fn parses_some_html() {
    use blitz_dom::{BaseDocument, DocumentConfig};

    let html = "<!DOCTYPE html><html><body><h1>hello world</h1></body></html>";
    let mut doc = BaseDocument::new(DocumentConfig::default());
    let mut mutr = doc.mutate();
    let sink = DocumentHtmlParser::new(&mut mutr);

    html5ever::parse_document(sink, Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes())
        .unwrap();

    drop(mutr);
    doc.print_tree()

    // Now our tree should have some nodes in it
}
