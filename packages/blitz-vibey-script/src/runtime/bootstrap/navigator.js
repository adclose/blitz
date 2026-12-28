    // `navigator`, `performance`, `screen` and the rest of what a window has
    {
        const [getEnvironment, setClipboard, isActive, hasBeenActive, dialog] = __blitz_environment;
        const environment = getEnvironment();
        const secret = {};
        const check = (key) => { if (key !== secret) throw new TypeError("Illegal constructor"); };
        const notAllowed = (message) => Promise.reject(new DOMException(message, "NotAllowedError"));
        const define = (values) => {
            for (const [name, value] of Object.entries(values)) {
                Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
            }
        };
        const tag = (iface, name) => Object.defineProperty(iface.prototype, Symbol.toStringTag, {
            value: name, configurable: true,
        });
        // Attributes that scripts can replace, as with `[Replaceable]`
        const replaceable = (name, get) => {
            if (name in globalThis) return;
            Object.defineProperty(globalThis, name, {
                get,
                set(value) {
                    Object.defineProperty(globalThis, name, {
                        value, writable: true, enumerable: true, configurable: true,
                    });
                },
                enumerable: true,
                configurable: true,
            });
        };

        class Permissions {
            constructor(key) { check(key); }
            async query({ name } = {}) {
                if (name === undefined) throw new TypeError("The name is missing");
                const status = new EventTarget();
                const state = name === "clipboard-write" ? "granted" : "denied";
                return Object.assign(status, { name: String(name), state, onchange: null });
            }
        }
        class Clipboard extends EventTarget {
            constructor(key) { check(key); super(); }
            writeText(text) {
                // Otherwise pages could replace what the user has copied at any time.
                if (!isActive()) return notAllowed("Writing to the clipboard needs a click or key press");
                return setClipboard(String(text)) ? Promise.resolve() : notAllowed("There is no clipboard");
            }
            async write(items) {
                for (const item of items) {
                    if (!item.types.includes("text/plain")) continue;
                    return this.writeText(await (await item.getType("text/plain")).text());
                }
                return notAllowed("Only text can be written");
            }
            readText() { return notAllowed("Pages can't read the clipboard"); }
            read() { return notAllowed("Pages can't read the clipboard"); }
        }
        class ClipboardItem {
            #data;
            constructor(data) { this.#data = data; }
            get types() { return Object.keys(this.#data); }
            async getType(type) {
                if (!(type in this.#data)) throw new DOMException("There is no such type", "NotFoundError");
                const value = await this.#data[type];
                return value instanceof Blob ? value : new Blob([value], { type });
            }
            static supports(type) { return type === "text/plain"; }
        }
        class StorageManager {
            constructor(key) { check(key); }
            async persisted() { return true; }
            async persist() { return true; }
            async estimate() { return { quota: 10485760, usage: 0 }; }
        }
        class UserActivation {
            constructor(key) { check(key); }
            get isActive() { return isActive(); }
            get hasBeenActive() { return hasBeenActive(); }
        }
        // Locks only have an effect within a document, as other documents don't share anything that
        // needs them except for storage.
        class LockManager {
            #held = [];
            #waiting = [];
            constructor(key) { check(key); }
            #next() {
                for (const request of [...this.#waiting]) {
                    const others = this.#held.filter(({ name }) => name === request.name);
                    const isFree = others.length === 0 ||
                        (request.mode === "shared" && others.every(({ mode }) => mode === "shared"));
                    const isFirst = this.#waiting.find(({ name }) => name === request.name) === request;
                    if (!isFree || !isFirst) continue;
                    this.#waiting.splice(this.#waiting.indexOf(request), 1);
                    this.#held.push(request);
                    request.start();
                }
            }
            request(name, options, callback) {
                if (typeof options === "function") [options, callback] = [{}, options];
                const { mode = "exclusive", ifAvailable = false, signal } = options ?? {};
                name = String(name);
                if (typeof callback !== "function") return Promise.reject(new TypeError("There is no callback"));
                return new Promise((resolve, reject) => {
                    if (signal?.aborted) return reject(signal.reason);
                    const request = { name, mode };
                    request.start = async () => {
                        try { resolve(await callback({ name, mode })); } catch (error) { reject(error); }
                        this.#held.splice(this.#held.indexOf(request), 1);
                        this.#next();
                    };
                    const isTaken = [...this.#held, ...this.#waiting].some((other) =>
                        other.name === name && (mode === "exclusive" || other.mode === "exclusive"));
                    if (ifAvailable && isTaken) {
                        Promise.resolve(callback(null)).then(resolve, reject);
                        return;
                    }
                    signal?.addEventListener("abort", () => {
                        const index = this.#waiting.indexOf(request);
                        if (index < 0) return;
                        this.#waiting.splice(index, 1);
                        reject(signal.reason);
                    });
                    this.#waiting.push(request);
                    queueMicrotask(() => this.#next());
                });
            }
            async query() {
                const list = (requests) => requests.map(({ name, mode }) => ({ name, mode, clientId: "" }));
                return { held: list(this.#held), pending: list(this.#waiting) };
            }
        }
        class Navigator {
            constructor(key) { check(key); }
            get userAgent() { return environment[0]; }
            get appVersion() { return environment[0].replace(/^Mozilla\//, ""); }
            get appName() { return "Netscape"; }
            get appCodeName() { return "Mozilla"; }
            get product() { return "Gecko"; }
            get productSub() { return "20030107"; }
            get vendor() { return ""; }
            get vendorSub() { return ""; }
            get platform() { return environment[1]; }
            get hardwareConcurrency() { return environment[2]; }
            get language() { return "en-US"; }
            get languages() { return languages; }
            get onLine() { return true; }
            get cookieEnabled() { return true; }
            get doNotTrack() { return null; }
            get webdriver() { return false; }
            get maxTouchPoints() { return 0; }
            get pdfViewerEnabled() { return false; }
            get plugins() { return plugins; }
            get mimeTypes() { return plugins; }
            get permissions() { return permissions; }
            get clipboard() { return clipboard; }
            get storage() { return storage; }
            get userActivation() { return userActivation; }
            get locks() { return locks; }
            javaEnabled() { return false; }
            taintEnabled() { return false; }
            vibrate() { return false; }
            sendBeacon(url, data) {
                url = new URL(url, document.baseURI);
                if (!/^https?:$/.test(url.protocol)) throw new TypeError("The URL has to be of a web server");
                fetch(url, { method: "POST", body: data ?? undefined, credentials: "include", mode: "no-cors", keepalive: true })
                    .catch(() => {});
                return true;
            }
        }
        const languages = Object.freeze(["en-US", "en"]);
        const plugins = Object.freeze(Object.assign([], { item: () => null, namedItem: () => null, refresh() {} }));
        const permissions = new Permissions(secret);
        const clipboard = new Clipboard(secret);
        const storage = new StorageManager(secret);
        const userActivation = new UserActivation(secret);
        const locks = new LockManager(secret);
        for (const [name, iface] of Object.entries({
            Permissions, Clipboard, ClipboardItem, StorageManager, UserActivation, LockManager, Navigator,
        })) {
            tag(iface, name);
            define({ [name]: iface });
        }
        const navigator = new Navigator(secret);
        for (const name of ["navigator", "clientInformation"]) {
            Object.defineProperty(globalThis, name, {
                get: () => navigator, set: undefined, enumerable: true, configurable: true,
            });
        }

        // https://w3c.github.io/user-timing/ and https://w3c.github.io/performance-timeline/
        const entrySecret = secret;
        class PerformanceEntry {
            #name; #type; #start; #duration;
            constructor(key, name, type, start, duration) {
                check(key);
                [this.#name, this.#type, this.#start, this.#duration] = [name, type, start, duration];
            }
            get name() { return this.#name; }
            get entryType() { return this.#type; }
            get startTime() { return this.#start; }
            get duration() { return this.#duration; }
            toJSON() {
                const { name, entryType, startTime, duration } = this;
                return { name, entryType, startTime, duration };
            }
        }
        class PerformanceMark extends PerformanceEntry {
            #detail;
            constructor(name, { startTime = performance.now(), detail = null } = {}) {
                if (startTime < 0) throw new TypeError("The time has to be positive");
                super(entrySecret, String(name), "mark", Number(startTime), 0);
                this.#detail = structuredClone(detail);
            }
            get detail() { return this.#detail; }
        }
        class PerformanceMeasure extends PerformanceEntry {
            #detail;
            constructor(key, name, start, duration, detail) {
                super(key, name, "measure", start, duration);
                this.#detail = structuredClone(detail);
            }
            get detail() { return this.#detail; }
        }
        class PerformanceResourceTiming extends PerformanceEntry {}
        class PerformanceNavigationTiming extends PerformanceResourceTiming {
            get type() { return "navigate"; }
            get redirectCount() { return 0; }
        }
        // These are only known once the document has loaded.
        const times = {};
        for (const name of ["unloadEventStart", "unloadEventEnd", "redirectStart", "redirectEnd", "workerStart",
            "fetchStart", "domainLookupStart", "domainLookupEnd", "connectStart", "connectEnd",
            "secureConnectionStart", "requestStart", "responseStart", "responseEnd", "domInteractive",
            "domContentLoadedEventStart", "domContentLoadedEventEnd", "domComplete", "loadEventStart",
            "loadEventEnd", "transferSize", "encodedBodySize", "decodedBodySize"]) {
            Object.defineProperty(PerformanceNavigationTiming.prototype, name, {
                get() { return times[name] ?? 0; }, configurable: true, enumerable: true,
            });
        }
        const recordTime = (...names) => {
            for (const name of names) times[name] ??= globalThis.performance.now();
        };
        addEventListener("DOMContentLoaded", () => {
            recordTime("domInteractive", "domContentLoadedEventStart");
            queueMicrotask(() => recordTime("domContentLoadedEventEnd"));
        }, { capture: true, once: true });
        addEventListener("load", (event) => {
            if (event.target !== document && event.target !== globalThis) return;
            recordTime("domComplete", "loadEventStart");
            queueMicrotask(() => recordTime("loadEventEnd"));
        }, { capture: true });

        const observers = new Set();
        const supported = Object.freeze(["mark", "measure", "navigation"]);
        class PerformanceObserverEntryList {
            #entries;
            constructor(key, entries) { check(key); this.#entries = entries; }
            getEntries() { return sorted(this.#entries); }
            getEntriesByType(type) { return sorted(this.#entries.filter((entry) => entry.entryType === type)); }
            getEntriesByName(name, type) { return sorted(this.#entries.filter(named(name, type))); }
        }
        class PerformanceObserver {
            #callback; #types = new Set(); #records = []; #isQueued = false;
            constructor(callback) {
                if (typeof callback !== "function") throw new TypeError("The callback has to be a function");
                this.#callback = callback;
            }
            static get supportedEntryTypes() { return supported; }
            observe({ entryTypes, type, buffered = false } = {}) {
                if (!entryTypes && type === undefined) throw new TypeError("The types are missing");
                if (entryTypes) this.#types = new Set(entryTypes);
                else this.#types.add(type);
                observers.add(this);
                if (type !== undefined && buffered) {
                    for (const entry of entries) this.add(secret, entry);
                }
            }
            add(key, entry) {
                check(key);
                if (!this.#types.has(entry.entryType)) return;
                this.#records.push(entry);
                if (this.#isQueued) return;
                this.#isQueued = true;
                setTimeout(() => {
                    this.#isQueued = false;
                    const records = this.takeRecords();
                    if (records.length === 0) return;
                    const list = new PerformanceObserverEntryList(secret, records);
                    this.#callback.call(this, list, this, { droppedEntriesCount: 0 });
                });
            }
            disconnect() { observers.delete(this); this.#records = []; }
            takeRecords() { return this.#records.splice(0); }
        }
        const sorted = (entries) => [...entries].sort((a, b) => a.startTime - b.startTime);
        const named = (name, type) => (entry) =>
            entry.name === String(name) && (type === undefined || entry.entryType === type);
        const navigation = new PerformanceNavigationTiming(secret, document.URL, "navigation", 0, 0);
        let entries = [navigation];
        const add = (entry) => {
            // Pages that never clear these shouldn't use up the memory.
            if (entries.length >= 10000) entries.splice(1, 1000);
            entries.push(entry);
            for (const observer of observers) observer.add(secret, entry);
            return entry;
        };
        const oldTimes = ["navigationStart", ...Object.getOwnPropertyNames(PerformanceNavigationTiming.prototype)
            .filter((name) => /(Start|End|Interactive|Complete)$/.test(name))];
        const { timeOrigin, now } = globalThis.performance;
        class Performance extends EventTarget {
            constructor(key) { check(key); super(); }
            get timeOrigin() { return timeOrigin; }
            now() { return now(); }
            mark(name, options) { return add(new PerformanceMark(name, options)); }
            measure(name, startOrOptions, end) {
                const timeOf = (mark) => {
                    if (typeof mark === "number") return mark;
                    const found = entries.findLast((entry) => entry.entryType === "mark" && entry.name === String(mark));
                    if (found) return found.startTime;
                    if (oldTimes.includes(mark)) return mark === "navigationStart" ? 0 : times[mark] ?? 0;
                    throw new DOMException(`There is no mark "${mark}"`, "SyntaxError");
                };
                let [start, detail, duration] = [startOrOptions, null, undefined];
                if (typeof start === "object" && start !== null) {
                    ({ start, end = end, detail = null, duration } = startOrOptions);
                }
                let from = start === undefined ? undefined : timeOf(start);
                let to = end === undefined ? undefined : timeOf(end);
                to ??= from !== undefined && duration !== undefined ? from + duration : this.now();
                from ??= duration !== undefined ? to - duration : 0;
                return add(new PerformanceMeasure(secret, String(name), from, to - from, detail));
            }
            #clear(type, name) {
                entries = entries.filter((entry) =>
                    entry.entryType !== type || (name !== undefined && entry.name !== String(name)));
            }
            clearMarks(name) { this.#clear("mark", name); }
            clearMeasures(name) { this.#clear("measure", name); }
            clearResourceTimings() {}
            setResourceTimingBufferSize() {}
            getEntries() { return sorted(entries); }
            getEntriesByType(type) { return sorted(entries.filter((entry) => entry.entryType === type)); }
            getEntriesByName(name, type) { return sorted(entries.filter(named(name, type))); }
            get timing() {
                const timing = {};
                for (const name of oldTimes) {
                    timing[name] = name === "navigationStart" ? Math.floor(timeOrigin)
                        : name in times ? Math.floor(timeOrigin + times[name]) : 0;
                }
                return timing;
            }
            get navigation() { return { type: 0, redirectCount: 0 }; }
            get eventCounts() { return new Map(); }
            toJSON() { return { timeOrigin, timing: this.timing, navigation: this.navigation }; }
        }
        for (const [name, iface] of Object.entries({
            PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformanceResourceTiming,
            PerformanceNavigationTiming, PerformanceObserver, PerformanceObserverEntryList, Performance,
        })) {
            tag(iface, name);
            define({ [name]: iface });
        }
        const performance = new Performance(secret);
        delete globalThis.performance;
        replaceable("performance", () => performance);

        // https://drafts.csswg.org/cssom-view/
        class ScreenOrientation extends EventTarget {
            constructor(key) { check(key); super(); }
            get type() { return screen.width >= screen.height ? "landscape-primary" : "portrait-primary"; }
            get angle() { return 0; }
            lock() { return Promise.reject(new DOMException("The screen can't be locked", "NotSupportedError")); }
            unlock() {}
        }
        // The size of the window, as pages don't need to know that of the screen.
        class Screen {
            constructor(key) { check(key); }
            get width() { return innerWidth; }
            get height() { return innerHeight; }
            get availWidth() { return innerWidth; }
            get availHeight() { return innerHeight; }
            get availLeft() { return 0; }
            get availTop() { return 0; }
            get colorDepth() { return 24; }
            get pixelDepth() { return 24; }
            get isExtended() { return false; }
            get orientation() { return orientation; }
        }
        class VisualViewport extends EventTarget {
            onresize = null;
            onscroll = null;
            constructor(key) {
                check(key);
                super();
                for (const type of ["resize", "scroll"]) {
                    this.addEventListener(type, (event) => this[`on${type}`]?.(event));
                    globalThis.addEventListener(type, (event) => {
                        const isOwn = event.target === globalThis || event.target === document;
                        if (type === "resize" && isOwn) this.dispatchEvent(new Event(type));
                    });
                }
            }
            get width() { return document.documentElement?.clientWidth ?? innerWidth; }
            get height() { return document.documentElement?.clientHeight ?? innerHeight; }
            get offsetLeft() { return 0; }
            get offsetTop() { return 0; }
            get pageLeft() { return scrollX; }
            get pageTop() { return scrollY; }
            get scale() { return 1; }
        }
        class BarProp {
            constructor(key) { check(key); }
            get visible() { return true; }
        }
        for (const [name, iface] of Object.entries({ ScreenOrientation, Screen, VisualViewport, BarProp })) {
            tag(iface, name);
            define({ [name]: iface });
        }
        const orientation = new ScreenOrientation(secret);
        const screen = new Screen(secret);
        const viewport = new VisualViewport(secret);
        const bar = new BarProp(secret);
        replaceable("screen", () => screen);
        replaceable("visualViewport", () => viewport);
        for (const name of ["locationbar", "menubar", "personalbar", "scrollbars", "statusbar", "toolbar"]) {
            replaceable(name, () => bar);
        }
        for (const name of ["screenX", "screenY", "screenLeft", "screenTop"]) replaceable(name, () => 0);
        replaceable("external", () => external);
        const external = { AddSearchProvider() {}, IsSearchProviderInstalled() {} };
        Object.defineProperties(globalThis, {
            isSecureContext: { get: () => environment[3], enumerable: true, configurable: true },
            crossOriginIsolated: { get: () => false, enumerable: true, configurable: true },
            originAgentCluster: { get: () => false, enumerable: true, configurable: true },
            status: { value: "", writable: true, enumerable: true, configurable: true },
        });

        // Dialogs
        const say = (kind, message, value) => dialog(kind, message === undefined ? "" : String(message), value);
        define({
            alert(message) { say("alert", message); },
            confirm(message) { return say("confirm", message); },
            prompt(message, value = "") { return say("prompt", message, String(value)); },
            print() {},
            find() { return false; },
            moveTo() {}, moveBy() {}, resizeTo() {}, resizeBy() {},
            captureEvents() {}, releaseEvents() {},
        });

        // https://w3c.github.io/requestidlecallback/
        class IdleDeadline {
            #end; #didTimeout;
            constructor(key, end, didTimeout) { check(key); this.#end = end; this.#didTimeout = didTimeout; }
            get didTimeout() { return this.#didTimeout; }
            timeRemaining() { return Math.max(0, this.#end - performance.now()); }
        }
        tag(IdleDeadline, "IdleDeadline");
        define({
            IdleDeadline,
            requestIdleCallback(callback, { timeout = 0 } = {}) {
                if (typeof callback !== "function") throw new TypeError("The callback has to be a function");
                const start = performance.now();
                return setTimeout(() => {
                    const time = performance.now();
                    callback(new IdleDeadline(secret, time + 10, timeout > 0 && time - start >= timeout));
                }, 1);
            },
            cancelIdleCallback(handle) { clearTimeout(handle); },
            webkitRequestAnimationFrame: requestAnimationFrame,
            webkitCancelAnimationFrame: cancelAnimationFrame,
            webkitURL: URL,
        });

        // https://wicg.github.io/scheduling-apis/
        class Scheduler {
            constructor(key) { check(key); }
            postTask(callback, { delay = 0, signal } = {}) {
                return new Promise((resolve, reject) => {
                    if (signal?.aborted) return reject(signal.reason);
                    const timer = setTimeout(() => {
                        try { resolve(callback()); } catch (error) { reject(error); }
                    }, delay);
                    signal?.addEventListener("abort", () => { clearTimeout(timer); reject(signal.reason); });
                });
            }
            yield() { return new Promise((resolve) => setTimeout(resolve)); }
        }
        tag(Scheduler, "Scheduler");
        const scheduler = new Scheduler(secret);
        define({ Scheduler });
        replaceable("scheduler", () => scheduler);
    }
