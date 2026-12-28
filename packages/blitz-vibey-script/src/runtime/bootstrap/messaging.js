    // Messages between windows, and between the ports of a channel
    // https://html.spec.whatwg.org/#web-messaging
    const { prepare, restore } = __blitz_clone;
    delete globalThis.__blitz_clone;

    const portIds = new WeakMap();
    // Ports that listen are kept, whether or not anything else refers to them.
    const listening = new Map();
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
        const ids = ports.map((port) => portIds.get(port));
        if (ids.includes(null)) throw cloneError("The port has been transferred already");
        return { data: prepare(value, ports, (item) => portIds.has(item)), ports, ids };
    };
    const send = (deliver, { data, ports, ids }) => {
        try {
            deliver(data, ids);
        } catch (error) {
            throw error instanceof DOMException ? error : cloneError(error.message);
        }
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

    setMessageCallback((port, data, origin, source, ids) => {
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
