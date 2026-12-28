//! Requests that scripts make, following the
//! [CORS protocol](https://fetch.spec.whatwg.org/#http-cors-protocol).
//!
//! Each redirect has to be checked again. Other sites only get cookies in the `include` mode, and
//! only those with `SameSite=None`.

use blitz_traits::net::{
    Body, BodyPart, BodySink, Bytes, CredentialsMode, HeaderMap, Method, Origin, RedirectMode,
    RequestMode, ResponseKind, ScriptRequest, ScriptResponse, Url,
    http::{HeaderName, HeaderValue, header},
};

use crate::redirect::{MAX_REDIRECTS, follow_redirect, is_redirect};
use crate::{Client, HostLimits, ProviderError, ReqwestExt as _, USER_AGENT, host_permit, send};

/// Ports of services that could take an HTTP request for something else:
/// <https://fetch.spec.whatwg.org/#port-blocking>
const BAD_PORTS: &[u16] = &[
    0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101,
    102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427,
    465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990,
    993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667,
    6668, 6669, 6679, 6697, 10080,
];

/// What scripts may see of a response from another origin without its permission
const SAFELISTED_RESPONSE_HEADERS: &[HeaderName] = &[
    header::CACHE_CONTROL,
    header::CONTENT_LANGUAGE,
    header::CONTENT_LENGTH,
    header::CONTENT_TYPE,
    header::EXPIRES,
    header::LAST_MODIFIED,
    header::PRAGMA,
];

/// The HTTP clients for the requests of scripts, none of which follows redirects
#[derive(Clone)]
pub(crate) struct ScriptClients {
    /// Has the cookies
    credentialed: Client,
    /// Also has the cookies, and a cache of its own. The cache for other requests can't be used:
    /// it holds responses that were redirected from another origin.
    #[cfg(feature = "cache")]
    cached: Client,
    #[cfg(feature = "cache")]
    cache_manager: crate::CACacheManager,
    anonymous: Client,
    /// Has the cookies, and only speaks the version of HTTP that WebSocket connections start with
    pub(crate) sockets: Client,
}

impl ScriptClients {
    pub fn new(#[cfg(feature = "cookies")] cookies: std::sync::Arc<crate::CookieJar>) -> Self {
        let builder = || reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        let anonymous = builder().build().unwrap();
        let credentialed = builder();
        let sockets = builder().http1_only();
        #[cfg(feature = "cookies")]
        let sockets = sockets.cookie_provider(cookies.clone());
        #[cfg(feature = "cookies")]
        let credentialed = credentialed.cookie_provider(cookies);
        let credentialed = credentialed.build().unwrap();

        #[cfg(feature = "cache")]
        let cache_manager = {
            let path = crate::get_cache_path().with_file_name("http-cache-scripts");
            crate::CACacheManager::new(path, true)
        };
        Self {
            #[cfg(feature = "cache")]
            cached: crate::with_cache(credentialed.clone(), cache_manager.clone()),
            #[cfg(feature = "cache")]
            cache_manager,
            #[allow(clippy::useless_conversion, reason = "depends on the features")]
            credentialed: credentialed.into(),
            #[allow(clippy::useless_conversion, reason = "depends on the features")]
            anonymous: anonymous.into(),
            #[allow(clippy::useless_conversion, reason = "depends on the features")]
            sockets: sockets.build().unwrap().into(),
        }
    }

    #[cfg(feature = "cache")]
    pub async fn clear_cache(&self) {
        let _ = self.cache_manager.clear().await;
    }

    /// Make a request, and give what the script may see of the response.
    pub async fn fetch(
        self,
        script_request: ScriptRequest,
        limits: HostLimits,
    ) -> Result<ScriptResponse, ProviderError> {
        let ScriptRequest {
            mut request,
            origin,
            mode,
            credentials,
            redirect,
            may_use_cache,
            needs_preflight,
            body_sink,
        } = script_request;
        if mode == RequestMode::NoCors
            && !(is_safelisted_method(&request.method)
                && unsafe_headers(&request.headers).is_empty())
        {
            return blocked("no-cors requests can't have this method or these headers");
        }

        // Whether the request has left the origin, and whether another origin has sent it to a
        // third one since then
        let mut is_cross_origin = false;
        let mut is_tainted = false;
        let mut redirects = 0;
        loop {
            check_url(&request.url, &origin)?;
            let is_same_origin = request.url.origin() == origin;
            is_cross_origin |= !is_same_origin;
            if is_cross_origin && mode == RequestMode::SameOrigin {
                return blocked("the URL is on another origin");
            }
            let needs_permission = is_cross_origin && mode == RequestMode::Cors;
            let has_credentials = match credentials {
                CredentialsMode::Omit => false,
                CredentialsMode::SameOrigin => !is_cross_origin,
                CredentialsMode::Include => true,
            };
            let origin_header = if is_tainted {
                HeaderValue::from_static("null")
            } else {
                HeaderValue::from_str(&origin.ascii_serialization())
                    .unwrap_or(HeaderValue::from_static("null"))
            };

            let _permit = host_permit(&limits, &request.url).await;
            if needs_permission {
                self.preflight(&request, &origin_header, has_credentials, needs_preflight)
                    .await?;
            }

            let is_read = matches!(request.method, Method::GET | Method::HEAD);
            let client = if !has_credentials {
                &self.anonymous
            } else {
                #[cfg(feature = "cache")]
                let client = if may_use_cache && !is_cross_origin {
                    &self.cached
                } else {
                    &self.credentialed
                };
                #[cfg(not(feature = "cache"))]
                let client = {
                    let _ = may_use_cache;
                    &self.credentialed
                };
                client
            };
            let mut builder = client
                .request(request.method.clone(), request.url.clone())
                .headers(request.headers.clone());
            if !request.headers.contains_key(header::USER_AGENT) {
                builder = builder.header(header::USER_AGENT, USER_AGENT);
            }
            if needs_permission || !is_read {
                builder = builder.header(header::ORIGIN, origin_header.clone());
            }
            let has_body = !matches!(request.body, Body::Empty);
            if !has_body && matches!(request.method, Method::POST | Method::PUT) {
                // Some servers insist on this.
                builder = builder.header(header::CONTENT_LENGTH, "0");
            }
            let builder = builder.apply_body(request.body.clone(), None).await;
            #[cfg(feature = "cache")]
            let uncached = crate::Uncached::default();
            #[cfg(feature = "cache")]
            let builder = builder.with_extension(uncached.clone());
            let response = send(builder, &request, Some(&origin)).await?;
            #[cfg(feature = "cache")]
            let response = uncached.take().unwrap_or(response);
            let status = response.status();
            if needs_permission {
                check_access(response.headers(), &origin_header, has_credentials)?;
            }

            let is_redirect = is_redirect(status);
            if is_redirect && redirect == RedirectMode::Error {
                return blocked("the response is a redirect");
            }
            if is_redirect && redirect == RedirectMode::Manual {
                return Ok(opaque(ResponseKind::OpaqueRedirect));
            }
            let previous = request.url.origin();
            if follow_redirect(&mut request, status, response.headers())? {
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return blocked("there are too many redirects");
                }
                let url = &request.url;
                let has_userinfo = !url.username().is_empty() || url.password().is_some();
                if mode == RequestMode::Cors
                    && has_userinfo
                    && (is_cross_origin || url.origin() != origin)
                {
                    return blocked("a redirect to another origin has credentials in its URL");
                }
                is_tainted |= !is_same_origin && url.origin() != previous;
                continue;
            }

            if is_cross_origin && mode == RequestMode::NoCors {
                return Ok(opaque(ResponseKind::Opaque));
            }
            let kind = if is_cross_origin {
                ResponseKind::Cors
            } else {
                ResponseKind::Basic
            };
            let headers = visible_headers(response.headers(), kind, has_credentials);
            let status_text = status_text(&response);
            let mut url = request.url;
            url.set_fragment(None);
            let response = crate::limit_body(response);
            let body = match body_sink {
                Some(sink) => {
                    crate::spawn(pass_on_body(response, sink, _permit));
                    Bytes::new()
                }
                None => response.bytes().await?,
            };
            return Ok(ScriptResponse {
                kind,
                url: url.into(),
                redirected: redirects > 0,
                status: status.as_u16(),
                status_text,
                headers,
                body,
            });
        }
    }

    /// Ask another origin whether it takes a request, unless any page could make it with a form.
    /// <https://fetch.spec.whatwg.org/#cors-preflight-fetch>
    async fn preflight(
        &self,
        request: &blitz_traits::net::Request,
        origin: &HeaderValue,
        has_credentials: bool,
        is_required: bool,
    ) -> Result<(), ProviderError> {
        let unsafe_headers = unsafe_headers(&request.headers);
        if !is_required && is_safelisted_method(&request.method) && unsafe_headers.is_empty() {
            return Ok(());
        }
        let mut builder = self
            .anonymous
            .request(Method::OPTIONS, request.url.clone())
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "*/*")
            .header(header::ORIGIN, origin.clone())
            .header(
                header::ACCESS_CONTROL_REQUEST_METHOD,
                request.method.as_str(),
            );
        if !unsafe_headers.is_empty() {
            let names = unsafe_headers.join(",");
            builder = builder.header(header::ACCESS_CONTROL_REQUEST_HEADERS, names);
        }
        let response = builder.send().await?;
        check_access(response.headers(), origin, has_credentials)?;
        if !response.status().is_success() {
            return blocked("the other origin refused the preflight request");
        }

        let methods = list(response.headers(), &header::ACCESS_CONTROL_ALLOW_METHODS);
        let allows = |allowed: &str| {
            allowed == request.method.as_str() || (allowed == "*" && !has_credentials)
        };
        if !is_safelisted_method(&request.method) && !methods.iter().any(|m| allows(m)) {
            return blocked("the other origin doesn't allow the method");
        }
        let allowed = list(response.headers(), &header::ACCESS_CONTROL_ALLOW_HEADERS);
        let allows_any = !has_credentials && allowed.iter().any(|name| name == "*");
        for name in unsafe_headers {
            // `*` doesn't stand for `Authorization`
            let is_allowed = (allows_any && name != "authorization")
                || allowed
                    .iter()
                    .any(|other| other.eq_ignore_ascii_case(&name));
            if !is_allowed {
                return blocked(&format!("the other origin doesn't allow the header {name}"));
            }
        }
        Ok(())
    }
}

#[cfg(not(feature = "cache"))]
impl ScriptClients {
    #[allow(dead_code, reason = "there is nothing to clear")]
    pub async fn clear_cache(&self) {}
}

/// Give `sink` the parts of the body as they arrive.
async fn pass_on_body(
    mut response: reqwest::Response,
    sink: BodySink,
    _permit: tokio::sync::OwnedSemaphorePermit,
) {
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if !sink.send(BodyPart::Data(chunk)) {
                    return;
                }
            }
            Ok(None) => break,
            Err(error) => {
                sink.send(BodyPart::Error(error.to_string()));
                return;
            }
        }
    }
    sink.send(BodyPart::End);
}

pub(crate) fn blocked<T>(reason: &str) -> Result<T, ProviderError> {
    Err(ProviderError::Blocked(reason.to_string()))
}

fn opaque(kind: ResponseKind) -> ScriptResponse {
    ScriptResponse {
        kind,
        url: String::new(),
        redirected: false,
        status: 0,
        status_text: String::new(),
        headers: HeaderMap::new(),
        body: Bytes::new(),
    }
}

/// What an HTTP/1 server calls the status. Later versions don't have this any more.
fn status_text(response: &reqwest::Response) -> String {
    if response.version() >= reqwest::Version::HTTP_2 {
        return String::new();
    }
    match response.extensions().get::<hyper::ext::ReasonPhrase>() {
        Some(reason) => reason
            .as_bytes()
            .iter()
            .map(|byte| char::from(*byte))
            .collect(),
        None => response
            .status()
            .canonical_reason()
            .unwrap_or_default()
            .to_string(),
    }
}

/// Whether scripts of `origin` may make a request to `url` at all
pub(crate) fn check_url(url: &Url, origin: &Origin) -> Result<(), ProviderError> {
    if !matches!(url.scheme(), "http" | "https") {
        return blocked("the URL is not an HTTP URL");
    }
    if url.port().is_some_and(|port| BAD_PORTS.contains(&port)) {
        return blocked("the port is blocked");
    }
    let is_secure_document = matches!(origin, Origin::Tuple(scheme, ..) if scheme == "https");
    let is_local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        None => false,
    };
    if is_secure_document && url.scheme() == "http" && !is_local {
        return blocked("an HTTPS page can't load HTTP URLs");
    }
    Ok(())
}

/// <https://fetch.spec.whatwg.org/#concept-cors-check>
fn check_access(
    headers: &HeaderMap,
    origin: &HeaderValue,
    has_credentials: bool,
) -> Result<(), ProviderError> {
    // More than one value is no valid permission.
    let mut allowed = headers.get_all(header::ACCESS_CONTROL_ALLOW_ORIGIN).iter();
    let (Some(allowed), None) = (allowed.next(), allowed.next()) else {
        return blocked("the other origin doesn't allow access");
    };
    if allowed == "*" && !has_credentials {
        return Ok(());
    }
    if allowed != origin {
        return blocked("the other origin doesn't allow access");
    }
    let credentials = headers.get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS);
    if has_credentials && credentials.is_none_or(|value| value != "true") {
        return blocked("the other origin doesn't allow access with credentials");
    }
    Ok(())
}

fn is_safelisted_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::POST)
}

/// The names of headers that another origin has to allow, in order
/// <https://fetch.spec.whatwg.org/#cors-unsafe-request-header-names>
fn unsafe_headers(headers: &HeaderMap) -> Vec<String> {
    let mut safe_len = 0;
    let mut safe = Vec::new();
    let mut names = Vec::new();
    for (name, value) in headers {
        if is_safelisted_header(name, value.as_bytes()) {
            safe.push(name.as_str().to_string());
            safe_len += value.len();
        } else {
            names.push(name.as_str().to_string());
        }
    }
    if safe_len > 1024 {
        names.append(&mut safe);
    }
    names.sort_unstable();
    names.dedup();
    names
}

fn is_safelisted_header(name: &HeaderName, value: &[u8]) -> bool {
    let is_unsafe_byte =
        |byte: &u8| (*byte < 0x20 && *byte != b'\t') || b"\"():<>?@[\\]{}\x7f".contains(byte);
    if value.len() > 128 {
        return false;
    }
    match *name {
        header::ACCEPT => !value.iter().any(is_unsafe_byte),
        header::ACCEPT_LANGUAGE | header::CONTENT_LANGUAGE => value
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b" *,-.;=".contains(byte)),
        header::CONTENT_TYPE => {
            let essence = value.split(|byte| *byte == b';').next().unwrap_or_default();
            let essence = essence.trim_ascii().to_ascii_lowercase();
            let is_form = [
                "application/x-www-form-urlencoded",
                "multipart/form-data",
                "text/plain",
            ]
            .iter()
            .any(|allowed| allowed.as_bytes() == essence);
            is_form && !value.iter().any(is_unsafe_byte)
        }
        _ => false,
    }
}

/// The items of a header with a list
fn list(headers: &HeaderMap, name: &HeaderName) -> Vec<String> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn visible_headers(headers: &HeaderMap, kind: ResponseKind, has_credentials: bool) -> HeaderMap {
    let exposed = list(headers, &header::ACCESS_CONTROL_EXPOSE_HEADERS);
    let exposes_all = !has_credentials && exposed.iter().any(|name| name == "*");
    headers
        .iter()
        .filter(|(name, _)| {
            **name != header::SET_COOKIE
                && name.as_str() != "set-cookie2"
                && (kind == ResponseKind::Basic
                    || exposes_all
                    || SAFELISTED_RESPONSE_HEADERS.contains(name)
                    || exposed
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(name.as_str())))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;
