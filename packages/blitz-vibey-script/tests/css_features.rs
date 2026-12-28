//! Container queries, first letters and lines, broken images and the overflow of the body

use std::sync::Arc;
use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::net::{NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>body {{ margin: 0 }}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        {script}
        </script>"
    );
    let config = DocumentConfig {
        viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(&html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn styles_depend_on_the_size_of_a_container() {
    let messages = run(
        "<style>
        #outer { container-type: inline-size; container-name: outer; width: 500px; padding: 0 20px }
        #inner { container-type: inline-size; width: 400px }
        #child { height: 10px; width: 10cqw }
        @container (min-width: 300px) { #child { height: 20px } }
        @container outer (max-width: 450px) { #inner { width: 100px } }
        </style>
        <div id=outer><div id=inner><div id=child></div></div></div>",
        "const size = () => log(child.offsetWidth, child.offsetHeight);
        size();
        inner.style.width = '200px';
        size();
        inner.style.width = '';
        outer.style.width = '440px';
        size();
        outer.style.width = '';
        size();",
    );
    assert_eq!(messages, ["40 20", "20 10", "10 10", "40 20"]);
}

/// The content doesn't affect the width of a container.
#[test]
fn containers_have_size_containment() {
    let messages = run(
        "<div style='display: flex'><div id=a style='container-type: inline-size'>Text</div></div>",
        "log(a.offsetWidth);",
    );
    assert_eq!(messages, ["0"]);
}

#[test]
fn drop_caps_are_boxes_of_their_own() {
    let messages = run(
        "<style>
        p { margin: 0; width: 300px; font: 20px/20px monospace }
        .cap { display: flow-root }
        .cap::first-letter { float: left; font-size: 80px; line-height: 80px }
        </style>
        <p id=a>O</p><p id=b class=cap>\u{201c}Once upon a <b>time</b> there was</p>
        <div id=c class=cap><p>Nested</p></div>",
        "log(a.offsetHeight, b.offsetHeight >= 80, c.offsetHeight >= 80);
        // The rest starts next to the letter.
        const range = document.createRange();
        range.setStart(b.firstChild, 2);
        range.setEnd(b.firstChild, 3);
        log(range.getBoundingClientRect().left > 40, b.childNodes.length, b.textContent.length);
        b.firstChild.data = 'Two';
        log(b.offsetHeight);
        b.className = '';
        log(b.offsetHeight);
        b.className = 'cap';
        log(b.offsetHeight);
        b.innerHTML = '<br>x';
        log(b.offsetHeight);
        b.remove();
        c.firstChild.remove();
        log(c.offsetHeight);",
    );
    assert_eq!(
        messages,
        ["20 true true", "true 3 27", "80", "20", "80", "40", "0"]
    );
}

#[test]
fn the_first_line_has_its_own_style() {
    let messages = run(
        "<style>
        p { margin: 0; width: 100px; font: 20px/1 monospace }
        .line::first-line { font-size: 40px }
        </style>
        <p id=a>aaa bbb ccc</p>",
        "log(a.offsetHeight);
        a.className = 'line';
        log(a.offsetHeight);
        a.style.width = '1000px';
        log(a.offsetHeight);
        a.className = '';
        log(a.offsetHeight);",
    );
    assert_eq!(messages, ["40", "60", "40", "20"]);
}

/// Images that can't be loaded
struct Offline;

impl NetProvider for Offline {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        handler.error(request.url.to_string(), "offline".to_string());
    }
}

#[test]
fn broken_images_show_their_alternative_text() {
    let html = "<!DOCTYPE html><img id=a src=x.png alt='A picture'><img id=b src=x.png alt=''>
        <img id=c src=x.png width=40 height=30>
        <script>
        const sizes = () => [a.offsetWidth > 60, a.offsetHeight >= 16, b.offsetWidth, c.offsetWidth];
        a.onerror = () => setTimeout(() => {
            const before = sizes();
            a.alt = '';
            __blitz_send_message([...before, a.offsetWidth].join(' '));
        });
        </script>";
    let config = DocumentConfig {
        base_url: Some("http://example.test/".into()),
        net_provider: Some(Arc::new(Offline)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(html, config);
    doc.execute_scripts();
    for _ in 0..50 {
        doc.inner_mut().resolve_at_frame_time();
        doc.poll(None);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), ["true true 0 40 0"]);
}

/// The overflow of `<body>` is that of the viewport.
#[test]
fn body_overflow_applies_to_the_viewport() {
    let messages = run(
        "<style>body { overflow: hidden; height: 100px }</style>
        <div id=a style='height: 2000px; margin-top: 30px'></div>",
        "log(document.body.scrollTop, document.documentElement.scrollHeight);
        document.body.scrollTop = 50;
        log(document.body.scrollTop, getComputedStyle(document.body).overflow);
        scrollTo(0, 70);
        log(scrollY, document.body.getBoundingClientRect().top);
        document.documentElement.style.overflow = 'auto';
        document.body.scrollTop = 50;
        log(document.body.scrollTop);",
    );
    // Margins only collapse through the body if it doesn't clip.
    assert_eq!(messages, ["0 2030", "0 hidden", "70 -40", "50"]);
}
