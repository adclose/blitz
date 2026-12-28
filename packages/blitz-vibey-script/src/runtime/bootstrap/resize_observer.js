    // https://drafts.csswg.org/resize-observer/
    if (typeof globalThis.ResizeObserver !== "function") {
        const setObserved = __blitz_observe_size;
        const secret = {};
        const boxes = ["content-box", "border-box", "device-pixel-content-box"];
        // The observers that observe something, in the order of their creation
        const active = new Set();

        const defineInterface = (constructor) => {
            Object.defineProperty(constructor.prototype, Symbol.toStringTag, {
                value: constructor.name, configurable: true,
            });
            Object.defineProperty(globalThis, constructor.name, {
                value: constructor, writable: true, enumerable: false, configurable: true,
            });
        };

        class ResizeObserverSize {
            #inlineSize;
            #blockSize;
            constructor(key, inlineSize, blockSize) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#inlineSize = inlineSize;
                this.#blockSize = blockSize;
            }
            get inlineSize() { return this.#inlineSize; }
            get blockSize() { return this.#blockSize; }
        }

        class ResizeObserverEntry {
            #target;
            #sizes;
            #contentRect;
            constructor(key, target, sizes, contentRect) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#target = target;
                this.#sizes = sizes;
                this.#contentRect = contentRect;
            }
            get target() { return this.#target; }
            get contentRect() { return this.#contentRect; }
            get contentBoxSize() { return this.#sizes["content-box"]; }
            get borderBoxSize() { return this.#sizes["border-box"]; }
            get devicePixelContentBoxSize() { return this.#sizes["device-pixel-content-box"]; }
        }

        class ResizeObserver {
            #callback;
            // The observed elements, with the box that matters and its last size
            #targets = new Map();
            constructor(callback) {
                if (typeof callback !== "function") throw new TypeError("The callback must be a function");
                this.#callback = callback;
            }
            observe(target, options) {
                if (!(target instanceof Element)) throw new TypeError("The target must be an element");
                const box = options?.box === undefined ? "content-box" : String(options.box);
                if (!boxes.includes(box)) throw new TypeError(`Unknown box: ${box}`);
                if (this.#targets.get(target)?.box === box) return;
                this.unobserve(target);
                this.#targets.set(target, { box, size: null });
                active.add(this);
                setObserved(target, true);
            }
            unobserve(target) {
                if (!(target instanceof Element)) throw new TypeError("The target must be an element");
                if (this.#targets.delete(target)) setObserved(target, false);
                if (this.#targets.size === 0) active.delete(this);
            }
            disconnect() {
                for (const target of [...this.#targets.keys()]) this.unobserve(target);
            }
            #notify(measured) {
                const entries = [];
                for (const [target, observation] of this.#targets) {
                    if (!measured.has(target)) continue;
                    const [sizes, contentRect] = measured.get(target);
                    const { inlineSize, blockSize } = sizes[observation.box][0];
                    const size = `${inlineSize} ${blockSize}`;
                    if (observation.size === size) continue;
                    observation.size = size;
                    entries.push(new ResizeObserverEntry(secret, target, sizes, contentRect));
                }
                if (entries.length > 0) this.#callback.call(this, entries, this);
            }
            static {
                __blitz_set_resize_callback((list) => {
                    const measured = new Map(list.map(([target, borderWidth, borderHeight, width, height, x, y]) => {
                        const size = (inlineSize, blockSize) =>
                            Object.freeze([new ResizeObserverSize(secret, inlineSize, blockSize)]);
                        const scale = devicePixelRatio;
                        return [target, [{
                            "border-box": size(borderWidth, borderHeight),
                            "content-box": size(width, height),
                            "device-pixel-content-box":
                                size(Math.round(width * scale), Math.round(height * scale)),
                        }, new DOMRectReadOnly(x, y, width, height)]];
                    }));
                    for (const observer of [...active]) {
                        try {
                            observer.#notify(measured);
                        } catch (error) {
                            reportError(error);
                        }
                    }
                });
            }
        }
        for (const constructor of [ResizeObserver, ResizeObserverEntry, ResizeObserverSize]) {
            defineInterface(constructor);
        }
    }
