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

#[test]
fn fonts_without_small_capitals_get_smaller_ones() {
    let messages = run(
        "<style>
        div { font: 20px/30px monospace }
        .caps { font-variant: small-caps }
        .all { font-variant: all-small-caps }
        </style>
        <div><span id=a>Abcd</span> <span id=b class=caps>Abcd</span></div>
        <div id=line><span id=c class=all>ABcd</span></div>
        <div><span id=d class=caps style='text-transform: capitalize'>abcd efgh</span></div>",
        "const letter = a.offsetWidth / 4;
        const near = (a, b) => Math.abs(a - b) < 1.5;
        log(near(b.offsetWidth, letter * 3.1), near(c.offsetWidth, letter * 2.8));
        log(near(d.offsetWidth, letter * (3 + 6 * 0.7)), line.offsetHeight);
        // Offsets still refer to the text that is written there.
        const range = document.createRange();
        range.setStart(b.firstChild, 1);
        range.setEnd(b.firstChild, 3);
        log(near(range.getBoundingClientRect().width, letter * 1.4));",
    );
    assert_eq!(messages, ["true true", "true 30", "true"]);
}

/// Each counter is as wide as its number of characters.
#[test]
fn counters_can_have_styles_of_their_own() {
    let messages = run(
        "<style>
        @counter-style dice { system: additive; additive-symbols: 6 'S', 5 'F', 1 'o' }
        @counter-style few { system: fixed 3; symbols: 'aaaa' 'bbbbb'; fallback: dice }
        @counter-style padded { system: extends decimal; pad: 4 '0'; negative: '((' ')' }
        @counter-style loop { system: extends loop }
        @counter-style limited { system: extends upper-roman; range: 1 3, 5 infinite }
        span { font: 20px monospace }
        </style><p><span id=it>",
        "const style = document.createElement('style');
        document.head.append(style);
        const count = (name, value) => {
            style.textContent = `span::before { counter-reset: n ${value}; content: counter(n, ${name}) }`;
            return Math.round(it.offsetWidth / letter);
        };
        let letter = 1;
        letter = count('decimal', 1);
        log(count('dice', 13), count('dice', -1), count('dice', 0));
        log(count('few', 3), count('few', 4), count('few', 12));
        log(count('padded', 7), count('padded', -7), count('padded', 12345));
        log(count('loop', 100), count('missing', 100));
        log(count('limited', 3), count('limited', 4), count('limited', 8));
        const late = document.createElement('style');
        late.textContent = \"@counter-style missing { system: cyclic; symbols: 'xxxxxx' }\";
        document.head.append(late);
        log(count('missing', 100));
        const rule = late.sheet.cssRules[0];
        rule.symbols = '\\'zz\\'';
        log(count('missing', 100), rule.symbols, rule.system);
        rule.symbols = '5px';
        late.sheet.insertRule('@counter-style new { symbols: \\'nnn\\' }');
        log(count('missing', 100), count('new', 1));",
    );
    assert_eq!(
        messages,
        [
            "3 2 1",
            "4 5 2",
            "4 4 5",
            "3 3",
            "3 1 4",
            "6",
            "2 \"zz\" cyclic",
            "2 3"
        ]
    );
}

struct Styles;

impl NetProvider for Styles {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let css = match request.url.path() {
            "/link.css" => {
                "@import 'import.css';
                #box { container-type: inline-size; width: 400px }
                @container (min-width: 300px) { #child { height: 20px } }"
            }
            _ => {
                "p::first-letter { font-size: 100px } p { counter-increment: x } p::after { content: counter(x) }"
            }
        };
        handler.bytes(request.url.to_string(), css.into());
    }
}

/// Styles from other files can use everything that those in the page can.
#[test]
fn features_work_in_files() {
    let html = "<!DOCTYPE html><link rel=stylesheet href=link.css>
        <div id=box><div id=child></div></div><p id=text style='font-size: 10px'>Text</p>";
    let config = DocumentConfig {
        viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
        base_url: Some("https://example.com/".to_string()),
        net_provider: Some(Arc::new(Styles)),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    for _ in 0..5 {
        doc.poll(None);
        doc.inner_mut().resolve_at_time_origin();
    }
    doc.eval("__blitz_send_message([child.offsetHeight, text.offsetHeight > 80].join())");
    assert_eq!(doc.take_messages(), ["20,true"]);
}

/// Boxes on a path are where it goes, or where a ray does.
#[test]
fn boxes_can_be_on_paths() {
    let messages = run(
        "<div style='position: relative; width: 400px; height: 200px'>
        <div id=moved style='width: 20px; height: 20px; offset: path(\"M 100 50 h 100\") 50%'></div>
        <div id=ray style='width: 20px; height: 20px; offset: ray(90deg at 0 0) 60px'></div></div>",
        "for (const { id } of [moved, ray]) {
            const { x, y } = document.getElementById(id).getBoundingClientRect();
            log(Math.round(x), Math.round(y));
        }",
    );
    assert_eq!(messages, ["140 40", "50 -10"]);
}
