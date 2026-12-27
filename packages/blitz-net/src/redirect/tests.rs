//! What servers get to see of requests from other sites, through redirects as well.
//!
//! `127.0.0.1` and `localhost` are different sites here.

use super::*;
use crate::script::tests::{Server, header_of};
use crate::{Provider, ProviderError};
use blitz_traits::net::{Bytes, FormData, Origin, RequestSource, Url};

fn origin(url: &str) -> Origin {
    url.parse::<Url>().unwrap().origin()
}

/// The URL of a server under its other name. The path is new each time, because of the cache.
fn on_localhost(server: &Server, path: &str) -> Url {
    let mut url = server.url(path);
    url.set_host(Some("localhost")).unwrap();
    url
}

fn fetch(provider: &Provider, request: Request) -> Result<(String, Bytes), ProviderError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(provider.fetch_async(request))
}

fn post(url: Url, from: RequestSource) -> Request {
    let mut request = Request::get(url).with_source(from);
    request.method = Method::POST;
    request.content_type = Some("application/x-www-form-urlencoded".to_string());
    request.body = Body::Form(FormData(vec![blitz_traits::net::Entry {
        name: "amount".to_string(),
        value: "1".into(),
    }]));
    request
}

fn provider() -> Provider {
    let provider = Provider::new(None);
    for cookie in ["strict=1; SameSite=Strict", "lax=1"] {
        let url = "http://127.0.0.1/".parse().unwrap();
        provider.cookies().set_script_cookie(&url, cookie);
    }
    provider
}

fn cookies(request: &str) -> String {
    header_of(request, "cookie").unwrap_or_default()
}

/// A form of another site can't act in the name of the user.
#[test]
fn forged_requests_have_no_cookies() {
    let bank = Server::new(|_, _, _| "200 OK\r\nCache-Control: no-store".to_string());
    let provider = provider();
    let evil = || RequestSource::Navigation(origin("http://evil.test/"));

    fetch(&provider, post(bank.url("/transfer"), evil())).unwrap();
    let requests = bank.take();
    assert!(requests[0].ends_with("amount=1"), "{requests:?}");
    assert_eq!(cookies(&requests[0]), "");
    let from = header_of(&requests[0], "origin");
    assert_eq!(from.unwrap(), "http://evil.test");

    // The same from the site itself
    let own = RequestSource::Navigation(origin("http://127.0.0.1:1/"));
    fetch(&provider, post(bank.url("/transfer"), own)).unwrap();
    assert_eq!(cookies(&bank.take()[0]), "lax=1; strict=1");

    // A link, an image and the address bar
    let get = |source| {
        let request = Request::get(bank.url("/page")).with_source(source);
        fetch(&provider, request).unwrap();
        let request = bank.take().remove(0);
        assert_eq!(header_of(&request, "origin"), None);
        cookies(&request)
    };
    assert_eq!(get(evil()), "lax=1");
    let page = [origin("http://evil.test/")];
    assert_eq!(get(RequestSource::Document(page.into())), "");
    assert_eq!(get(RequestSource::User), "lax=1; strict=1");
}

/// The way of many logins: another site gets a form, and sends the user back.
#[test]
fn each_redirect_is_decided_on_its_own() {
    let site = Server::new(|_, _, _| "200 OK\r\nCache-Control: no-store".to_string());
    let callback = site.url("/callback").to_string();
    let login = Server::new(move |_, path, _| {
        let status = &path[1..];
        format!(
            "{status} Go\r\nLocation: {callback}\r\nCache-Control: no-store\r\nSet-Cookie: login=1; SameSite=Strict"
        )
    });
    let provider = provider();
    let form = |status: &str| {
        let url = on_localhost(&login, &format!("/{status}"));
        post(url.clone(), RequestSource::Navigation(url.origin()))
    };

    let (url, _) = fetch(&provider, form("302")).unwrap();
    assert_eq!(url, site.url("/callback").to_string());
    let requests = site.take();
    assert!(requests[0].starts_with("GET /callback "), "{requests:?}");
    assert_eq!(cookies(&requests[0]), "lax=1");
    assert_eq!(header_of(&requests[0], "content-type"), None);
    assert_eq!(cookies(&login.take()[0]), "");

    // This passes the form on, which `Lax` doesn't allow.
    fetch(&provider, form("307")).unwrap();
    let requests = site.take();
    assert!(requests[0].starts_with("POST /callback "), "{requests:?}");
    assert!(requests[0].ends_with("amount=1"));
    assert_eq!(cookies(&requests[0]), "");
    // The cookie of the first response is there now.
    assert_eq!(cookies(&login.take()[0]), "login=1");
}

#[test]
fn origins_are_hidden_after_a_detour() {
    let site = Server::new(|_, _, _| "200 OK\r\nCache-Control: no-store".to_string());
    let target = site.url("/").to_string();
    let other = Server::new(move |_, _, _| {
        format!("307 Go\r\nLocation: {target}\r\nCache-Control: no-store")
    });
    let source = RequestSource::Navigation(origin("http://page.test/"));
    fetch(&provider(), post(on_localhost(&other, "/"), source)).unwrap();
    let requests = other.take();
    assert_eq!(
        header_of(&requests[0], "origin").unwrap(),
        "http://page.test"
    );
    assert_eq!(header_of(&site.take()[0], "origin").unwrap(), "null");
}

#[test]
fn bad_redirects() {
    let server = Server::new(|_, path, _| {
        let location = match path {
            "/loop" => "/loop",
            "/file" => "file:///etc/passwd",
            "/data" => "data:text/html,hi",
            _ => "http://",
        };
        format!("302 Go\r\nLocation: {location}\r\nCache-Control: no-store")
    });
    for path in ["/loop", "/file", "/data", "/invalid"] {
        let result = fetch(&provider(), Request::get(server.url(path)));
        assert!(matches!(result, Err(ProviderError::Blocked(_))), "{path}");
    }
}
