    // Messages between windows, and between the ports of a channel
    // https://html.spec.whatwg.org/#web-messaging
    const { prepare, restore } = __blitz_clone;
    delete globalThis.__blitz_clone;

    const portIds = new WeakMap();
    // Ports that listen are kept, whether or not anything else refers to them.
    const listening = new Map();
    __blitz_set_messages({ prepare, restore, listen: (port, dispatchEvent) => listening.set(port, { dispatchEvent }) });
    delete globalThis.__blitz_set_messages;
    const handlers = new WeakMap();
    const cloneError = (message) => new DOMException(message, "DataCloneError");

    // Returns what `value` is sent as, and the ports that go with it.
    const serialize = (value, transfer, sender) => {
        const ports = [...transfer ?? []].filter((item) => {
            const isPort = portIds.has(item);
            if (!isPort && !ArrayBuffer.isView(item) && !(item instanceof ArrayBuffer)) {
                throw cloneError("This can't be transferred");
            }
            return isPort;
        });
        if (new Set(ports).size !== ports.length || ports.includes(sender)) {
            throw cloneError("A port can't be transferred like this");
        }
        const buffers = [...transfer ?? []].filter((item) => item instanceof ArrayBuffer);
        if (buffers.some((buffer) => buffer.detached)) throw cloneError("The buffer has been transferred already");
        const ids = ports.map((port) => portIds.get(port));
        if (ids.includes(null)) throw cloneError("The port has been transferred already");
        return { data: prepare(value, ports, (item) => portIds.has(item)), ports, ids, buffers };
    };
    const send = (deliver, { data, ports, ids, buffers }) => {
        try {
            deliver(data, ids);
        } catch (error) {
            throw error instanceof DOMException ? error : cloneError(error.message);
        }
        // The others have a copy, and the sender can't use them any more.
        for (const buffer of buffers) buffer.transfer(0);
        for (const port of ports) {
            listening.delete(portIds.get(port));
            portIds.set(port, null);
        }
    };

    const isOptions = (value) => typeof value === "object" && value !== null;
    postMessage = (id, args) => {
        if (args.length === 0) throw new TypeError("A message is required");
        const [message, second, third] = args;
        const options = isOptions(second) ? second : { targetOrigin: second, transfer: third };
        const target = options.targetOrigin === undefined ? "/" : String(options.targetOrigin);
        let origin = null;
        if (target === "/") {
            origin = ownOrigin();
        } else if (target !== "*") {
            try {
                origin = new URL(target).origin;
            } catch {
                throw new DOMException(`"${target}" is not an origin`, "SyntaxError");
            }
        }
        const content = serialize(message, options.transfer);
        send((data, ids) => postMessageTo(id, data, origin, ids), content);
    };
    define(globalThis, {
        postMessage(message, targetOrigin, transfer) { postMessage(own, [...arguments]); },
    });

    let isAllowed = false;
    class MessagePort extends EventTarget {
        constructor() {
            if (!isAllowed) throw new TypeError("Illegal constructor");
            super();
        }
        get onmessage() { return handlers.get(this) ?? null; }
        set onmessage(handler) {
            handlers.set(this, typeof handler === "function" ? handler : null);
            this.start();
        }
        postMessage(message, options) {
            if (arguments.length === 0) throw new TypeError("A message is required");
            const id = portIds.get(this);
            const transfer = Symbol.iterator in Object(options) ? options : options?.transfer;
            const content = serialize(message, transfer, this);
            if (id !== null) send((data, ids) => postToPort(id, data, ids), content);
        }
        start() {
            const id = portIds.get(this);
            if (id === null || listening.has(id)) return;
            listening.set(id, this);
            startPort(id);
        }
        close() {
            const id = portIds.get(this);
            if (id === null) return;
            listening.delete(id);
            portIds.set(this, null);
            closePort(id);
        }
    }
    const createPort = (id) => {
        isAllowed = true;
        const port = new MessagePort();
        isAllowed = false;
        portIds.set(port, id);
        return port;
    };
    class MessageChannel {
        #ports = createChannel().map(createPort);
        get port1() { return this.#ports[0]; }
        get port2() { return this.#ports[1]; }
    }
    for (const constructor of [MessagePort, MessageChannel]) {
        Object.defineProperty(constructor.prototype, Symbol.toStringTag, {
            value: constructor.name, configurable: true,
        });
    }
    define(globalThis, { MessagePort, MessageChannel });

    // https://html.spec.whatwg.org/#broadcasting-to-other-browsing-contexts
    const [openChannel, postToChannel, closeChannel] = __blitz_channels;
    delete globalThis.__blitz_channels;
    class BroadcastChannel extends EventTarget {
        #name;
        #id;
        constructor(name) {
            if (arguments.length === 0) throw new TypeError("A name is required");
            super();
            this.#name = String(name);
            this.#id = openChannel(this.#name);
            listening.set(this.#id, this);
        }
        get name() { return this.#name; }
        postMessage(message) {
            if (arguments.length === 0) throw new TypeError("A message is required");
            if (this.#id === null) throw new DOMException("The channel is closed", "InvalidStateError");
            send((data) => postToChannel(this.#name, this.#id, data), serialize(message));
        }
        close() {
            if (this.#id === null) return;
            listening.delete(this.#id);
            closeChannel(this.#name, this.#id);
            this.#id = null;
        }
    }
    for (const event of ["message", "messageerror"]) {
        const values = new WeakMap();
        Object.defineProperty(BroadcastChannel.prototype, `on${event}`, {
            configurable: true,
            enumerable: true,
            get() { return values.get(this) ?? null; },
            set(handler) { values.set(this, typeof handler === "function" ? handler : null); },
        });
    }
    Object.defineProperty(BroadcastChannel.prototype, Symbol.toStringTag, {
        value: "BroadcastChannel", configurable: true,
    });
    define(globalThis, { BroadcastChannel });

    // https://html.spec.whatwg.org/#workers
    const [
        createWorker, postToWorker, terminateWorker, setEnterCallback, postToParent, closeWorker, importScript,
    ] = __blitz_workers;
    delete globalThis.__blitz_workers;
    const defineEventHandlers = (prototype, events) => {
        for (const event of events) {
            const values = new WeakMap();
            Object.defineProperty(prototype, `on${event}`, {
                configurable: true,
                enumerable: true,
                get() { return values.get(this) ?? null; },
                set(handler) {
                    values.set(this, typeof handler === "function" || isOptions(handler) ? handler : null);
                },
            });
        }
    };
    const transferOf = (options) => Symbol.iterator in Object(options) ? options : options?.transfer;
    const serializeForWorker = (message, options) => {
        const transfer = transferOf(options);
        const content = serialize(message, transfer);
        // Ports only connect documents of the same thread.
        if (content.ports.length > 0) throw cloneError("Ports can't be sent to workers");
        return content;
    };
    class Worker extends EventTarget {
        #port;
        constructor(url, options) {
            if (arguments.length === 0) throw new TypeError("A URL is required");
            super();
            const type = options?.type === undefined ? "classic" : String(options.type);
            if (type !== "classic" && type !== "module") throw new TypeError(`Invalid type: ${type}`);
            this.#port = createWorker(String(url), type === "module", String(options?.name ?? ""));
            if (this.#port === null) {
                // The policies of the page don't allow it.
                setTimeout(() => this.dispatchEvent(new Event("error", { cancelable: true })));
                return;
            }
            listening.set(this.#port, this);
        }
        postMessage(message, options) {
            if (arguments.length === 0) throw new TypeError("A message is required");
            send((data) => postToWorker(this.#port, data), serializeForWorker(message, options));
        }
        terminate() {
            listening.delete(this.#port);
            terminateWorker(this.#port);
        }
    }
    defineEventHandlers(Worker.prototype, ["message", "messageerror", "error"]);
    Object.defineProperty(Worker.prototype, Symbol.toStringTag, { value: "Worker", configurable: true });
    define(globalThis, { Worker });

    // This is called if the document is only there for a worker.
    setEnterCallback((name) => {
        const { href, origin, protocol, host, hostname, port, pathname, search, hash } = location;
        const own = new Set([
            "window", "document", "parent", "top", "frames", "frameElement", "opener", "length", "alert", "confirm",
            "prompt", "open", "print", "stop", "history", "location", "localStorage", "sessionStorage",
            "customElements", "getComputedStyle", "getSelection", "matchMedia", "scroll", "scrollTo", "scrollBy",
            "scrollX", "scrollY", "pageXOffset", "pageYOffset", "innerWidth", "innerHeight", "outerWidth",
            "outerHeight", "screen", "screenX", "screenY", "visualViewport", "devicePixelRatio", "Window", "Document",
            "DocumentFragment", "ShadowRoot", "Element", "Attr", "CharacterData", "Text", "Comment", "Image", "Audio",
            "Option", "DOMParser", "XMLSerializer", "MutationObserver", "ResizeObserver", "IntersectionObserver",
            "Range", "Selection", "History", "Location", "Storage", "focus", "blur", "event", "external",
        ]);
        for (const key of Object.getOwnPropertyNames(globalThis)) {
            if (own.has(key) || /^(HTML|SVG|Node)/.test(key)) delete globalThis[key];
        }
        class WorkerLocation {
            toString() { return this.href; }
        }
        const values = { href, origin, protocol, host, hostname, port, pathname, search, hash };
        for (const [key, value] of Object.entries(values)) {
            Object.defineProperty(WorkerLocation.prototype, key, { get: () => value, enumerable: true });
        }
        class WorkerGlobalScope extends EventTarget {
            constructor() { throw new TypeError("Illegal constructor"); }
            static [Symbol.hasInstance](value) { return value === globalThis; }
        }
        class DedicatedWorkerGlobalScope extends WorkerGlobalScope {}
        const scope = {
            WorkerGlobalScope, DedicatedWorkerGlobalScope, WorkerLocation,
            name,
            location: Object.create(WorkerLocation.prototype),
            postMessage(message, options) {
                if (arguments.length === 0) throw new TypeError("A message is required");
                send((data) => postToParent(data), serializeForWorker(message, options));
            },
            close() { closeWorker(); },
            importScripts(...urls) { for (const url of urls) importScript(String(url)); },
        };
        for (const key of Object.keys(scope)) {
            Object.defineProperty(globalThis, key, { value: scope[key], writable: true, configurable: true });
        }
        Object.defineProperty(globalThis, Symbol.toStringTag, { value: "DedicatedWorkerGlobalScope", configurable: true });
        // The messages of the parent
        listening.set(0, { dispatchEvent: (event) => globalThis.dispatchEvent(event) });
    });

    setMessageCallback((port, data, origin, source, ids, isError) => {
        if (isError) {
            const event = new ErrorEvent("error", { message: data, cancelable: true });
            if (listening.get(port)?.dispatchEvent(event) !== false) console.error("In a worker:", data);
            return;
        }
        const ports = ids.map(createPort);
        const event = new MessageEvent("message", {
            data: restore(data, ports), origin, source: windowFor(source), ports: Object.freeze(ports),
        });
        if (port === null) dispatchTrusted(event);
        else {
            Object.defineProperty(event, "isTrusted", { value: true });
            listening.get(port)?.dispatchEvent(event);
        }
    });

    const { structuredClone } = globalThis;
    define(globalThis, {
        structuredClone(value, options) {
            const transfer = [...options?.transfer ?? []];
            if (arguments.length === 0 || !transfer.some((item) => portIds.has(item))) {
                return structuredClone(...arguments);
            }
            const content = serialize(value, transfer);
            let result;
            send((data, ids) => {
                result = restore(structuredClone(data), ids.map(createPort));
            }, content);
            return result;
        },
    });
