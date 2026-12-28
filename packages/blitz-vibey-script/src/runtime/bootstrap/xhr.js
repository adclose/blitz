    // `XMLHttpRequest`, on top of the same requests as `fetch()`. Responses arrive as a whole.
    // https://xhr.spec.whatwg.org/
    if (typeof globalThis.XMLHttpRequest !== "function" && internalFetch) {
        const { send, Headers, Request, bytesOf } = internalFetch;
        const nativeDecode = __blitz_decode;
        const secret = {};
        const eventNames = ["loadstart", "progress", "abort", "error", "load", "timeout", "loadend"];

        // `on…` attributes, which only take what can be called or handles events
        const defineHandlers = (constructor, names) => {
            const handlers = new WeakMap();
            for (const name of names) {
                Object.defineProperty(constructor.prototype, `on${name}`, {
                    configurable: true,
                    enumerable: true,
                    get() { return handlers.get(this)?.[name] ?? null; },
                    set(value) {
                        if (!handlers.has(this)) handlers.set(this, {});
                        const isValid = typeof value === "function" ||
                            (typeof value === "object" && value !== null);
                        handlers.get(this)[name] = isValid ? value : null;
                    },
                });
            }
            constructor.hasHandlers = (key, target) =>
                key === secret && Object.values(handlers.get(target) ?? {}).some((handler) => handler);
        };

        let isListening;
        globalThis.XMLHttpRequestEventTarget = class XMLHttpRequestEventTarget extends EventTarget {
            #hasListeners = false;
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                super();
            }
            addEventListener(type, callback, options) {
                if (callback != null) this.#hasListeners = true;
                super.addEventListener(type, callback, options);
            }
            static {
                isListening = (target) =>
                    target.#hasListeners || hasHandlers(secret, target);
            }
        };
        defineHandlers(XMLHttpRequestEventTarget, eventNames);
        const hasHandlers = XMLHttpRequestEventTarget.hasHandlers;
        delete XMLHttpRequestEventTarget.hasHandlers;
        globalThis.XMLHttpRequestUpload =
            class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {};

        const fire = (target, name, loaded = 0, total = 0) => {
            const lengthComputable = total > 0;
            target.dispatchEvent(new ProgressEvent(name, { lengthComputable, loaded, total }));
        };
        // `type/subtype` and the charset of a content type
        const parseType = (text) => {
            const [essence, ...parameters] = String(text ?? "").split(";");
            const charset = parameters.map((parameter) => /^\s*charset\s*=\s*"?([^"\s]+)/i.exec(parameter))
                .find((match) => match)?.[1];
            const isValid = /^\s*[!#$%&'*+\-.^_`|~\w]+\/[!#$%&'*+\-.^_`|~\w]+\s*$/.test(essence);
            return { essence: isValid ? essence.trim().toLowerCase() : null, charset };
        };
        const decode = (bytes, label) => {
            if (label?.toLowerCase() === "x-user-defined") {
                let text = "";
                for (const byte of bytes) text += String.fromCharCode(byte < 0x80 ? byte : 0xf700 + byte);
                return text;
            }
            return nativeDecode(bytes.slice().buffer, label ?? "utf-8");
        };

        const UNSENT = 0, OPENED = 1, HEADERS_RECEIVED = 2, LOADING = 3, DONE = 4;
        const invalidState = (message) => new DOMException(message, "InvalidStateError");

        globalThis.XMLHttpRequest = class XMLHttpRequest extends XMLHttpRequestEventTarget {
            #state = UNSENT;
            #isSent = false;
            #method;
            #url;
            #isAsync = true;
            #headers;
            #authorization;
            #upload = new XMLHttpRequestUpload(secret);
            #isUploading = false;
            #withCredentials = false;
            #timeout = 0;
            #timer;
            #started = 0;
            #responseType = "";
            #mimeType = null;
            #response = null;
            #bytes = new Uint8Array();
            #value;
            #document_;
            // Which request responses belong to. Others are too late.
            #generation = 0;

            constructor() {
                super(secret);
            }

            get readyState() { return this.#state; }
            get upload() { return this.#upload; }
            get withCredentials() { return this.#withCredentials; }
            set withCredentials(value) {
                if (this.#state > OPENED || this.#isSent) throw invalidState("The request was already sent");
                this.#withCredentials = Boolean(value);
            }
            get timeout() { return this.#timeout; }
            set timeout(value) {
                if (!this.#isAsync) {
                    throw new DOMException("Synchronous requests can't have a timeout", "InvalidAccessError");
                }
                this.#timeout = Number(value) >>> 0;
                if (this.#isSent) this.#startTimer();
            }
            get responseType() { return this.#responseType; }
            set responseType(value) {
                if (!["", "arraybuffer", "blob", "document", "json", "text"].includes(String(value))) return;
                if (this.#state >= LOADING) throw invalidState("The response is already loading");
                if (!this.#isAsync) {
                    throw new DOMException("Synchronous requests can't have a type", "InvalidAccessError");
                }
                this.#responseType = String(value);
            }

            open(method, url, isAsync = true, user = null, password = null) {
                if (arguments.length < 2) throw new TypeError("The method and the URL are required");
                method = String(method);
                if (!/^[!#$%&'*+\-.^_`|~\w]+$/.test(method)) {
                    throw new DOMException("Invalid method", "SyntaxError");
                }
                if (/^(connect|trace|track)$/i.test(method)) {
                    throw new DOMException("The method isn't allowed", "SecurityError");
                }
                const base = location.href;
                url = String(url);
                if (user !== null && user !== undefined) user = String(user);
                if (password !== null && password !== undefined) password = String(password);
                if (!URL.canParse(url, base)) throw new DOMException("Invalid URL", "SyntaxError");
                isAsync = arguments.length < 3 || Boolean(isAsync);
                if (!isAsync && (this.#timeout !== 0 || this.#responseType !== "")) {
                    throw new DOMException(
                        "Synchronous requests can't have a timeout or a type", "InvalidAccessError");
                }
                this.#generation++;
                clearTimeout(this.#timer);
                this.#isSent = false;
                this.#isUploading = false;
                this.#method = method;
                url = new URL(url, base);
                user = user || decodeURIComponent(url.username);
                password = password || decodeURIComponent(url.password);
                url.username = url.password = "";
                this.#url = url.href;
                // Only the page's own server gets a password.
                this.#authorization = null;
                if ((user || password) && url.origin === location.origin) {
                    const bytes = new TextEncoder().encode(`${user}:${password}`);
                    this.#authorization = "Basic " + btoa(String.fromCharCode(...bytes));
                }
                this.#isAsync = isAsync;
                this.#headers = new Headers();
                this.#setResponse(null);
                if (this.#state !== OPENED) this.#setState(OPENED);
            }

            setRequestHeader(name, value) {
                if (arguments.length < 2) throw new TypeError("The name and the value are required");
                if (this.#state !== OPENED || this.#isSent) throw invalidState("The request isn't open");
                name = String(name);
                value = String(value);
                if (/[^\0-\xff]/.test(name + value)) {
                    throw new TypeError("Headers can't have characters above U+00FF");
                }
                try {
                    this.#headers.append(name, value);
                } catch (error) {
                    throw new DOMException(error.message, "SyntaxError");
                }
            }

            send(body = null) {
                const isBinary = isBuffer(body) || blobBytes.has(body);
                const isForm = body instanceof FormData;
                if (body !== null && !isBinary && !isForm && !(body instanceof URLSearchParams)) {
                    body = String(body);
                }
                if (this.#state !== OPENED || this.#isSent) throw invalidState("The request isn't open");
                const isRead = /^(get|head)$/i.test(this.#method);
                const headers = new Headers(this.#headers);
                if (this.#authorization && !headers.has("authorization")) {
                    headers.set("authorization", this.#authorization);
                }
                // Text is always sent as UTF-8.
                const type = headers.get("content-type");
                if (body !== null && !isBinary && !isForm && !isRead && type) {
                    headers.set("content-type",
                        type.replace(/(;\s*charset=)("[^"]*"|[^;\s]*)/i,
                            (all, prefix, charset) => /^"?utf-8"?$/i.test(charset) ? all : prefix + "UTF-8"));
                }
                const init = {
                    method: this.#method,
                    headers,
                    body: isRead ? null : body,
                    credentials: this.#withCredentials ? "include" : "same-origin",
                };
                const request = new Request(this.#url, init);
                const size = bytesOf(request)?.byteLength ?? 0;
                // Without listeners, other origins aren't asked for permission to report this.
                this.#isUploading = size > 0 && isListening(this.#upload);
                const needsPreflight = this.#isUploading;
                const generation = ++this.#generation;

                if (!this.#isAsync) {
                    let response;
                    try {
                        response = send(request, undefined, needsPreflight);
                    } catch (error) {
                        this.#state = DONE;
                        throw new DOMException(error.message, "NetworkError");
                    }
                    this.#setResponse(response);
                    this.#finish(generation);
                    return;
                }

                this.#isSent = true;
                this.#started = performance.now();
                fire(this, "loadstart");
                if (this.#isUploading && generation === this.#generation) {
                    fire(this.#upload, "loadstart", 0, size);
                }
                if (generation !== this.#generation || this.#state !== OPENED) return;
                this.#startTimer();
                const complete = (response) => {
                    if (generation !== this.#generation) return;
                    if (!response) return this.#fail("error");
                    this.#receive(response, generation, size);
                };
                try {
                    const response = send(request, complete, needsPreflight);
                    if (response) setTimeout(() => complete(response));
                } catch {
                    setTimeout(complete);
                }
            }

            abort() {
                this.#generation++;
                clearTimeout(this.#timer);
                if (this.#isSent) this.#fail("abort");
                if (this.#state === DONE) {
                    this.#state = UNSENT;
                    this.#setResponse(null);
                }
            }

            #setState(state) {
                this.#state = state;
                this.dispatchEvent(new Event("readystatechange"));
            }
            #setResponse(response) {
                this.#response = response;
                this.#bytes = (response && bytesOf(response)) || new Uint8Array();
                this.#value = undefined;
                this.#document_ = undefined;
            }
            #startTimer() {
                clearTimeout(this.#timer);
                if (this.#timeout === 0) return;
                const generation = this.#generation;
                const rest = this.#timeout - (performance.now() - this.#started);
                this.#timer = setTimeout(() => {
                    if (this.#isSent && generation === this.#generation) this.#fail("timeout");
                }, Math.max(rest, 0));
            }
            #receive(response, generation, uploaded) {
                const isCurrent = () => generation === this.#generation;
                clearTimeout(this.#timer);
                if (this.#isUploading) {
                    this.#isUploading = false;
                    for (const name of ["progress", "load", "loadend"]) {
                        fire(this.#upload, name, uploaded, uploaded);
                        if (!isCurrent()) return;
                    }
                }
                this.#setResponse(response);
                const bytes = this.#bytes;
                this.#bytes = new Uint8Array();
                this.#setState(HEADERS_RECEIVED);
                if (!isCurrent()) return;
                this.#bytes = bytes;
                if (bytes.byteLength > 0) {
                    this.#setState(LOADING);
                    if (!isCurrent()) return;
                }
                fire(this, "progress", ...this.#progress());
                if (!isCurrent()) return;
                this.#finish(generation);
            }
            #progress() {
                const total = Number(this.#response?.headers.get("content-length") ?? 0);
                const loaded = this.#bytes.byteLength;
                // The size of a compressed response says nothing.
                return [loaded, total === loaded ? total : 0];
            }
            #finish(generation) {
                this.#isSent = false;
                this.#setState(DONE);
                for (const name of ["load", "loadend"]) {
                    if (generation === this.#generation) fire(this, name, ...this.#progress());
                }
            }
            #fail(name) {
                const generation = ++this.#generation;
                const isUploading = this.#isUploading;
                clearTimeout(this.#timer);
                this.#isSent = false;
                this.#isUploading = false;
                this.#setResponse(null);
                this.#setState(DONE);
                const targets = isUploading ? [this.#upload, this] : [this];
                for (const target of targets) {
                    for (const event of [name, "loadend"]) {
                        if (generation === this.#generation) fire(target, event);
                    }
                }
            }

            get status() { return this.#response?.status ?? 0; }
            get statusText() { return this.#response?.statusText ?? ""; }
            get responseURL() { return this.#response?.url ?? ""; }
            getResponseHeader(name) {
                if (arguments.length < 1) throw new TypeError("The name is required");
                try {
                    return this.#response?.headers.get(name) ?? null;
                } catch {
                    return null;
                }
            }
            getAllResponseHeaders() {
                const headers = [...(this.#response?.headers ?? [])];
                return headers.map(([name, value]) => `${name}: ${value}\r\n`).join("");
            }
            overrideMimeType(type) {
                if (this.#state >= LOADING) throw invalidState("The response is already loading");
                const { essence, charset } = parseType(type);
                this.#mimeType = { essence: essence ?? "application/octet-stream", charset };
            }

            #text() {
                const charset = this.#mimeType?.charset ??
                    parseType(this.getResponseHeader("content-type")).charset;
                return decode(this.#bytes, charset);
            }
            #document() {
                const type = this.#mimeType?.essence ??
                    parseType(this.getResponseHeader("content-type") ?? "text/xml").essence;
                const isHtml = type === "text/html";
                // HTML is only parsed if a script asks for it.
                if (this.#bytes.length === 0 || (isHtml && this.#responseType === "")) return null;
                if (!isHtml && !/(^(text|application)\/|\+)xml$/.test(type ?? "")) return null;
                const result = new DOMParser().parseFromString(this.#text(), isHtml ? type : "text/xml");
                return result.querySelector("parsererror") && !isHtml ? null : result;
            }
            get responseText() {
                if (this.#responseType !== "" && this.#responseType !== "text") {
                    throw invalidState("The type of the response isn't text");
                }
                if (this.#state < LOADING) return "";
                return this.#value ??= this.#text();
            }
            get responseXML() {
                if (!["", "document"].includes(this.#responseType)) {
                    throw invalidState("The type of the response isn't document");
                }
                if (this.#responseType === "document") return this.response;
                if (this.#state !== DONE || !this.#response) return null;
                return this.#document_ ??= this.#document();
            }
            get response() {
                if (this.#responseType === "" || this.#responseType === "text") return this.responseText;
                if (this.#state !== DONE || !this.#response) return null;
                if (this.#value === undefined) {
                    if (this.#responseType === "arraybuffer") {
                        this.#value = this.#bytes.slice().buffer;
                    } else if (this.#responseType === "blob") {
                        const type = this.#mimeType?.essence ?? this.getResponseHeader("content-type") ?? "";
                        this.#value = new Blob([this.#bytes], { type });
                    } else if (this.#responseType === "document") {
                        this.#value = this.#document();
                    } else {
                        try {
                            this.#value = JSON.parse(new TextDecoder().decode(this.#bytes));
                        } catch {
                            this.#value = null;
                        }
                    }
                }
                return this.#value;
            }
        };
        defineHandlers(XMLHttpRequest, ["readystatechange"]);
        delete XMLHttpRequest.hasHandlers;
        const constants = { UNSENT, OPENED, HEADERS_RECEIVED, LOADING, DONE };
        for (const name of Object.keys(constants)) {
            for (const target of [XMLHttpRequest, XMLHttpRequest.prototype]) {
                Object.defineProperty(target, name, { value: constants[name], enumerable: true });
            }
        }
        for (const constructor of [XMLHttpRequestEventTarget, XMLHttpRequestUpload, XMLHttpRequest]) {
            const { name, prototype } = constructor;
            Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
            Object.defineProperty(globalThis, name, {
                value: constructor, writable: true, enumerable: false, configurable: true,
            });
        }
    }
