//! `localStorage`, `sessionStorage`, blobs and `crypto`

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{ScriptDocument, Storage};

fn page(url: Option<&str>, script: &str, storage: &(Storage, Storage)) -> ScriptDocument {
    let html = format!(
        r#"<!DOCTYPE html><body><input type=file id=file><script>
            const log = [];
            const done = (value) => __blitz_send_message(String(value));
            const wait = (time = 50) => new Promise((resolve) => setTimeout(resolve, time));
            const attempt = (f) => {{ try {{ return String(f()); }} catch (error) {{ return error.name; }} }};
            const bytes = (b) => [...new Uint8Array(b)].join(" ");
            (async () => {{ {script} }})().catch((error) => done("error: " + error));
        </script></body>"#
    );
    let config = DocumentConfig {
        base_url: url.map(str::to_string),
        ..Default::default()
    };
    ScriptDocument::from_html(&html, config)
        .with_virtual_time()
        .with_storage(storage.0.clone(), storage.1.clone())
}

fn finish(doc: &mut ScriptDocument) -> String {
    for _ in 0..500 {
        let now = doc.clock_now();
        doc.inner_mut().resolve_frame(now);
        doc.poll(None);
        assert_eq!(doc.take_js_errors(), Vec::<String>::new());
        if let Some(message) = doc.take_messages().pop() {
            return message;
        }
        let next = doc.next_deadline().unwrap_or(now);
        doc.advance_clock_to(next.max(now + std::time::Duration::from_millis(1)));
    }
    panic!("the script did not finish");
}

fn run(script: &str) -> String {
    finish(&mut page(
        Some("https://a.example/"),
        script,
        &Default::default(),
    ))
}

#[test]
fn storage_has_items() {
    let out = run(r#"
        const s = localStorage;
        s.setItem("b", 1);
        s.a = null;
        s["key with space"] = "x";
        s.setItem("length", "strange");
        log.push(s.length, s.getItem("b"), s.a, s.missing, s.getItem("missing"), s.key(0), s.key(9));
        log.push(Object.keys(s).join("/"), "b" in s, "missing" in s, JSON.stringify(s));
        delete s.b;
        s.removeItem("missing");
        log.push(s.b, s.length, s === localStorage, s === sessionStorage, s instanceof Storage,
                 Object.prototype.toString.call(s), attempt(() => new Storage()), attempt(() => s.getItem()));
        s.setItem("\ud800ä€", "\udc00");
        log.push(s.getItem("\ud800ä€") === "\udc00");
        s.clear();
        done([...log, s.length]);
    "#);
    assert_eq!(
        out,
        "4,1,null,,,b,,b/a/key with space,true,false,{\"b\":\"1\",\"a\":\"null\",\"key with space\":\"x\"},\
         ,3,true,false,true,[object Storage],TypeError,TypeError,true,0"
    );
}

#[test]
fn storage_has_a_limit() {
    let out = run(r#"
        const s = localStorage;
        s.big = "x".repeat(5 * 1024 * 1024 - 3);
        log.push(attempt(() => { s.setItem("a", "b"); }), s.length);
        s.big = "";
        s.a = "b";
        done([...log, s.length]);
    "#);
    assert_eq!(out, "QuotaExceededError,1,2");
}

#[test]
fn storage_is_shared_by_documents_of_an_origin() {
    let local = Storage::new();
    let tabs = [(); 2].map(|_| (local.clone(), Storage::new()));
    let listen = r#"
        addEventListener("storage", (e) => {
            log.push([e.key, e.oldValue, e.newValue, e.url, e.storageArea === localStorage, e.isTrusted]);
            if (e.key === null) done(log.join(";"));
        });
    "#;
    let mut first = page(Some("https://a.example/1"), listen, &tabs[0]);
    first.execute_scripts();
    first.poll(None);
    let write = r#"
        addEventListener("storage", () => log.push("own"));
        localStorage.x = 1; localStorage.x = 1; localStorage.x = 2; sessionStorage.y = 1;
        delete localStorage.x;
        localStorage.z = 1;
        localStorage.clear();
        await wait();
        done(log.length);
    "#;
    assert_eq!(
        finish(&mut page(Some("https://a.example/2"), write, &tabs[1])),
        "0"
    );
    let url = "https://a.example/2,true,true";
    assert_eq!(
        finish(&mut first),
        format!("x,,1,{url};x,1,2,{url};x,2,,{url};z,,1,{url};,,,{url}")
    );

    // Other origins have their own.
    let read = "localStorage.a = 1; done([localStorage.x, localStorage.length])";
    for other in [
        "https://b.example/",
        "http://a.example/",
        "https://a.example:8080/",
    ] {
        assert_eq!(finish(&mut page(Some(other), read, &tabs[0])), ",1");
    }
    // The next page in the same tab
    let again = "done([sessionStorage.y, sessionStorage.length])";
    let page = |tab: usize| finish(&mut page(Some("https://a.example/3"), again, &tabs[tab]));
    assert_eq!(page(1), "1,1");
    assert_eq!(page(0), ",0");
}

#[test]
fn some_documents_have_no_storage() {
    let out = run(r#"
        const f = document.createElement("iframe");
        f.sandbox = "allow-scripts";
        f.srcdoc = `<script>try { localStorage } catch (e) { parent.postMessage(e.name, "*") }<\/script>`;
        addEventListener("message", (event) => done(event.data));
        document.body.append(f);
    "#
    .replace("</script", "<\\/script")
    .as_str());
    assert_eq!(out, "SecurityError");
    // A part of the application
    let own = page(
        None,
        "localStorage.a = 1; done(localStorage.a)",
        &Default::default(),
    );
    assert_eq!(finish(&mut { own }), "1");
}

#[test]
fn blobs() {
    let out = run(r#"
        const b = new Blob(["ä", new Uint8Array([1, 2, 3]).subarray(1), new Blob(["x"]).slice(0, 1), 5], { type: "Text/Plain" });
        log.push(b.size, b.type, bytes(await b.arrayBuffer()), await b.slice(-2).text(), b.slice(1, 3, "a/b").type);
        const f = new File(["ab"], "n.txt", { lastModified: 7 });
        log.push(f.name, f.lastModified, f instanceof Blob, f.type, await f.text(), String(f), String(b));
        const url = URL.createObjectURL(f), other = URL.createObjectURL(f);
        log.push(/^blob:https:\/\/a\.example\/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(url),
                 url !== other, await (await fetch(url)).text());
        URL.revokeObjectURL(url);
        log.push(await fetch(url).catch((error) => error.name));
        log.push(attempt(() => new Blob("text")), attempt(() => URL.createObjectURL({})));
        done(log);
    "#);
    assert_eq!(
        out,
        "6,text/plain,195 164 2 3 120 53,x5,a/b,n.txt,7,true,,ab,[object File],[object Blob],true,true,ab,TypeError,TypeError,TypeError"
    );
}

#[test]
fn blobs_can_be_read_sent_and_run() {
    let out = run(r#"
        const read = (method, ...args) => new Promise((resolve) => {
            const reader = new FileReader();
            reader.onload = () => resolve(reader.result);
            reader[method](...args);
        });
        const b = new Blob(["\u00e4"], { type: "text/x" });
        log.push(await read("readAsText", b), await read("readAsDataURL", b),
                 bytes(await read("readAsArrayBuffer", b)), (await read("readAsBinaryString", b)).length);
        const reader = new FileReader();
        for (const type of ["loadstart", "load", "loadend", "abort"]) reader.addEventListener(type, () => log.push(type));
        reader.readAsText(b);
        log.push(reader.readyState, attempt(() => reader.readAsText(b)));
        reader.abort();
        log.push(reader.readyState, reader.error.name);

        const form = new FormData();
        form.append("t", "1\n2");
        form.append("f", new Blob(["\0\xff"], { type: "a/b" }), 'na"me');
        const copy = await new Response(form).formData();
        const file = copy.get("f");
        log.push(JSON.stringify(copy.get("t")), file.name, file.type, bytes(await file.arrayBuffer()));
        const clone = structuredClone({ b, f: file });
        log.push(clone.b !== b, clone.b.type, clone.f.name, await clone.b.text());
        log.push((await new Response(b).blob()).type);

        globalThis.ran = 0;
        const script = document.createElement("script");
        script.src = URL.createObjectURL(new Blob(["ran = 1"]));
        await new Promise((resolve) => { script.onload = resolve; document.body.append(script); });
        const frame = document.createElement("iframe");
        frame.src = URL.createObjectURL(new Blob(["<b>page</b><script>parent.ran++<\/script>"], { type: "text/html" }));
        await new Promise((resolve) => { frame.onload = resolve; document.body.append(frame); });
        log.push(ran, frame.contentDocument.body.textContent.slice(0, 4), frame.contentWindow.location.protocol);
        log.push(document.getElementById("file").files.length);
        done(log);
    "#.replace("</script", "<\\/script").as_str());
    assert_eq!(
        out,
        "ä,data:text/x;base64,w6Q=,195 164,2,1,InvalidStateError,abort,loadend,2,AbortError,\
         \"1\\r\\n2\",na\"me,a/b,0 195 191,true,text/x,na\"me,ä,text/x,2,page,blob:,0"
    );
}

#[test]
fn crypto() {
    let out = run(r#"
        const hex = (buffer) => [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, "0")).join("");
        const data = new TextEncoder().encode("abc");
        for (const name of ["SHA-1", "sha-256", { name: "SHA-512" }]) {
            log.push(hex(await crypto.subtle.digest(name, data)).slice(0, 16));
        }
        const array = new Uint32Array(8);
        log.push(crypto.getRandomValues(array) === array, new Set(array).size > 4,
                 crypto.randomUUID() !== crypto.randomUUID(), crypto.randomUUID().length,
                 attempt(() => crypto.getRandomValues(new Float32Array(1))),
                 attempt(() => crypto.getRandomValues(new Uint8Array(65537))),
                 await crypto.subtle.digest("MD5", data).catch((error) => error.name));
        done(log);
    "#);
    assert_eq!(
        out,
        "a9993e364706816a,ba7816bf8f01cfea,ddaf35a193617aba,true,true,true,36,TypeMismatchError,\
         QuotaExceededError,NotSupportedError"
    );
}
