    // The Fetch API, on top of the `__blitz_fetch` native. That one decides what a script may
    // request and what it gets to see; nothing here is needed for security. Bodies are
    // read as a whole, so there are no streams.
    // What `XMLHttpRequest` needs of it
    let internalFetch;
    if (typeof globalThis.fetch !== "function") {
        const nativeFetch = __blitz_fetch;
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

        // Only with text, as there are no files
        class FormData {
            #entries = [];
            constructor(form) {
                if (form === undefined) return;
                if (String(form?.tagName).toLowerCase() !== "form") {
                    throw new TypeError("The argument must be a form");
                }
                for (const control of form.querySelectorAll("input, select, textarea")) {
                    const name = control.getAttribute("name");
                    const type = control.getAttribute("type")?.toLowerCase();
                    if (!name || control.matches(":disabled")) continue;
                    if (["submit", "button", "image", "reset", "file"].includes(type)) continue;
                    if (["checkbox", "radio"].includes(type)) {
                        if (control.checked) this.append(name, control.getAttribute("value") ?? "on");
                    } else if (control.hasAttribute("multiple") && control.matches("select")) {
                        for (const option of control.querySelectorAll("option[selected]")) {
                            this.append(name, option.value);
                        }
                    } else {
                        this.append(name, control.value ?? "");
                    }
                }
            }
            append(name, value) { this.#entries.push([String(name), String(value)]); }
            set(name, value) {
                name = String(name);
                const index = this.#entries.findIndex(([other]) => other === name);
                if (index < 0) return this.append(name, value);
                this.#entries = this.#entries.filter(([other], i) => i <= index || other !== name);
                this.#entries[index] = [name, String(value)];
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
            let text = "";
            for (const [name, value] of form) {
                const escaped = lines(name).replaceAll("\r", "%0D").replaceAll("\n", "%0A")
                    .replaceAll('"', "%22");
                text += `--${boundary}\r\nContent-Disposition: form-data; name="${escaped}"\r\n\r\n`;
                text += lines(value) + "\r\n";
            }
            return new TextEncoder().encode(`${text}--${boundary}--\r\n`);
        };

        // The bytes of a body, which nothing else refers to, and its content type
        const extract = (body) => {
            if (body instanceof ArrayBuffer) return [new Uint8Array(body.slice(0)), null];
            if (ArrayBuffer.isView(body)) {
                const end = body.byteOffset + body.byteLength;
                return [new Uint8Array(body.buffer.slice(body.byteOffset, end)), null];
            }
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
            // `null` or an `Uint8Array`
            #bytes = null;
            #used = false;
            constructor(key, body, headers) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                if (body === null || body === undefined) return;
                const [bytes, type] = extract(body);
                this.#bytes = bytes;
                if (type && !headers.has("content-type")) headers.set("content-type", type);
            }
            static bytesOf(key, body) {
                if (key !== secret) throw new TypeError("Illegal invocation");
                if (body.#used) throw new TypeError("The body was already used");
                return body.#bytes;
            }
            get bodyUsed() { return this.#used; }
            async bytes() {
                if (this.#used) throw new TypeError("The body was already used");
                if (this.#bytes) this.#used = true;
                return this.#bytes ?? new Uint8Array();
            }
            async arrayBuffer() {
                const bytes = await this.bytes();
                return bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer;
            }
            async text() { return new TextDecoder().decode(await this.bytes()); }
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
                const body = init.body ?? (from ? Body.bytesOf(secret, from) : null);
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
                Body.bytesOf(secret, this);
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
                return new Response(Body.bytesOf(secret, this), this, { key: secret, url, type, redirected });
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
        const send = (request, callback, needsPreflight = false) => {
            const { url, method, headers, mode, credentials, redirect, cache } = request;
            const convert = ([status, url, body, type, redirected, flat, statusText]) => {
                const headers = [];
                for (let i = 0; i < flat.length; i += 2) headers.push([flat[i], flat[i + 1]]);
                const isEmpty = method === "HEAD" || status === 0 || hasNullBody(status);
                return new Response(isEmpty ? null : body, { status, statusText, headers },
                    { key: secret, url, type, redirected });
            };
            const response = nativeFetch(
                url, method, [...headers].flat(), Body.bytesOf(secret, request)?.buffer,
                [mode, credentials, redirect, cache, needsPreflight],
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
        globalThis.fetch = function fetch(input, init) {
            return new Promise((resolve, reject) => {
                const request = new Request(input, init);
                const { signal } = request;
                signal.throwIfAborted();
                signal.addEventListener("abort", () => reject(signal.reason), { once: true });
                const response = send(request, (response, error) => {
                    if (response) resolve(response);
                    else reject(error);
                });
                // Otherwise it is on its way.
                if (response) resolve(response);
            });
        };
    }
