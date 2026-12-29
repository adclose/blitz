//! Scripts in `<iframe>` elements, and what they have access to

use std::collections::HashMap;
use std::sync::Arc;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{
    NetHandler, NetProvider, Request, ResponseKind, ScriptCallback, ScriptRequest, ScriptResponse,
};
use blitz_vibey_script::ScriptDocument;

/// Pages by their URL
struct Pages(HashMap<&'static str, &'static str>);

impl NetProvider for Pages {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        match self.0.get(url.as_str()) {
            Some(html) => handler.bytes(url, html.as_bytes().into()),
            None => handler.error(url, "not found".to_string()),
        }
    }

    fn fetch_for_script(&self, _: usize, request: ScriptRequest, callback: ScriptCallback) {
        let url = request.request.url.to_string();
        let page = self.0.get(url.as_str());
        callback(
            page.ok_or("not found".to_string())
                .map(|text| ScriptResponse {
                    kind: ResponseKind::Basic,
                    url,
                    redirected: false,
                    status: 200,
                    status_text: String::new(),
                    headers: Default::default(),
                    body: text.as_bytes().into(),
                }),
        );
    }
}

struct Navigations(std::sync::mpsc::Sender<String>);

impl NavigationProvider for Navigations {
    fn navigate_to(&self, options: NavigationOptions) {
        let _ = self.0.send(options.url.to_string());
    }
}

/// The page at `https://a.example/`, with the frames at `pages`. `script` calls `done`.
struct Test {
    doc: ScriptDocument,
    navigations: std::sync::mpsc::Receiver<String>,
}

impl Test {
    fn new(body: &str, script: &str, pages: &[(&'static str, &'static str)]) -> Self {
        let script = script
            .replace("<\\/script", "</script")
            .replace("</script", "<\\/script");
        let html = format!(
            r#"<!DOCTYPE html><html><head></head><body>{body}
            <script>
                const log = [];
                const done = (value) => __blitz_send_message(String(value));
                const wait = (time = 50) => new Promise((resolve) => setTimeout(resolve, time));
                const loaded = (el) => new Promise((resolve) => el.addEventListener("load", resolve, {{ once: true }}));
                const message = () => new Promise((resolve) => addEventListener("message", resolve, {{ once: true }}));
                const attempt = (f) => {{ try {{ return String(f()); }} catch (error) {{ return error.name; }} }};
                const add = (properties) => {{
                    const el = Object.assign(document.createElement("iframe"), properties);
                    document.body.append(el);
                    return el;
                }};
                (async () => {{ {script} }})().catch((error) => done("error: " + error));
            </script></body></html>"#
        );
        let (sender, navigations) = std::sync::mpsc::channel();
        let config = DocumentConfig {
            base_url: Some("https://a.example/".to_string()),
            net_provider: Some(Arc::new(Pages(pages.iter().copied().collect()))),
            navigation_provider: Some(Arc::new(Navigations(sender))),
            viewport: Some(blitz_traits::shell::Viewport::new(
                400,
                300,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..Default::default()
        };
        let mut doc = ScriptDocument::from_html(&html, config).with_virtual_time();
        doc.execute_scripts();
        Self { doc, navigations }
    }

    fn run(&mut self) -> String {
        for _ in 0..500 {
            let now = self.doc.clock_now();
            self.doc.inner_mut().resolve_frame(now);
            self.doc.poll(None);
            assert_eq!(self.doc.take_js_errors(), Vec::<String>::new());
            if let Some(message) = self.doc.take_messages().pop() {
                return message;
            }
            let next = self.doc.next_deadline().unwrap_or(now);
            self.doc
                .advance_clock_to(next.max(now + std::time::Duration::from_millis(1)));
        }
        panic!("the script did not finish");
    }
}

fn run(body: &str, script: &str) -> String {
    Test::new(body, script, &[]).run()
}

fn run_with(pages: &[(&'static str, &'static str)], body: &str, script: &str) -> String {
    Test::new(body, script, pages).run()
}

#[test]
fn scripts_run_in_a_frame() {
    let out = run(
        "<iframe id=f srcdoc='<p id=p>old</p><script>p.textContent = [1, 2].map((x) => x * 2)</script>'></iframe>",
        r#"
            const f = document.getElementById("f");
            await loaded(f);
            done([f.contentDocument.getElementById("p").textContent, f.contentDocument.URL,
                  f.contentWindow.location.href, f.contentWindow.origin].join("|"));
        "#,
    );
    assert_eq!(out, "2,4|about:srcdoc|about:srcdoc|https://a.example");
}

#[test]
fn globals_are_separate() {
    let out = run(
        "",
        r#"
            globalThis.shared = "outer";
            const f = add({ srcdoc: "<script>var shared = 'inner'; Array.prototype.evil = 1;</script>" });
            await loaded(f);
            const w = f.contentWindow;
            done([shared, w.shared, [].evil, w.Array === Array, new w.Array() instanceof Array,
                  w.document === document, w.eval("shared")].join());
        "#,
    );
    assert_eq!(out, "outer,inner,,false,false,false,inner");
}

#[test]
fn a_new_frame_can_be_used_right_away() {
    let out = run(
        "",
        r#"
            const f = document.createElement("iframe");
            const before = f.contentWindow;
            document.body.append(f);
            const d = f.contentDocument;
            d.body.innerHTML = "<b>hi</b>";
            const inside = [d.URL, d.body.textContent, d !== document, f.contentWindow.parent === window];
            f.remove();
            done([before, ...inside, f.contentWindow, f.contentDocument].join());
        "#,
    );
    assert_eq!(out, ",about:blank,hi,true,true,,");
}

#[test]
fn windows_refer_to_each_other() {
    let out = run(
        "<iframe name=one srcdoc='<iframe name=two srcdoc=x></iframe>'></iframe>",
        r#"
            const f = document.querySelector("iframe");
            await loaded(f);
            const w = f.contentWindow, two = w.frames[0];
            const { parent, top, frameElement } = window;
            done([parent === window, top === window, frameElement,
                  w.parent === window, w.top === window, two.parent === w, two.top === window,
                  w === frames[0], w === frames.one, w === window.one, w.two === two, length, w.length,
                  w.frameElement === f, w.self === w, w.eval("parent.document === top.document"),
                  w.eval("window === self && self !== parent")].join());
        "#,
    );
    assert_eq!(
        out,
        "true,true,,true,true,true,true,true,true,true,true,1,1,true,true,true,true"
    );
}

#[test]
fn frames_load_before_the_page() {
    let out = run_with(
        &[(
            "https://a.example/f",
            "<script>parent.order.push('script')</script>",
        )],
        "<script>var order = []</script><iframe src=/f></iframe>",
        r#"
            const f = document.querySelector("iframe");
            f.addEventListener("load", () => order.push("frame"));
            addEventListener("load", () => { order.push("page"); done(order); });
        "#,
    );
    assert_eq!(out, "script,frame,page");
}

#[test]
fn load_events_of_each_kind_of_frame() {
    let out = run_with(
        &[("https://a.example/f", "page")],
        "",
        r#"
            for (const properties of [{}, { src: "about:blank" }, { srcdoc: "x" }, { src: "/f" }, { src: "/missing" }]) {
                const f = document.createElement("iframe");
                let count = 0;
                f.onload = () => count++;
                Object.assign(f, properties);
                document.body.append(f);
                await wait();
                await wait();
                log.push(count + (f.contentDocument?.body.textContent ?? "-"));
            }
            done(log);
        "#,
    );
    assert_eq!(out, "1,1,1x,1page,1-");
}

#[test]
fn messages() {
    let out = run_with(
        &[(
            "https://b.example/f",
            "<script>onmessage = (e) => e.source.postMessage({ got: e.data, from: e.origin, trusted: e.isTrusted }, e.origin)</script>",
        )],
        "<iframe src='https://b.example/f'></iframe>",
        r#"
            const f = document.querySelector("iframe");
            await loaded(f);
            const sent = { list: [1, new Date(5)], map: new Map([[1, "x"]]) };
            f.contentWindow.postMessage("nobody", "https://c.example");
            f.contentWindow.postMessage("nobody");
            f.contentWindow.postMessage(sent, "https://b.example/path");
            const event = await message();
            const { got, from, trusted } = event.data;
            done([event instanceof MessageEvent, event.origin, event.source === f.contentWindow, from, trusted,
                  got.list[0], got.list[1] instanceof Date, got.map instanceof Map, got.map.get(1),
                  attempt(() => f.contentWindow.postMessage(() => {}, "*")),
                  attempt(() => f.contentWindow.postMessage(1, "nonsense"))].join());
        "#,
    );
    assert_eq!(
        out,
        "true,https://b.example,true,https://a.example,true,1,true,true,x,DataCloneError,SyntaxError"
    );
}

#[test]
fn messages_of_frames_of_the_same_origin_have_the_right_source() {
    let out = run(
        "",
        r#"
            const f = add({ srcdoc: "<script>parent.postMessage('hi', '*')</script>" });
            const event = await message();
            postMessage("self");
            const own = await message();
            done([event.data, event.source === f.contentWindow, own.data, own.source === window].join());
        "#,
    );
    assert_eq!(out, "hi,true,self,true");
}

#[test]
fn ports_can_be_sent_to_a_frame() {
    let out = run_with(
        &[(
            "https://b.example/f",
            "<script>onmessage = (e) => { const port = e.ports[0]; port.onmessage = (m) => port.postMessage([m.data, e.data.port === port]); }</script>",
        )],
        "<iframe src='https://b.example/f'></iframe>",
        r#"
            const f = document.querySelector("iframe");
            await loaded(f);
            const { port1, port2 } = new MessageChannel();
            port1.postMessage("early");
            f.contentWindow.postMessage({ port: port2 }, "*", [port2]);
            port1.onmessage = (event) => {
                log.push(event.data);
                if (log.length === 2) done([...log, attempt(() => postMessage(0, "*", [port2]))]);
            };
            port1.postMessage("late");
        "#,
    );
    assert_eq!(out, "early,true,late,true,DataCloneError");
}

#[test]
fn channels_within_a_document() {
    let out = run(
        "",
        r#"
            const { port1, port2 } = new MessageChannel();
            port2.addEventListener("message", (event) => log.push(event.data));
            port1.postMessage(1);
            await wait();
            log.push("start");
            port2.start();
            await wait();
            port1.postMessage(2);
            await wait();
            port2.close();
            port1.postMessage(3);
            await wait();
            done(log);
        "#,
    );
    assert_eq!(out, "start,1,2");
}

const PROBE: &str = "<script>
    const attempt = (f) => { try { return String(f()); } catch (error) { return error.name; } };
    const w = parent;
    const result = [
        attempt(() => w.document), attempt(() => w.secret), attempt(() => w.location.href),
        attempt(() => { w.secret = 1; }), attempt(() => 'secret' in w),
        attempt(() => Object.getOwnPropertyDescriptor(w, 'secret')),
        attempt(() => { delete w.secret; }), attempt(() => w.Array),
        attempt(() => Object.getPrototypeOf(w)), attempt(() => frameElement),
        attempt(() => w.postMessage.constructor === Function), attempt(() => w.closed),
        attempt(() => w.length), attempt(() => w[0] === window), attempt(() => w.window === w),
        attempt(() => { w.location.href = 'https://evil.example/'; }),
        attempt(() => { w.location = 'https://evil.example/'; }),
        attempt(() => top === w), attempt(() => Object.keys(w).length < 20),
        attempt(() => localStorage), document.referrer,
    ];
    w.postMessage(result.join(), '*');
</script>";

const REFUSED: &str = "SecurityError,SecurityError,SecurityError,SecurityError,SecurityError,\
    SecurityError,SecurityError,SecurityError,null,null,true,false,1,true,true,\
    SecurityError,SecurityError,true,true,STORAGE,https://a.example/";

#[test]
fn other_origins_have_no_access() {
    let mut test = Test::new(
        "<iframe src='https://b.example/f'></iframe>",
        r#"
            globalThis.secret = "secret";
            const f = document.querySelector("iframe");
            const { data } = await message();
            const w = f.contentWindow;
            const outside = [f.contentDocument, attempt(() => w.document), attempt(() => w.attempt),
                             attempt(() => w.location.href), await Promise.resolve(w) === w];
            done([data, secret, ...outside].join());
        "#,
        &[("https://b.example/f", PROBE)],
    );
    let expected = format!(
        "{},secret,,SecurityError,SecurityError,SecurityError,true",
        REFUSED.replace("STORAGE", "[object Storage]")
    );
    assert_eq!(test.run(), expected);
    assert!(
        test.navigations.try_recv().is_err(),
        "the page must not change"
    );
}

#[test]
fn sandboxed_documents_do_not_run_handlers() {
    let out = run(
        "",
        r#"
            const f = add({ sandbox: "allow-same-origin", srcdoc: "<b onclick='top.log2 = 1'>x</b>" });
            await loaded(f);
            const b = f.contentDocument.querySelector("b");
            b.addEventListener("click", () => log.push("outer listener"));
            b.click();
            done([...log, typeof log2, attempt(() => f.contentWindow.eval("1"))]);
        "#,
    );
    // Browsers let pages with access to the document do what they want in it.
    assert_eq!(out, "outer listener,undefined,1");
}

#[test]
fn sandboxed_frames() {
    let out = run_with(
        &[("https://a.example/f", PROBE)],
        "",
        r#"
            // Without access to its own origin, it is treated like another one.
            add({ sandbox: "allow-scripts", src: "/f" });
            const event = await message();
            log.push(event.data, event.origin);
            // The page can look into this one, but no scripts run in it.
            const f = add({ sandbox: "allow-same-origin", srcdoc: "<p>x</p><script>parent.log.push('bad')</script>" });
            await loaded(f);
            log.push(f.contentDocument.querySelector("p").textContent);
            // Neither is allowed in a frame of a sandboxed one.
            const nested = add({ srcdoc: "" });
            nested.sandbox.add("allow-same-origin");
            nested.srcdoc = "<iframe srcdoc='<script>top.log.push(1)<\/script>'></iframe>";
            await loaded(nested);
            await wait();
            log.push(nested.getAttribute("sandbox"));
            done(log);
        "#,
    );
    let expected = REFUSED.replace("STORAGE", "SecurityError");
    assert_eq!(out, format!("{expected},null,x,allow-same-origin"));
}

#[test]
fn a_frame_that_changes_its_origin_loses_access() {
    let out = run_with(
        &[
            ("https://a.example/f", "<script>var x = 1</script>"),
            (
                "https://b.example/f",
                "<script>onmessage = (e) => e.source.postMessage('b', '*')</script>",
            ),
        ],
        "<iframe src=/f></iframe>",
        r#"
            const f = document.querySelector("iframe");
            await loaded(f);
            const w = f.contentWindow, d = f.contentDocument;
            log.push(w.x);
            w.location = "https://b.example/f";
            await loaded(f);
            await wait();
            log.push(f.contentWindow === w, attempt(() => w.x), f.contentDocument, attempt(() => d.body));
            w.postMessage("", "*");
            log.push((await message()).data);
            w.location.replace("https://a.example/f");
            await loaded(f);
            log.push(w.x);
            done(log);
        "#,
    );
    assert_eq!(out, "1,true,SecurityError,,TypeError,b,1");
}

#[test]
fn closed_frames_stop() {
    let out = run(
        "",
        r#"
            globalThis.count = 0;
            const f = add({ srcdoc: "<script>setInterval(() => parent.count++, 10)</script>" });
            await loaded(f);
            await wait(100);
            const w = f.contentWindow;
            const before = count;
            f.remove();
            await wait(100);
            done([before > 5, count - before < 2, w.closed, attempt(() => w.count),
                  attempt(() => w.postMessage(1, "*"))].join());
        "#,
    );
    assert_eq!(out, "true,true,true,undefined,undefined");
}

#[test]
fn a_frame_can_remove_itself() {
    let out = run(
        "",
        r#"
            globalThis.finished = 0;
            const f = add({ srcdoc: "<body><script>const p = parent; frameElement.remove(); p.finished = document.body.localName</script>" });
            await wait();
            done([finished, f.isConnected, length].join());
        "#,
    );
    assert_eq!(out, "body,false,0");
}

#[test]
fn nodes_can_be_used_from_outside() {
    let out = run(
        "",
        r#"
            const f = add({ srcdoc: "<style>p { width: 70px }</style><p id=p class=c>text</p>" });
            await loaded(f);
            const d = f.contentDocument, p = d.getElementById("p");
            p.addEventListener("click", (event) => log.push(event.type, event.target === p));
            p.click();
            log.push(getComputedStyle(p).width, p.ownerDocument === d,
                     Element.prototype.getAttribute.call(p, "class"),
                     Element.prototype.matches.call(p, ".c"), document.body.contains(p),
                     p instanceof f.contentWindow.HTMLElement, p.getBoundingClientRect().width);
            done(log);
        "#,
    );
    assert_eq!(out, "click,true,70px,true,c,true,false,true,70");
}

#[test]
fn nodes_can_move_between_documents() {
    let out = run(
        "",
        r#"
            const f = add({ srcdoc: "<ul id=list><li>one<li class=x>two</ul>" });
            await loaded(f);
            const d = f.contentDocument, list = d.getElementById("list"), item = list.lastChild;
            item.note = "kept";
            item.addEventListener("click", () => log.push("clicked"));
            document.body.append(list);
            log.push(list.ownerDocument === document, d.getElementById("list"), list.isConnected,
                     document.querySelector(".x") === item, item.note, item.textContent);
            item.click();
            const own = document.createElement("i");
            own.textContent = "mine";
            d.body.append(own, "text");
            log.push(d.body.textContent.trim(), own.ownerDocument === d);
            const copy = document.importNode(own, true);
            log.push(copy.outerHTML, copy.ownerDocument === document, own.ownerDocument === d);
            log.push(document.adoptNode(own) === own, own.ownerDocument === document, own.parentNode);
            done(log);
        "#,
    );
    assert_eq!(
        out,
        "true,,true,true,kept,two,clicked,minetext,true,<i>mine</i>,true,true,true,true,"
    );
}

#[test]
fn mutations_are_observed_in_the_frame() {
    let out = run(
        "",
        r#"
            const f = add({ srcdoc: "<p id=p></p><script>new MutationObserver((r) => parent.postMessage(r.length, '*')).observe(p, { childList: true })</script>" });
            await loaded(f);
            f.contentDocument.getElementById("p").textContent = "new";
            done((await message()).data);
        "#,
    );
    assert_eq!(out, "1");
}

#[test]
fn scripts_run_in_order_in_a_frame() {
    let out = run_with(
        &[
            ("https://a.example/f", "<script>parent.order.push(document.readyState)</script><script src=1.js></script><script>parent.order.push(2)</script>
              <script defer src=3.js></script><script type=module>import { x } from './m.js'; parent.order.push(x)</script>
              <script>document.addEventListener('DOMContentLoaded', () => parent.order.push('ready')); onload = () => parent.order.push('load')</script>"),
            ("https://a.example/1.js", "parent.order.push(1)"),
            ("https://a.example/m.js", "export const x = 4; parent.order.push('m')"),
            ("https://a.example/3.js", "parent.order.push(3)"),
        ],
        "<script>var order = []</script>",
        r#"
            const f = add({ src: "/f" });
            await loaded(f);
            done(order);
        "#,
    );
    assert_eq!(out, "loading,1,2,3,m,4,ready,load");
}

#[test]
fn documents_can_be_written() {
    let out = run(
        "",
        r#"
            const f = add({});
            const d = f.contentDocument;
            d.open();
            d.write("<title>t</title><p id=a>one");
            d.write("</p><script>document.answer = 42; var x = document.getElementById('a').textContent<\/script>");
            d.close();
            log.push(d.answer, d.title, f.contentWindow.x, f.contentDocument === d);
            d.write("<b>again</b>");
            await loaded(f);
            log.push(d.body.innerHTML);
            done(log);
        "#,
    );
    assert_eq!(out, "42,t,one,true,<b>again</b>");
}

#[test]
fn a_page_can_write_while_it_loads() {
    let out = run(
        r#"<div id=d><script>
            document.write("<i id=i>1</i>");
            globalThis.first = document.getElementById("i").textContent;
            document.write("<u>");
            document.write("2</u><script>document.write('<s>3</s>')<\/script>");
            document.write("<b>4</b>");
        </script>5</div>"#,
        r#"
            const d = document.getElementById("d");
            for (const script of d.querySelectorAll("script")) script.remove();
            done([first, d.innerHTML].join());
        "#,
    );
    assert_eq!(out, "1,<i id=\"i\">1</i><u>2</u><s>3</s><b>4</b>5");
}

#[test]
fn location() {
    let mut test = Test::new(
        "<p id=part style='margin-top: 2000px'>x</p>",
        r#"
            addEventListener("hashchange", (event) => log.push(event.type, event.newURL));
            location.hash = "part";
            await wait();
            log.push(location.href, location.hash, scrollY > 0, String(location));
            history.pushState({ a: 1 }, "", "/other?q=1");
            log.push(location.pathname, location.search, history.state.a, document.URL,
                     attempt(() => history.pushState(null, "", "https://b.example/")));
            location = "next";
            document.location.assign("https://b.example/");
            log.push(attempt(() => location.assign("https://:80")));
            location.href = "file:///etc/passwd";
            done(log);
        "#,
        &[],
    );
    assert_eq!(
        test.run(),
        "hashchange,https://a.example/#part,https://a.example/#part,#part,true,https://a.example/#part,\
         /other,?q=1,1,https://a.example/other?q=1,SecurityError,SyntaxError"
    );
    let navigations: Vec<String> = test.navigations.try_iter().collect();
    assert_eq!(
        navigations,
        ["https://a.example/next", "https://b.example/"]
    );
}

#[test]
fn pages_that_contain_themselves_stop() {
    let out = run_with(
        &[
            ("https://a.example/f", "<iframe src=/g></iframe>"),
            ("https://a.example/g", "<iframe src=/f></iframe>"),
        ],
        "",
        r#"
            let w = add({ src: "/f" });
            await loaded(w);
            w = w.contentWindow;
            let depth = 0;
            while (w) { depth++; w = w[0]; }
            done(depth);
        "#,
    );
    assert_eq!(out, "3");
}

#[test]
fn cookies_are_not_available_to_frames_of_other_sites() {
    let page = "<script>document.cookie = 'x=1'; parent.postMessage([location.host, document.cookie], '*')</script>";
    let out = run_with(
        &[
            ("https://b.example/f", page),
            ("https://sub.a.example/f", page),
        ],
        "",
        r#"
            for (const host of ["b.example", "sub.a.example"]) {
                add({ src: `https://${host}/f` });
                log.push((await message()).data);
            }
            done(log);
        "#,
    );
    assert_eq!(out, "b.example,,sub.a.example,x=1");
}

#[test]
fn errors_are_reported_in_their_own_window() {
    let mut test = Test::new(
        "",
        r#"
            addEventListener("error", () => log.push("outer"));
            const f = add({ srcdoc: "<script>onerror = (m) => { parent.log2 = m; }; null.x</script>" });
            await loaded(f);
            setTimeout(() => done([log.length, typeof log2].join()), 100);
        "#,
        &[],
    );
    for _ in 0..20 {
        let now = test.doc.clock_now() + std::time::Duration::from_millis(20);
        test.doc.advance_clock_to(now);
        test.doc.poll(None);
    }
    assert_eq!(test.doc.take_js_errors().len(), 1);
    assert_eq!(test.doc.take_messages(), ["0,string"]);
}

#[test]
fn many_frames_are_cleaned_up() {
    let out = run(
        "",
        r#"
            for (let i = 0; i < 40; i++) {
                const f = add({ srcdoc: "<script>var data = new Array(1000).fill(document)</script>" });
                await loaded(f);
                f.remove();
            }
            done([length, document.querySelectorAll("iframe").length]);
        "#,
    );
    assert_eq!(out, "0,0");
}

#[test]
fn a_frame_without_anything_to_load_is_loaded_right_away() {
    let out = run(
        "",
        r#"
            const f = document.createElement("iframe");
            f.onload = () => log.push("load");
            document.body.append(f);
            log.push("appended");
            await wait();
            await wait();
            done(log);
        "#,
    );
    assert_eq!(out, "load,appended");
}

#[test]
fn handlers_in_attributes() {
    let out = run(
        r#"<form name=f><input name=other value=v><button type=button id=b title=T
             onclick="order.push(this === b, event.type, title, this.form.localName, typeof done); return false">x</button></form>
           <script>var order = [];</script>
           <iframe srcdoc=x onload="order.push('loaded')"></iframe>"#,
        r#"
            const b = document.getElementById("b");
            await wait();
            await wait();
            const event = new MouseEvent("click", { cancelable: true });
            log.push(b.dispatchEvent(event), order.splice(0));
            b.setAttribute("onclick", "order.push('changed')");
            b.addEventListener("click", () => order.push("listener"), { once: true });
            b.click();
            b.onclick = () => order.push("property");
            b.click();
            b.onclick = null;
            b.removeAttribute("onclick");
            b.click();
            document.body.setAttribute("onmessage", "order.push(event.data)");
            postMessage("message", "*");
            await wait();
            // The function of the page, not the handler itself
            window.onoffline = undefined;
            Object.defineProperty(window, "onoffline", { value: () => order.push("page"), configurable: true });
            document.body.setAttribute("onoffline", "onoffline()");
            dispatchEvent(new Event("offline"));
            done([...log, ...order]);
        "#,
    );
    assert_eq!(
        out,
        "false,loaded,true,click,T,form,function,changed,listener,property,message,page"
    );
}

#[test]
fn windows_are_only_opened_for_the_user() {
    let mut test = Test::new(
        "<iframe name=f></iframe>",
        r#"
            const f = document.querySelector("iframe");
            log.push(open("/popup"), open("/f", "f") === f.contentWindow);
            await loaded(f);
            done([...log, f.contentDocument.body.textContent]);
        "#,
        &[("https://a.example/f", "page")],
    );
    assert_eq!(test.run(), ",true,page");
    assert!(test.navigations.try_recv().is_err());
}

#[test]
fn links_and_forms_can_refer_to_a_frame() {
    let out = run_with(
        &[
            ("https://a.example/f", "link"),
            ("https://a.example/g?x=1", "form"),
        ],
        "<iframe name=f></iframe><a target=f href=/f>x</a><form target=f action=/g><input name=x value=1><button>x</button></form>",
        r#"
            const f = document.querySelector("iframe");
            for (const selector of ["a", "button"]) {
                document.querySelector(selector).click();
                await loaded(f);
                log.push(f.contentDocument.body.textContent);
            }
            done(log);
        "#,
    );
    assert_eq!(out, "link,form");
}
