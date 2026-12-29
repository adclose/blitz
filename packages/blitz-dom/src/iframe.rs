//! Loading of `<iframe>` elements into sub-documents.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use blitz_traits::navigation::{NavigationOptions, NavigationProvider, NavigationTarget};
use blitz_traits::net::{AbortController, AbortSignal, Origin, RequestSource, Url};
use blitz_traits::node_id::NodeId;
use blitz_traits::shell::ShellProvider;

use crate::csp::{DocumentPolicies, PolicyHeader, Purpose};
use crate::document::DocumentEvent;
use crate::encoding::Encoding;
use crate::net::{DocumentSrcHandler, RequestContext, ResourceHandler};
use crate::{BaseDocument, DocumentConfig, UserAgentStylesheet, local_name};

/// What a document has to know if it is in an `<iframe>`
#[derive(Clone)]
pub struct FrameConfig {
    /// The `<iframe>`, in the document around it
    pub element: NodeId,
    /// The URL that scripts see, if it isn't the one that others are relative to: `about:blank` or
    /// `about:srcdoc`
    pub url: Option<&'static str>,
    pub origin: Origin,
    pub sandbox: Sandbox,
    /// Whether this is there only until something else has been loaded
    pub is_initial: bool,
    /// The URLs of the documents around it
    pub ancestor_urls: Vec<Url>,
}

/// What the `sandbox` attribute of an `<iframe>` allows. Without the attribute, that is everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sandbox {
    pub allows_scripts: bool,
    pub allows_same_origin: bool,
    pub allows_popups: bool,
    pub allows_top_navigation: bool,
    pub allows_forms: bool,
    pub allows_modals: bool,
}

impl Sandbox {
    pub const NONE: Self = Self {
        allows_scripts: true,
        allows_same_origin: true,
        allows_popups: true,
        allows_top_navigation: true,
        allows_forms: true,
        allows_modals: true,
    };

    /// `outer` is what applies to the document around the `<iframe>`.
    fn new(attribute: Option<&str>, outer: Self) -> Self {
        let Some(attribute) = attribute else {
            // The origin of the outer document is opaque already, and that of others is their own.
            return Self {
                allows_same_origin: true,
                ..outer
            };
        };
        let has = |name: &str| {
            let mut tokens = attribute.split_ascii_whitespace();
            tokens.any(|token| token.eq_ignore_ascii_case(name))
        };
        Self {
            allows_scripts: outer.allows_scripts && has("allow-scripts"),
            allows_same_origin: has("allow-same-origin"),
            allows_popups: outer.allows_popups && has("allow-popups"),
            allows_top_navigation: outer.allows_top_navigation
                && (has("allow-top-navigation") || has("allow-top-navigation-by-user-activation")),
            allows_forms: outer.allows_forms && has("allow-forms"),
            allows_modals: outer.allows_modals && has("allow-modals"),
        }
    }
}

/// What a document in a frame is made from
pub(crate) enum FrameContent<'a> {
    Blank {
        is_initial: bool,
    },
    Srcdoc(&'a str),
    /// The URL that a page was loaded from, its HTML, what that was decoded
    /// from, and its policies
    Page(
        Option<String>,
        &'a str,
        &'static Encoding,
        Vec<PolicyHeader>,
    ),
    /// It couldn't be loaded.
    Failed,
}

/// Maximum nesting depth of documents-within-documents. Iframes nested deeper
/// than this are not loaded (this guards against infinitely recursive
/// self-embedding pages).
pub(crate) const MAX_SUBDOCUMENT_DEPTH: usize = 10;

/// Per-iframe load state: the abort controller covering the current
/// "generation" of the iframe's content (the HTML fetch and, once loaded, the
/// sub-document's own sub-resource fetches), plus the id of the in-flight HTML
/// request (if any) so stale responses can be discarded.
pub(crate) struct IframeLoad {
    pub(crate) request_id: Option<usize>,
    pub(crate) abort_controller: AbortController,
}

/// A [`NavigationProvider`] given to iframe sub-documents. It routes
/// in-frame navigations to the enclosing document to reload the iframe,
/// and other targets to the enclosing document's navigation provider.
struct IframeNavigationProvider {
    node_id: NodeId,
    tx: Sender<DocumentEvent>,
    shell_provider: Arc<dyn ShellProvider>,
    parent_navigation_provider: Arc<dyn NavigationProvider>,
    sandbox: Sandbox,
}

impl NavigationProvider for IframeNavigationProvider {
    fn navigate_to(&self, mut options: NavigationOptions) {
        let is_allowed = match options.target {
            NavigationTarget::Self_ => true,
            NavigationTarget::Parent | NavigationTarget::Top => self.sandbox.allows_top_navigation,
            NavigationTarget::Blank => self.sandbox.allows_popups,
        };
        if !is_allowed {
            return;
        }
        match options.target {
            NavigationTarget::Self_ => {
                let _ = self.tx.send(DocumentEvent::NavigateIframe {
                    node_id: self.node_id,
                    options: Box::new(options),
                });
                self.shell_provider.request_redraw();
            }
            NavigationTarget::Parent => {
                options.target = NavigationTarget::Self_;
                self.parent_navigation_provider.navigate_to(options);
            }
            NavigationTarget::Blank | NavigationTarget::Top => {
                self.parent_navigation_provider.navigate_to(options);
            }
        }
    }
}

impl BaseDocument {
    /// Build the [`DocumentConfig`] for an iframe sub-document, inheriting
    /// providers and settings from this (parent) document.
    fn iframe_document_config(
        &self,
        node_id: NodeId,
        content: &FrameContent<'_>,
        abort_signal: AbortSignal,
    ) -> DocumentConfig {
        let attribute = self.nodes[node_id].element_data().and_then(|element| {
            let mut attributes = element.attrs().iter();
            let sandbox = attributes.find(|attr| &*attr.name.local == "sandbox");
            sandbox.map(|attr| &*attr.value)
        });
        let outer = self.frame.as_ref().map_or(Sandbox::NONE, |it| it.sandbox);
        let mut sandbox = Sandbox::new(attribute, outer);
        let policies = match content {
            FrameContent::Page(url, _, _, headers) => {
                let url = url.as_ref().and_then(|url| Url::parse(url).ok());
                match url {
                    // These come from this document, in a way.
                    Some(url) if matches!(url.scheme(), "blob" | "data") => {
                        self.policies().inherit()
                    }
                    Some(url) => DocumentPolicies::new(headers, &url),
                    None => DocumentPolicies::default(),
                }
            }
            _ => self.policies().inherit(),
        };
        if let Some(tokens) = policies.sandbox() {
            let allows_same_origin = sandbox.allows_same_origin;
            sandbox = Sandbox::new(Some(&tokens), sandbox);
            sandbox.allows_same_origin &= allows_same_origin;
        }

        // These have the origin of the document that has made them.
        let inherited = Some(self.document_url().to_string());
        let (url, base_url, origin) = match content {
            FrameContent::Blank { .. } => (Some("about:blank"), inherited, None),
            FrameContent::Srcdoc(_) => (Some("about:srcdoc"), inherited, None),
            FrameContent::Page(url, ..) => {
                let origin = url.as_ref().and_then(|url| Url::parse(url).ok());
                let origin = origin.map_or_else(Origin::new_opaque, |url| url.origin());
                (None, url.clone(), Some(origin))
            }
            FrameContent::Failed => (Some("about:blank"), None, Some(Origin::new_opaque())),
        };
        let origin = match sandbox.allows_same_origin {
            true => origin.unwrap_or_else(|| self.security_origin.clone()),
            false => Origin::new_opaque(),
        };
        let mut ancestor_urls = vec![self.document_url().clone()];
        if let Some(frame) = &self.frame {
            ancestor_urls.extend(frame.ancestor_urls.iter().cloned());
        }
        let frame = FrameConfig {
            element: node_id,
            url,
            origin,
            sandbox,
            is_initial: matches!(content, FrameContent::Blank { is_initial: true }),
            ancestor_urls,
        };
        let encoding = match content {
            FrameContent::Page(_, _, encoding, _) => Some(*encoding),
            _ => None,
        };
        DocumentConfig {
            viewport: None,
            encoding,
            has_quirks_mode: self.has_quirks_mode && !matches!(content, FrameContent::Srcdoc(_)),
            policies: Arc::new(policies),
            base_url,
            ua_stylesheets: vec![UserAgentStylesheet::default_sheet()],
            net_provider: Some(self.net_provider.clone()),
            navigation_provider: Some(Arc::new(IframeNavigationProvider {
                node_id,
                tx: self.tx.clone(),
                shell_provider: self.shell_provider.clone(),
                parent_navigation_provider: self.navigation_provider.clone(),
                sandbox,
            })),
            shell_provider: Some(self.shell_provider.clone()),
            html_parser_provider: Some(self.html_parser_provider.clone()),
            font_ctx: Some(self.font_ctx.lock().unwrap().clone()),
            media_type: Some(self.media_type.clone()),
            style_threading: self.style_threading,
            incremental: Some(self.incremental_layout),
            abort_signal: Some(abort_signal),
            ancestor_origins: self.origins(),
            frame: Some(frame),
            subdocument_depth: self.subdocument_depth + 1,
            time_origin: self.frame_time,
            // A sub-document is a separate devtools target with its own provider
            #[cfg(feature = "devtools")]
            devtools_provider: None,
        }
    }

    /// Abort the current generation of the iframe's content (in-flight HTML
    /// fetch and/or the loaded sub-document's sub-resource fetches) and start
    /// a new generation.
    fn new_iframe_generation(&mut self, node_id: NodeId, request_id: Option<usize>) -> AbortSignal {
        if let Some(load) = self.iframe_loads.remove(&node_id) {
            load.abort_controller.abort();
        }
        let abort_controller = AbortController::default();
        let signal = abort_controller.signal.clone();
        self.iframe_loads.insert(
            node_id,
            IframeLoad {
                request_id,
                abort_controller,
            },
        );
        signal
    }

    /// Pages from the network can't show files.
    pub(crate) fn may_show_in_frame(&self, url: &Url) -> bool {
        url.scheme() != "file" || !matches!(self.document_url().scheme(), "http" | "https")
    }

    /// The `<iframe>` with this name, which links can refer to
    pub(crate) fn iframe_with_name(&self, name: &str) -> Option<NodeId> {
        if name.is_empty() || name.starts_with('_') {
            return None;
        }
        let mut frames = self.nodes.iter().filter_map(|(id, node)| {
            let element = node
                .element_data()
                .filter(|_| node.flags.is_in_document())?;
            let is_frame = element.name.local == local_name!("iframe")
                && element.attr(local_name!("name")) == Some(name);
            is_frame.then_some(id)
        });
        frames.next()
    }

    /// Whether one of these documents is around the others already: this one, those that it is in,
    /// and one at `url`. This stops pages that contain themselves.
    pub(crate) fn is_embedded_in(&self, url: &Url) -> bool {
        let without_fragment = |url: &Url| {
            let mut url = url.clone();
            url.set_fragment(None);
            url
        };
        let url = without_fragment(url);
        let ancestors = self.frame.iter().flat_map(|frame| &frame.ancestor_urls);
        let is_page = |it: &&Url| without_fragment(it) == url;
        ancestors.filter(is_page).count() > 0
    }

    /// Parse a document and make it the one of the frame.
    fn attach_iframe_document(
        &mut self,
        node_id: NodeId,
        content: FrameContent<'_>,
        abort_signal: AbortSignal,
    ) {
        let config = self.iframe_document_config(node_id, &content, abort_signal);
        let html = match content {
            FrameContent::Blank { .. } | FrameContent::Failed => "",
            FrameContent::Srcdoc(html) | FrameContent::Page(_, html, ..) => html,
        };
        let sub_doc = self
            .html_parser_provider
            .clone()
            .parse_document(html, config);
        self.set_sub_document(node_id, sub_doc);
        self.shell_provider.request_redraw();
    }

    /// Give a frame an empty document if scripts could use it. `is_initial` is set if there will be
    /// another one, until which a document that is there already stays.
    pub(crate) fn show_blank_iframe(&mut self, node_id: NodeId, is_initial: bool) {
        let has_document = self.nodes[node_id].subdoc().is_some();
        let is_needed = self.html_parser_provider.needs_blank_documents();
        match is_initial {
            true if has_document || !is_needed => return,
            false if !has_document && !is_needed => return,
            _ => {}
        }
        let signal = self.new_iframe_generation(node_id, None);
        self.attach_iframe_document(node_id, FrameContent::Blank { is_initial }, signal);
    }

    /// Attach a sub-document parsed from the iframe's `srcdoc` attribute.
    /// Relative URLs within a `srcdoc` document resolve against the parent
    /// document's base URL.
    pub(crate) fn load_iframe_srcdoc(&mut self, node_id: NodeId, srcdoc: &str) {
        let signal = self.new_iframe_generation(node_id, None);
        self.attach_iframe_document(node_id, FrameContent::Srcdoc(srcdoc), signal);
    }

    /// Start fetching HTML for an iframe from `url`. The parsed document is
    /// attached when the response arrives (via [`DocumentEvent::ResourceLoad`]).
    /// `navigation` has the details if this isn't due to the iframe itself.
    pub(crate) fn start_iframe_load(
        &mut self,
        node_id: NodeId,
        url: Url,
        navigation: Option<NavigationOptions>,
    ) {
        let handler = ResourceHandler::new(
            self.tx.clone(),
            self.id(),
            Some(node_id),
            url.clone(),
            self.shell_provider.clone(),
            DocumentSrcHandler {
                container: (self.security_origin.clone(), self.encoding()),
                policies: Vec::new(),
            },
        );
        let signal = self.new_iframe_generation(node_id, Some(handler.request_id()));
        // Cookies are for this site only, whoever starts to load the page.
        let mut origins = self.origins();
        if let Some(RequestSource::Navigation(origin)) = navigation.as_ref().map(|it| &it.source) {
            origins.push(origin.clone());
        }
        let context = RequestContext {
            signal: Some(signal),
            source: match origins.is_empty() {
                true => RequestSource::User,
                false => RequestSource::Document(origins.into()),
            },
            policies: Arc::clone(self.policies()),
        };
        let mut request = context.request(url);
        if let Some(navigation) = navigation {
            // Forms can send something.
            request.method = navigation.method;
            request.content_type = navigation.content_type;
            request.body = navigation.document_resource;
        }
        // Pages can refuse to be in a frame.
        let destination = "iframe".parse().expect("this is valid");
        request.headers.insert("sec-fetch-dest", destination);
        let purpose = Purpose {
            element: Some(node_id),
            ..Purpose::new("frame-src")
        };
        let handler = Box::new(handler);
        let policies = self.policies();
        crate::net::fetch(
            &self.net_provider,
            policies,
            self.id(),
            request,
            &purpose,
            handler,
        );
    }

    /// Handle a navigation originating from within an iframe's sub-document
    /// (e.g. a link click) by loading the new URL into the iframe.
    pub(crate) fn navigate_iframe(&mut self, node_id: NodeId, options: NavigationOptions) {
        let Some(node) = self.get_node(node_id) else {
            return;
        };
        if !node.flags.is_in_document() || !self.may_show_in_frame(&options.url) {
            return;
        }
        if options.url.scheme() == "about" {
            self.show_blank_iframe(node_id, false);
            return;
        }
        self.start_iframe_load(node_id, options.url.clone(), Some(options));
    }

    /// Apply fetched iframe HTML, discarding stale responses (the iframe may
    /// have been removed or re-navigated since the request was issued).
    pub(crate) fn apply_iframe_html(
        &mut self,
        node_id: NodeId,
        request_id: usize,
        content: FrameContent<'_>,
    ) {
        if let Some(signal) = self.finish_iframe_load(node_id, request_id) {
            self.attach_iframe_document(node_id, content, signal);
        }
    }

    /// There is no document to show, so the frame becomes empty.
    pub(crate) fn handle_failed_iframe(&mut self, node_id: NodeId, request_id: usize) {
        if let Some(signal) = self.finish_iframe_load(node_id, request_id) {
            self.attach_iframe_document(node_id, FrameContent::Failed, signal);
        }
    }

    /// Returns `None` if the frame doesn't wait for this response any more.
    fn finish_iframe_load(&mut self, node_id: NodeId, request_id: usize) -> Option<AbortSignal> {
        let load = self.iframe_loads.get_mut(&node_id)?;
        if load.request_id != Some(request_id) {
            return None;
        }
        load.request_id = None;
        let signal = load.abort_controller.signal.clone();
        let element = self.get_node(node_id)?.element_data()?;
        (element.name.local == local_name!("iframe")).then_some(signal)
    }
}
