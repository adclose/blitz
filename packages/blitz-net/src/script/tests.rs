use super::*;
use blitz_traits::net::Request;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// A server that remembers the requests, and answers with what `respond` gives for the method,
/// the path and all the headers
pub(crate) struct Server {
    pub origin: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub fn new(respond: impl Fn(&str, &str, &str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                while reader.read_line(&mut request).unwrap_or(0) > 2 {}
                let request = request.trim_end().to_string();
                let len = header_of(&request, "content-length");
                let mut body = vec![0; len.map_or(0, |len| len.parse().unwrap())];
                reader.read_exact(&mut body).unwrap();
                let mut parts = request.split(' ');
                let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
                let head = respond(method, path, &request);
                let entry = format!("{request}\r\n\r\n{}", String::from_utf8_lossy(&body));
                log.lock().unwrap().push(entry);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret"
                );
            }
        });
        Self { origin, requests }
    }

    pub fn url(&self, path: &str) -> Url {
        format!("{}{path}", self.origin).parse().unwrap()
    }

    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

pub(crate) fn header_of(request: &str, name: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

fn clients() -> ScriptClients {
    // The cache would be on disk, and `may_use_cache` is false here.
    #[cfg(feature = "cookies")]
    let jar = Arc::new(crate::CookieJar::default());
    // Cookies don't depend on the port.
    #[cfg(feature = "cookies")]
    jar.set_script_cookie(&"http://127.0.0.1/".parse().unwrap(), "session=1");
    ScriptClients::new(
        #[cfg(feature = "cookies")]
        jar,
    )
}

fn request(origin: &str, url: Url) -> ScriptRequest {
    ScriptRequest {
        request: Request::get(url),
        origin: origin.parse::<Url>().unwrap().origin(),
        mode: RequestMode::Cors,
        credentials: CredentialsMode::SameOrigin,
        redirect: RedirectMode::Follow,
        may_use_cache: false,
        needs_preflight: false,
        body_sink: None,
    }
}

fn fetch(request: ScriptRequest) -> Result<ScriptResponse, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(clients().fetch(request, HostLimits::default()))
        .map_err(|error| error.to_string())
}

const PAGE: &str = "http://page.test";

/// A server for which `headers` are part of every response
fn server_with(headers: &'static str) -> Server {
    Server::new(move |_, _, _| format!("200 Fine\r\n{headers}X-Private: 1\r\nSet-Cookie: a=b"))
}

#[test]
fn same_origin() {
    let server = server_with("");
    let response = fetch(request(&server.origin, server.url("/a"))).unwrap();
    assert_eq!(response.kind, ResponseKind::Basic);
    assert_eq!(response.body, "secret");
    assert_eq!(response.status_text, "Fine");
    assert!(response.headers.contains_key("x-private"));
    assert!(!response.headers.contains_key("set-cookie"));
    let requests = server.take();
    assert_eq!(header_of(&requests[0], "origin"), None);
    #[cfg(feature = "cookies")]
    assert_eq!(header_of(&requests[0], "cookie").unwrap(), "session=1");
}

#[test]
fn other_origins_have_to_allow_access() {
    for (headers, credentials, is_allowed) in [
        ("", CredentialsMode::SameOrigin, false),
        (
            "Access-Control-Allow-Origin: *\r\n",
            CredentialsMode::SameOrigin,
            true,
        ),
        (
            "Access-Control-Allow-Origin: http://page.test\r\n",
            CredentialsMode::SameOrigin,
            true,
        ),
        (
            "Access-Control-Allow-Origin: http://page.test:81\r\n",
            CredentialsMode::Omit,
            false,
        ),
        (
            "Access-Control-Allow-Origin: http://page.test, *\r\n",
            CredentialsMode::Omit,
            false,
        ),
        (
            "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Origin: *\r\n",
            CredentialsMode::Omit,
            false,
        ),
        (
            "Access-Control-Allow-Origin: null\r\n",
            CredentialsMode::Omit,
            false,
        ),
        // Stricter with credentials
        (
            "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Credentials: true\r\n",
            CredentialsMode::Include,
            false,
        ),
        (
            "Access-Control-Allow-Origin: http://page.test\r\n",
            CredentialsMode::Include,
            false,
        ),
        (
            "Access-Control-Allow-Origin: http://page.test\r\nAccess-Control-Allow-Credentials: true\r\n",
            CredentialsMode::Include,
            true,
        ),
    ] {
        let server = server_with(headers);
        let request = ScriptRequest {
            credentials,
            ..request(PAGE, server.url("/"))
        };
        let result = fetch(request);
        assert_eq!(result.is_ok(), is_allowed, "{headers} {result:?}");
        if let Ok(response) = result {
            assert_eq!(response.kind, ResponseKind::Cors);
            assert!(!response.headers.contains_key("x-private"));
        }
        let requests = server.take();
        assert_eq!(header_of(&requests[0], "origin").unwrap(), PAGE);
        assert_eq!(header_of(&requests[0], "cookie"), None);
    }
}

#[test]
fn exposed_headers() {
    let names = |headers, credentials| {
        let server = server_with(headers);
        let request = ScriptRequest {
            credentials,
            ..request(PAGE, server.url("/"))
        };
        let response = fetch(request).unwrap();
        assert!(!response.headers.contains_key("set-cookie"));
        response.headers.contains_key("x-private")
    };
    assert!(names(
        "Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: x-other, X-Private, set-cookie\r\n",
        CredentialsMode::Omit
    ));
    assert!(names(
        "Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: *\r\n",
        CredentialsMode::Omit
    ));
    assert!(!names(
        "Access-Control-Allow-Origin: http://page.test\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Expose-Headers: *\r\n",
        CredentialsMode::Include
    ));
}

#[test]
fn preflight() {
    let send = |allow: &'static str, method: Method, name: &'static str, value: &str| {
        let server = Server::new(move |method, _, _| {
            let allow = if method == "OPTIONS" { allow } else { "" };
            format!("200 OK\r\n{allow}Access-Control-Allow-Origin: *")
        });
        let mut request = request(PAGE, server.url("/"));
        request.request.method = method;
        request.request.body = Body::Bytes("body".into());
        let value = HeaderValue::from_str(value).unwrap();
        request
            .request
            .headers
            .insert(HeaderName::from_static(name), value);
        (fetch(request).is_ok(), server.take())
    };

    // What forms can do as well needs none.
    let (is_ok, requests) = send("", Method::POST, "content-type", "text/plain;charset=UTF-8");
    assert!(is_ok);
    assert_eq!(requests.len(), 1);
    assert!(requests[0].ends_with("\r\n\r\nbody"));

    // Otherwise the request isn't sent without permission.
    let (is_ok, requests) = send("", Method::POST, "content-type", "application/json");
    assert!(!is_ok);
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("OPTIONS / "));
    let requested = header_of(&requests[0], "access-control-request-headers");
    assert_eq!(requested.unwrap(), "content-type");
    assert_eq!(header_of(&requests[0], "cookie"), None);

    let (is_ok, requests) = send("", Method::DELETE, "accept", "*/*");
    assert!(!is_ok && requests.len() == 1);

    let server = server_with("Access-Control-Allow-Origin: *\r\n");
    let mut request = request(PAGE, server.url("/"));
    request.needs_preflight = true;
    assert!(fetch(request).is_ok());
    let requests = server.take();
    assert!(requests[0].starts_with("OPTIONS ") && requests[1].starts_with("GET "));

    const ALLOW: &str = "Access-Control-Allow-Methods: PUT, DELETE\r\nAccess-Control-Allow-Headers: Content-Type, x-a\r\n";
    let (is_ok, requests) = send(ALLOW, Method::DELETE, "x-a", "1");
    assert!(is_ok);
    assert!(requests[1].starts_with("DELETE / "));
    assert!(!send(ALLOW, Method::PATCH, "x-a", "1").0);
    assert!(!send(ALLOW, Method::PUT, "x-b", "1").0);

    const ANY: &str = "Access-Control-Allow-Methods: *\r\nAccess-Control-Allow-Headers: *\r\n";
    assert!(send(ANY, Method::PUT, "x-b", "1").0);
    assert!(!send(ANY, Method::PUT, "authorization", "1").0);
}

#[test]
fn redirects() {
    // Another origin that allows access only if it is asked by the page itself
    let other = Server::new(|_, _, request| {
        let origin = header_of(request, "origin").unwrap_or_default();
        format!("200 OK\r\nAccess-Control-Allow-Origin: http://page.test\r\nX-Origin: {origin}")
    });
    let target = other.url("/target").to_string();
    let first = Server::new(move |_, path, _| {
        let target = match path {
            "/out" => target.clone(),
            "/loop" => "/loop".to_string(),
            "/file" => "file:///etc/passwd".to_string(),
            _ => return "200 OK\r\nX-Private: 1".to_string(),
        };
        format!("302 Found\r\nAccess-Control-Allow-Origin: *\r\nLocation: {target}")
    });

    // From the page's own origin to another, which refuses it
    let mut leaving = request(&first.origin, first.url("/out"));
    leaving.request.method = Method::POST;
    let mut same_origin_only = leaving.clone();
    leaving
        .request
        .headers
        .insert("authorization", HeaderValue::from_static("mine"));
    assert!(fetch(leaving).is_err());
    let requests = other.take();
    assert!(requests[0].starts_with("GET /target "), "{requests:?}");
    assert_eq!(header_of(&requests[0], "authorization"), None);
    assert_eq!(header_of(&requests[0], "cookie"), None);
    assert_eq!(header_of(&requests[0], "origin").unwrap(), first.origin);

    same_origin_only.mode = RequestMode::SameOrigin;
    assert!(fetch(same_origin_only).is_err());
    assert!(other.take().is_empty());

    // From another origin to a third one, which can't tell any more who asks
    assert!(fetch(request(PAGE, first.url("/out"))).is_err());
    let requests = other.take();
    assert_eq!(header_of(&requests[0], "origin").unwrap(), "null");

    for path in ["/loop", "/file"] {
        assert!(fetch(request(&first.origin, first.url(path))).is_err());
    }
    let with_redirect = |redirect| ScriptRequest {
        redirect,
        ..request(&first.origin, first.url("/out"))
    };
    assert!(fetch(with_redirect(RedirectMode::Error)).is_err());
    let response = fetch(with_redirect(RedirectMode::Manual)).unwrap();
    assert_eq!(response.kind, ResponseKind::OpaqueRedirect);
    assert!(response.headers.is_empty() && response.body.is_empty());
    assert!(other.take().is_empty());
}

#[test]
fn no_cors_reveals_nothing() {
    let server = server_with("");
    let mut opaque = request(PAGE, server.url("/"));
    opaque.mode = RequestMode::NoCors;
    let response = fetch(opaque.clone()).unwrap();
    assert_eq!(response.kind, ResponseKind::Opaque);
    assert_eq!((response.status, response.url.as_str()), (0, ""));
    assert!(response.headers.is_empty() && response.body.is_empty());

    opaque.request.method = Method::PUT;
    assert!(fetch(opaque).is_err());
    assert_eq!(server.take().len(), 1);
}

#[test]
fn urls() {
    let check = |url: &str, origin: &str| {
        let origin = origin.parse::<Url>().unwrap().origin();
        check_url(&url.parse().unwrap(), &origin).is_ok()
    };
    assert!(check("http://a.test/", "http://b.test"));
    assert!(!check("http://a.test:25/", "http://b.test"));
    assert!(!check("file:///etc/passwd", "file:///home/page.html"));
    // Mixed content
    assert!(!check("http://a.test/", "https://a.test"));
    assert!(check("http://localhost:8080/", "https://a.test"));
    assert!(check("http://[::1]/", "https://a.test"));
    // Pages without an origin of their own
    let mut request = request("file:///page.html", "http://a.test/".parse().unwrap());
    assert_eq!(request.origin.ascii_serialization(), "null");
    request.mode = RequestMode::SameOrigin;
    assert!(fetch(request).is_err());
}

/// Other sites get only the cookies that are meant for this.
#[cfg(feature = "cookies")]
#[test]
fn credentials_for_other_origins() {
    const ALLOW: &str = "Access-Control-Allow-Origin: http://page.test\r\nAccess-Control-Allow-Credentials: true\r\nCache-Control: no-store\r\n";
    let jar = Arc::new(crate::CookieJar::default());
    let site = "http://127.0.0.1/".parse().unwrap();
    jar.set_script_cookie(&site, "lax=1");
    jar.set_script_cookie(&site, "none=1; SameSite=None; Secure");
    let clients = ScriptClients::new(jar);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let server = server_with(ALLOW);
    let cookies = |origin: &str, credentials, mode| {
        let request = ScriptRequest {
            credentials,
            mode,
            ..request(origin, server.url("/"))
        };
        let response = clients.clone().fetch(request, HostLimits::default());
        // Another port is another origin, which isn't allowed here. It gets a request anyway.
        let _ = runtime.block_on(response);
        header_of(&server.take()[0], "cookie").unwrap_or_default()
    };
    use {CredentialsMode::*, RequestMode::*};
    assert_eq!(cookies(PAGE, Include, Cors), "none=1");
    assert_eq!(cookies(PAGE, Include, NoCors), "none=1");
    assert_eq!(cookies(PAGE, CredentialsMode::SameOrigin, Cors), "");
    assert_eq!(cookies(PAGE, Omit, Cors), "");
    let same_site = "http://127.0.0.1:1";
    assert_eq!(cookies(same_site, Include, Cors), "lax=1; none=1");
    assert_eq!(cookies(same_site, CredentialsMode::SameOrigin, Cors), "");
}
