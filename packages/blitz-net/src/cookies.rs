//! The cookies of all requests, which scripts can have access to as well.
//!
//! This follows [RFC 6265bis](https://httpwg.org/http-extensions/draft-ietf-httpbis-rfc6265bis.html)
//! where it protects cookies from other sites, insecure connections and scripts.

use std::collections::HashSet;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use blitz_traits::net::http::{HeaderValue, request::Parts};
use blitz_traits::net::{Method, Origin, Request, RequestSource, Url};
use cookie::SameSite;
use cookie::time::{Duration, OffsetDateTime};
use cookie_store::{Cookie, CookieDomain, CookieExpiration, CookieStore, RawCookie};
use tokio::sync::watch;
use url::Host;

/// The most bytes that the name and value of a cookie can have together
const MAX_COOKIE_SIZE: usize = 4096;
/// The most bytes that the value of an attribute can have
const MAX_ATTRIBUTE_SIZE: usize = 1024;
/// The most cookies that the domains of a site can have together
const MAX_COOKIES_PER_SITE: usize = 180;
const MAX_COOKIES: usize = 3000;
/// How long a cookie can be kept without being set again
const MAX_LIFETIME: Duration = Duration::days(400);

/// Which cookies a request can have, and its response can set
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Access {
    /// It comes from the same site or the user.
    SameSite,
    /// A page of another site opens one of this site.
    CrossSiteNavigation {
        /// Whether the request can't change anything, which is why `SameSite=Lax` lets it through
        is_safe: bool,
        from: String,
    },
    /// A page of another site needs something, or has one of this site in a frame.
    CrossSite { from: String },
}

impl Access {
    /// `script_origin` is the one of the script that makes the request, if any.
    pub fn new(request: &Request, script_origin: Option<&Origin>) -> Self {
        let target = request.url.origin();
        let is_foreign = |origin: &&Origin| !is_same_site(origin, &target);
        if let Some(origin) = script_origin.filter(is_foreign) {
            let from = site_name(origin);
            return Self::CrossSite { from };
        }
        match &request.source {
            RequestSource::User => Self::SameSite,
            RequestSource::Document(origins) => match origins.iter().find(is_foreign) {
                Some(origin) => Self::CrossSite {
                    from: site_name(origin),
                },
                None => Self::SameSite,
            },
            RequestSource::Navigation(origin) if is_foreign(&origin) => Self::CrossSiteNavigation {
                is_safe: matches!(request.method, Method::GET | Method::HEAD),
                from: site_name(origin),
            },
            RequestSource::Navigation(_) => Self::SameSite,
        }
    }

    /// Whether `cookie` is sent. Without `SameSite` it is treated like `Lax`.
    fn allows(&self, cookie: &Cookie<'_>) -> bool {
        match self {
            Self::SameSite => true,
            _ if cookie.same_site() == Some(SameSite::None) => true,
            Self::CrossSiteNavigation { is_safe, .. } => {
                *is_safe && cookie.same_site() != Some(SameSite::Strict)
            }
            Self::CrossSite { .. } => false,
        }
    }
}

tokio::task_local! {
    /// The HTTP client only tells the URL when it asks for cookies. This has the rest.
    static ACCESS: Access;
}

/// Let the HTTP client know which cookies `request` can have.
pub(crate) fn with_access<F: Future>(
    access: Access,
    request: F,
) -> impl Future<Output = F::Output> {
    ACCESS.scope(access, request)
}

/// The access of the request that is being made. If something makes one without telling, that
/// counts as cross-site.
fn current_access() -> Access {
    ACCESS
        .try_with(Access::clone)
        .unwrap_or_else(|_| Access::CrossSite {
            from: "null".to_string(),
        })
}

/// Responses for other sites are kept apart from those for the same one, and from each other.
/// This also prevents sites from finding out what others have loaded.
#[cfg_attr(not(feature = "cache"), allow(dead_code))]
pub(crate) fn cache_key(request: &Parts) -> String {
    let key = format!("{}:{}", request.method, request.uri);
    match current_access() {
        Access::SameSite => key,
        Access::CrossSiteNavigation { from, .. } => format!("{from} opens {key}"),
        Access::CrossSite { from } => format!("{from} loads {key}"),
    }
}

/// <https://html.spec.whatwg.org/#same-site>
fn is_same_site(a: &Origin, b: &Origin) -> bool {
    match (a, b) {
        (Origin::Tuple(scheme_a, host_a, _), Origin::Tuple(scheme_b, host_b, _)) => {
            scheme_a == scheme_b && {
                let (host_a, host_b) = (host_a.to_string(), host_b.to_string());
                site_of(&host_a) == site_of(&host_b)
            }
        }
        _ => false,
    }
}

fn site_name(origin: &Origin) -> String {
    match origin {
        Origin::Tuple(scheme, host, _) => {
            let host = host.to_string();
            format!("{scheme}://{}", site_of(&host))
        }
        Origin::Opaque(_) => "null".to_string(),
    }
}

/// Who sets a cookie
#[derive(Clone, Copy, PartialEq)]
enum Source<'a> {
    Response(&'a Access),
    Script,
    /// [`CookieJar::restore`]
    Saved,
}

/// Keeps cookies in memory, for all requests of a [`Provider`](crate::Provider).
#[derive(Default)]
pub struct CookieJar {
    store: RwLock<CookieStore>,
    changes: watch::Sender<()>,
}

impl CookieJar {
    /// The cookies that scripts of a page at `url` can read, like `a=1; b=2`. Those with
    /// `HttpOnly` are left out.
    pub fn script_cookies(&self, url: &Url) -> String {
        self.cookies_for(url, Source::Script)
    }

    /// Set a cookie for a script of a page at `url`. Invalid ones are ignored, as are those that
    /// a script may not set. `cookie` has the syntax of a `Set-Cookie` header.
    pub fn set_script_cookie(&self, url: &Url, cookie: &str) {
        self.set(url, cookie, Source::Script);
    }

    /// Forget all cookies.
    pub fn clear(&self) {
        self.write().clear();
        self.changes.send_replace(());
    }

    /// How many cookies there are, and how many sites have some
    pub fn count(&self) -> (usize, usize) {
        let store = self.read();
        let domains: Vec<&str> = store
            .iter_unexpired()
            .filter_map(|cookie| domain_of(cookie))
            .collect();
        let sites: HashSet<&str> = domains.iter().map(|domain| site_of(domain)).collect();
        (domains.len(), sites.len())
    }

    /// Get to know when cookies have changed. This includes those that aren't saved.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    /// The cookies that outlast the session, for [`Self::restore`]. These are secrets, which only
    /// the user may be able to read.
    ///
    /// Each line has a host, and a cookie of it in the syntax of a `Set-Cookie` header.
    pub fn save(&self) -> String {
        let mut saved = String::new();
        for cookie in self.read().iter_unexpired() {
            let CookieExpiration::AtUtc(expires) = cookie.expires else {
                continue;
            };
            let Some(domain) = domain_of(cookie) else {
                continue;
            };
            // Lifetimes that count from when a cookie has been set would start again.
            let mut header: RawCookie<'_> = (**cookie).clone();
            header.set_max_age(None);
            header.set_expires(expires);
            header.set_path(String::from(&cookie.path));
            match &cookie.domain {
                CookieDomain::Suffix(domain) => header.set_domain(domain.clone()),
                _ => header.unset_domain(),
            }
            saved.push_str(&format!("{domain}\t{header}\n"));
        }
        saved
    }

    /// Add the cookies from [`Self::save`]. All rules apply again, so what isn't valid or has
    /// expired is left out.
    pub fn restore(&self, saved: &str) {
        for line in saved.lines().take(MAX_COOKIES) {
            let Some((domain, cookie)) = line.split_once('\t') else {
                continue;
            };
            let url = Url::parse(&format!("https://{domain}/"));
            // Nothing but a host may be in the URL.
            if let Some(url) = url.ok().filter(|url| url.host_str() == Some(domain)) {
                self.set(&url, cookie, Source::Saved);
            }
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, CookieStore> {
        self.store.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, CookieStore> {
        self.store.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn cookies_for(&self, url: &Url, source: Source<'_>) -> String {
        if !matches!(url.scheme(), "http" | "https") {
            return String::new();
        }
        let store = self.read();
        let mut cookies = store.matches(url);
        match source {
            Source::Script => cookies.retain(|cookie| cookie.http_only() != Some(true)),
            Source::Response(access) => cookies.retain(|cookie| access.allows(cookie)),
            Source::Saved => {}
        }
        // Those with longer paths have to come first. The names make the order predictable.
        cookies.sort_by_key(|cookie| {
            let path: &str = cookie.path.as_ref();
            (std::cmp::Reverse(path.len()), cookie.name())
        });
        let pairs = cookies.iter().map(|cookie| cookie.name_value());
        let pairs: Vec<String> = pairs
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        pairs.join("; ")
    }

    /// Returns `None` if the cookie is refused.
    fn set(&self, url: &Url, cookie: &str, source: Source<'_>) -> Option<()> {
        if !matches!(url.scheme(), "http" | "https") || cookie.contains(is_forbidden) {
            return None;
        }
        let mut cookie = RawCookie::parse(cookie).ok()?.into_owned();
        let is_too_long = |value: Option<&str>| value.is_some_and(|v| v.len() > MAX_ATTRIBUTE_SIZE);
        if cookie.name().len() + cookie.value().len() > MAX_COOKIE_SIZE
            || is_too_long(cookie.domain())
            || is_too_long(cookie.path())
        {
            return None;
        }
        if source == Source::Script && cookie.http_only() == Some(true) {
            return None;
        }
        // The library that decides what is sent takes these for secure, too.
        let is_secure_url = url.scheme() == "https" || is_loopback(url);
        let is_secure = cookie.secure() == Some(true);
        if is_secure && !is_secure_url {
            return None;
        }

        if cookie.same_site() == Some(SameSite::None) {
            if !is_secure {
                return None;
            }
        } else if matches!(source, Source::Response(Access::CrossSite { .. })) {
            // It wouldn't be sent there either.
            return None;
        }

        // Servers rely on these names to know that nobody else has set the cookie.
        let name = cookie.name().to_ascii_lowercase();
        let is_host_cookie = name.starts_with("__host-");
        if (is_host_cookie || name.starts_with("__secure-")) && !is_secure
            || is_host_cookie && (cookie.domain().is_some() || cookie.path() != Some("/"))
        {
            return None;
        }

        if let Some(domain) = cookie.domain().filter(|domain| !domain.is_empty()) {
            let domain = Host::parse(domain.trim_start_matches('.'))
                .ok()?
                .to_string();
            if is_public_suffix(&domain) {
                // It would be sent to unrelated sites.
                if url.host_str() != Some(&domain) {
                    return None;
                }
                cookie.unset_domain();
            } else {
                cookie.set_domain(domain);
            }
        }

        let mut cookie = Cookie::try_from_raw_cookie(&cookie, url).ok()?.into_owned();
        if let CookieExpiration::AtUtc(expires) = &mut cookie.expires {
            *expires = (*expires).min(OffsetDateTime::now_utc() + MAX_LIFETIME);
        }
        let domain = domain_of(&cookie)?.to_string();
        let path: &str = cookie.path.as_ref();
        let mut store = self.write();
        let is_new = match store.get_any(&domain, path, cookie.name()) {
            Some(old) if source == Source::Script && old.http_only() == Some(true) => return None,
            old => old.is_none(),
        };
        // An insecure page can't replace or hide what a secure one has set.
        if !is_secure_url
            && store.iter_unexpired().any(|old| {
                old.secure() == Some(true)
                    && old.name() == cookie.name()
                    && domain_of(old).is_some_and(|old| is_related(old, &domain))
                    && path_matches(path, old.path.as_ref())
            })
        {
            return None;
        }

        // Those that have been saved were within the limits.
        if is_new && source != Source::Saved && !make_room(&mut store, &domain) {
            return None;
        }
        store.insert(cookie, url).ok()?;
        drop(store);
        self.changes.send_replace(());
        Some(())
    }
}

impl reqwest::cookie::CookieStore for CookieJar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let access = current_access();
        for header in headers {
            if let Ok(cookie) = std::str::from_utf8(header.as_bytes()) {
                self.set(url, cookie, Source::Response(&access));
            }
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let cookies = self.cookies_for(url, Source::Response(&current_access()));
        let header = (!cookies.is_empty()).then(|| HeaderValue::from_bytes(cookies.as_bytes()));
        header.and_then(Result::ok)
    }
}

/// Whether a cookie with this character is refused
fn is_forbidden(c: char) -> bool {
    c.is_ascii_control() && c != '\t'
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether anyone can register names in this domain, like in `com` and `co.uk`
fn is_public_suffix(domain: &str) -> bool {
    !is_ip_address(domain) && psl::suffix_str(domain).is_none_or(|suffix| suffix == domain)
}

fn is_ip_address(host: &str) -> bool {
    matches!(Host::parse(host), Ok(Host::Ipv4(_) | Host::Ipv6(_)))
}

/// The domain that someone has registered, which the given one belongs to
fn site_of(domain: &str) -> &str {
    if is_ip_address(domain) {
        return domain;
    }
    psl::domain_str(domain).unwrap_or(domain)
}

fn domain_of<'a>(cookie: &'a Cookie<'_>) -> Option<&'a str> {
    match &cookie.domain {
        CookieDomain::HostOnly(domain) | CookieDomain::Suffix(domain) => Some(domain),
        _ => None,
    }
}

/// Whether one of the domains is the other one or in it
fn is_related(a: &str, b: &str) -> bool {
    let is_in = |a: &str, b: &str| a.strip_suffix(b).is_some_and(|rest| rest.ends_with('.'));
    a == b || is_in(a, b) || is_in(b, a)
}

/// Whether a cookie with the path `cookie_path` is sent to `path`
fn path_matches(path: &str, cookie_path: &str) -> bool {
    path.strip_prefix(cookie_path)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || cookie_path.ends_with('/'))
}

/// Make sure that there can be another cookie for `domain`. Returns `false` if its site has too
/// many of them, none of which is removed: otherwise, any subdomain could get rid of the cookies
/// of the others.
fn make_room(store: &mut CookieStore, domain: &str) -> bool {
    let count_of_site = |store: &CookieStore, site: &str| {
        let domains = store.iter_any().filter_map(|cookie| domain_of(cookie));
        domains.filter(|domain| site_of(domain) == site).count()
    };
    // Finding the site of a domain takes longer than counting.
    let total = store.iter_any().count();
    if total < MAX_COOKIES_PER_SITE {
        return true;
    }

    let site = site_of(domain);
    if total < MAX_COOKIES && count_of_site(store, site) < MAX_COOKIES_PER_SITE {
        return true;
    }
    remove_cookies(store, |cookie| cookie.is_expired());
    if count_of_site(store, site) >= MAX_COOKIES_PER_SITE {
        return false;
    }
    if store.iter_any().count() >= MAX_COOKIES {
        // Whoever has the most of them has to give way.
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for domain in store.iter_any().filter_map(|cookie| domain_of(cookie)) {
            *counts.entry(site_of(domain).to_string()).or_default() += 1;
        }
        let busiest = counts.into_iter().max_by_key(|(_, count)| *count);
        if let Some((busiest, _)) = busiest {
            remove_cookies(store, |cookie| {
                domain_of(cookie).is_some_and(|domain| site_of(domain) == busiest)
            });
        }
    }
    true
}

fn remove_cookies(store: &mut CookieStore, should_remove: impl Fn(&Cookie<'_>) -> bool) {
    let keys: Vec<_> = store
        .iter_any()
        .filter(|cookie| should_remove(cookie))
        .filter_map(|cookie| {
            let path: &str = cookie.path.as_ref();
            let name = cookie.name().to_string();
            Some((domain_of(cookie)?.to_string(), path.to_string(), name))
        })
        .collect();
    for (domain, path, name) in keys {
        store.remove(&domain, &path, &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::cookie::CookieStore as _;

    fn url(url: &str) -> Url {
        url.parse().unwrap()
    }

    fn respond(jar: &CookieJar, from: &str, cookie: &str) {
        respond_to(jar, Access::SameSite, from, cookie);
    }

    fn respond_to(jar: &CookieJar, access: Access, from: &str, cookie: &str) {
        let header = HeaderValue::from_bytes(cookie.as_bytes()).unwrap();
        ACCESS.sync_scope(access, || {
            jar.set_cookies(&mut [&header].into_iter(), &url(from));
        });
    }

    fn sent(jar: &CookieJar, to: &str) -> String {
        sent_with(jar, Access::SameSite, to)
    }

    fn sent_with(jar: &CookieJar, access: Access, to: &str) -> String {
        let header = ACCESS.sync_scope(access, || jar.cookies(&url(to)));
        header.map_or(String::new(), |header| {
            String::from_utf8(header.as_bytes().to_vec()).unwrap()
        })
    }

    #[test]
    fn scripts_and_requests_share_cookies() {
        let jar = CookieJar::default();
        let page = url("https://shop.example.com/cart/view");
        respond(&jar, page.as_str(), "session=1; Path=/; HttpOnly; Secure");
        respond(
            &jar,
            page.as_str(),
            "theme=dark; Path=/; Domain=example.com",
        );
        jar.set_script_cookie(&page, "seen=yes");
        assert_eq!(jar.script_cookies(&page), "seen=yes; theme=dark");
        let all = "seen=yes; session=1; theme=dark";
        assert_eq!(sent(&jar, page.as_str()), all);
        assert_eq!(
            sent(&jar, "https://shop.example.com/"),
            "session=1; theme=dark"
        );
        assert_eq!(sent(&jar, "https://example.com/"), "theme=dark");
        assert_eq!(sent(&jar, "https://example.org/"), "");
        assert_eq!(sent(&jar, "https://notexample.com/"), "");

        jar.set_script_cookie(&page, "theme=; Path=/; Domain=example.com; Max-Age=0");
        assert_eq!(jar.script_cookies(&page), "seen=yes");
        assert_eq!(jar.script_cookies(&url("file:///page")), "");
        jar.clear();
        assert_eq!(sent(&jar, page.as_str()), "");
    }

    #[test]
    fn scripts_cannot_touch_http_only_cookies() {
        let jar = CookieJar::default();
        let page = url("https://example.com/");
        respond(&jar, page.as_str(), "session=1; HttpOnly");
        jar.set_script_cookie(&page, "session=stolen");
        jar.set_script_cookie(&page, "session=; Max-Age=0");
        jar.set_script_cookie(&page, "own=1; HttpOnly");
        assert_eq!(jar.script_cookies(&page), "");
        assert_eq!(sent(&jar, page.as_str()), "session=1");
    }

    #[test]
    fn cookies_are_not_for_public_suffixes() {
        let jar = CookieJar::default();
        for (page, domain) in [
            ("https://evil.co.uk/", "co.uk"),
            ("https://evil.com/", ".com"),
            ("https://evil.github.io/", "github.io"),
            ("https://evil.com/", "example.com"),
            ("https://evil.com/", "deeper.evil.com"),
            ("https://127.0.0.1/", "0.0.1"),
        ] {
            respond(&jar, page, &format!("a=1; Domain={domain}"));
            jar.set_script_cookie(&url(page), &format!("a=1; Domain={domain}"));
            assert_eq!(sent(&jar, page), "", "{page} {domain}");
        }
        // A host that is a suffix itself can have cookies of its own.
        respond(&jar, "https://github.io/", "a=1; Domain=github.io");
        assert_eq!(sent(&jar, "https://github.io/"), "a=1");
        assert_eq!(sent(&jar, "https://evil.github.io/"), "");
        respond(&jar, "http://localhost/", "b=1; Domain=localhost");
        assert_eq!(sent(&jar, "http://localhost:8080/"), "b=1");
        respond(
            &jar,
            "https://www.bücher.example/",
            "c=1; Domain=bücher.example",
        );
        assert_eq!(sent(&jar, "https://xn--bcher-kva.example/"), "c=1");
        respond(&jar, "http://192.168.0.1/", "d=1; Domain=192.168.0.1");
        assert_eq!(sent(&jar, "http://192.168.0.1/"), "d=1");
    }

    #[test]
    fn insecure_pages_cannot_replace_secure_cookies() {
        let jar = CookieJar::default();
        let secure = "https://www.example.com/";
        respond(&jar, secure, "session=1; Secure; Path=/account");
        for cookie in [
            "session=2; Path=/account",
            "session=2; Path=/account/deep",
            "session=2; Path=/account; Domain=example.com",
            "other=1; Secure",
            "__Secure-a=1",
        ] {
            respond(&jar, "http://www.example.com/", cookie);
            jar.set_script_cookie(&url("http://www.example.com/"), cookie);
        }
        assert_eq!(
            sent(&jar, "https://www.example.com/account/deep"),
            "session=1"
        );
        assert_eq!(sent(&jar, "http://www.example.com/account/deep"), "");
        // This one isn't sent along with the other.
        respond(&jar, "http://www.example.com/", "session=2; Path=/accounts");
        assert_eq!(sent(&jar, "http://www.example.com/accounts"), "session=2");
    }

    #[test]
    fn prefixes_are_checked() {
        let jar = CookieJar::default();
        let page = "https://www.example.com/";
        for cookie in [
            "__Host-a=1; Path=/",
            "__Host-a=1; Secure",
            "__host-a=1; Secure; Path=/; Domain=example.com",
            "__Secure-a=1",
        ] {
            respond(&jar, page, cookie);
        }
        assert_eq!(sent(&jar, page), "");
        respond(&jar, page, "__Host-a=1; Secure; Path=/");
        respond(&jar, page, "__Secure-b=1; Secure; Domain=example.com");
        assert_eq!(sent(&jar, page), "__Host-a=1; __Secure-b=1");
    }

    #[test]
    fn invalid_and_excessive_cookies_are_ignored() {
        let jar = CookieJar::default();
        let page = url("https://a.example.com/");
        jar.set_script_cookie(&page, "a=1\r\nX-Injected: 1");
        jar.set_script_cookie(&page, "a=\0");
        jar.set_script_cookie(&page, "");
        jar.set_script_cookie(&page, "=nameless");
        jar.set_script_cookie(&page, &format!("a={}", "x".repeat(MAX_COOKIE_SIZE)));
        assert_eq!(sent(&jar, page.as_str()), "");

        respond(&jar, "https://b.example.com/", "session=1; HttpOnly");
        for i in 0..2 * MAX_COOKIES_PER_SITE {
            jar.set_script_cookie(&page, &format!("a{i}=1; Domain=example.com"));
        }
        assert_eq!(jar.read().iter_any().count(), MAX_COOKIES_PER_SITE);
        let sent_to_b = sent(&jar, "https://b.example.com/");
        assert!(sent_to_b.contains("session=1"));
        // Those that exist can still be changed, and others take the place of expired ones.
        jar.set_script_cookie(&page, "a0=2; Domain=example.com");
        assert!(jar.script_cookies(&page).contains("a0=2"));
        jar.set_script_cookie(&page, "a0=; Domain=example.com; Max-Age=0");
        jar.set_script_cookie(&page, "new=1");
        assert!(jar.script_cookies(&page).contains("new=1"));

        for site in 0..MAX_COOKIES {
            respond(&jar, &format!("https://site{site}.com/"), "a=1");
        }
        assert!(jar.read().iter_any().count() <= MAX_COOKIES);
        assert_eq!(
            sent(&jar, &format!("https://site{}.com/", MAX_COOKIES - 1)),
            "a=1"
        );
    }

    fn access(source: RequestSource, method: Method, to: &str) -> Access {
        let mut request = Request::get(url(to)).with_source(source);
        request.method = method;
        Access::new(&request, None)
    }

    fn page(at: &str) -> Origin {
        url(at).origin()
    }

    #[test]
    fn sites() {
        for (a, b, expected) in [
            (
                "https://a.example.com/",
                "https://b.example.com:8443/",
                true,
            ),
            ("https://example.com/", "http://example.com/", false),
            ("https://a.co.uk/", "https://b.co.uk/", false),
            ("https://a.github.io/", "https://b.github.io/", false),
            ("https://github.io/", "https://a.github.io/", false),
            ("http://127.0.0.1/", "http://127.0.0.1:81/", true),
            ("http://127.0.0.1/", "http://1.0.0.1/", false),
            ("http://localhost/", "http://127.0.0.1/", false),
            ("file:///a", "file:///a", false),
        ] {
            assert_eq!(is_same_site(&page(a), &page(b)), expected, "{a} {b}");
        }
    }

    #[test]
    fn same_site_cookies() {
        const BANK: &str = "https://bank.com/";
        let jar = CookieJar::default();
        for cookie in [
            "strict=1; SameSite=Strict",
            "lax=1; SameSite=Lax",
            "default=1",
            "unknown=1; SameSite=Whatever",
            "none=1; SameSite=None; Secure",
            // This one is refused.
            "insecure=1; SameSite=None",
        ] {
            respond(&jar, BANK, cookie);
        }
        let all = "default=1; lax=1; none=1; strict=1; unknown=1";
        let lax = "default=1; lax=1; none=1; unknown=1";
        let evil = || page("https://evil.com/");
        let own = || page("https://www.bank.com/");
        let document = |origins: &[Origin]| RequestSource::Document(origins.into());
        for (source, method, expected) in [
            (RequestSource::User, Method::GET, all),
            (RequestSource::User, Method::POST, all),
            (document(&[own()]), Method::GET, all),
            (document(&[evil()]), Method::GET, "none=1"),
            // The site itself in a frame of another one
            (document(&[own(), evil()]), Method::GET, "none=1"),
            (document(&[Origin::new_opaque()]), Method::GET, "none=1"),
            (RequestSource::Navigation(own()), Method::POST, all),
            (RequestSource::Navigation(evil()), Method::GET, lax),
            (RequestSource::Navigation(evil()), Method::POST, "none=1"),
            (
                RequestSource::Navigation(page("http://bank.com/")),
                Method::POST,
                "none=1",
            ),
        ] {
            let access = access(source.clone(), method.clone(), BANK);
            assert_eq!(
                sent_with(&jar, access, BANK),
                expected,
                "{source:?} {method}"
            );
        }
        // Without any information
        let header = jar.cookies(&url(BANK)).unwrap();
        assert_eq!(header, "none=1");

        // A script on another site, whatever the request says
        let request = Request::get(url(BANK));
        assert!(matches!(
            Access::new(&request, Some(&evil())),
            Access::CrossSite { .. }
        ));
        assert_eq!(Access::new(&request, Some(&own())), Access::SameSite);
        // Scripts of the site itself have access to all of them.
        assert_eq!(jar.script_cookies(&url(BANK)), all);
    }

    #[test]
    fn other_sites_cannot_have_same_site_cookies_set() {
        let jar = CookieJar::default();
        let to = "https://bank.com/";
        let evil = page("https://evil.com/");
        let embedded = access(
            RequestSource::Document([evil.clone()].into()),
            Method::GET,
            to,
        );
        for cookie in ["a=1", "a=1; SameSite=Lax", "a=1; SameSite=Strict"] {
            respond_to(&jar, embedded.clone(), to, cookie);
        }
        assert_eq!(sent(&jar, to), "");
        respond_to(&jar, embedded, to, "b=1; SameSite=None; Secure");
        // The page has been opened, so it is no different from others.
        let opened = access(RequestSource::Navigation(evil), Method::POST, to);
        respond_to(&jar, opened, to, "c=1; SameSite=Strict");
        assert_eq!(sent(&jar, to), "b=1; c=1");
    }

    #[test]
    fn cache_keys() {
        let (parts, ()) = blitz_traits::net::http::Request::get("https://cdn.com/a")
            .body(())
            .unwrap()
            .into_parts();
        let key = |source| {
            let access = access(source, Method::GET, "https://cdn.com/a");
            ACCESS.sync_scope(access, || cache_key(&parts))
        };
        let from = |at: &str| key(RequestSource::Document([page(at)].into()));
        assert_eq!(key(RequestSource::User), "GET:https://cdn.com/a");
        assert_eq!(from("https://www.cdn.com/"), "GET:https://cdn.com/a");
        assert_eq!(from("https://a.com/"), from("https://www.a.com/"));
        assert_ne!(from("https://a.com/"), from("https://b.com/"));
        assert_ne!(from("https://a.com/"), key(RequestSource::User));
    }

    #[test]
    fn saved_cookies() {
        let jar = CookieJar::default();
        let page = "https://www.example.com/a/b";
        for cookie in [
            "session=1",
            "gone=1; Max-Age=0",
            "login=\"s=1, 2\"; Max-Age=1000; HttpOnly; Secure; SameSite=Strict",
            "wide=ü\tx; Max-Age=1000; Domain=example.com; Path=/",
            "__Host-a=1; Max-Age=1000; Secure; Path=/",
            "open=1; Max-Age=1000; SameSite=None; Secure; Path=/",
        ] {
            respond(&jar, page, cookie);
        }
        respond(&jar, "http://[::1]:8080/", "ip=1; Max-Age=1000");
        respond(&jar, "http://localhost/", "local=1; Max-Age=1000");
        assert_eq!(jar.count(), (7, 3));

        let restored = CookieJar::default();
        restored.restore(&jar.save());
        assert_eq!(restored.count(), (6, 3));
        assert_eq!(
            sent(&restored, page).replace("; ", "\n"),
            "login=\"s=1, 2\"\n__Host-a=1\nopen=1\nwide=ü\tx"
        );
        assert_eq!(sent(&restored, "https://example.com/"), "wide=ü\tx");
        assert_eq!(sent(&restored, "http://[::1]/"), "ip=1");
        // The attributes are still there.
        let cookies = restored.script_cookies(&url(page));
        assert_eq!(cookies, "__Host-a=1; open=1; wide=ü\tx");
        let foreign = Access::CrossSite {
            from: String::new(),
        };
        assert_eq!(sent_with(&restored, foreign, page), "open=1");
        let lifetimes = |jar: &CookieJar| {
            let store = jar.read();
            let cookie = store.get("www.example.com", "/a", "login").unwrap();
            cookie.expires.clone()
        };
        assert_eq!(lifetimes(&restored), lifetimes(&jar));

        restored.clear();
        assert_eq!(restored.save(), "");
    }

    #[test]
    fn lifetimes_are_limited() {
        let jar = CookieJar::default();
        respond(&jar, "https://a.com/", "a=1; Max-Age=99999999999");
        respond(
            &jar,
            "https://a.com/",
            "b=1; Expires=Fri, 31 Dec 9999 23:59:59 GMT",
        );
        let limit = OffsetDateTime::now_utc() + MAX_LIFETIME;
        assert_eq!(jar.count().0, 2);
        assert!(
            jar.read()
                .iter_any()
                .all(|cookie| cookie.expires.expires_by(&limit))
        );
    }

    #[test]
    fn changed_files_do_not_get_around_the_rules() {
        let jar = CookieJar::default();
        jar.restore(concat!(
            "garbage\n\n\t\n",
            "evil.co.uk\ta=1; Domain=co.uk; Max-Age=1000\n",
            "user@a.com\ta=1; Max-Age=1000\n",
            "a.com/path\ta=1; Max-Age=1000\n",
            "a.com:80\ta=1; Max-Age=1000\n",
            "a.com\t__Host-a=1; Domain=a.com; Secure; Max-Age=1000\n",
            "a.com\told=1; Expires=Thu, 01 Jan 2015 00:00:00 GMT\n",
            "a.com\tgood=1; Max-Age=1000\n",
        ));
        assert_eq!(jar.count(), (1, 1));
        assert_eq!(sent(&jar, "https://a.com/"), "good=1");
    }
}
