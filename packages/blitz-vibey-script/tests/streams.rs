//! Streams, responses that arrive in parts, and connections that stay open

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::net::{
    BodyPart, BodySink, HeaderMap, NetHandler, NetProvider, Request, ResponseKind, ScriptCallback,
    ScriptRequest, ScriptResponse, SocketCallback, SocketCommand, SocketEvent, SocketRequest,
    SocketSender,
};
use blitz_vibey_script::{ScriptDocument, Storage};

type Sockets = Vec<(SocketRequest, Arc<SocketCallback>)>;

/// A server that tests answer themselves
#[derive(Default)]
struct Server {
    requests: Mutex<VecDeque<(ScriptRequest, ScriptCallback)>>,
    sockets: Mutex<Sockets>,
    commands: Arc<Mutex<Vec<SocketCommand>>>,
}

impl NetProvider for Server {
    fn fetch(&self, _: usize, _: Request, _: Box<dyn NetHandler>) {}

    fn fetch_for_script(&self, _: usize, request: ScriptRequest, callback: ScriptCallback) {
        self.requests.lock().unwrap().push_back((request, callback));
    }

    fn open_socket(
        &self,
        _: usize,
        request: SocketRequest,
        report: SocketCallback,
    ) -> Option<SocketSender> {
        self.sockets.lock().unwrap().push((request, report.into()));
        let commands = Arc::clone(&self.commands);
        Some(Box::new(move |command| {
            commands.lock().unwrap().push(command)
        }))
    }
}

impl Server {
    /// Answer the oldest request. The body follows.
    fn respond(&self, content_type: &str) -> (ScriptRequest, BodySink) {
        let (request, callback) = self.requests.lock().unwrap().pop_front().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("content-type", content_type.parse().unwrap());
        callback(Ok(ScriptResponse {
            kind: ResponseKind::Basic,
            url: request.request.url.to_string(),
            redirected: false,
            status: 200,
            status_text: "OK".to_string(),
            headers,
            body: Default::default(),
        }));
        let sink = request.body_sink.clone().unwrap();
        (request, sink)
    }
}

struct Page {
    doc: ScriptDocument,
    server: Arc<Server>,
}

impl Page {
    fn new(script: &str) -> Self {
        Self::with_storage(script, &Storage::new())
    }

    fn with_storage(script: &str, storage: &Storage) -> Self {
        let server = Arc::new(Server::default());
        let html = format!(
            "<body><script>
            const log = (...values) => __blitz_send_message(values.join(' '));
            const run = async () => {{ {script} }};
            run().catch((error) => log('failed', error, error?.stack));
            </script>"
        );
        let config = DocumentConfig {
            base_url: Some("http://example.test/dir/page.html".into()),
            net_provider: Some(server.clone()),
            ..Default::default()
        };
        let doc = ScriptDocument::from_html(&html, config);
        let mut doc = doc.with_storage(storage.clone(), Storage::new());
        doc.execute_scripts();
        Self { doc, server }
    }

    #[track_caller]
    fn expect(&mut self, expected: &[&str]) {
        for _ in 0..5 {
            self.doc.poll(None);
        }
        assert_eq!(self.doc.take_messages(), expected);
        assert_eq!(self.doc.take_js_errors(), Vec::<String>::new());
    }
}

fn data(text: &str) -> BodyPart {
    BodyPart::Data(text.to_string().into())
}

#[test]
fn stream_interfaces() {
    let mut page = Page::new(
        r#"
        const collect = async (stream) => { const all = []; for await (const it of stream) all.push(it); return all; };
        const double = new TransformStream({ transform(it, to) { to.enqueue(it * 2); }, flush(to) { to.enqueue("end"); } });
        log(await collect(ReadableStream.from([1, 2, 3]).pipeThrough(double)));
        const [a, b] = ReadableStream.from("xyz").tee();
        log(await collect(a), await collect(b));

        const written = [];
        const slow = new WritableStream({ async write(it) { await null; written.push(it); }, close() { written.push("closed"); } });
        await ReadableStream.from([1, 2]).pipeTo(slow);
        log(written, slow.locked);
        const failing = new WritableStream({ write() { throw new Error("full"); } });
        let reason;
        const source = new ReadableStream({ pull(to) { to.enqueue(1); }, cancel(it) { reason = it.message; } });
        try { await source.pipeTo(failing); } catch (error) { log(error.message, reason); }

        const reader = new ReadableStream({ start(it) { it.enqueue(1); it.error(new TypeError("bad")); } }).getReader();
        try { await reader.read(); } catch (error) { log(error.name, await reader.closed.catch((it) => it.message)); }
        const bytes = new ReadableStream({ type: "bytes", start(it) { it.enqueue(new Uint8Array([1, 2, 3])); it.close(); } });
        const byob = bytes.getReader({ mode: "byob" });
        log((await byob.read(new Uint8Array(2))).value, (await byob.read(new Uint8Array(2))).value);

        const text = ReadableStream.from([new Uint8Array([0xe2, 0x82]), new Uint8Array([0xac])]);
        log(await collect(text.pipeThrough(new TextDecoderStream())));
        const decoder = new TextDecoder("utf-8", { fatal: true });
        log(decoder.decode(new Uint8Array([0xc3]), { stream: true }) + decoder.decode(new Uint8Array([0xa9])));
        try { decoder.decode(new Uint8Array([0xff])); } catch (error) { log(error.name); }
        log(new TextDecoder("latin1").encoding, new TextDecoder("shift_jis").decode(new Uint8Array([0x82, 0xa0])));
        log(await new Response(new Blob(["a", "b"]).stream()).text());
        log(await new Response(ReadableStream.from([new Uint8Array([104]), new Uint8Array([105])])).text());
        log(Object.prototype.toString.call(new ReadableStream()), "ReadableStream" in window);
        "#,
    );
    page.expect(&[
        "2,4,6,end",
        "x,y,z x,y,z",
        "1,2,closed false",
        "full full",
        "TypeError bad",
        "1,2 3",
        "€",
        "é",
        "TypeError",
        "windows-1252 あ",
        "ab",
        "hi",
        "[object ReadableStream] true",
    ]);
}

#[test]
fn responses_in_parts() {
    let mut page = Page::new(
        r#"
        const response = await fetch("a");
        log("head", response.status, response.bodyUsed);
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        for (;;) {
            const { value, done } = await reader.read();
            if (done) break;
            log("part", decoder.decode(value, { stream: true }));
        }
        log("end", response.bodyUsed, await response.text().catch((error) => error.name));

        const other = await fetch("b");
        const copy = other.clone();
        log(await other.text(), await copy.text());
        const json = await fetch("c");
        log((await json.json()).a);
        const bad = await fetch("d");
        log(await bad.text().catch((error) => error.name));

        const controller = new AbortController();
        const aborted = await fetch("e", { signal: controller.signal });
        const text = aborted.text();
        controller.abort();
        log(await text.catch((error) => error.name));
        "#,
    );
    let (_, body) = page.server.respond("text/plain");
    page.expect(&["head 200 false"]);
    assert!(body.send(data("on")));
    page.expect(&["part on"]);
    assert!(body.send(data("e, ")));
    assert!(body.send(data("two")));
    page.expect(&["part e, two"]);
    assert!(body.send(BodyPart::End));
    page.expect(&["end true TypeError"]);

    let (_, body) = page.server.respond("text/plain");
    body.send(data("x"));
    page.expect(&[]);
    body.send(data("y"));
    body.send(BodyPart::End);
    page.expect(&["xy xy"]);
    let (_, body) = page.server.respond("application/json");
    page.expect(&[]);
    body.send(data("{\"a\":"));
    page.expect(&[]);
    body.send(data("5}"));
    body.send(BodyPart::End);
    page.expect(&["5"]);
    let (_, body) = page.server.respond("text/plain");
    body.send(data("x"));
    body.send(BodyPart::Error("lost".to_string()));
    page.expect(&["TypeError"]);

    let (request, body) = page.server.respond("text/plain");
    page.expect(&["AbortError"]);
    assert!(request.request.signal.unwrap().aborted());
    assert!(!body.send(data("x")));
}

#[test]
fn event_sources() {
    let mut page = Page::new(
        r#"
        const source = new EventSource("events");
        log(source.url, source.readyState, EventSource.OPEN);
        source.onopen = () => log("open", source.readyState);
        source.onmessage = (event) => log("message", JSON.stringify(event.data), event.lastEventId, event.origin);
        source.addEventListener("special", (event) => { log("special", event.data); });
        source.onerror = () => log("error", source.readyState);
        window.source = source;
        "#,
    );
    page.expect(&["http://example.test/dir/events 0 1"]);
    let (request, body) = page.server.respond("text/event-stream; charset=utf-8");
    assert_eq!(request.request.headers["accept"], "text/event-stream");
    assert!(!request.may_use_cache);
    page.expect(&["open 1"]);
    body.send(data(": comment\nretry: 1\ndata: a\ndata:b\nid: 7\n"));
    page.expect(&[]);
    body.send(data("\nevent: special\ndata: c\r\n\r"));
    body.send(data("\ndata: \u{e9}"));
    page.expect(&[r#"message "a\nb" 7 http://example.test"#, "special c"]);
    body.send(BodyPart::End);
    page.expect(&["error 0"]);
    std::thread::sleep(std::time::Duration::from_millis(10));
    page.expect(&[]);
    // It connects again, and says what it has got last.
    let (request, body) = page.server.respond("text/event-stream");
    assert_eq!(request.request.headers["last-event-id"], "7");
    page.expect(&["open 1"]);
    body.send(BodyPart::Error("lost".to_string()));
    page.expect(&["error 0"]);
    std::thread::sleep(std::time::Duration::from_millis(10));
    page.expect(&[]);
    page.server.respond("text/html");
    page.expect(&["error 2"]);
    assert!(page.server.requests.lock().unwrap().is_empty());
}

#[test]
fn web_sockets() {
    let mut page = Page::new(
        r#"
        const failure = (create) => { try { create(); } catch (error) { return error.name; } };
        log(failure(() => new WebSocket("ftp://a.test/")), failure(() => new WebSocket("ws://a.test/#x")),
            failure(() => new WebSocket("ws://a.test/", ["a", "a"])));
        const socket = new WebSocket("/chat", ["a", "b"]);
        log(socket.url, socket.readyState, socket.binaryType, failure(() => socket.send("early")));
        socket.onopen = () => {
            log("open", socket.protocol, socket.readyState);
            socket.send("é");
            socket.send(new Uint8Array([1, 2, 3]).subarray(1));
            log(socket.bufferedAmount);
        };
        socket.onmessage = async ({ data, origin }) => {
            log("message", typeof data === "string" ? data : `${data.constructor.name} ${data.size ?? data.byteLength}`, origin);
            socket.binaryType = "arraybuffer";
            if (data === "stop") {
                log(socket.bufferedAmount, failure(() => socket.close(5)));
                socket.close(3001, "enough");
                log(socket.readyState);
            }
        };
        socket.onclose = (event) => log("close", event.code, event.reason, event.wasClean, socket.readyState);
        "#,
    );
    page.expect(&[
        "SyntaxError SyntaxError SyntaxError",
        "ws://example.test/chat 0 blob InvalidStateError",
    ]);
    let (request, report) = page.server.sockets.lock().unwrap().pop().unwrap();
    assert_eq!(request.request.url.as_str(), "ws://example.test/chat");
    assert_eq!(request.protocols, ["a", "b"]);
    assert_eq!(request.origin.ascii_serialization(), "http://example.test");
    let protocol = "b".to_string();
    report(SocketEvent::Opened { protocol });
    page.expect(&["open b 1", "4"]);
    let commands = std::mem::take(&mut *page.server.commands.lock().unwrap());
    assert!(
        matches!(&commands[..], [SocketCommand::Text(text), SocketCommand::Binary(data)]
        if text == "é" && data == &[2, 3][..])
    );
    report(SocketEvent::Sent(2));
    report(SocketEvent::Binary(vec![0; 5].into()));
    report(SocketEvent::Binary(vec![0; 5].into()));
    report(SocketEvent::Text("stop".to_string()));
    let origin = "ws://example.test";
    page.expect(&[
        &format!("message Blob 5 {origin}"),
        &format!("message ArrayBuffer 5 {origin}"),
        &format!("message stop {origin}"),
        "2 InvalidAccessError",
        "2",
    ]);
    let commands = std::mem::take(&mut *page.server.commands.lock().unwrap());
    assert!(
        matches!(&commands[..], [SocketCommand::Close(Some((3001, reason)))] if reason == "enough")
    );
    report(SocketEvent::Closed {
        code: 3001,
        reason: "enough".to_string(),
        was_clean: true,
    });
    page.expect(&["close 3001 enough true 3"]);
}

#[test]
fn channels_between_pages() {
    let storage = Storage::new();
    let script = r#"
        const channel = new BroadcastChannel("news");
        channel.onmessage = ({ data, origin, source }) => log(name, data.text, data.date instanceof Date, origin, source);
        new BroadcastChannel("other").onmessage = () => log("wrong");
    "#;
    let named = |name: &str| format!("const name = '{name}'; {script}");
    let mut first = Page::with_storage(&named("first"), &storage);
    let mut second = Page::with_storage(
        &format!(
            "{}
            const own = new BroadcastChannel('news');
            own.onmessage = () => log('not for the sender');
            own.postMessage({{ text: 'hello', date: new Date() }});
            own.close();
            try {{ own.postMessage(1); }} catch (error) {{ log(error.name); }}",
            named("second")
        ),
        &storage,
    );
    second.expect(&[
        "InvalidStateError",
        "second hello true http://example.test ",
    ]);
    first.expect(&["first hello true http://example.test "]);
}
