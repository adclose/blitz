// Connections that stay open
(function ({ document, blobBytes, internalFetch, natives }) {
    const constants = (constructor, names) => names.forEach((name, value) => {
        for (const target of [constructor, constructor.prototype]) {
            Object.defineProperty(target, name, { value, enumerable: true });
        }
    });
    const finishInterface = (constructor, events) => {
        const { prototype, name } = constructor;
        const handlers = new WeakMap();
        for (const event of events) {
            Object.defineProperty(prototype, `on${event}`, {
                configurable: true,
                enumerable: true,
                get() { return handlers.get(this)?.[event] ?? null; },
                set(value) {
                    if (!handlers.has(this)) handlers.set(this, {});
                    const isValid = typeof value === "function" || (typeof value === "object" && value !== null);
                    handlers.get(this)[event] = isValid ? value : null;
                },
            });
        }
        for (const key of Object.getOwnPropertyNames(prototype)) {
            if (key !== "constructor") Object.defineProperty(prototype, key, { enumerable: true });
        }
        Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
    };
    const trusted = (event) => Object.defineProperty(event, "isTrusted", { value: true });

    // https://websockets.spec.whatwg.org/
    const [openSocket, sendToSocket, closeSocket] = natives;
    const [CONNECTING, OPEN, CLOSING, CLOSED] = [0, 1, 2, 3];
    const isBuffer = (value) => value instanceof ArrayBuffer || ArrayBuffer.isView(value);
    class WebSocket extends EventTarget {
        #id;
        #url;
        #state = CONNECTING;
        #protocol = "";
        #buffered = 0;
        #binaryType = "blob";
        constructor(url, protocols = []) {
            super();
            const syntaxError = (message) => new DOMException(message, "SyntaxError");
            let parsed;
            try { parsed = new URL(String(url), document.baseURI); } catch {
                throw syntaxError(`"${url}" is not a valid URL`);
            }
            const scheme = { "http:": "ws:", "https:": "wss:" }[parsed.protocol] ?? parsed.protocol;
            if (scheme !== "ws:" && scheme !== "wss:") throw syntaxError("The URL isn't one of a WebSocket");
            if (parsed.href.includes("#")) throw syntaxError("The URL can't have a fragment");
            this.#url = scheme + parsed.href.slice(parsed.protocol.length);
            protocols = typeof protocols === "object" && protocols !== null && Symbol.iterator in protocols
                ? [...protocols].map(String) : [String(protocols)];
            const isValid = protocols.every((name) => /^[!#$%&'*+\-.^_`|~\w]+$/.test(name));
            if (!isValid || new Set(protocols.map((name) => name.toLowerCase())).size !== protocols.length) {
                throw syntaxError("The protocols are invalid");
            }
            this.#id = openSocket(this.#url, protocols, (name, ...details) => this.#handle(name, ...details));
        }
        #handle(name, data, reason, wasClean) {
            const fire = (event) => { this.dispatchEvent(trusted(event)); };
            if (name === "sent") {
                this.#buffered -= data;
            } else if (name === "open") {
                if (this.#state !== CONNECTING) return;
                this.#state = OPEN;
                this.#protocol = data;
                fire(new Event("open"));
            } else if (name === "message") {
                if (this.#state !== OPEN) return;
                if (typeof data !== "string" && this.#binaryType === "blob") data = new Blob([data]);
                fire(new MessageEvent("message", { data, origin: new URL(this.#url).origin }));
            } else if (name === "error") {
                this.#state = CLOSED;
                console.warn(`The WebSocket connection to ${this.#url} has failed: ${data}`);
                fire(new Event("error"));
            } else {
                this.#state = CLOSED;
                fire(new CloseEvent("close", { code: data, reason, wasClean }));
            }
        }
        get url() { return this.#url; }
        get readyState() { return this.#state; }
        get bufferedAmount() { return this.#buffered; }
        get extensions() { return ""; }
        get protocol() { return this.#protocol; }
        get binaryType() { return this.#binaryType; }
        set binaryType(type) {
            if (["blob", "arraybuffer"].includes(String(type))) this.#binaryType = String(type);
        }
        send(data) {
            if (arguments.length === 0) throw new TypeError("There is nothing to send");
            if (this.#state === CONNECTING) {
                throw new DOMException("The connection isn't open yet", "InvalidStateError");
            }
            if (blobBytes.has(data)) data = blobBytes.get(data);
            if (ArrayBuffer.isView(data)) {
                const { buffer, byteOffset, byteLength } = data;
                data = byteLength === buffer.byteLength ? buffer : buffer.slice(byteOffset, byteOffset + byteLength);
            } else if (!isBuffer(data)) {
                data = String(data);
            }
            if (this.#state === OPEN) this.#buffered += sendToSocket(this.#id, data);
            else this.#buffered += typeof data === "string" ? new TextEncoder().encode(data).length : data.byteLength;
        }
        close(code, reason) {
            if (code !== undefined) {
                code = Number(code) & 0xffff;
                if (code !== 1000 && !(code >= 3000 && code <= 4999)) {
                    throw new DOMException(`The code ${code} can't be used`, "InvalidAccessError");
                }
            }
            reason = reason === undefined ? "" : String(reason);
            if (new TextEncoder().encode(reason).length > 123) {
                throw new DOMException("The reason is too long", "SyntaxError");
            }
            if (this.#state === CLOSING || this.#state === CLOSED) return;
            this.#state = CLOSING;
            closeSocket(this.#id, code ?? (reason ? 1000 : undefined), reason);
        }
    }
    constants(WebSocket, ["CONNECTING", "OPEN", "CLOSING", "CLOSED"]);
    finishInterface(WebSocket, ["open", "error", "close", "message"]);

    // https://html.spec.whatwg.org/#server-sent-events
    const ENDED = 2;
    const { send, Request } = internalFetch;
    class EventSource extends EventTarget {
        #url;
        #withCredentials;
        #state = CONNECTING;
        #lastId = "";
        #delay = 3000;
        #timer;
        #abort;
        constructor(url, options) {
            super();
            try { this.#url = new URL(String(url), document.baseURI).href; } catch {
                throw new DOMException(`"${url}" is not a valid URL`, "SyntaxError");
            }
            this.#withCredentials = !!options?.withCredentials;
            this.#connect();
        }
        get url() { return this.#url; }
        get withCredentials() { return this.#withCredentials; }
        get readyState() { return this.#state; }
        close() {
            this.#state = ENDED;
            clearTimeout(this.#timer);
            this.#abort?.abort();
        }
        #fire(event) { this.dispatchEvent(trusted(event)); }
        #fail() {
            if (this.#state === ENDED) return;
            this.#state = ENDED;
            this.#fire(new Event("error"));
        }
        #reconnect() {
            if (this.#state === ENDED) return;
            this.#state = CONNECTING;
            this.#fire(new Event("error"));
            if (this.#state === CONNECTING) this.#timer = setTimeout(() => this.#connect(), this.#delay);
        }
        #connect() {
            const headers = { accept: "text/event-stream", "cache-control": "no-cache" };
            if (this.#lastId) {
                // Headers are bytes, not text.
                headers["last-event-id"] = String.fromCharCode(...new TextEncoder().encode(this.#lastId));
            }
            this.#abort = new AbortController();
            const { signal } = this.#abort;
            const request = new Request(this.#url, {
                headers, signal, cache: "no-store",
                credentials: this.#withCredentials ? "include" : "same-origin",
            });
            const receive = (response) => {
                if (this.#state === ENDED || signal.aborted) return;
                if (!response) return this.#reconnect();
                const type = response.headers.get("content-type") ?? "";
                if (response.status !== 200 || !/^\s*text\/event-stream\s*(;|$)/i.test(type)) return this.#fail();
                this.#read(response, signal).catch(() => {}).then(() => {
                    if (!signal.aborted) this.#reconnect();
                });
            };
            try {
                const response = send(request, receive, false, true);
                if (response) setTimeout(() => receive(response));
            } catch {
                setTimeout(() => this.#fail());
            }
        }
        async #read(response, signal) {
            this.#state = OPEN;
            this.#fire(new Event("open"));
            const { origin } = new URL(response.url || this.#url);
            const reader = response.body.getReader();
            signal.addEventListener("abort", () => reader.cancel().catch(() => {}));
            const decoder = new TextDecoder();
            let rest = "";
            let data = "";
            let type = "";
            let id = this.#lastId;
            const handle = (line) => {
                if (line === "") {
                    this.#lastId = id;
                    if (data !== "") {
                        const event = new MessageEvent(type || "message", {
                            data: data.slice(0, -1), origin, lastEventId: id,
                        });
                        data = type = "";
                        this.#fire(event);
                    }
                    type = "";
                    return;
                }
                const colon = line.indexOf(":");
                if (colon === 0) return;
                const name = colon < 0 ? line : line.slice(0, colon);
                const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
                if (name === "data") data += value + "\n";
                else if (name === "event") type = value;
                else if (name === "id" && !value.includes("\0")) id = value;
                else if (name === "retry" && /^[0-9]+$/.test(value)) this.#delay = Number(value);
            };
            for (;;) {
                const { value, done } = await reader.read();
                if (done || signal.aborted) return;
                rest += decoder.decode(value, { stream: true });
                // A line feed after a carriage return may still be on its way.
                let end;
                let start = 0;
                const breaks = /\r\n|\n|\r(?!$)/g;
                while ((end = breaks.exec(rest))) {
                    handle(rest.slice(start, end.index));
                    start = breaks.lastIndex;
                    if (signal.aborted) return;
                }
                rest = rest.slice(start);
            }
        }
    }
    constants(EventSource, ["CONNECTING", "OPEN", "CLOSED"]);
    finishInterface(EventSource, ["open", "message", "error"]);
    return { WebSocket, EventSource };
})
