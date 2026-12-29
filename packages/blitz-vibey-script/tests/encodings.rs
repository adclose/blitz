//! Pages, styles, scripts, links and forms in encodings other than UTF-8

use std::sync::{Arc, Mutex};

use blitz_dom::encoding::{Encoding, decode_html};
use blitz_dom::{Document, DocumentConfig};
use blitz_html::HtmlProvider;
use blitz_traits::net::{NetHandler, NetProvider, Request};
use blitz_vibey_script::ScriptDocument;

/// `日本` in Shift_JIS
const NIHON: &[u8] = b"\x93\xfa\x96\x7b";

/// Files with a path, a `Content-Type` and content
struct Server {
    files: Vec<(&'static str, Option<&'static str>, Vec<u8>)>,
    requested: Mutex<Vec<String>>,
}

impl NetProvider for Server {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        self.requested.lock().unwrap().push(url.clone());
        let mut files = self.files.iter();
        let file = files.find(|(path, ..)| *path == request.url.path());
        match file {
            Some((_, content_type, bytes)) => {
                let content_type = content_type.map(str::to_owned);
                handler.response(url, content_type, bytes.clone().into());
            }
            None => handler.error(url, "there is no such file".to_string()),
        }
    }
}

fn load(page: &[u8], files: Vec<(&'static str, Option<&'static str>, Vec<u8>)>) -> Vec<String> {
    let (html, encoding): (_, &'static Encoding) = decode_html(page, None, None);
    let server = Arc::new(Server {
        files,
        requested: Mutex::default(),
    });
    let config = DocumentConfig {
        base_url: Some("https://example.com/page".to_string()),
        encoding: Some(encoding),
        net_provider: Some(server.clone()),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(&html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    for _ in 0..20 {
        doc.poll(None);
        doc.inner_mut().resolve_at_time_origin();
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

fn page(parts: &[&[u8]]) -> Vec<u8> {
    let start: &[u8] = b"<!DOCTYPE html><meta charset=shift_jis><script>
        const log = (...values) => __blitz_send_message(values.join(' '));</script>";
    [start]
        .iter()
        .chain(parts)
        .copied()
        .collect::<Vec<_>>()
        .concat()
}

#[test]
fn pages_say_what_they_are_encoded_in() {
    let page = page(&[
        b"<p id=text>",
        NIHON,
        b"</p><a id=link href='/?q=\x93\xfa#\x93\xfa'></a>
        <script>
        log(text.textContent, document.characterSet);
        log(link.href);
        log(new Document().characterSet);
        </script>",
    ]);
    assert_eq!(
        load(&page, Vec::new()),
        [
            "日本 Shift_JIS",
            "https://example.com/?q=%93%FA#%E6%97%A5",
            "UTF-8"
        ]
    );
}

#[test]
fn scripts_and_styles_are_decoded() {
    let script = [
        b"log(document.currentScript.src.at(-4), '".as_slice(),
        NIHON,
        b"');",
    ]
    .concat();
    let utf8 = "log(document.currentScript.src.at(-4), '日本');"
        .as_bytes()
        .to_vec();
    let style = [b"#text::before { content: '".as_slice(), NIHON, b"' }"].concat();
    let page = page(&[b"<link rel=stylesheet href=style.css><p id=text></p>
        <script>
        const load = (src, charset = '') => {
            const script = document.createElement('script');
            script.async = false;
            script.setAttribute('charset', charset);
            script.src = src;
            document.head.append(script);
        };
        load('1.js');
        load('2.js');
        load('3.js', 'utf-8');
        </script>
        <script>addEventListener('load', () => log(getComputedStyle(text, '::before').content));</script>"]);
    let files = vec![
        ("/style.css", None, style),
        ("/1.js", None, script),
        (
            "/2.js",
            Some("text/javascript; charset=utf-8"),
            utf8.clone(),
        ),
        ("/3.js", Some("text/javascript"), utf8),
    ];
    assert_eq!(
        load(&page, files),
        ["1 日本", "2 日本", "3 日本", "\"日本\""]
    );
}

#[test]
fn frames_have_their_own_encoding() {
    let frame = [b"<p>".as_slice(), NIHON].concat();
    let page = page(&[
        b"<iframe id=a src=a.html></iframe><iframe id=b src=b.html></iframe><script>
        addEventListener('load', () => {
            for (const { contentDocument } of [a, b]) {
                log(contentDocument.body.textContent, contentDocument.characterSet);
            }
        });
        </script>",
    ]);
    let files = vec![
        ("/a.html", None, frame),
        (
            "/b.html",
            Some("text/html; charset=\"windows-1251\""),
            b"\xcf".to_vec(),
        ),
    ];
    assert_eq!(load(&page, files), ["日本 Shift_JIS", "П windows-1251"]);
}

/// Markup in plain text isn't a page, and images are shown.
#[test]
fn frames_can_have_text_and_images() {
    let page = page(&[
        b"<iframe id=a src=a.txt></iframe><iframe id=b src=b.png></iframe><script>
        addEventListener('load', () => {
            log(a.contentDocument.body.textContent, a.contentDocument.querySelector('p'));
            log(b.contentDocument.querySelector('img').src);
        });
        </script>",
    ]);
    let files = vec![
        ("/a.txt", Some("text/plain"), b"<p>&amp;".to_vec()),
        ("/b.png", Some("image/png"), Vec::new()),
    ];
    assert_eq!(
        load(&page, files),
        ["<p>&amp; ", "https://example.com/b.png"]
    );
}
