//! `DOMParser`, documents that are not shown, and `NodeIterator`

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use blitz_dom::DocumentConfig;
use blitz_traits::net::{NetHandler, NetProvider, Request};
use blitz_vibey_script::ScriptDocument;

#[derive(Default)]
struct CountingNet(AtomicUsize);

impl NetProvider for CountingNet {
    fn fetch(&self, _: usize, _: Request, _: Box<dyn NetHandler>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn run(script: &str) -> (Vec<String>, usize) {
    let html = format!(
        r#"<html><head><title>page</title></head><body><p id=p>page</p><script>
            const log = __blitz_send_message;
            const parse = (markup, type = "text/html") => new DOMParser().parseFromString(markup, type);
            {script}
        </script></body></html>"#
    );
    let net = Arc::new(CountingNet::default());
    let config = DocumentConfig {
        html_parser_provider: Some(Arc::new(blitz_html::HtmlProvider)),
        net_provider: Some(net.clone()),
        base_url: Some("https://example.com/".to_string()),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    (doc.take_messages(), net.0.load(Ordering::Relaxed))
}

#[test]
fn html() {
    let (messages, _) = run(r#"
        const doc = parse("<!doctype html><title>other</title><p id=p class=c>one<p>two");
        log([doc instanceof Document, doc === document, doc.nodeType, doc.contentType].join());
        log([doc.title, document.title, doc.body.children.length].join());
        const p = doc.getElementById("p");
        log([p.textContent, document.getElementById("p").textContent].join());
        log([p.ownerDocument === doc, p.isConnected, document.contains(p), p.getRootNode() === doc].join());
        log([doc.querySelector("p.c") === p, doc.querySelectorAll("p").length,
            document.querySelectorAll("p").length, doc.getElementsByTagName("p").length,
            doc.getElementsByClassName("c").length].join());
        log([doc.defaultView, doc.location, doc.cookie, doc.readyState, doc.ownerDocument].join());
        log(doc.documentElement.outerHTML);
        document.body.append(p);
        log([p.ownerDocument === document, doc.body.children.length, document.querySelector(".c") === p].join());
        const made = doc.createElement("i");
        log([made.ownerDocument === doc, document.createElement("i").ownerDocument === document].join());
    "#);
    assert_eq!(
        messages,
        [
            "true,false,9,text/html",
            "other,page,2",
            "one,page",
            "true,true,false,true",
            "true,2,1,2,1",
            ",,,complete,",
            "<html><head><title>other</title></head><body><p id=\"p\" class=\"c\">one</p><p>two</p></body></html>",
            "true,1,true",
            "true,true",
        ]
    );
}

/// Sanitizers rely on this.
#[test]
fn nothing_runs_or_loads() {
    let (messages, requests) = run(r#"
        globalThis.x = 0;
        customElements.define("x-a", class extends HTMLElement { constructor() { super(); x++; } });
        const doc = parse(`
            <link rel=stylesheet href=/a.css><style>@import "/b.css"; p { color: red }</style>
            <body onload="x++"><img src=/c.png onerror="x++"><script>x++<\/script><script src=/d.js><\/script>
            <iframe src=/e></iframe><x-a></x-a><template><script>x++<\/script></template>`);
        doc.querySelector("img").setAttribute("src", "/f.png");
        doc.createElement("x-a");
        doc.querySelector("x-a").cloneNode();
        const other = document.implementation.createHTMLDocument("t");
        other.body.innerHTML = "<img src=/g.png><x-a></x-a>";
        log(x);
        // The scripts don't run either when they move into the page.
        document.body.append(...doc.querySelectorAll("script"));
        document.body.append(doc.querySelector("template").content.cloneNode(true));
        log(x);
        document.body.append(doc.querySelector("x-a"));
        log(x);
        log(getComputedStyle(document.getElementById("p")).color);
    "#);
    assert_eq!(messages, ["0", "0", "1", "rgb(0, 0, 0)"]);
    assert_eq!(requests, 0);
}

#[test]
fn xml() {
    let (messages, _) = run(r#"
        const doc = parse(`<?xml version="1.0"?><Root a="1"><Item>x</Item></Root>`, "text/xml");
        log([doc.documentElement.localName, doc.querySelector("Item").textContent, doc.body, doc.contentType].join());
        const svg = parse(`<svg xmlns="http://www.w3.org/2000/svg"><g/></svg>`, "image/svg+xml").documentElement;
        log([svg instanceof SVGElement, svg.children.length].join());
        const bad = parse("<a><b></a>", "application/xml");
        log(bad.getElementsByTagName("parsererror").length);
        const empty = document.implementation.createDocument(null, "r");
        log([empty.documentElement.localName, empty.childNodes.length].join());
        const div = doc.createElementNS("http://www.w3.org/1999/xhtml", "div");
        doc.documentElement.append(div);
        const before = div.tagName;
        document.body.append(div);
        log([before, div.tagName, new Document().childNodes.length, div.baseURI].join());
        try { parse("", "text/plain"); } catch (e) { log(e.name); }
    "#);
    assert_eq!(
        messages,
        [
            "Root,x,,text/xml",
            "true,1",
            "1",
            "r,1",
            "div,DIV,0,https://example.com/",
            "TypeError"
        ]
    );
}

#[test]
fn node_iterators() {
    let (messages, _) = run(r#"
        const doc = parse("<div id=a><i id=b>x</i><i id=c><u id=d></u></i></div><b id=e></b>");
        const name = (node) => node && (node.id || node.nodeName);
        const all = (it, step) => { const r = []; let n; while ((n = it[step]())) r.push(name(n)); return r.join(); };
        const it = doc.createNodeIterator(doc.body, NodeFilter.SHOW_ELEMENT);
        log(all(it, "nextNode"));
        log(all(it, "previousNode"));
        const some = doc.createNodeIterator(doc.body, NodeFilter.SHOW_ELEMENT,
            (node) => node.localName === "i" ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT);
        log(all(some, "nextNode"));

        // Like a sanitizer: what follows a removed node is still found.
        const removing = doc.createNodeIterator(doc.body, NodeFilter.SHOW_ELEMENT);
        const seen = [];
        let node;
        while ((node = removing.nextNode())) {
            seen.push(name(node));
            if (node.localName === "i") node.remove();
        }
        log(seen.join());
        log([name(removing.referenceNode), removing.pointerBeforeReferenceNode].join());
    "#);
    assert_eq!(
        messages,
        [
            "BODY,a,b,c,d,e",
            "e,d,c,b,a,BODY",
            "BODY,a,d,e",
            "BODY,a,b,c,e",
            "e,false",
        ]
    );
}
