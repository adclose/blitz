    // Other windows: those of <iframe> elements, and the ones that this document is in.
    //
    // Windows are identified by numbers here. The native functions check whether this document has
    // access to another one, each time that something is used.
    const [
        ownWindow, windowOf, access, parentOf, childrenOf, ownElement, navigate, documentUrl,
        resolveUrl, postMessageTo, setMessageCallback, createChannel, postToPort, startPort,
        closePort, dispatchTrusted, ownOrigin, referrer, reportLoadAgain, documentOf,
        openWindow,
    ] = __blitz_frames;
    delete globalThis.__blitz_frames;

    const own = ownWindow();
    const documentProto = Document.prototype;
    const expose = (name, get, set) => Object.defineProperty(globalThis, name, {
        get, set, enumerable: true, configurable: true,
    });
    const define = (object, properties) => {
        const descriptors = Object.getOwnPropertyDescriptors(properties);
        for (const descriptor of Object.values(descriptors)) descriptor.enumerable = false;
        Object.defineProperties(object, descriptors);
    };
    const forbid = () => {
        throw new DOMException("The page is of another origin", "SecurityError");
    };

    // [[window, name], ...]
    const framesIn = (id) => {
        const list = childrenOf(id);
        const frames = [];
        for (let i = 0; i < list.length; i += 2) frames.push([list[i], list[i + 1]]);
        return frames;
    };
    const isIndex = (key) => typeof key === "string" && /^(0|[1-9]\d*)$/.test(key);

    // Set by messaging.js
    let postMessage;

    // What pages of other origins can use
    const restricted = (id, proxy) => ({
        window: proxy,
        self: proxy,
        frames: proxy,
        opener: null,
        get location() {
            return Object.freeze({
                get href() { return forbid(); },
                set href(url) { navigate(id, String(url)); },
                replace(url) { navigate(id, String(url)); },
            });
        },
        set location(url) { navigate(id, String(url)); },
        get closed() { return access(id) === null; },
        get length() { return framesIn(id).length; },
        get parent() { return windowFor(parentOf(id) ?? id); },
        get top() { return windowFor(0); },
        close() {},
        focus() {},
        blur() {},
        postMessage(...args) { return postMessage(id, args); },
        // Promises and the like look for these.
        then: undefined,
        [Symbol.toStringTag]: undefined,
        [Symbol.hasInstance]: undefined,
        [Symbol.isConcatSpreadable]: undefined,
    });

    // It stands for whatever the frame shows, which can change.
    const createProxy = (id) => {
        let limited;
        // These are the same for all origins, and differ from what the other document sees itself.
        const shared = new Set([
            "window", "self", "frames", "globalThis", "parent", "top", "closed", "postMessage",
        ]);
        const handler = {
            get(_, key) {
                const other = access(id);
                if (shared.has(key)) return key === "globalThis" ? proxy : limited[key];
                if (isIndex(key)) {
                    const frame = framesIn(id)[key];
                    return frame && windowFor(frame[0]);
                }
                if (!other) {
                    if (Object.hasOwn(limited, key)) return limited[key];
                    return other === null ? undefined : forbid();
                }
                if (typeof key === "string" && !(key in other)) {
                    const frame = framesIn(id).find(([, name]) => name !== "" && name === key);
                    if (frame) return windowFor(frame[0]);
                }
                return Reflect.get(other, key);
            },
            set(_, key, value) {
                const other = access(id);
                if (other) return Reflect.set(other, key, value);
                if (key !== "location") return other === null || forbid();
                limited.location = value;
                return true;
            },
            has(_, key) {
                const other = access(id);
                if (shared.has(key) || (isIndex(key) && framesIn(id)[key])) return true;
                if (other) return key in other;
                return Object.hasOwn(limited, key) || (other === false && forbid());
            },
            deleteProperty(_, key) {
                const other = access(id);
                return other ? Reflect.deleteProperty(other, key) : forbid();
            },
            defineProperty(_, key, descriptor) {
                const other = access(id);
                if (!other) return forbid();
                // Proxies can't have properties that stay as they are.
                return Reflect.defineProperty(other, key, { ...descriptor, configurable: true });
            },
            getOwnPropertyDescriptor(_, key) {
                const other = access(id);
                if (!other) {
                    if (!Object.hasOwn(limited, key)) return other === null ? undefined : forbid();
                    return { value: limited[key], writable: false, enumerable: false, configurable: true };
                }
                const descriptor = Reflect.getOwnPropertyDescriptor(other, key);
                return descriptor && { ...descriptor, configurable: true };
            },
            ownKeys() {
                return Reflect.ownKeys(access(id) || limited);
            },
            getPrototypeOf() {
                const other = access(id);
                return other ? Reflect.getPrototypeOf(other) : null;
            },
            setPrototypeOf: () => false,
            preventExtensions: () => false,
        };
        const proxy = new Proxy({}, handler);
        limited = restricted(id, proxy);
        return proxy;
    };

    const proxies = new Map();
    const windowFor = (id) => {
        if (id === null) return null;
        if (id === own) return globalThis;
        if (!proxies.has(id)) proxies.set(id, createProxy(id));
        return proxies.get(id);
    };

    // `window[0]` and `window.name_of_a_frame`
    const defined = new Set();
    const defineFrames = () => {
        const frames = framesIn(own);
        const names = new Map(frames.map(([id], index) => [String(index), id]));
        for (const [id, name] of frames) {
            if (name !== "" && !names.has(name)) names.set(name, id);
        }
        for (const name of defined) {
            if (names.has(name)) continue;
            defined.delete(name);
            delete globalThis[name];
        }
        for (const [name, id] of names) {
            if (!defined.has(name) && name in globalThis) continue;
            defined.add(name);
            Object.defineProperty(globalThis, name, {
                value: windowFor(id), writable: true, enumerable: isIndex(name), configurable: true,
            });
        }
        return frames;
    };
    Object.defineProperty(globalThis, "__blitz_define_frames", { value: defineFrames });

    expose("parent", () => windowFor(parentOf(own) ?? own));
    expose("top", () => windowFor(0));
    expose("length", () => defineFrames().length);
    expose("frames", () => {
        defineFrames();
        return globalThis;
    });
    expose("frameElement", () => ownElement());
    expose("origin", ownOrigin);
    expose("closed", () => access(own) === null);
    for (const name of ["parent", "length", "frames", "origin"]) {
        // Scripts often have variables with these names.
        const { get } = Object.getOwnPropertyDescriptor(globalThis, name);
        expose(name, get, (value) => Object.defineProperty(globalThis, name, {
            value, writable: true, enumerable: true, configurable: true,
        }));
    }
    for (const name of ["focus", "blur", "close", "stop"]) {
        if (!(name in globalThis)) define(globalThis, { [name]() {} });
    }

    define(globalThis, {
        // Windows that have been opened aren't available to scripts.
        open(url = "", target = "_blank") {
            url = String(url);
            target = String(target);
            const special = { _self: own, _parent: parentOf(own) ?? own, _top: 0 }[target.toLowerCase()];
            const id = special ?? framesIn(own).find(([, name]) => name !== "" && name === target)?.[0];
            if (id === undefined) {
                openWindow(url);
                return null;
            }
            if (url !== "") navigate(id, url);
            return windowFor(id);
        },
    });

    // Scripts assign to these without `window.`, which strict mode only allows if they exist.
    for (const type of [
        "abort", "afterprint", "beforeprint", "beforeunload", "blur", "change", "click", "contextmenu",
        "dblclick", "error", "focus", "hashchange", "input", "keydown", "keypress", "keyup",
        "languagechange", "load", "message", "messageerror", "mousedown", "mousemove", "mouseout",
        "mouseover", "mouseup", "offline", "online", "pagehide", "pageshow", "pointerdown",
        "pointermove", "pointerup", "popstate", "rejectionhandled", "resize", "scroll", "storage",
        "submit", "touchcancel", "touchend", "touchmove", "touchstart", "unhandledrejection", "unload",
        "wheel",
    ]) {
        const name = `on${type}`;
        if (name in globalThis) continue;
        Object.defineProperty(globalThis, name, {
            value: null, writable: true, enumerable: true, configurable: true,
        });
    }

    // The URL of the document
    // https://html.spec.whatwg.org/#the-location-interface
    const secret = {};
    const parts = () => new URL(documentUrl());
    const go = (url) => {
        const next = resolveUrl(String(url));
        if (next === null) {
            throw new DOMException(`"${url}" is not a valid URL`, "SyntaxError");
        }
        const current = documentUrl();
        const withoutHash = (url) => url.split("#", 1)[0];
        if (!next.includes("#") || withoutHash(next) !== withoutHash(current)) {
            navigate(own, next);
            return;
        }
        // Go to a part of this document.
        documentUrl(next);
        const id = decodeURIComponent(next.slice(next.indexOf("#") + 1));
        const target = document.getElementById(id) ?? document.querySelector(`a[name="${CSS.escape(id)}"]`);
        if (target) target.scrollIntoView();
        else if (id === "" || id.toLowerCase() === "top") scrollTo(0, 0);
        if (next === current) return;
        setTimeout(() => {
            dispatchTrusted(new HashChangeEvent("hashchange", { oldURL: current, newURL: next }));
        });
    };
    const goWith = (change) => {
        const url = parts();
        change(url);
        go(url.href);
    };
    class Location {
        constructor(key) {
            if (key !== secret) throw new TypeError("Illegal constructor");
        }
        get href() { return documentUrl(); }
        set href(url) { go(url); }
        get origin() { return parts().origin; }
        get protocol() { return parts().protocol; }
        set protocol(value) { goWith((url) => { url.protocol = value; }); }
        get host() { return parts().host; }
        set host(value) { goWith((url) => { url.host = value; }); }
        get hostname() { return parts().hostname; }
        set hostname(value) { goWith((url) => { url.hostname = value; }); }
        get port() { return parts().port; }
        set port(value) { goWith((url) => { url.port = value; }); }
        get pathname() { return parts().pathname; }
        set pathname(value) { goWith((url) => { url.pathname = value; }); }
        get search() { return parts().search; }
        set search(value) { goWith((url) => { url.search = value; }); }
        get hash() { return parts().hash; }
        set hash(value) {
            value = String(value).replace(/^#/, "");
            const [url] = documentUrl().split("#", 1);
            const next = new URL(`${url}#${value}`);
            if (next.hash !== parts().hash) go(next.href);
        }
        assign(url) { go(url); }
        replace(url) { go(url); }
        reload() { navigate(own, documentUrl()); }
        toString() { return this.href; }
        get [Symbol.toStringTag]() { return "Location"; }
    }
    define(globalThis, { Location });
    const location = new Location(secret);
    expose("location", () => location, go);
    Object.defineProperty(documentProto, "location", {
        get() { return this === document ? location : null; },
        set(url) { if (this === document) go(url); },
        enumerable: true, configurable: true,
    });

    // An in-memory History implementation, sufficient for SPA routers (e.g. React Router): `state`,
    // `pushState`/`replaceState` (which update `location`) and no-op `go`/`back`/`forward`. There is
    // no real session history, so `popstate` events are never fired.
    let historyState = null;
    const setState = (state, url) => {
        if (url !== undefined && url !== null) {
            const next = resolveUrl(String(url));
            const origin = (url) => URL.canParse?.(url) === false ? null : new URL(url).origin;
            if (next === null || origin(next) !== origin(documentUrl())) {
                throw new DOMException("The URL is of another origin", "SecurityError");
            }
            documentUrl(next);
        }
        historyState = state;
    };
    globalThis.history = {
        length: 1,
        scrollRestoration: "auto",
        get state() { return historyState; },
        pushState(state, _unused, url) { setState(state, url); },
        replaceState(state, _unused, url) { setState(state, url); },
        go() {},
        back() {},
        forward() {},
    };

    define(documentProto, {
        get referrer() { return this === document ? referrer() : ""; },
    });

    // https://html.spec.whatwg.org/#the-iframe-element
    const reflect = (attribute) => ({
        get() { return this.getAttribute(attribute) ?? ""; },
        set(value) { this.setAttribute(attribute, value); },
        enumerable: true, configurable: true,
    });
    const iframeProto = HTMLIFrameElement.prototype;
    for (const [property, attribute] of Object.entries({
        srcdoc: "srcdoc", name: "name", allow: "allow", width: "width", height: "height",
        referrerPolicy: "referrerpolicy", loading: "loading", frameBorder: "frameborder",
        scrolling: "scrolling", align: "align", marginWidth: "marginwidth",
        marginHeight: "marginheight",
    })) {
        Object.defineProperty(iframeProto, property, reflect(attribute));
    }
    Object.defineProperty(iframeProto, "allowFullscreen", {
        get() { return this.hasAttribute("allowfullscreen"); },
        set(value) { this.toggleAttribute("allowfullscreen", Boolean(value)); },
        enumerable: true, configurable: true,
    });
    const documentIn = (iframe) => {
        const id = windowOf(iframe);
        return (id !== null && access(id)) ? access(id).document : null;
    };
    Object.defineProperties(iframeProto, {
        contentWindow: {
            get() { return windowFor(windowOf(this)); }, enumerable: true, configurable: true,
        },
        contentDocument: {
            get() { return documentIn(this); }, enumerable: true, configurable: true,
        },
    });

    // Nodes of another frame
    const isForeign = (node) => ![null, documentOf(document)].includes(documentOf(node));
    const bring = (node) => {
        // Inserting it somewhere moves it to this document.
        const holder = document.createDocumentFragment();
        holder.append(node);
        if (node.nodeType === 11) node.append(holder);
        else node.remove();
        return node;
    };
    const { adoptNode, importNode } = documentProto;
    define(documentProto, {
        adoptNode(node) {
            if (!isForeign(node) || node.nodeType === 9) return adoptNode.call(this, node);
            return bring(node);
        },
        importNode(node, isDeep = false) {
            if (!isForeign(node) || node.nodeType === 9) return importNode.call(this, node, isDeep);
            return bring(node.cloneNode(typeof isDeep === "object" ? !isDeep?.selfOnly : isDeep));
        },
    });
    define(iframeProto, { getSVGDocument() { return null; } });
