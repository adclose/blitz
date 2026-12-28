    // Fonts that scripts add. The engine loads them by means of `@font-face` rules.
    // https://drafts.csswg.org/css-font-loading/
    {
        const descriptors = {
            style: "normal", weight: "normal", stretch: "normal", unicodeRange: "U+0-10FFFF", featureSettings: "normal",
            variationSettings: "normal", display: "auto", ascentOverride: "normal", descentOverride: "normal", lineGapOverride: "normal",
        };
        const cssNames = { featureSettings: "font-feature-settings", variationSettings: "font-variation-settings",
            style: "font-style", weight: "font-weight", stretch: "font-stretch", display: "font-display" };
        const cssName = (name) => cssNames[name] ?? name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
        const secrets = new WeakMap();
        class FontFace {
            #source;
            #status = "unloaded";
            #loaded = Promise.withResolvers();
            constructor(family, source, options = {}) {
                this.family = String(family);
                for (const [name, initial] of Object.entries(descriptors)) this[name] = String(options[name] ?? initial);
                this.#loaded.promise.catch(() => {});
                if (typeof source === "string") {
                    if (!/^\s*(url|local)\(/i.test(source)) {
                        this.#status = "error";
                        this.#loaded.reject(new DOMException("This isn't a source of a font", "SyntaxError"));
                    }
                    this.#source = source;
                } else {
                    const url = URL.createObjectURL(new Blob([source], { type: "font/sfnt" }));
                    this.#source = `url("${url}")`;
                    this.#status = "loaded";
                    this.#loaded.resolve(this);
                }
                secrets.set(this, () => {
                    const rules = Object.entries(descriptors).filter(([name, initial]) => this[name] !== initial)
                        .map(([name]) => `${cssName(name)}:${this[name]};`);
                    const family = this.family.replace(/^["']|["']$/g, "");
                    return `@font-face{font-family:${JSON.stringify(family)};src:${this.#source};${rules.join("")}}`;
                });
            }
            get status() { return this.#status; }
            get loaded() { return this.#loaded.promise; }
            load() {
                if (this.#status === "unloaded") {
                    this.#status = "loading";
                    const url = /url\(\s*["']?([^"')]+)/i.exec(this.#source)?.[1];
                    const loading = url ? fetch(new URL(url, document.baseURI)) : Promise.resolve({ ok: true });
                    loading.then(({ ok }) => {
                        if (!ok) throw new Error("not found");
                        this.#status = "loaded";
                        this.#loaded.resolve(this);
                    }).catch(() => {
                        this.#status = "error";
                        this.#loaded.reject(new DOMException("The font can't be loaded", "NetworkError"));
                    });
                }
                return this.loaded;
            }
        }
        class FontFaceSet extends EventTarget {
            #faces = new Map();
            #ready;
            constructor() {
                super();
                this.#ready = Promise.resolve(this);
            }
            add(face) {
                if (!(face instanceof FontFace)) throw new TypeError("This isn't a FontFace");
                if (this.#faces.has(face)) return this;
                const style = document.createElement("style");
                style.textContent = secrets.get(face)();
                (document.head ?? document.documentElement).append(style);
                this.#faces.set(face, style);
                if (face.status !== "error") this.#ready = face.load().then(() => this, () => this);
                return this;
            }
            delete(face) {
                this.#faces.get(face)?.remove();
                return this.#faces.delete(face);
            }
            clear() { for (const face of [...this.#faces.keys()]) this.delete(face); }
            has(face) { return this.#faces.has(face); }
            get size() { return this.#faces.size; }
            forEach(callback, thisArg) { for (const face of this) callback.call(thisArg, face, face, this); }
            keys() { return this.#faces.keys(); }
            values() { return this.#faces.keys(); }
            entries() { return [...this.#faces.keys()].map((face) => [face, face]).values(); }
            [Symbol.iterator]() { return this.#faces.keys(); }
            get status() { return [...this.#faces.keys()].some((face) => face.status === "loading") ? "loading" : "loaded"; }
            get ready() { return this.#ready; }
            check() { return this.status === "loaded"; }
            load(font) {
                const faces = [...this.#faces.keys()].filter(({ family }) => String(font).includes(family.replace(/["']/g, "")));
                return Promise.all(faces.map((face) => face.load()));
            }
            get onloading() { return null; }
        }
        Object.assign(globalThis, { FontFace, FontFaceSet });
        for (const constructor of [FontFace, FontFaceSet]) {
            Object.defineProperty(constructor.prototype, Symbol.toStringTag, { value: constructor.name, configurable: true });
            Object.defineProperty(globalThis, constructor.name, { enumerable: false });
        }
        document.fonts = new FontFaceSet();
    }
