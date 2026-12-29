    // The Fetch API, on top of the `__blitz_fetch` native. That one decides what a script may
    // request and what it gets to see; nothing here is needed for security.
    // What `XMLHttpRequest` needs of it
    let internalFetch;
    if (typeof globalThis.fetch !== "function") {
        const nativeFetch = __blitz_fetch;
        const readBody = __blitz_read_body;
        const cancelBody = __blitz_cancel_body;
        const secret = {};

        class Headers {
            #map = new Map();
            constructor(init) {
                if (init === undefined) return;
                if (typeof init !== "object" || init === null) {
                    throw new TypeError("The headers must be an object");
                }
                if (typeof init[Symbol.iterator] === "function") {
                    for (const pair of init) {
                        const [name, value, ...rest] = pair;
                        if (value === undefined || rest.length > 0) {
                            throw new TypeError("Each header must be a name and a value");
                        }
                        this.append(name, value);
                    }
                } else {
                    for (const name of Object.keys(init)) this.append(name, init[name]);
                }
            }
            static #name(name) {
                name = String(name);
                if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(name)) {
                    throw new TypeError(`Invalid header name: ${name}`);
                }
                return name.toLowerCase();
            }
            static #value(value) {
                value = String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, "");
                if (/[\0\r\n]|[^\0-\xff]/.test(value)) throw new TypeError("Invalid header value");
                return value;
            }
            append(name, value) {
                const key = Headers.#name(name);
                value = Headers.#value(value);
                const existing = this.#map.get(key);
                this.#map.set(key, existing === undefined ? value : existing + ", " + value);
            }
            set(name, value) { this.#map.set(Headers.#name(name), Headers.#value(value)); }
            get(name) { return this.#map.get(Headers.#name(name)) ?? null; }
            has(name) { return this.#map.has(Headers.#name(name)); }
            delete(name) { this.#map.delete(Headers.#name(name)); }
            forEach(cb, thisArg) { for (const [k, v] of this) cb.call(thisArg, v, k, this); }
            *entries() { yield* [...this.#map.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1)); }
            *keys() { for (const [k] of this.entries()) yield k; }
            *values() { for (const [, v] of this.entries()) yield v; }
            [Symbol.iterator]() { return this.entries(); }
        }

        class FormData {
            #entries = [];
            constructor(form) {
                if (form === undefined) return;
                if (String(form?.tagName).toLowerCase() !== "form") {
                    throw new TypeError("The argument must be a form");
                }
                for (const control of form.elements) {
                    if (formValues.has(control) && !control.matches(":disabled")) {
                        const value = formValues.get(control);
                        const name = control.getAttribute("name");
                        if (value instanceof FormData) for (const [name, item] of value) this.append(name, item);
                        else if (value !== null && name) this.append(name, value);
                        continue;
                    }
                    if (!control.matches("input, select, textarea")) continue;
                    const name = control.getAttribute("name");
                    const type = control.getAttribute("type")?.toLowerCase();
                    if (!name || control.matches(":disabled")) continue;
                    if (["submit", "button", "image", "reset"].includes(type)) continue;
                    if (type === "file") {
                        const files = [...filesOf(control)];
                        if (files.length === 0) files.push(new File([], "", { type: "application/octet-stream" }));
                        for (const file of files) this.append(name, file);
                        continue;
                    }
                    if (["checkbox", "radio"].includes(type)) {
                        if (control.checked) this.append(name, control.getAttribute("value") ?? "on");
                    } else if (control.hasAttribute("multiple") && control.matches("select")) {
                        for (const option of control.selectedOptions) {
                            if (!option.matches(":disabled")) this.append(name, option.value);
                        }
                    } else {
                        this.append(name, control.value ?? "");
                    }
                }
            }
            static #value(value, args) {
                if (!blobBytes.has(value)) {
                    if (args.length > 2) throw new TypeError("Only files can have a name");
                    return String(value);
                }
                if (value instanceof File && args.length < 3) return value;
                const name = args.length > 2 ? args[2] : "blob";
                return new File([value], name, { type: value.type, lastModified: value.lastModified });
            }
            append(name, value) { this.#entries.push([String(name), FormData.#value(value, arguments)]); }
            set(name, value) {
                name = String(name);
                const index = this.#entries.findIndex(([other]) => other === name);
                if (index < 0) return this.append(...arguments);
                this.#entries = this.#entries.filter(([other], i) => i <= index || other !== name);
                this.#entries[index] = [name, FormData.#value(value, arguments)];
            }
            get(name) { return this.getAll(name)[0] ?? null; }
            getAll(name) {
                return this.#entries.filter(([other]) => other === String(name)).map(([, value]) => value);
            }
            has(name) { return this.#entries.some(([other]) => other === String(name)); }
            delete(name) { this.#entries = this.#entries.filter(([other]) => other !== String(name)); }
            forEach(cb, thisArg) { for (const [k, v] of this) cb.call(thisArg, v, k, this); }
            *entries() { for (const [k, v] of this.#entries) yield [k, v]; }
            *keys() { for (const [k] of this.#entries) yield k; }
            *values() { for (const [, v] of this.#entries) yield v; }
            [Symbol.iterator]() { return this.entries(); }
        }
        // https://html.spec.whatwg.org/#multipart-form-data
        const encodeForm = (form, boundary) => {
            const lines = (text) => text.replace(/\r\n?|\n/g, "\r\n");
            const escape = (text) =>
                text.replaceAll("\r", "%0D").replaceAll("\n", "%0A").replaceAll('"', "%22");
            const parts = [];
            for (const [name, value] of form) {
                parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${escape(lines(name))}"`);
                if (typeof value === "string") {
                    parts.push(`\r\n\r\n${lines(value)}\r\n`);
                } else {
                    parts.push(`; filename="${escape(value.name)}"\r\n`,
                        `Content-Type: ${value.type || "application/octet-stream"}\r\n\r\n`, value, "\r\n");
                }
            }
            return blobBytes.get(new Blob([...parts, `--${boundary}--\r\n`]));
        };

        const decodeForm = (bytes, boundary) => {
            // Each character stands for a byte, until it is known what it belongs to.
            let text = "";
            for (let i = 0; i < bytes.length; i += 8192) {
                text += String.fromCharCode(...bytes.subarray(i, i + 8192));
            }
            const form = new FormData();
            const encoded = (text) => Uint8Array.from(text, (char) => char.charCodeAt(0));
            const decoded = (text) => new TextDecoder().decode(encoded(text));
            const parts = `\r\n${text}`.split(`\r\n--${boundary}`);
            if (parts.length < 2 || !parts.at(-1).startsWith("--")) throw new TypeError("The form is incomplete");
            for (const part of parts.slice(1, -1)) {
                const end = part.indexOf("\r\n\r\n");
                const head = decoded(part.slice(0, end));
                const content = part.slice(end + 4);
                const name = /content-disposition:[^\r]*[;\s]name="([^"]*)"/i.exec(head)?.[1];
                if (end < 0 || name === undefined) throw new TypeError("The form is damaged");
                const unescape = (text) =>
                    text.replaceAll("%0D", "\r").replaceAll("%0A", "\n").replaceAll("%22", '"');
                const file = /content-disposition:[^\r]*filename="([^"]*)"/i.exec(head)?.[1];
                if (file === undefined) {
                    form.append(unescape(name), decoded(content));
                    continue;
                }
                const type = /content-type:\s*([^\r]*)/i.exec(head)?.[1] ?? "text/plain";
                form.append(unescape(name), new File([encoded(content)], unescape(file), { type }));
            }
            return form;
        };

        // A body that is still being loaded
        class Incoming {
            #native;
            #error;
            #reject;
            constructor(native) { this.#native = native; }
            // A buffer with what has arrived or with everything, or `null` if there is nothing left
            read(all) {
                return new Promise((resolve, reject) => {
                    if (this.#error) throw this.#error.reason;
                    this.#reject = reject;
                    const next = () => {
                        if (this.#error) return;
                        try {
                            const buffer = readBody(this.#native, all, next);
                            if (buffer !== undefined) resolve(buffer);
                        } catch (error) {
                            reject(error);
                        }
                    };
                    next();
                });
            }
            cancel(reason) {
                if (this.#error) return;
                this.#error = { reason };
                cancelBody(this.#native);
                this.#reject?.(reason);
            }
            // `onAbort` gets what makes the stream fail.
            stream(onAbort) {
                return streams().streamOfBytes.make({
                    start: (controller) => onAbort((reason) => controller.error(reason)),
                    pull: async (controller) => {
                        const buffer = await this.read(false);
                        if (buffer) controller.enqueue(new Uint8Array(buffer));
                        else controller.close();
                    },
                    cancel: (reason) => this.cancel(reason),
                });
            }
        }
        const isStream = (value) => value instanceof Object && Symbol.asyncIterator in value &&
            streams().streamOfBytes.is(value);

        // The bytes of a body, which nothing else refers to, and its content type
        const extract = (body) => {
            if (body instanceof ArrayBuffer) return [new Uint8Array(body.slice(0)), null];
            if (ArrayBuffer.isView(body)) {
                const end = body.byteOffset + body.byteLength;
                return [new Uint8Array(body.buffer.slice(body.byteOffset, end)), null];
            }
            if (blobBytes.has(body)) return [blobBytes.get(body).slice(), body.type || null];
            if (body instanceof FormData) {
                const random = () => Math.random().toString(36).slice(2);
                const boundary = `----blitz${random()}${random()}`;
                return [encodeForm(body, boundary), `multipart/form-data; boundary=${boundary}`];
            }
            const type = body instanceof URLSearchParams
                ? "application/x-www-form-urlencoded;charset=UTF-8"
                : "text/plain;charset=UTF-8";
            return [new TextEncoder().encode(String(body)), type];
        };

        class Body {
            // What the body is: `null`, an `Uint8Array`, an `Incoming`, or a stream once somebody
            // needs one
            #bytes = null;
            #incoming = null;
            #stream = null;
            #used = false;
            #abort = null;
            #headers;
            constructor(key, body, headers) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#headers = headers;
                if (body === null || body === undefined) return;
                if (body instanceof Incoming) {
                    this.#incoming = body;
                } else if (isStream(body)) {
                    const { isUsed, isLocked } = streams().streamOfBytes;
                    if (isUsed(body) || isLocked(body)) throw new TypeError("The stream was already used");
                    this.#stream = body;
                } else {
                    const [bytes, type] = extract(body);
                    this.#bytes = bytes;
                    if (type && !headers.has("content-type")) headers.set("content-type", type);
                }
            }
            #check() {
                if (this.bodyUsed || (this.#stream && this.#stream.locked)) {
                    throw new TypeError("The body was already used");
                }
            }
            static bytesOf(key, body) {
                if (key !== secret) throw new TypeError("Illegal invocation");
                body.#check();
                return body.#bytes;
            }
            // What another object can be made of
            static copyOf(key, body) {
                if (key !== secret) throw new TypeError("Illegal invocation");
                body.#check();
                if (body.#bytes) return body.#bytes;
                if (!body.#incoming && !body.#stream) return null;
                const [own, other] = body.body.tee();
                body.#stream = own;
                return other;
            }
            // Makes the rest of the body fail.
            static abort(key, body, reason) {
                if (key !== secret) throw new TypeError("Illegal invocation");
                body.#incoming?.cancel(reason);
                body.#abort?.(reason);
            }
            get body() {
                if (this.#stream) return this.#stream;
                if (this.#incoming) {
                    this.#stream = this.#incoming.stream((abort) => { this.#abort = abort; });
                } else if (this.#bytes) {
                    const bytes = this.#bytes;
                    this.#stream = streams().streamOfBytes.make({
                        start(controller) {
                            if (bytes.byteLength > 0) controller.enqueue(bytes);
                            controller.close();
                        },
                    });
                    this.#bytes = null;
                }
                return this.#stream;
            }
            get bodyUsed() {
                return this.#used || (this.#stream !== null && streams().streamOfBytes.isUsed(this.#stream));
            }
            async bytes() {
                this.#check();
                if (this.#stream) return streams().bytesOfStream(this.#stream);
                if (this.#bytes || this.#incoming) this.#used = true;
                if (!this.#incoming) return this.#bytes ?? new Uint8Array();
                return new Uint8Array(await this.#incoming.read(true) ?? 0);
            }
            async arrayBuffer() {
                const bytes = await this.bytes();
                return bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer;
            }
            async text() { return new TextDecoder().decode(await this.bytes()); }
            async blob() {
                const type = this.#headers.get("content-type") ?? "";
                return new Blob([await this.bytes()], { type });
            }
            async formData() {
                const type = this.#headers.get("content-type") ?? "";
                const bytes = await this.bytes();
                if (/^application\/x-www-form-urlencoded/i.test(type)) {
                    const form = new FormData();
                    for (const [name, value] of new URLSearchParams(new TextDecoder().decode(bytes))) {
                        form.append(name, value);
                    }
                    return form;
                }
                const boundary = /^multipart\/form-data.*;\s*boundary=(?:"([^"]+)"|([^;\s]+))/i.exec(type);
                if (!boundary) throw new TypeError("The body isn't a form");
                return decodeForm(bytes, boundary[1] ?? boundary[2]);
            }
            async json() { return JSON.parse(await this.text()); }
        }
        const define = (object, values) => {
            for (const name of Object.keys(values)) {
                Object.defineProperty(object, name, {
                    value: values[name], enumerable: true, configurable: true,
                });
            }
        };
        const pick = (value, fallback, allowed, name) => {
            if (value === undefined) return fallback;
            value = String(value);
            if (!allowed.includes(value)) throw new TypeError(`Invalid ${name}: ${value}`);
            return value;
        };

        class Request extends Body {
            constructor(input, init = {}) {
                init = init ?? {};
                const from = input instanceof Request ? input : null;
                const headers = new Headers(init.headers ?? from?.headers);
                let method = String(init.method ?? from?.method ?? "GET");
                if (/^(delete|get|head|options|post|put)$/i.test(method)) method = method.toUpperCase();
                if (/^(connect|trace|track)$/i.test(method) || !/^[!#$%&'*+\-.^_`|~\w]+$/.test(method)) {
                    throw new TypeError(`Invalid method: ${method}`);
                }
                const body = init.body ?? (from ? Body.copyOf(secret, from) : null);
                if (body !== null && (method === "GET" || method === "HEAD")) {
                    throw new TypeError("A request with this method can't have a body");
                }
                super(secret, body, headers);
                const base = globalThis.location?.href;
                const url = from ? from.url : String(input);
                define(this, {
                    url: URL.canParse(url, base) ? new URL(url, base).href : url,
                    method,
                    headers,
                    mode: pick(init.mode, from?.mode ?? "cors", ["cors", "no-cors", "same-origin"], "mode"),
                    credentials: pick(init.credentials, from?.credentials ?? "same-origin",
                        ["omit", "same-origin", "include"], "credentials"),
                    redirect: pick(init.redirect, from?.redirect ?? "follow",
                        ["follow", "error", "manual"], "redirect"),
                    cache: pick(init.cache, from?.cache ?? "default",
                        ["default", "no-store", "reload", "no-cache", "force-cache"], "cache"),
                    signal: init.signal ?? from?.signal ?? new AbortController().signal,
                });
            }
            clone() {
                return new Request(this);
            }
        }

        const hasNullBody = (status) => [101, 103, 204, 205, 304].includes(status);

        class Response extends Body {
            constructor(body = null, init = {}, internal) {
                init = init ?? {};
                const isInternal = internal?.key === secret;
                const status = init.status === undefined ? 200 : Number(init.status);
                if (!isInternal && (!Number.isInteger(status) || status < 200 || status > 599)) {
                    throw new RangeError("The status provided (" + status + ") is outside the range [200, 599].");
                }
                if (body !== null && body !== undefined && hasNullBody(status)) {
                    throw new TypeError("A response with this status can't have a body");
                }
                const headers = new Headers(init.headers);
                super(secret, body, headers);
                define(this, {
                    status,
                    statusText: init.statusText === undefined ? "" : String(init.statusText),
                    headers,
                    url: isInternal ? internal.url : "",
                    type: isInternal ? internal.type : "default",
                    redirected: isInternal ? internal.redirected : false,
                });
            }
            get ok() { return this.status >= 200 && this.status <= 299; }
            clone() {
                const { url, type, redirected } = this;
                return new Response(Body.copyOf(secret, this), this, { key: secret, url, type, redirected });
            }
            static json(data, init = {}) {
                const headers = new Headers(init?.headers);
                if (!headers.has("content-type")) headers.set("content-type", "application/json");
                return new Response(JSON.stringify(data), { ...init, headers });
            }
            static error() {
                return new Response(null, { status: 0 },
                    { key: secret, url: "", type: "error", redirected: false });
            }
        }

        // Send a request, and call `callback` with a response or with `undefined` and an error.
        // If there is a response already, or without a callback, this returns it instead.
        // The body of the response can arrive later if it `isStreamed`.
        const send = (request, callback, needsPreflight = false, isStreamed = false) => {
            const { url, method, headers, mode, credentials, redirect, cache } = request;
            const convert = ([status, url, body, type, redirected, flat, statusText]) => {
                const headers = [];
                for (let i = 0; i < flat.length; i += 2) headers.push([flat[i], flat[i + 1]]);
                const isEmpty = method === "HEAD" || status === 0 || hasNullBody(status);
                if (!isEmpty && !(body instanceof ArrayBuffer)) body = new Incoming(body);
                return new Response(isEmpty ? null : body, { status, statusText, headers },
                    { key: secret, url, type, redirected });
            };
            const response = nativeFetch(
                url, method, [...headers].flat(), Body.bytesOf(secret, request)?.buffer,
                [mode, credentials, redirect, cache, needsPreflight, isStreamed],
                callback && ((response, error) => {
                    if (response) callback(convert(response));
                    else callback(undefined, error);
                }),
            );
            return response && convert(response);
        };
        internalFetch = { send, Headers, Request, bytesOf: (body) => Body.bytesOf(secret, body) };

        globalThis.FormData = FormData;
        globalThis.Headers = Headers;
        globalThis.Request = Request;
        globalThis.Response = Response;
        globalThis.fetch = async function fetch(input, init) {
            let request = new Request(input, init);
            const { signal } = request;
            signal.throwIfAborted();
            if (isStream(init?.body)) {
                // It can only be sent as a whole.
                const { bytesOfStream } = streams();
                request = new Request(request, { body: await bytesOfStream(request.body) });
                signal.throwIfAborted();
            }
            return new Promise((resolve, reject) => {
                let received;
                signal.addEventListener("abort", () => {
                    reject(signal.reason);
                    if (received) Body.abort(secret, received, signal.reason);
                }, { once: true });
                const receive = (response, error) => {
                    if (!response) return reject(error);
                    received = response;
                    if (signal.aborted) Body.abort(secret, response, signal.reason);
                    resolve(response);
                };
                const response = send(request, receive, false, true);
                // Otherwise it is on its way.
                if (response) receive(response);
            });
        };
    }
