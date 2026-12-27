//! All requests tell which documents they are for, so that other sites don't get `SameSite`
//! cookies.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use blitz_dom::{Document, DocumentConfig};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_test_harness::mouse_pointer_event;
use blitz_traits::{
    events::{UiEvent, UiEventData},
    navigation::{NavigationOptions, NavigationProvider},
    net::{NetHandler, NetProvider, Origin, Request, RequestSource},
    shell::{ColorScheme, Viewport},
};

const PAGE: &str = "https://page.test/";
const FRAME: &str = "https://frame.test/";

#[derive(Default)]
struct Recorder {
    requests: Mutex<BTreeMap<String, RequestSource>>,
}

impl NetProvider for Recorder {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        let body = match request.url.path() {
            "/style.css" => {
                r#"@import "imported.css";
                @font-face { font-family: A; src: url(font.woff2) format("woff2"); }
                div { background-image: url(background.png); mask-image: url(mask.png); }"#
            }
            "/imported.css" => {
                r#"@font-face { font-family: B; src: url(imported.woff2) format("woff2"); }"#
            }
            "/frame" => {
                r#"<body style="margin:0"><img src="framed.png"><iframe src="https://page.test/inner"></iframe>
                <a href="next" style="position:absolute;inset:0">link</a></body>"#
            }
            _ => "",
        };
        self.requests
            .lock()
            .unwrap()
            .insert(url.clone(), request.source);
        if !body.is_empty() {
            handler.bytes(url, body.into());
        }
    }
}

impl NavigationProvider for Recorder {
    fn navigate_to(&self, options: NavigationOptions) {
        let request = options.into_request();
        let key = format!("open {}", request.url);
        self.requests.lock().unwrap().insert(key, request.source);
    }
}

fn origins(urls: &[&str]) -> RequestSource {
    let origins = urls.iter().map(|url| origin(url));
    RequestSource::Document(origins.collect())
}

fn origin(url: &str) -> Origin {
    url.parse::<blitz_traits::net::Url>().unwrap().origin()
}

fn load(html: &str, base_url: Option<&str>) -> (HtmlDocument, Arc<Recorder>) {
    let recorder = Arc::new(Recorder::default());
    let config = DocumentConfig {
        base_url: base_url.map(str::to_string),
        viewport: Some(Viewport::new(200, 200, 1.0, ColorScheme::Light)),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        navigation_provider: Some(recorder.clone()),
        net_provider: Some(recorder.clone()),
        ..Default::default()
    };
    let mut doc = HtmlDocument::from_html(html, config);
    for _ in 0..4 {
        doc.resolve_at_time_origin();
    }
    (doc, recorder)
}

fn click(doc: &mut HtmlDocument) {
    let event = mouse_pointer_event(50.0, 50.0);
    doc.handle_ui_event(UiEvent::untimed(UiEventData::PointerDown(event.clone())));
    doc.handle_ui_event(UiEvent::untimed(UiEventData::PointerUp(event)));
    for _ in 0..4 {
        doc.resolve_at_frame_time();
    }
}

#[test]
fn resources_of_a_page() {
    let (_doc, recorder) = load(
        r#"<head><link rel="stylesheet" href="style.css"><style>
            @import "inline.css";
            @font-face { font-family: C; src: url(inline.woff2) format("woff2"); }
        </style></head><body><div>text</div><img src="image.png"><input type="image" src="input.png">"#,
        Some(PAGE),
    );
    let requests = recorder.requests.lock().unwrap();
    for name in [
        "style.css",
        "imported.css",
        "imported.woff2",
        "font.woff2",
        "background.png",
        "mask.png",
        "inline.css",
        "inline.woff2",
        "image.png",
    ] {
        let source = requests.get(&format!("{PAGE}{name}"));
        assert_eq!(source, Some(&origins(&[PAGE])), "{name}");
    }
    for (url, source) in requests.iter() {
        assert_eq!(*source, origins(&[PAGE]), "{url}");
    }
}

#[test]
fn frames_belong_to_all_documents_around_them() {
    let html = format!(
        r#"<body style="margin:0"><iframe src="{FRAME}frame"
            style="display:block;border:0;width:100px;height:100px"></iframe></body>"#
    );
    let (mut doc, recorder) = load(&html, Some(PAGE));
    let source = |url: &str| recorder.requests.lock().unwrap().get(url).cloned().unwrap();
    assert_eq!(source(&format!("{FRAME}frame")), origins(&[PAGE]));
    let framed = origins(&[FRAME, PAGE]);
    assert_eq!(source(&format!("{FRAME}framed.png")), framed);
    // This is the site of the page again, but in a frame of another one.
    assert_eq!(source(&format!("{PAGE}inner")), framed);

    click(&mut doc);
    let after_link = source(&format!("{FRAME}next"));
    assert_eq!(after_link, origins(&[PAGE, FRAME]));
}

#[test]
fn navigations() {
    let html = r#"<body style="margin:0"><a href="https://other.test/" style="display:block;height:100px">link</a>
        <form method="post" action="https://other.test/form"><input name="a"></form></body>"#;
    let (mut doc, recorder) = load(html, Some(PAGE));
    click(&mut doc);
    let form = doc.query_selector("form").unwrap().unwrap();
    doc.submit_form(form, form);
    let requests = recorder.requests.lock().unwrap();
    for url in ["open https://other.test/", "open https://other.test/form"] {
        let source = RequestSource::Navigation(origin(PAGE));
        assert_eq!(requests.get(url), Some(&source), "{url}");
    }
}

/// The document of an application isn't a website. Pages without an origin are.
#[test]
fn applications_and_opaque_origins() {
    let html = r#"<img src="https://other.test/image.png">"#;
    let source = |base_url| {
        let (_doc, recorder) = load(html, base_url);
        let requests = recorder.requests.lock().unwrap();
        requests["https://other.test/image.png"].clone()
    };
    assert_eq!(source(None), RequestSource::User);
    assert_eq!(source(Some("dioxus://index.html")), RequestSource::User);
    for url in ["file:///page.html", "data:text/html,a"] {
        let RequestSource::Document(origins) = source(Some(url)) else {
            panic!("{url} has no origin");
        };
        assert!(!origins[0].is_tuple(), "{url}");
    }
}
