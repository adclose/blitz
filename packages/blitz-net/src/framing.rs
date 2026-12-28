//! Which pages may be shown in a frame. Pages can refuse it, so that others can't make users click
//! on something in them that these don't see.

use blitz_traits::net::http::{HeaderMap, header};
use blitz_traits::net::{Origin, Request, RequestSource, Url};

/// The header that tells what a request is for
const DESTINATION: &str = "sec-fetch-dest";

/// Whether the response to `request` can be used for what it is meant for.
pub(crate) fn is_allowed(request: &Request, headers: &HeaderMap) -> bool {
    let destination = request.headers.get(DESTINATION);
    if destination.is_none_or(|it| it != "iframe") {
        return true;
    }
    let RequestSource::Document(ancestors) = &request.source else {
        return true;
    };

    // <https://www.w3.org/TR/CSP3/#directive-frame-ancestors>
    let mut has_policy = false;
    let policies = values(headers, header::CONTENT_SECURITY_POLICY);
    for policy in policies.iter().flat_map(|header| header.split(',')) {
        let directives = policy.split(';').map(str::split_ascii_whitespace);
        for mut directive in directives {
            let name = directive.next().unwrap_or_default();
            if !name.eq_ignore_ascii_case("frame-ancestors") {
                continue;
            }
            has_policy = true;
            let sources: Vec<&str> = directive.collect();
            let is_listed = |origin: &Origin| {
                let mut sources = sources.iter();
                sources.any(|source| matches_source(source, origin, &request.url))
            };
            if !ancestors.iter().all(is_listed) {
                return false;
            }
            // Only the first directive of a policy counts.
            break;
        }
    }
    if has_policy {
        return true;
    }

    // <https://html.spec.whatwg.org/#the-x-frame-options-header>
    let options = values(headers, header::X_FRAME_OPTIONS);
    let mut options = options.iter().flat_map(|header| header.split(','));
    options.all(|option| match option.trim().to_ascii_lowercase().as_str() {
        "deny" => false,
        "sameorigin" => ancestors
            .iter()
            .all(|origin| *origin == request.url.origin()),
        _ => true,
    })
}

fn values(headers: &HeaderMap, name: header::HeaderName) -> Vec<&str> {
    let values = headers.get_all(name).iter();
    values.filter_map(|value| value.to_str().ok()).collect()
}

/// <https://www.w3.org/TR/CSP3/#match-url-to-source-expression>
fn matches_source(source: &str, origin: &Origin, url: &Url) -> bool {
    let source = source.to_ascii_lowercase();
    if source == "'self'" {
        return *origin == url.origin();
    }
    let Origin::Tuple(scheme, host, port) = origin else {
        return false;
    };
    // Something secure can stand in for what isn't.
    let is_scheme = |allowed: &str| scheme == allowed || (allowed == "http" && scheme == "https");
    if source == "*" {
        return matches!(scheme.as_str(), "http" | "https");
    }
    if let Some(allowed) = source.strip_suffix(':') {
        return is_scheme(allowed);
    }
    let rest = match source.split_once("://") {
        Some((allowed, _)) if !is_scheme(allowed) => return false,
        Some((_, rest)) => rest,
        None if !is_scheme(url.scheme()) => return false,
        None => &source,
    };
    let rest = rest.split('/').next().unwrap_or_default();
    let (allowed_host, allowed_port) = match rest.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, Some(port)),
        _ => (rest, None),
    };
    let is_port = match allowed_port {
        Some("*") => true,
        Some(allowed) => allowed.parse() == Ok(*port),
        None => matches!((scheme.as_str(), port), ("http", 80) | ("https", 443)),
    };
    let host = host.to_string();
    let is_host = match allowed_host.strip_prefix('*') {
        Some("") => true,
        Some(suffix) => suffix.starts_with('.') && host.ends_with(suffix),
        None => host == allowed_host,
    };
    is_port && is_host
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(ancestors: &[&str], name: header::HeaderName, value: &str) -> bool {
        let origins: Vec<Origin> = ancestors
            .iter()
            .map(|url| Url::parse(url).unwrap().origin())
            .collect();
        let url = Url::parse("https://bank.example/login").unwrap();
        let source = RequestSource::Document(origins.into());
        let mut request = Request::get(url).with_source(source);
        let mut headers = HeaderMap::new();
        headers.insert(name, value.parse().unwrap());
        assert!(is_allowed(&request, &headers), "only frames can be refused");
        let destination = "iframe".parse().unwrap();
        request.headers.insert(DESTINATION, destination);
        is_allowed(&request, &headers)
    }

    #[test]
    fn frame_options() {
        let check = |from: &[&str], value| check(from, header::X_FRAME_OPTIONS, value);
        let own = "https://bank.example";
        assert!(!check(&[own], "DENY"));
        assert!(check(&[own], "SAMEORIGIN"));
        assert!(!check(&["https://evil.example"], "sameorigin"));
        assert!(!check(&[own, "https://evil.example"], "SAMEORIGIN"));
        assert!(!check(&["https://evil.example"], "SAMEORIGIN, SAMEORIGIN"));
        assert!(check(&["https://evil.example"], "ALLOWALL"));
    }

    #[test]
    fn frame_ancestors() {
        let check = |from: &str, sources: &str| {
            let policy = format!("default-src 'none'; frame-ancestors {sources}");
            check(&[from], header::CONTENT_SECURITY_POLICY, &policy)
        };
        let shop = "https://shop.example";
        assert!(!check(shop, "'none'"));
        assert!(!check(shop, ""));
        assert!(!check(shop, "'self'"));
        assert!(check("https://bank.example", "'self'"));
        assert!(check(shop, "'self' https://shop.example"));
        assert!(check(shop, "shop.example"));
        assert!(!check("http://shop.example", "shop.example"));
        assert!(!check("https://shop.example:8080", "shop.example"));
        assert!(check("https://shop.example:8080", "shop.example:*"));
        assert!(check("https://a.shop.example", "*.shop.example"));
        assert!(!check("https://evilshop.example", "*.shop.example"));
        assert!(!check(shop, "*.shop.example"));
        assert!(check(shop, "https:"));
        assert!(!check("http://shop.example", "https:"));
    }
}
