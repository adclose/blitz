    // https://w3c.github.io/FileAPI/#APIASynch
    {
        const EMPTY = 0, LOADING = 1, DONE = 2;
        const base64 = (bytes) => {
            let text = "";
            for (let i = 0; i < bytes.length; i += 8192) {
                text += String.fromCharCode(...bytes.subarray(i, i + 8192));
            }
            return text;
        };
        class FileReader extends EventTarget {
            #state = EMPTY;
            #result = null;
            #error = null;
            // Which call results belong to
            #generation = 0;
            get readyState() { return this.#state; }
            get result() { return this.#result; }
            get error() { return this.#error; }
            #fire(name, size) {
                this.dispatchEvent(new ProgressEvent(name, { lengthComputable: true, loaded: size, total: size }));
            }
            #read(blob, convert) {
                if (!blobBytes.has(blob)) throw new TypeError("The argument is not a blob");
                if (this.#state === LOADING) {
                    throw new DOMException("Something is being read already", "InvalidStateError");
                }
                this.#state = LOADING;
                this.#result = null;
                this.#error = null;
                const generation = ++this.#generation;
                setTimeout(() => {
                    if (generation !== this.#generation) return;
                    this.#fire("loadstart", 0);
                    if (generation !== this.#generation) return;
                    const bytes = blobBytes.get(blob);
                    if (bytes.length > 0) this.#fire("progress", bytes.length);
                    if (generation !== this.#generation) return;
                    this.#state = DONE;
                    this.#result = convert(bytes);
                    this.#fire("load", bytes.length);
                    if (this.#state !== LOADING) this.#fire("loadend", bytes.length);
                });
            }
            readAsArrayBuffer(blob) { this.#read(blob, (bytes) => bytes.slice().buffer); }
            readAsBinaryString(blob) { this.#read(blob, base64); }
            readAsDataURL(blob) {
                this.#read(blob, (bytes) =>
                    `data:${blob.type || "application/octet-stream"};base64,${btoa(base64(bytes))}`);
            }
            readAsText(blob, encoding) {
                this.#read(blob, (bytes) => {
                    const charset = encoding ?? /;\s*charset=([^;]+)/i.exec(blob.type)?.[1] ?? "utf-8";
                    return __blitz_decode(bytes.slice().buffer, String(charset));
                });
            }
            abort() {
                if (this.#state !== LOADING) {
                    this.#result = null;
                    return;
                }
                this.#generation++;
                this.#state = DONE;
                this.#result = null;
                this.#error = new DOMException("Reading was aborted", "AbortError");
                this.#fire("abort", 0);
                if (this.#state !== LOADING) this.#fire("loadend", 0);
            }
        }
        for (const [name, value] of Object.entries({ EMPTY, LOADING, DONE })) {
            for (const target of [FileReader, FileReader.prototype]) {
                Object.defineProperty(target, name, { value, enumerable: true });
            }
        }
        for (const name of ["loadstart", "progress", "load", "abort", "error", "loadend"]) {
            const handlers = new WeakMap();
            Object.defineProperty(FileReader.prototype, `on${name}`, {
                get() { return handlers.get(this) ?? null; },
                set(value) { handlers.set(this, typeof value === "function" ? value : null); },
                enumerable: true, configurable: true,
            });
        }
        Object.defineProperty(FileReader.prototype, Symbol.toStringTag, {
            value: "FileReader", configurable: true,
        });
        Object.defineProperty(globalThis, "FileReader", {
            value: FileReader, writable: true, enumerable: false, configurable: true,
        });
        Object.defineProperty(HTMLInputElement.prototype, "files", {
            get() { return this.type === "file" ? filesOf(this) : null; },
            // The selection can only come from the user.
            set() {},
            enumerable: true, configurable: true,
        });
    }
