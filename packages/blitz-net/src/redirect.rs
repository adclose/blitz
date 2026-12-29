//! Redirects are followed here rather than by the HTTP client, because each step needs a decision
//! about cookies, or about access for scripts.

use blitz_traits::net::{
    Body, HeaderMap, Method, Request,
    http::{StatusCode, header},
};

use crate::ProviderError;

pub(crate) const MAX_REDIRECTS: usize = 20;

pub(crate) fn is_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Change `request` to what a response redirects it to. Returns `false` if that isn't a redirect.
/// <https://fetch.spec.whatwg.org/#http-redirect-fetch>
pub(crate) fn follow_redirect(
    request: &mut Request,
    status: StatusCode,
    headers: &HeaderMap,
) -> Result<bool, ProviderError> {
    let (true, Some(location)) = (is_redirect(status), headers.get(header::LOCATION)) else {
        return Ok(false);
    };
    let location = String::from_utf8_lossy(location.as_bytes());
    let blocked = |reason: &str| Err(ProviderError::Blocked(reason.to_string()));
    let Ok(mut url) = request.url.join(&location) else {
        return blocked("the URL of a redirect is invalid");
    };
    if !matches!(url.scheme(), "http" | "https") {
        return blocked("a redirect leads to a URL that is not an HTTP URL");
    }
    if url.fragment().is_none() {
        url.set_fragment(request.url.fragment());
    }
    let policy = request.policy.as_ref();
    if policy.is_some_and(|policy| !policy.allows(&url)) {
        return blocked("the page doesn't allow the URL of a redirect");
    }

    let becomes_get = match status.as_u16() {
        301 | 302 => request.method == Method::POST,
        303 => !matches!(request.method, Method::GET | Method::HEAD),
        _ => false,
    };
    if becomes_get {
        request.method = Method::GET;
        request.body = Body::Empty;
        request.content_type = None;
        for name in [
            header::CONTENT_ENCODING,
            header::CONTENT_LANGUAGE,
            header::CONTENT_LOCATION,
            header::CONTENT_TYPE,
        ] {
            request.headers.remove(name);
        }
    }
    if url.origin() != request.url.origin() {
        for name in [
            header::AUTHORIZATION,
            header::COOKIE,
            header::PROXY_AUTHORIZATION,
        ] {
            request.headers.remove(name);
        }
    }
    request.url = url;
    Ok(true)
}

#[cfg(all(test, feature = "cookies"))]
mod tests;
