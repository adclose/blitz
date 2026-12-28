//! Scripts on other threads

use std::time::{Duration, Instant};

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

struct Page(ScriptDocument);

impl Page {
    fn new(script: &str) -> Self {
        let html = format!(
            "<script>
            const log = (...values) => __blitz_send_message(values.join(' '));
            const start = (code, options) => new Worker(URL.createObjectURL(new Blob([code])), options);
            {script}
            </script>"
        );
        let config = DocumentConfig {
            base_url: Some("http://example.test/dir/page.html".into()),
            ..Default::default()
        };
        let mut doc = ScriptDocument::from_html(&html, config);
        doc.execute_scripts();
        Self(doc)
    }

    #[track_caller]
    fn expect(&mut self, expected: &[&str]) {
        let start = Instant::now();
        let mut messages = Vec::new();
        while messages.len() < expected.len() && start.elapsed() < Duration::from_secs(20) {
            self.0.poll(None);
            messages.extend(self.0.take_messages());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(messages, expected);
        assert_eq!(self.0.take_js_errors(), Vec::<String>::new());
    }
}

#[test]
fn messages_and_scope() {
    let mut page = Page::new(
        r#"
        const worker = start(`
            postMessage([typeof window, typeof document, typeof localStorage, typeof HTMLElement, typeof importScripts, name,
                self instanceof DedicatedWorkerGlobalScope, String(self), location.origin].join());
            onmessage = ({ data }) => {
                if (data === "end") { close(); postMessage("late"); return; }
                data.list.push(data.map.get("a"), data.bytes.length);
                self.postMessage(data);
            };
            addEventListener("message", (event) => { if (event.data === "end") return; setTimeout(() => postMessage("timer"), 5); });
        `, { name: "helper" });
        worker.onmessage = ({ data }) => {
            log(typeof data === "string" ? data : [data.list, data.date instanceof Date]);
            if (data === "timer") worker.postMessage("end");
        };
        worker.postMessage({ list: [1], map: new Map([["a", 2]]), bytes: new Uint8Array(3), date: new Date() });
        "#,
    );
    page.expect(&[
        "undefined,undefined,undefined,undefined,function,helper,true,[object DedicatedWorkerGlobalScope],http://example.test",
        "1,2,3,true",
        "timer",
    ]);
}

#[test]
fn errors_and_ends() {
    let mut page = Page::new(
        r#"
        const failure = (create) => { try { create(); return "none"; } catch (error) { return error.name; } };
        log(failure(() => new Worker("https://other.test/a.js")), failure(() => new Worker("a.js", { type: "x" })), failure(() => new Worker()));
        const worker = start(`setTimeout(() => { throw new RangeError("oh no"); }, 1); onmessage = () => postMessage("still here");`);
        worker.onerror = (event) => {
            event.preventDefault();
            log("error", event.message.includes("oh no"));
            worker.postMessage(1);
        };
        worker.onmessage = ({ data }) => {
            log(data);
            worker.terminate();
            worker.postMessage(1);
            const port = new MessageChannel().port1;
            log(failure(() => worker.postMessage(port, [port])));
        };
        "#,
    );
    page.expect(&[
        "SecurityError TypeError TypeError",
        "error true",
        "still here",
        "DataCloneError",
    ]);
}

#[test]
fn what_workers_can_use() {
    let mut page = Page::new(
        r##"
        const library = URL.createObjectURL(new Blob(["var answer = 42;"]));
        const module = URL.createObjectURL(new Blob(["export const value = 7;"]));
        const worker = start(`
            importScripts("${library}");
            let failed;
            try { importScripts("nonsense:x"); } catch (error) { failed = error.name; }
            const channel = new BroadcastChannel("all");
            channel.postMessage("hi");
            const canvas = new OffscreenCanvas(2, 2);
            const ctx = canvas.getContext("2d");
            ctx.fillStyle = "red";
            ctx.fillRect(0, 0, 2, 2);
            (async () => {
                const text = await (await fetch("data:text/plain,abc")).text();
                const hash = await crypto.subtle.digest("SHA-256", new Uint8Array(1));
                const url = new URL("x", location.href).href;
                postMessage([answer, failed, text, hash.byteLength, url, ctx.getImageData(1, 1, 1, 1).data.join("/")].join());
            })();
        `);
        new BroadcastChannel("all").onmessage = (event) => log("broadcast", event.data);
        worker.onmessage = ({ data }) => {
            log(data);
            start(`import { value } from "${module}"; postMessage(value);`, { type: "module" }).onmessage = ({ data }) => log(data);
        };
        "##,
    );
    page.expect(&[
        "broadcast hi",
        "42,NetworkError,abc,32,http://example.test/dir/x,255/0/0/255",
        "7",
    ]);
}

/// Work goes on at the same time.
#[test]
fn workers_run_in_parallel() {
    let mut page = Page::new(
        r#"
        let ticks = 0;
        const timer = setInterval(() => ticks++, 1);
        const worker = start(`let sum = 0; const end = Date.now() + 200; while (Date.now() < end) sum++; postMessage(sum > 0);`);
        worker.onmessage = ({ data }) => { clearInterval(timer); log(data, ticks > 5); };
        "#,
    );
    page.expect(&["true true"]);
}
