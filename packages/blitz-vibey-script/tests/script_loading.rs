//! Scripts that are loaded over the network, and when they run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use blitz_dom::{Document as _, DocumentConfig};
use blitz_traits::net::{
    Bytes, HeaderMap, NetHandler, NetProvider, Request, RequestMode, ResponseKind, ScriptCallback,
    ScriptRequest, ScriptResponse,
};
use blitz_vibey_script::ScriptDocument;

type Respond = Box<dyn FnOnce(Result<&str, &str>) + Send>;

/// Requests to a server that tests answer themselves
#[derive(Default)]
struct Server {
    requests: Mutex<HashMap<String, Respond>>,
}

impl Server {
    fn add(&self, url: String, respond: Respond) {
        let name = url.strip_prefix("http://a.test/").unwrap_or(&url);
        let mut requests = self.requests.lock().unwrap();
        let previous = requests.insert(name.to_string(), respond);
        assert!(previous.is_none(), "{name} was requested twice");
    }

    fn requested(&self) -> Vec<String> {
        let mut names: Vec<_> = self.requests.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }
}

impl NetProvider for Server {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        let respond = move |result: Result<&str, &str>| match result {
            Ok(code) => handler.bytes(String::new(), Bytes::copy_from_slice(code.as_bytes())),
            Err(error) => handler.error(String::new(), error.to_string()),
        };
        self.add(url, Box::new(respond));
    }

    fn fetch_for_script(&self, _: usize, request: ScriptRequest, callback: ScriptCallback) {
        assert_eq!(request.mode, RequestMode::Cors);
        let respond = move |result: Result<&str, &str>| {
            callback(match result {
                Ok(code) => Ok(ScriptResponse {
                    kind: ResponseKind::Cors,
                    url: String::new(),
                    redirected: false,
                    status: 200,
                    status_text: String::new(),
                    headers: HeaderMap::new(),
                    body: Bytes::copy_from_slice(code.as_bytes()),
                }),
                Err(error) => Err(error.to_string()),
            });
        };
        self.add(request.request.url.to_string(), Box::new(respond));
    }
}

struct Page {
    doc: ScriptDocument,
    server: Arc<Server>,
}

impl Page {
    fn new(html: &str) -> Self {
        let server = Arc::new(Server::default());
        let head = r#"<script>
            const log = __blitz_send_message;
            document.addEventListener("DOMContentLoaded", () => log("dom " + document.readyState));
            addEventListener("load", () => log("load " + document.readyState));
        </script>"#;
        let mut doc = ScriptDocument::from_html(
            &format!("<html><head>{head}</head><body>{html}</body></html>"),
            DocumentConfig {
                base_url: Some("http://a.test/".to_string()),
                net_provider: Some(server.clone()),
                ..Default::default()
            },
        );
        doc.execute_scripts();
        Self { doc, server }
    }

    fn respond(&mut self, name: &str, result: Result<&str, &str>) {
        let respond = self.server.requests.lock().unwrap().remove(name);
        respond.unwrap_or_else(|| panic!("{name} wasn't requested"))(result);
        self.doc.poll(None);
    }

    /// What scripts have logged since the last call
    #[track_caller]
    fn expect(&mut self, messages: &[&str]) {
        assert_eq!(self.doc.take_messages(), messages);
    }

    #[track_caller]
    fn expect_no_errors(&mut self) {
        assert_eq!(self.doc.take_js_errors(), Vec::<String>::new());
    }
}

const INSERT: &str = r#"
    function insert(src, change) {
        const script = document.createElement("script");
        document.body.appendChild(script);
        script.onload = () => log("loaded " + src);
        script.onerror = () => log("failed " + src);
        change?.(script);
        script.src = src;
        return script;
    }
"#;

#[test]
fn inserted_scripts_run_once_they_are_loaded() {
    let mut page = Page::new(&format!(
        r#"<script>{INSERT}
            const script = insert("a.js");
            log([script.src, script.async, document.currentScript === script].join());
            insert("b.js");
            insert("missing.js");
        </script>"#
    ));
    // `load` waits, but `DOMContentLoaded` doesn't.
    page.expect(&["http://a.test/a.js,false,false", "dom interactive"]);
    page.respond("b.js", Ok("log('b')"));
    page.expect(&["b", "loaded b.js"]);
    page.respond("a.js", Ok("log(document.currentScript === script)"));
    page.expect(&["true", "loaded a.js"]);
    page.expect_no_errors();
    page.respond("missing.js", Err("HTTP 404"));
    page.expect(&["failed missing.js", "load complete"]);
    assert_eq!(page.doc.take_js_errors().len(), 1);

    // Later as well
    page.doc
        .eval("insert('late.js'); log(document.currentScript)");
    page.expect(&["null"]);
    page.respond("late.js", Ok("log('late'); insert('later.js')"));
    page.expect(&["late", "loaded late.js"]);
    page.respond("later.js", Ok("throw new Error('mine')"));
    page.expect(&["loaded later.js"]);
    assert_eq!(page.doc.take_js_errors().len(), 1);
}

#[test]
fn inserted_scripts_can_be_ordered() {
    let mut page = Page::new(&format!(
        r#"<script>{INSERT}
            const ordered = (script) => {{ log(script.async); script.async = false; log(script.async); }};
            insert("1.js", ordered);
            insert("2.js", ordered);
            insert("any.js");
        </script>"#
    ));
    page.expect(&["true", "false", "true", "false", "dom interactive"]);
    page.respond("2.js", Ok("log(2)"));
    page.expect(&[]);
    page.respond("any.js", Ok("log('any')"));
    page.expect(&["any", "loaded any.js"]);
    page.respond("1.js", Ok("log(1)"));
    page.expect(&["1", "loaded 1.js", "2", "loaded 2.js", "load complete"]);
    page.expect_no_errors();
}

#[test]
fn deferred_and_async_scripts_in_markup() {
    let mut page = Page::new(
        r#"
        <script defer src="1.js"></script>
        <script async src="any.js"></script>
        <script defer src="2.js"></script>
        <script nomodule>log("for old browsers")</script>
        <script defer>log("inline " + document.readyState)</script>
        "#,
    );
    page.expect(&["inline loading"]);
    assert_eq!(page.server.requested(), ["1.js", "2.js", "any.js"]);
    page.respond("2.js", Ok("log(2)"));
    page.expect(&[]);
    page.respond("1.js", Ok("log(1 + document.readyState)"));
    page.expect(&["1interactive", "2", "dom interactive"]);
    page.respond("any.js", Ok("log('any')"));
    page.expect(&["any", "load complete"]);
    page.expect_no_errors();
}

#[test]
fn modules_are_loaded_with_their_imports() {
    let mut page = Page::new(
        r#"
        <script type="module">
            import { b } from "./b.js";
            log("inline " + b + " " + import.meta.url);
        </script>
        <script type="module" src="dir/a.js" onload="log('loaded')"></script>
        <script defer src="last.js"></script>
        "#,
    );
    // All at the same time
    assert_eq!(page.server.requested(), ["b.js", "dir/a.js", "last.js"]);
    page.respond("last.js", Ok("log('last')"));
    let a = "import { b } from '../b.js'; import { c } from './c.js'; log('a' + b + c + import.meta.url)";
    page.respond("dir/a.js", Ok(a));
    page.expect(&[]);
    // It is needed twice, but loaded once. The two import each other.
    page.respond(
        "b.js",
        Ok("import { c } from './dir/c.js'; log('running b'); export const b = 'B'"),
    );
    page.expect(&[]);
    page.respond("dir/c.js", Ok("import '../b.js'; export const c = 'C'"));
    page.expect(&[
        "running b",
        "inline B http://a.test/",
        "aBChttp://a.test/dir/a.js",
        "loaded",
        "last",
        "dom interactive",
        "load complete",
    ]);
    page.expect_no_errors();
}

#[test]
fn modules_that_fail() {
    let mut page = Page::new(
        r#"
        <script type="module" id="missing" src="a.js"></script>
        <script type="module" src="invalid.js"></script>
        <script type="module">log("not affected")</script>
        <script>
            document.getElementById("missing").onerror = () => log("failed");
        </script>
        "#,
    );
    page.respond("a.js", Ok("import './gone.js'; log('never')"));
    page.respond("invalid.js", Ok("this is no JavaScript"));
    page.expect(&[]);
    page.respond("gone.js", Err("HTTP 404"));
    page.expect(&["failed", "not affected", "dom interactive", "load complete"]);
    let errors = page.doc.take_js_errors();
    assert_eq!(errors.len(), 2);
    assert!(
        errors[0].contains("http://a.test/gone.js: HTTP 404"),
        "{errors:?}"
    );
}

#[test]
fn dynamic_imports() {
    let mut page = Page::new(
        r#"
        <script>
            import("./chunk.js").then(({ chunk }) => log(chunk));
            setTimeout(() => log("timer"));
        </script>
        <script type="module">
            await import("./gone.js").catch((error) => log(error.name));
            await import("./invalid.js").catch((error) => log(error.name));
            log("done");
            throw new Error("mine");
        </script>
        "#,
    );
    // The page goes on without them.
    page.doc.poll(None);
    page.expect(&["dom interactive", "load complete", "timer"]);
    page.respond(
        "chunk.js",
        Ok("import { part } from './part.js'; export const chunk = 'chunk ' + part"),
    );
    page.expect(&[]);
    page.respond("part.js", Ok("export const part = 'part'"));
    page.expect(&["chunk part"]);
    page.expect_no_errors();
    page.respond("gone.js", Err("HTTP 404"));
    page.expect(&["TypeError"]);
    page.respond("invalid.js", Ok("syntax error"));
    page.expect(&["SyntaxError", "done"]);
    assert_eq!(page.doc.take_js_errors().len(), 1);

    // Both get the same module, which only runs once.
    page.doc
        .eval("for (const i of [1, 2]) import('./once.js').then((m) => log(i + m.default))");
    page.respond("once.js", Ok("log('running'); export default '!'"));
    page.expect(&["running", "1!", "2!"]);
}

/// Bundlers load the stylesheet of a chunk like this before its code.
#[test]
fn inserted_stylesheets_have_events() {
    let mut page = Page::new(
        r#"<script>
            for (const name of ["a.css", "missing.css"]) {
                const link = document.createElement("link");
                link.rel = "stylesheet";
                link.crossOrigin = "";
                link.href = name;
                link.addEventListener("load", () => log("loaded " + name));
                link.addEventListener("error", () => log("failed " + name));
                document.head.appendChild(link);
                log([link.rel, link.crossOrigin].join());
            }
        </script>"#,
    );
    let inserted = "stylesheet,anonymous";
    page.expect(&[inserted, inserted, "dom interactive", "load complete"]);
    page.respond("a.css", Ok("body { color: red }"));
    page.doc.inner_mut().resolve_at_frame_time();
    page.doc.poll(None);
    page.expect(&["loaded a.css"]);
    page.respond("missing.css", Err("HTTP 404"));
    page.doc.inner_mut().resolve_at_frame_time();
    page.doc.poll(None);
    page.expect(&["failed missing.css"]);
}
