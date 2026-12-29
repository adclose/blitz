    // `document.write()`. Documents have been parsed completely when their scripts run, so what a
    // script writes is inserted after the script.
    // https://html.spec.whatwg.org/#dynamic-markup-insertion
    const parseDocument = __blitz_parse_document;
    const parseFragment = __blitz_parse_fragment;
    const markWritten = __blitz_mark_written;
    delete globalThis.__blitz_mark_written;
    const takeMode = __blitz_take_mode;
    delete globalThis.__blitz_take_mode;
    const NOT_IN_HEAD = ":not(base, basefont, bgsound, link, meta, noscript, script, style, template, title)";
    const VOID = /^(area|base|br|col|embed|hr|img|input|link|meta|param|source|track|wbr|p|li|td|tr)$/i;

    // What `open()` has started, until `close()`
    let content = null;
    // By the script that has written something: `html` that isn't complete, and the last node
    const written = new Map();

    const inOrder = (scripts) => {
        for (const script of scripts) {
            script.async = false;
            markWritten(script);
        }
    };
    // Whether all elements that begin in it end there too
    const isComplete = (html) => {
        let depth = 0;
        for (const [, end, name] of html.matchAll(/<(\/?)([a-z][^\s/>]*)(?:"[^"]*"|'[^']*'|[^'">])*>/gi)) {
            if (!VOID.test(name)) depth += end ? -1 : 1;
        }
        return depth <= 0 && html.lastIndexOf("<") <= html.lastIndexOf(">");
    };
    const insert = (script) => {
        let { html, last } = written.get(script);
        if (html === "") return;
        // The last node can be a script that has written something itself.
        while (last !== script && written.has(last)) last = written.get(last).last;
        const fragment = parseFragment(document.body ?? null, html);
        const nodes = [...fragment.childNodes];
        if (nodes.length === 0) return;
        inOrder(fragment.querySelectorAll("script"));
        written.set(script, { html: "", last: nodes[nodes.length - 1] });
        const isContent = nodes.some((node) => node.nodeType === 1 && node.matches(NOT_IN_HEAD));
        if (isContent && last.parentNode === document.head && document.body) {
            document.body.prepend(fragment);
        } else if (last.parentNode) {
            last.parentNode.insertBefore(fragment, last.nextSibling);
        }
    };
    const finish = () => {
        if (content === null) return;
        const html = content;
        content = null;
        const parsed = parseDocument(html, "text/html", true);
        inOrder(parsed.querySelectorAll("script"));
        takeMode(parsed);
        document.replaceChildren(...parsed.childNodes);
        setTimeout(() => {
            document.dispatchEvent(new Event("DOMContentLoaded", { bubbles: true }));
            dispatchTrusted(new Event("load"));
            reportLoadAgain();
        });
    };
    const check = (target) => {
        if (target === document) return;
        throw new DOMException("This document can't be written to", "InvalidStateError");
    };
    const isParsing = () => document.readyState === "loading" && document.currentScript !== null;

    define(documentProto, {
        open() {
            check(this);
            if (!isParsing()) content ??= "";
            return this;
        },
        write(...text) {
            check(this);
            const html = text.map(String).join("");
            if (content !== null) {
                content += html;
                return;
            }
            const script = document.currentScript;
            if (!isParsing()) {
                content = html;
                setTimeout(finish);
                return;
            }
            if (!written.has(script)) written.set(script, { html: "", last: script });
            const entry = written.get(script);
            entry.html += html;
            if (isComplete(entry.html)) insert(script);
            else queueMicrotask(() => insert(script));
        },
        writeln(...text) { this.write(...text, "\n"); },
        close() {
            check(this);
            finish();
        },
    });
