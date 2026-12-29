//! Content security policies, by which pages say where what they need comes from. Injected scripts
//! don't run then.
//!
//! <https://www.w3.org/TR/CSP3/>

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use blitz_traits::net::http::{HeaderMap, header};
use blitz_traits::net::{Request, RequestPolicy, Url};
use blitz_traits::node_id::NodeId;
use markup5ever::{LocalName, local_name};
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::BaseDocument;
use crate::node::ElementData;

/// A policy as it is in a header, and whether it only reports what doesn't conform to it
pub type PolicyHeader = (String, bool);

/// The policies in the headers of a response
pub fn policy_headers(headers: &HeaderMap) -> Vec<PolicyHeader> {
    let values = |name: header::HeaderName, is_report_only: bool| {
        let values = headers.get_all(name).iter();
        values.filter_map(move |value| Some((value.to_str().ok()?.to_owned(), is_report_only)))
    };
    values(header::CONTENT_SECURITY_POLICY, false)
        .chain(values(header::CONTENT_SECURITY_POLICY_REPORT_ONLY, true))
        .collect()
}

#[derive(Debug, Clone)]
struct Policy {
    text: String,
    is_report_only: bool,
    /// The names in lower case, with the values
    directives: Vec<(String, Vec<String>)>,
    /// What `'self'` stands for
    own_url: Url,
}

/// What kind of code or style is written in the document itself
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InlineKind {
    Script,
    ScriptAttribute,
    /// A `javascript:` URL
    ScriptUrl,
    Style,
    StyleAttribute,
}

/// Code or style in the document itself
#[derive(Debug, Clone, Copy)]
pub struct Inline<'a> {
    pub kind: InlineKind,
    pub text: &'a str,
    /// The `nonce` of the element
    pub nonce: Option<&'a str>,
    pub element: Option<NodeId>,
    /// Whether a script has created the element
    pub is_by_script: bool,
}

/// Something that a policy doesn't allow
#[derive(Debug, Clone)]
pub struct PolicyViolation {
    pub directive: &'static str,
    /// A URL, or what kind of thing it is
    pub blocked: String,
    pub policy: String,
    pub is_report_only: bool,
    /// The start of the code or style, if the policy asks for that
    pub sample: String,
    pub element: Option<NodeId>,
}

/// What a request is for
#[derive(Debug, Clone, Copy, Default)]
pub struct Purpose<'a> {
    /// The directive about it
    pub directive: &'static str,
    /// The `nonce` of the element
    pub nonce: Option<&'a str>,
    /// Whether a script has created the element
    pub is_by_script: bool,
    pub element: Option<NodeId>,
    /// How many policies there were before the element. Those in `<meta>` elements only count for
    /// what follows them.
    pub policies: Option<usize>,
    /// The `integrity` of the element, for whoever gets the response
    pub integrity: Option<&'a str>,
}

impl Purpose<'_> {
    pub fn new(directive: &'static str) -> Self {
        Self {
            directive,
            ..Self::default()
        }
    }
}

/// The policies of a document
#[derive(Debug, Default)]
pub struct DocumentPolicies {
    policies: RwLock<Vec<Policy>>,
    /// Whether there are any, since most documents have none
    has_policies: AtomicBool,
    violations: Mutex<Vec<PolicyViolation>>,
    /// For scripts and styles before a `<meta>` element with policies, how many there were
    earlier_elements: RwLock<HashMap<NodeId, usize>>,
}

/// How many violations are kept until the page is told about them
const MAX_VIOLATIONS: usize = 100;

/// The directives that say something about what `directive` is about, the most specific one first
fn related(directive: &'static str) -> &'static [&'static str] {
    match directive {
        "script-src-elem" => &["script-src-elem", "script-src", "default-src"],
        "script-src-attr" => &["script-src-attr", "script-src", "default-src"],
        "script-src" => &["script-src", "default-src"],
        "style-src-elem" => &["style-src-elem", "style-src", "default-src"],
        "style-src-attr" => &["style-src-attr", "style-src", "default-src"],
        "worker-src" => &["worker-src", "child-src", "script-src", "default-src"],
        "frame-src" => &["frame-src", "child-src", "default-src"],
        "connect-src" => &["connect-src", "default-src"],
        "font-src" => &["font-src", "default-src"],
        "img-src" => &["img-src", "default-src"],
        "media-src" => &["media-src", "default-src"],
        "object-src" => &["object-src", "default-src"],
        "base-uri" => &["base-uri"],
        "form-action" => &["form-action"],
        _ => &[],
    }
}

impl Policy {
    fn parse(text: &str, is_report_only: bool, own_url: &Url) -> Option<Self> {
        let mut directives: Vec<(String, Vec<String>)> = Vec::new();
        for directive in text.split(';') {
            let mut parts = directive.split_ascii_whitespace();
            let Some(name) = parts.next().map(str::to_ascii_lowercase) else {
                continue;
            };
            // Only the first one counts.
            if directives.iter().all(|(other, _)| *other != name) {
                directives.push((name, parts.map(str::to_owned).collect()));
            }
        }
        (!directives.is_empty()).then(|| Self {
            text: text.trim().to_owned(),
            is_report_only,
            directives,
            own_url: own_url.clone(),
        })
    }

    fn values(&self, name: &str) -> Option<&[String]> {
        let mut directives = self.directives.iter();
        directives
            .find(|(other, _)| other == name)
            .map(|(_, values)| &values[..])
    }

    fn sources(&self, directive: &'static str) -> Option<&[String]> {
        let mut names = related(directive).iter();
        names.find_map(|name| self.values(name))
    }

    fn allows_url(&self, url: &Url, purpose: &Purpose<'_>, is_redirected: bool) -> bool {
        let Some(sources) = self.sources(purpose.directive) else {
            return true;
        };
        let has_elements = matches!(purpose.directive, "script-src-elem" | "style-src-elem");
        if has_elements && has_nonce(sources, purpose.nonce) {
            return true;
        }
        let is_script = matches!(purpose.directive, "script-src-elem" | "worker-src");
        let integrity = purpose
            .integrity
            .filter(|_| purpose.directive == "script-src-elem");
        if integrity.is_some_and(|integrity| has_integrity(sources, integrity)) {
            return true;
        }
        if is_script && has(sources, "'strict-dynamic'") {
            return purpose.is_by_script;
        }
        let mut sources = sources.iter();
        sources.any(|source| matches_url(source, url, &self.own_url, is_redirected))
    }

    fn allows_inline(&self, code: &Inline<'_>) -> bool {
        let &Inline {
            kind, text, nonce, ..
        } = code;
        let Some(sources) = self.sources(directive_of(kind)) else {
            return true;
        };
        let is_script = !matches!(kind, InlineKind::Style | InlineKind::StyleAttribute);
        // These are stricter, for browsers that know them.
        let is_specific = sources.iter().any(|source| {
            let source = source.to_ascii_lowercase();
            source.starts_with("'nonce-")
                || hash_of(&source).is_some()
                || (is_script && source == "'strict-dynamic'")
        });
        if !is_specific && has(sources, "'unsafe-inline'") {
            return true;
        }
        if kind == InlineKind::Script && code.is_by_script && has(sources, "'strict-dynamic'") {
            return true;
        }
        let is_element = matches!(kind, InlineKind::Script | InlineKind::Style);
        if is_element && has_nonce(sources, nonce) {
            return true;
        }
        (is_element || has(sources, "'unsafe-hashes'"))
            && sources.iter().any(|source| {
                let hash = hash_of(source);
                hash.is_some_and(|(algorithm, expected)| {
                    is_same_hash(&digest(algorithm, text.as_bytes()), expected)
                })
            })
    }

    fn violation(&self, directive: &'static str, blocked: &str) -> PolicyViolation {
        PolicyViolation {
            directive,
            blocked: blocked.to_owned(),
            policy: self.text.clone(),
            is_report_only: self.is_report_only,
            sample: String::new(),
            element: None,
        }
    }
}

fn directive_of(kind: InlineKind) -> &'static str {
    match kind {
        InlineKind::Script | InlineKind::ScriptUrl => "script-src-elem",
        InlineKind::ScriptAttribute => "script-src-attr",
        InlineKind::Style => "style-src-elem",
        InlineKind::StyleAttribute => "style-src-attr",
    }
}

fn has(sources: &[String], keyword: &str) -> bool {
    let mut sources = sources.iter();
    sources.any(|source| source.eq_ignore_ascii_case(keyword))
}

fn has_nonce(sources: &[String], nonce: Option<&str>) -> bool {
    let nonce = nonce.filter(|nonce| !nonce.is_empty());
    nonce.is_some_and(|nonce| {
        sources.iter().any(|source| {
            let prefix = source.get(..7);
            prefix.is_some_and(|prefix| prefix.eq_ignore_ascii_case("'nonce-"))
                && source[7..].strip_suffix('\'') == Some(nonce)
        })
    })
}

/// Whether all that an `integrity` attribute allows is in a policy
fn has_integrity(sources: &[String], integrity: &str) -> bool {
    let mut hashes = integrity_hashes(integrity).peekable();
    let is_listed = |(algorithm, value): (u32, String)| {
        let mut sources = sources.iter().filter_map(|source| hash_of(source));
        sources.any(|(other, expected)| other == algorithm && is_same_hash(&value, expected))
    };
    hashes.peek().is_some() && hashes.all(is_listed)
}

fn integrity_hashes(integrity: &str) -> impl Iterator<Item = (u32, String)> + '_ {
    integrity.split_ascii_whitespace().filter_map(|hash| {
        let hash = hash.split('?').next()?;
        hash_of(&format!("'{hash}'")).map(|(algorithm, value)| (algorithm, value.to_owned()))
    })
}

/// The `nonce` of an element, unless there are signs that it is that of another element which has
/// become a part of this one by an injected attribute that doesn't end.
/// <https://www.w3.org/TR/CSP3/#is-element-nonceable>
pub fn nonce_of(element: &ElementData) -> Option<&str> {
    let nonce = element.attr(LocalName::from("nonce"))?;
    let is_suspicious = |text: &str| {
        let text = text.to_ascii_lowercase();
        ["<script", "<style", "<link"]
            .iter()
            .any(|tag| text.contains(tag))
    };
    let mut attributes = element.attrs().iter();
    let is_injected =
        attributes.any(|it| is_suspicious(&it.name.local) || is_suspicious(&it.value));
    (!is_injected).then_some(nonce)
}

/// The length of the hash and its value in Base64
fn hash_of(source: &str) -> Option<(u32, &str)> {
    let source = source.strip_prefix('\'')?.strip_suffix('\'')?;
    let (algorithm, value) = source.split_once('-')?;
    let algorithm = match algorithm.to_ascii_lowercase().as_str() {
        "sha256" => 256,
        "sha384" => 384,
        "sha512" => 512,
        _ => return None,
    };
    Some((algorithm, value))
}

/// Whether something that has been loaded is what an `integrity` attribute says
/// <https://www.w3.org/TR/SRI/#does-response-match-metadatalist>
pub fn matches_integrity(integrity: &str, bytes: &[u8]) -> bool {
    let hashes: Vec<_> = integrity_hashes(integrity).collect();
    // The weaker ones are for browsers that don't know the strongest.
    let Some(strongest) = hashes.iter().map(|(algorithm, _)| *algorithm).max() else {
        return true;
    };
    let digest = digest(strongest, bytes);
    let mut hashes = hashes.iter();
    hashes.any(|(algorithm, value)| *algorithm == strongest && is_same_hash(&digest, value))
}

/// The hash in Base64
fn digest(algorithm: u32, bytes: &[u8]) -> String {
    base64(&match algorithm {
        256 => Sha256::digest(bytes).to_vec(),
        384 => Sha384::digest(bytes).to_vec(),
        _ => Sha512::digest(bytes).to_vec(),
    })
}

fn is_same_hash(digest: &str, expected: &str) -> bool {
    let expected = expected.replace('-', "+").replace('_', "/");
    digest.trim_end_matches('=') == expected.trim_end_matches('=')
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let bits = group
            .iter()
            .fold(0, |bits, byte| bits << 8 | u32::from(*byte));
        let bits = bits << (8 * (3 - group.len()));
        for index in 0..4 {
            if index <= group.len() {
                let digit = bits >> (18 - 6 * index) & 63;
                result.push(DIGITS[digit as usize] as char);
            } else {
                result.push('=');
            }
        }
    }
    result
}

/// Whether something with the scheme `actual` can stand in for `allowed`, as what is more secure
/// can
fn matches_scheme(allowed: &str, actual: &str) -> bool {
    allowed == actual
        || matches!(
            (allowed, actual),
            ("http", "https" | "ws" | "wss") | ("https", "wss") | ("ws", "wss" | "http" | "https")
        )
}

/// <https://www.w3.org/TR/CSP3/#match-url-to-source-expression>
fn matches_url(source: &str, url: &Url, own_url: &Url, is_redirected: bool) -> bool {
    let scheme = url.scheme();
    if source == "*" {
        return matches!(scheme, "http" | "https" | "ws" | "wss") || scheme == own_url.scheme();
    }
    let default_port = |scheme: &str| match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    };
    if source.eq_ignore_ascii_case("'self'") {
        if url.origin() == own_url.origin() && url.origin().is_tuple() {
            return true;
        }
        let ports = (url.port_or_known_default(), own_url.port_or_known_default());
        let is_same_port = ports.0 == ports.1
            || (ports.0 == default_port(scheme) && ports.1 == default_port(own_url.scheme()));
        return url.host() == own_url.host()
            && url.host().is_some()
            && is_same_port
            && matches_scheme(own_url.scheme(), scheme);
    }
    if source.starts_with('\'') {
        return false;
    }
    if let Some(allowed) = source.strip_suffix(':') {
        return matches_scheme(&allowed.to_ascii_lowercase(), scheme);
    }

    let (allowed_scheme, rest) = match source.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, source),
    };
    match &allowed_scheme {
        Some(allowed) if !matches_scheme(allowed, scheme) => return false,
        None if !matches_scheme(own_url.scheme(), scheme) => return false,
        _ => {}
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    let (allowed_host, allowed_port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, Some(port)),
        _ => (authority, None),
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let allowed_host = allowed_host.to_ascii_lowercase();
    let is_host = match allowed_host.strip_prefix('*') {
        Some("") => true,
        Some(suffix) => suffix.starts_with('.') && host.ends_with(suffix),
        None => host == allowed_host,
    };
    let port = url.port_or_known_default();
    let is_port = match allowed_port {
        Some("*") => true,
        Some(allowed) => {
            let allowed = allowed.parse().ok();
            allowed == port || (allowed == Some(80) && port == Some(443))
        }
        None => port == default_port(scheme),
    };
    if !is_host || !is_port {
        return false;
    }
    // Where something has been redirected to is none of the business of the page.
    if path.is_empty() || is_redirected {
        return true;
    }
    let path = percent_decode_str(path.split(['?', '#']).next().unwrap_or_default());
    let path: Vec<u8> = path.collect();
    let actual: Vec<u8> = percent_decode_str(url.path()).collect();
    if path.ends_with(b"/") {
        actual.starts_with(&path)
    } else {
        actual == path
    }
}

/// What scripts may know about a URL that has been blocked
fn blocked_url(url: &Url) -> String {
    match url.scheme() {
        "http" | "https" | "ws" | "wss" => {
            let mut url = url.clone();
            url.set_fragment(None);
            url.into()
        }
        scheme => scheme.to_owned(),
    }
}

impl BaseDocument {
    /// Whether the `style` attribute that an element has now counts
    pub(crate) fn allows_style_attribute(&self, data: &ElementData, id: Option<NodeId>) -> bool {
        if self.policies().is_empty() || self.is_style_by_script {
            return true;
        }
        let style = data.attr(local_name!("style"));
        style.is_none_or(|style| {
            let kind = InlineKind::StyleAttribute;
            self.policies().allows_inline(kind, style, None, id)
        })
    }
}

impl DocumentPolicies {
    /// `own_url` is where the document comes from.
    pub fn new(headers: &[PolicyHeader], own_url: &Url) -> Self {
        let policies = headers.iter().flat_map(|(header, is_report_only)| {
            let policies = header.split(',');
            policies.filter_map(|policy| Policy::parse(policy, *is_report_only, own_url))
        });
        Self::from_policies(policies.collect())
    }

    fn from_policies(policies: Vec<Policy>) -> Self {
        Self {
            has_policies: AtomicBool::new(!policies.is_empty()),
            policies: RwLock::new(policies),
            violations: Mutex::default(),
            earlier_elements: RwLock::default(),
        }
    }

    /// For a document that this one has made itself, such as that of an `<iframe>` with `srcdoc`
    pub fn inherit(&self) -> Self {
        Self::from_policies(self.policies.read().unwrap().clone())
    }

    /// Add the policies in a `<meta>` element.
    pub fn add_from_meta(
        &self,
        content: &str,
        own_url: &Url,
        earlier_elements: impl Iterator<Item = NodeId>,
    ) {
        let mut policies = self.policies.write().unwrap();
        let mut elements = self.earlier_elements.write().unwrap();
        for id in earlier_elements {
            elements.entry(id).or_insert(policies.len());
        }
        for policy in content.split(',') {
            let Some(mut policy) = Policy::parse(policy, false, own_url) else {
                continue;
            };
            let is_ignored = ["report-uri", "frame-ancestors", "sandbox"];
            let directives = &mut policy.directives;
            directives.retain(|(name, _)| !is_ignored.contains(&name.as_str()));
            policies.push(policy);
        }
        let has_policies = !policies.is_empty();
        self.has_policies.store(has_policies, Ordering::Release);
    }

    pub fn is_empty(&self) -> bool {
        !self.has_policies.load(Ordering::Acquire)
    }

    /// See [`Purpose::policies`].
    pub fn earlier_policies(&self, element: NodeId) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        self.earlier_elements.read().unwrap().get(&element).copied()
    }

    /// Whether nothing speaks against something, after noting what does
    fn check(
        &self,
        limit: Option<usize>,
        is_allowed: impl Fn(&Policy) -> bool,
        violation: impl Fn(&Policy) -> PolicyViolation,
    ) -> bool {
        if self.is_empty() {
            return true;
        }
        let policies = self.policies.read().unwrap();
        let mut result = true;
        let policies = policies.iter().take(limit.unwrap_or(usize::MAX));
        for policy in policies.filter(|policy| !is_allowed(policy)) {
            result &= policy.is_report_only;
            let mut violations = self.violations.lock().unwrap();
            if violations.len() < MAX_VIOLATIONS {
                violations.push(violation(policy));
            }
        }
        result
    }

    pub fn allows_url(&self, url: &Url, purpose: &Purpose<'_>) -> bool {
        self.check(
            purpose.policies,
            |policy| policy.allows_url(url, purpose, false),
            |policy| PolicyViolation {
                element: purpose.element,
                ..policy.violation(purpose.directive, &blocked_url(url))
            },
        )
    }

    /// Whether something will be allowed once it is needed
    pub fn would_allow_url(&self, url: &Url, purpose: &Purpose<'_>) -> bool {
        let policies = self.policies.read().unwrap();
        policies
            .iter()
            .take(purpose.policies.unwrap_or(usize::MAX))
            .all(|policy| policy.is_report_only || policy.allows_url(url, purpose, false))
    }

    /// Whether a request can be made. It gets a more secure URL if the policy wants that, and
    /// can't be redirected to where it couldn't be made to.
    pub fn allows_request(self: &Arc<Self>, request: &mut Request, purpose: &Purpose<'_>) -> bool {
        if self.is_empty() {
            return true;
        }
        self.upgrade(&mut request.url);
        if !self.allows_url(&request.url, purpose) {
            return false;
        }
        self.limit_redirects(request, purpose);
        true
    }

    /// Keep a request from being redirected to where it couldn't be made to.
    pub fn limit_redirects(self: &Arc<Self>, request: &mut Request, purpose: &Purpose<'_>) {
        if self.is_empty() {
            return;
        }
        let policies = Arc::clone(self);
        let directive = purpose.directive;
        let nonce = purpose.nonce.map(str::to_owned);
        let (is_by_script, element) = (purpose.is_by_script, purpose.element);
        let limit = purpose.policies;
        let first_url = blocked_url(&request.url);
        request.policy = Some(RequestPolicy(Arc::new(move |url: &Url| {
            let purpose = Purpose {
                directive,
                nonce: nonce.as_deref(),
                is_by_script,
                element,
                policies: limit,
                integrity: None,
            };
            policies.check(
                limit,
                |policy| policy.allows_url(url, &purpose, true),
                |policy| PolicyViolation {
                    element,
                    ..policy.violation(directive, &first_url)
                },
            )
        })));
    }

    /// `upgrade-insecure-requests`
    pub fn upgrade(&self, url: &mut Url) {
        if self.is_empty() || !matches!(url.scheme(), "http" | "ws") {
            return;
        }
        let policies = self.policies.read().unwrap();
        let mut policies = policies.iter().filter(|policy| !policy.is_report_only);
        if policies.any(|policy| policy.values("upgrade-insecure-requests").is_some()) {
            let scheme = if url.scheme() == "ws" { "wss" } else { "https" };
            let _ = url.set_scheme(scheme);
        }
    }

    pub fn allows_inline(
        &self,
        kind: InlineKind,
        text: &str,
        nonce: Option<&str>,
        element: Option<NodeId>,
    ) -> bool {
        self.allows_code(&Inline {
            kind,
            text,
            nonce,
            element,
            is_by_script: false,
        })
    }

    pub fn allows_code(&self, code: &Inline<'_>) -> bool {
        let &Inline {
            kind,
            text,
            element,
            ..
        } = code;
        let directive = directive_of(kind);
        let limit = element.and_then(|element| self.earlier_policies(element));
        self.check(
            limit,
            |policy| policy.allows_inline(code),
            |policy| {
                let sources = policy.sources(directive).unwrap_or_default();
                let has_sample = has(sources, "'report-sample'");
                PolicyViolation {
                    sample: match has_sample {
                        true => text.chars().take(40).collect(),
                        false => String::new(),
                    },
                    element,
                    ..policy.violation(directive, "inline")
                }
            },
        )
    }

    /// Whether strings can be run as scripts, for example with `eval()`
    pub fn allows_eval(&self, code: &str) -> bool {
        self.check(
            None,
            |policy| {
                let sources = policy.sources("script-src");
                sources.is_none_or(|sources| has(sources, "'unsafe-eval'"))
            },
            |policy| {
                let sources = policy.sources("script-src").unwrap_or_default();
                let has_sample = has(sources, "'report-sample'");
                PolicyViolation {
                    sample: match has_sample {
                        true => code.chars().take(40).collect(),
                        false => String::new(),
                    },
                    ..policy.violation("script-src", "eval")
                }
            },
        )
    }

    /// The tokens of the `sandbox` directive, if there is one
    pub fn sandbox(&self) -> Option<String> {
        let policies = self.policies.read().unwrap();
        let mut policies = policies.iter().filter(|policy| !policy.is_report_only);
        policies.find_map(|policy| Some(policy.values("sandbox")?.join(" ")))
    }

    pub fn has_violations(&self) -> bool {
        !self.is_empty() && !self.violations.lock().unwrap().is_empty()
    }

    pub fn take_violations(&self) -> Vec<PolicyViolation> {
        std::mem::take(&mut *self.violations.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policies(text: &str) -> Arc<DocumentPolicies> {
        let own_url = Url::parse("https://page.test/a/").unwrap();
        Arc::new(DocumentPolicies::new(&[(text.to_owned(), false)], &own_url))
    }

    fn allows(policy: &str, directive: &'static str, url: &str) -> bool {
        let url = Url::parse(url).unwrap();
        policies(policy).allows_url(&url, &Purpose::new(directive))
    }

    #[test]
    fn urls_match_sources() {
        let image = |policy: &str, url: &str| allows(policy, "img-src", url);
        assert!(image("script-src 'none'", "http://other.test/"));
        assert!(!image("img-src 'none'", "https://page.test/"));
        assert!(!image("default-src 'none'", "https://page.test/"));
        assert!(!image("img-src", "https://page.test/"));
        assert!(image("default-src 'none'; img-src *", "http://other.test/"));
        assert!(!image("img-src *", "data:,x"));
        assert!(image("img-src data:", "data:,x"));
        assert!(image("img-src 'self'", "https://page.test/b.png"));
        assert!(!image("img-src 'self'", "https://page.test:444/b.png"));
        assert!(!image("img-src 'self'", "http://page.test/b.png"));
        assert!(image("img-src http://a.test", "https://a.test/x"));
        assert!(!image("img-src https://a.test", "http://a.test/x"));
        assert!(!image("img-src a.test", "http://a.test/x"));
        assert!(image("img-src *.a.test", "https://b.a.test/x"));
        assert!(!image("img-src *.a.test", "https://a.test/x"));
        assert!(!image("img-src *.a.test", "https://evila.test/x"));
        assert!(image("img-src a.test:*", "https://a.test:81/x"));
        assert!(image("img-src a.test/b/", "https://a.test/b/c"));
        assert!(!image("img-src a.test/b", "https://a.test/b/c"));
        assert!(!image("img-src a.test/b/", "https://a.test/c"));
        assert!(!image("img-src 'none'; img-src *", "https://a.test/c"));
        assert!(!image("img-src *, img-src 'none'", "https://a.test/c"));
        assert!(allows(
            "connect-src 'self'",
            "connect-src",
            "wss://page.test/"
        ));
        assert!(!allows("child-src 'none'", "frame-src", "https://a.test/"));
        assert!(allows(
            "child-src 'none'; frame-src *",
            "frame-src",
            "https://a.test/"
        ));
        assert!(allows(
            "default-src 'none'",
            "form-action",
            "https://a.test/"
        ));
    }

    #[test]
    fn inline_code_needs_a_reason() {
        let allows = |policy: &str, kind: InlineKind, nonce: Option<&str>| {
            policies(policy).allows_inline(kind, "alert(1)", nonce, None)
        };
        let script = InlineKind::Script;
        let attribute = InlineKind::ScriptAttribute;
        assert!(allows("img-src 'none'", script, None));
        assert!(!allows("script-src 'self'", script, None));
        assert!(allows("script-src 'unsafe-inline'", script, None));
        assert!(allows("script-src 'nonce-abc'", script, Some("abc")));
        assert!(!allows("script-src 'nonce-abc'", script, Some("ABC")));
        assert!(!allows("script-src 'nonce-'", script, Some("")));
        // Nonces and hashes turn off `'unsafe-inline'`.
        assert!(!allows(
            "script-src 'unsafe-inline' 'nonce-abc'",
            script,
            None
        ));
        assert!(!allows("script-src 'nonce-abc'", attribute, Some("abc")));
        let hash = "'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='";
        assert!(allows(&format!("script-src {hash}"), script, None));
        assert!(!allows(&format!("script-src {hash}"), attribute, None));
        let hash = format!("script-src 'unsafe-hashes' {hash}");
        assert!(allows(&hash, attribute, None));
        assert!(!allows(
            "default-src 'self'",
            InlineKind::StyleAttribute,
            None
        ));

        let policies = policies("script-src 'self' 'report-sample'");
        assert!(!policies.allows_eval("1 + 1"));
        let violations = policies.take_violations();
        assert_eq!(violations.len(), 1);
        assert_eq!(
            (
                violations[0].blocked.as_str(),
                violations[0].sample.as_str()
            ),
            ("eval", "1 + 1")
        );
    }

    #[test]
    fn integrity_has_to_match() {
        let hash = "sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI=";
        assert!(matches_integrity(hash, b"alert(1)"));
        assert!(!matches_integrity(hash, b"alert(2)"));
        assert!(matches_integrity(
            &format!("sha256-x {hash}?a md5-y"),
            b"alert(1)"
        ));
        assert!(!matches_integrity(&format!("{hash} sha512-x"), b"alert(1)"));
        assert!(matches_integrity("unknown", b"alert(2)"));
    }

    #[test]
    fn requests_become_secure() {
        let policies = policies("upgrade-insecure-requests; img-src https:");
        let mut request = Request::get(Url::parse("http://a.test/x").unwrap());
        assert!(policies.allows_request(&mut request, &Purpose::new("img-src")));
        assert_eq!(request.url.as_str(), "https://a.test/x");
        let policy = request.policy.unwrap();
        assert!(!(policy.0)(&Url::parse("http://b.test/").unwrap()));
        assert_eq!(policies.take_violations()[0].blocked, "https://a.test/x");
    }
}
