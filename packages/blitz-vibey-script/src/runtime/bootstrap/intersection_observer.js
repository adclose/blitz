    // https://w3c.github.io/IntersectionObserver/
    if (typeof globalThis.IntersectionObserver !== "function") {
        const observe = __blitz_observe_intersection;
        const unobserve = __blitz_unobserve_intersection;
        // Those that observe something, by their number
        const active = new Map();
        let count = 0;

        const PIXELS = { px: 1, in: 96, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, pt: 96 / 72, pc: 16 };
        const parseMargin = (value, name) => {
            const parts = String(value).trim().split(/\s+/).filter(Boolean);
            const margins = parts.map((part) => {
                const [, number, unit] = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)(px|in|cm|mm|q|pt|pc|%)?$/i.exec(part) ?? [];
                if (number === undefined || (unit === undefined && Number(number) !== 0)) {
                    throw new DOMException(`${name} must be in pixels or percent`, "SyntaxError");
                }
                if (unit === "%") return [Number(number), "%"];
                const scale = PIXELS[unit?.toLowerCase()] ?? 1;
                // Other units are rounded down to pixels.
                return [scale === 1 ? Number(number) : Math.trunc(Number(number) * scale), "px"];
            });
            if (margins.length > 4) throw new DOMException(`${name} has too many parts`, "SyntaxError");
            const [top = [0, "px"], right = top, bottom = top, left = right] = margins;
            return [top, right, bottom, left];
        };
        const serializeMargin = (margins) => margins.map((margin) => margin.join("")).join(" ");
        const flatten = (margins) => margins.flatMap(([number, unit]) => [number, unit === "%" ? 1 : 0]);

        class IntersectionObserverEntry {
            #values;
            constructor(init) {
                if (typeof init !== "object" || init === null) throw new TypeError("The argument is not an object");
                const rect = (value) => DOMRectReadOnly.fromRect(value);
                this.#values = {
                    time: Number(init.time),
                    rootBounds: init.rootBounds ? rect(init.rootBounds) : null,
                    boundingClientRect: rect(init.boundingClientRect),
                    intersectionRect: rect(init.intersectionRect),
                    isIntersecting: Boolean(init.isIntersecting),
                    intersectionRatio: Number(init.intersectionRatio),
                    target: init.target,
                };
            }
            static {
                for (const name of ["time", "rootBounds", "boundingClientRect", "intersectionRect",
                    "isIntersecting", "intersectionRatio", "target"]) {
                    Object.defineProperty(this.prototype, name, {
                        get() { return this.#values[name]; }, enumerable: true, configurable: true,
                    });
                }
            }
        }

        class IntersectionObserver {
            #id = ++count;
            #callback;
            #root;
            #rootMargin;
            #scrollMargin;
            #thresholds;
            #targets = new Set();
            #entries = [];
            constructor(callback, options) {
                if (typeof callback !== "function") throw new TypeError("The callback must be a function");
                const { root = null, rootMargin = "0px", scrollMargin = "0px", threshold = 0 } = options ?? {};
                if (root !== null && !(root instanceof Element) && !(root instanceof Document)) {
                    throw new TypeError("The root must be an element or a document");
                }
                const isList = typeof threshold === "object" && threshold !== null;
                const thresholds = (isList ? [...threshold] : [threshold]).map(Number);
                if (thresholds.some(Number.isNaN)) throw new TypeError("A threshold is not a number");
                if (thresholds.some((it) => it < 0 || it > 1)) {
                    throw new RangeError("Thresholds must be between 0 and 1");
                }
                if (thresholds.length === 0) thresholds.push(0);
                this.#callback = callback;
                this.#root = root;
                this.#rootMargin = parseMargin(rootMargin, "rootMargin");
                this.#scrollMargin = parseMargin(scrollMargin, "scrollMargin");
                this.#thresholds = Object.freeze(thresholds.sort((a, b) => a - b));
            }
            get root() { return this.#root; }
            get rootMargin() { return serializeMargin(this.#rootMargin); }
            get scrollMargin() { return serializeMargin(this.#scrollMargin); }
            get thresholds() { return this.#thresholds; }
            get delay() { return 0; }
            get trackVisibility() { return false; }
            observe(target) {
                if (!(target instanceof Element)) throw new TypeError("The target must be an element");
                if (this.#targets.has(target)) return;
                this.#targets.add(target);
                active.set(this.#id, this);
                const root = this.#root instanceof Element ? this.#root : null;
                observe(this.#id, target, root, flatten(this.#rootMargin), flatten(this.#scrollMargin),
                    [...this.#thresholds]);
            }
            unobserve(target) {
                if (!(target instanceof Element)) throw new TypeError("The target must be an element");
                if (!this.#targets.delete(target)) return;
                unobserve(this.#id, target);
                if (this.#targets.size === 0 && this.#entries.length === 0) active.delete(this.#id);
            }
            disconnect() {
                for (const target of [...this.#targets]) this.unobserve(target);
                active.delete(this.#id);
            }
            takeRecords() {
                return this.#entries.splice(0);
            }
            static {
                __blitz_set_intersection_callback((changes) => {
                    const time = performance.now();
                    const notified = new Set();
                    for (const [id, target, isIntersecting, intersectionRatio, ...sides] of changes) {
                        const observer = active.get(id);
                        if (!observer?.#targets.has(target)) continue;
                        const rect = (index) => ({
                            x: sides[index], y: sides[index + 1],
                            width: sides[index + 2], height: sides[index + 3],
                        });
                        observer.#entries.push(new IntersectionObserverEntry({
                            time, target, isIntersecting, intersectionRatio,
                            boundingClientRect: rect(0), intersectionRect: rect(4), rootBounds: rect(8),
                        }));
                        notified.add(observer);
                    }
                    for (const observer of notified) {
                        const entries = observer.takeRecords();
                        if (entries.length === 0) continue;
                        try {
                            observer.#callback.call(observer, entries, observer);
                        } catch (error) {
                            reportError(error);
                        }
                    }
                });
            }
        }
        for (const constructor of [IntersectionObserver, IntersectionObserverEntry]) {
            Object.defineProperty(constructor.prototype, Symbol.toStringTag, {
                value: constructor.name, configurable: true,
            });
            Object.defineProperty(globalThis, constructor.name, {
                value: constructor, writable: true, enumerable: false, configurable: true,
            });
        }
    }
