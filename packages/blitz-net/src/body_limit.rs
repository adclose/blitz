//! A limit for the size of responses, which are held in memory as a whole. Without it, a server could
//! use up all memory, most easily with a response that is tiny until it is decompressed.

use blitz_traits::net::http;
use http_body_util::Limited;
use reqwest::{Body, Response, ResponseBuilderExt as _};

#[cfg(not(test))]
const MAX_BODY_SIZE: usize = 256 * 1024 * 1024;
#[cfg(test)]
const MAX_BODY_SIZE: usize = 1024 * 1024;

/// The same response, but reading its body fails once that turns out to be larger than allowed.
pub(crate) fn limit_body(response: Response) -> Response {
    // Don't even start if the server says that it is too large.
    let is_too_large = response
        .content_length()
        .is_some_and(|len| len > MAX_BODY_SIZE as u64);
    let limit = if is_too_large { 0 } else { MAX_BODY_SIZE };

    // The conversion loses the URL otherwise.
    let url = http::Response::builder()
        .url(response.url().clone())
        .body(());
    let (mut parts, body) = http::Response::<Body>::from(response).into_parts();
    if let Ok(url) = url {
        parts.extensions.extend(url.into_parts().0.extensions);
    }
    let body = Body::wrap(Limited::new(body, limit));
    http::Response::from_parts(parts, body).into()
}
