//! `navigator`, `performance`, `history` and what else a window or a document has

use std::sync::{Arc, Mutex};
use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::shell::{PageDialog, PageDialogKind, ShellProvider};
use blitz_vibey_script::ScriptDocument;

fn run_with(html: &str, config: DocumentConfig) -> Vec<String> {
    let html = html.replace(
        "<script>",
        "<script>const log = (...values) => __blitz_send_message(values.map((value) => \
         Array.isArray(value) ? value.join(',') : String(value)).join('|'));",
    );
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(3));
        doc.poll(None);
    }
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "{errors:?}");
    doc.take_messages()
}

fn run(html: &str) -> Vec<String> {
    let config = DocumentConfig {
        base_url: Some("https://example.org/dir/page.html?q=1".into()),
        ..Default::default()
    };
    run_with(html, config)
}

#[test]
fn history_has_states() {
    let messages = run(r#"
        <h1 id="part">Part</h1>
        <script>
            log(history.length, history.state, history instanceof History);
            addEventListener("popstate", (event) => log("popstate", JSON.stringify(event.state), location.href));
            addEventListener("hashchange", (event) => log("hashchange", event.oldURL, event.newURL));
            const date = new Date(0);
            history.pushState({ page: 1, date }, "", "/one");
            history.pushState({ page: 2 }, "", "two?x");
            log(history.length, history.state.page, location.pathname + location.search);
            history.replaceState("other", "");
            log(history.length, history.state, document.URL);
            try { history.pushState(() => {}, ""); } catch (error) { log(error.name); }
            try { history.pushState(null, "", "https://other.org/"); } catch (error) { log(error.name); }
            setTimeout(() => {
                history.back();
                setTimeout(() => {
                    log(history.state.page, history.state.date instanceof Date);
                    history.go(-5);
                    history.forward();
                    setTimeout(() => {
                        location.hash = "part";
                        log(history.length, history.state);
                        history.back();
                    }, 9);
                }, 9);
            });
        </script>"#);
    assert_eq!(
        messages,
        [
            "1|null|true",
            "3|2|/two?x",
            "3|other|https://example.org/two?x",
            "DataCloneError",
            "SecurityError",
            r#"popstate|{"page":1,"date":"1970-01-01T00:00:00.000Z"}|https://example.org/one"#,
            "1|true",
            "popstate|\"other\"|https://example.org/two?x",
            "4|null",
            "hashchange|https://example.org/two?x|https://example.org/two?x#part",
            "popstate|\"other\"|https://example.org/two?x",
            "hashchange|https://example.org/two?x#part|https://example.org/two?x",
        ]
    );
}

#[test]
fn navigator_and_window() {
    let messages = run(r#"
        <script>
            log(navigator instanceof Navigator, navigator.language, navigator.onLine, "serviceWorker" in navigator);
            log(isSecureContext, screen.colorDepth, screen.width === innerWidth, visualViewport.scale, status === "");
            navigator.clipboard.writeText("x").catch((error) => log(error.name));
            requestIdleCallback((deadline) => log(deadline.timeRemaining() > 0, deadline.didTimeout));
            navigator.locks.request("a", async (lock) => { log(lock.name); await null; log("done"); });
            navigator.locks.request("a", () => log("second"));
            log(document.hidden, document.visibilityState, document.hasFocus(), document.domain, document.doctype?.name);
        </script>"#);
    assert_eq!(
        messages[..3],
        [
            "true|en-US|true|false",
            "true|24|true|1|true",
            "false|visible|true|example.org|undefined"
        ]
    );
    let mut rest = messages[3..].to_vec();
    rest.sort();
    assert_eq!(
        rest,
        ["NotAllowedError", "a", "done", "second", "true|false"]
    );
}

#[test]
fn performance_has_entries() {
    let messages = run(r#"
        <script>
            new PerformanceObserver((list) => log(list.getEntries().map((entry) => entry.name)))
                .observe({ entryTypes: ["mark", "measure"] });
            performance.mark("a", { startTime: 5, detail: { x: 1 } });
            performance.mark("b", { startTime: 9 });
            const measure = performance.measure("m", "a", "b");
            log(measure.duration, measure instanceof PerformanceMeasure, performance.getEntriesByName("a")[0].detail.x);
            performance.clearMarks("a");
            log(performance.getEntriesByType("mark").length, performance.timing.navigationStart > 0);
            log(performance.getEntriesByType("navigation")[0].type);
        </script>"#);
    assert_eq!(messages, ["4|true|1", "1|true", "navigate", "a,m,b"]);
}

#[derive(Default)]
struct Shell(Mutex<Vec<PageDialog>>);

impl ShellProvider for Shell {
    fn show_page_dialog(&self, dialog: &PageDialog) -> Option<String> {
        self.0.lock().unwrap().push(dialog.clone());
        match &dialog.kind {
            PageDialogKind::Prompt { value } => Some(format!("{value}!")),
            _ => Some(String::new()),
        }
    }
}

#[test]
fn dialogs_are_shown_but_not_too_many() {
    let shell = Arc::new(Shell::default());
    let config = DocumentConfig {
        base_url: Some("https://example.org/".into()),
        shell_provider: Some(shell.clone()),
        ..Default::default()
    };
    let messages = run_with(
        r#"<script>
            log(alert("Hello"), confirm("Sure?"), prompt("Name?", "x"));
            for (let i = 0; i < 99; i++) alert(i);
            log(confirm("Still?"));
        </script>"#,
        config,
    );
    assert_eq!(messages, ["undefined|true|x!", "false"]);
    let dialogs = shell.0.lock().unwrap();
    assert_eq!(dialogs.len(), 5);
    assert_eq!(dialogs[0].title, "https://example.org says");
    assert_eq!(dialogs[1].message, "Sure?");
}

#[test]
fn elements_have_more_properties() {
    let messages = run(r##"<!DOCTYPE html>
        <div id="d" contenteditable><p id="p" hidden>x</p></div><a id="a" href="#">y</a>
        <script>
            const $ = (id) => document.getElementById(id);
            log($("p").isContentEditable, $("d").contentEditable, $("p").contentEditable);
            log($("a").draggable, $("p").draggable, $("p").checkVisibility(), $("a").checkVisibility());
            log($("p").spellcheck, $("p").translate, $("a").ariaLabel, $("d").nonce === "");
            $("a").ariaLabel = "Link";
            log($("a").getAttribute("aria-label"));
            log(document.doctype.name, new XMLSerializer().serializeToString($("a")));
            const xml = new DOMParser().parseFromString("<a><b c='1'>&lt;</b><d/></a>", "text/xml");
            log(new XMLSerializer().serializeToString(xml));
            log($("d").lookupNamespaceURI(null));
        </script>"##);
    assert_eq!(
        messages,
        [
            "true|true|inherit",
            "true|false|false|true",
            "true|true|null|true",
            "Link",
            "html|<a xmlns=\"http://www.w3.org/1999/xhtml\" id=\"a\" href=\"#\" aria-label=\"Link\">y</a>",
            "<a><b c=\"1\">&lt;</b><d/></a>",
            "http://www.w3.org/1999/xhtml"
        ]
    );
}

#[test]
fn base_elements_change_what_urls_are_relative_to() {
    let messages = run(r##"
        <head><base href="/app/"></head><a id="a" href="x">x</a><img id="i" src="y.png">
        <script>
            const a = document.getElementById("a");
            log(document.URL, document.baseURI, a.href, document.getElementById("i").src, document.compatMode);
            history.pushState(null, "", "other");
            log(location.href, document.baseURI, a.href);
            document.querySelector("base").href = "https://cdn.example.org/";
            log(document.baseURI, a.href);
            document.querySelector("base").remove();
            log(document.baseURI, new URL("z", document.baseURI).href);
        </script>"##);
    assert_eq!(
        messages,
        [
            "https://example.org/dir/page.html?q=1|https://example.org/app/|https://example.org/app/x|https://example.org/app/y.png|BackCompat",
            "https://example.org/app/other|https://example.org/app/|https://example.org/app/x",
            "https://cdn.example.org/|https://cdn.example.org/x",
            "https://example.org/app/other|https://example.org/app/z",
        ]
    );
}

#[test]
fn fonts_can_be_added() {
    let html = "<body><script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        log([...document.fonts].length, document.fonts.status, document.fonts instanceof FontFaceSet);
        const face = new FontFace('Mine', new Uint8Array(4), { weight: '700' });
        log(face.family, face.status, face.weight, face.style);
        document.fonts.add(face);
        log(document.fonts.size, document.fonts.has(face), [...document.fonts][0] === face);
        document.fonts.ready.then((fonts) => log('ready', fonts === document.fonts));
        document.fonts.delete(face);
        log(document.fonts.size);
        new FontFace('Other', 'nothing').loaded.catch((error) => log(error.name));
        </script>";
    let doc = ScriptDocument::from_html(html, DocumentConfig::default());
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let mut messages = doc.take_messages();
    messages.sort();
    assert_eq!(
        messages,
        [
            "0",
            "0 loaded true",
            "1 true true",
            "Mine loaded 700 normal",
            "SyntaxError",
            "ready true"
        ]
    );
}

/// Frameworks replace or borrow the functions of `EventTarget`.
#[test]
fn event_targets_share_their_functions() {
    let html = "<body><p></p><script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const p = document.querySelector('p');
        const { addEventListener, dispatchEvent, removeEventListener } = EventTarget.prototype;
        const listener = (event) => log(event.type, event.currentTarget?.localName ?? 'window');
        addEventListener.call(p, 'a', listener);
        addEventListener.call(window, 'a', listener);
        dispatchEvent.call(p, new Event('a', { bubbles: true }));
        removeEventListener.call(p, 'a', listener);
        dispatchEvent.call(p, new Event('a'));
        EventTarget.prototype.addEventListener = function (type, ...rest) {
            log('patched', type);
            return addEventListener.call(this, type, ...rest);
        };
        p.addEventListener('b', listener);
        p.dispatchEvent(new Event('b'));
        document.addEventListener('c', () => {});
        const own = new EventTarget();
        own.addEventListener('d', () => log('own'));
        own.dispatchEvent(new Event('d'));
        </script>";
    let doc = ScriptDocument::from_html(html, DocumentConfig::default());
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        doc.take_messages(),
        [
            "a p",
            "a window",
            "patched b",
            "b p",
            "patched c",
            "patched d",
            "own"
        ]
    );
}
