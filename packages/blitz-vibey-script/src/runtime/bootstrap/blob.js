    // Files and other binary data. Nothing is loaded in parts, so a blob has its bytes in memory.
    // https://w3c.github.io/FileAPI/
    const [
        createObjectUrl, revokeObjectUrl, selectedFiles, randomValues, randomUuid, digest,
    ] = __blitz_blob;
    delete globalThis.__blitz_blob;
    // The bytes of blobs, which never change
    const blobBytes = new WeakMap();
    const parseBlobType = (type) => {
        type = String(type);
        return /[^\x20-\x7e]/.test(type) ? "" : type.toLowerCase();
    };
    const joinBytes = (parts) => {
        const result = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
        let offset = 0;
        for (const part of parts) {
            result.set(part, offset);
            offset += part.length;
        }
        return result;
    };
    const bytesOfBuffer = (value) => ArrayBuffer.isView(value)
        ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
        : new Uint8Array(value);
    const isBuffer = (value) => ArrayBuffer.isView(value) || value instanceof ArrayBuffer;

    class Blob {
        #type = "";
        constructor(parts = [], options = {}) {
            if (typeof parts !== "object" || parts === null || typeof parts[Symbol.iterator] !== "function") {
                throw new TypeError("The parts must be in an array");
            }
            const { type = "", endings = "transparent" } = options ?? {};
            if (!["transparent", "native"].includes(String(endings))) throw new TypeError("Invalid endings");
            const encoder = new TextEncoder();
            const bytes = [...parts].map((part) => {
                if (blobBytes.has(part)) return blobBytes.get(part);
                if (isBuffer(part)) return bytesOfBuffer(part);
                const text = String(part);
                return encoder.encode(endings === "native" ? text.replace(/\r\n?/g, "\n") : text);
            });
            blobBytes.set(this, joinBytes(bytes));
            this.#type = parseBlobType(type);
        }
        get size() { return blobBytes.get(this).length; }
        get type() { return this.#type; }
        slice(start = 0, end = this.size, type = "") {
            const position = (value) => {
                value = Math.trunc(Number(value)) || 0;
                return value < 0 ? Math.max(this.size + value, 0) : Math.min(value, this.size);
            };
            const from = position(start);
            const result = new Blob([], { type });
            blobBytes.set(result, blobBytes.get(this).slice(from, Math.max(position(end), from)));
            return result;
        }
        async arrayBuffer() { return blobBytes.get(this).slice().buffer; }
        async bytes() { return blobBytes.get(this).slice(); }
        stream() {
            const bytes = blobBytes.get(this);
            return streams().streamOfBytes.make({
                start(controller) {
                    if (bytes.length > 0) controller.enqueue(bytes.slice());
                    controller.close();
                },
            });
        }
        async text() { return new TextDecoder().decode(blobBytes.get(this)); }
        get [Symbol.toStringTag]() { return "Blob"; }
    }

    class File extends Blob {
        #name;
        #lastModified;
        constructor(parts, name, options = {}) {
            if (arguments.length < 2) throw new TypeError("The content and the name are required");
            super(parts, options);
            this.#name = String(name);
            const time = options?.lastModified;
            this.#lastModified = time === undefined ? Date.now() : Math.trunc(Number(time)) || 0;
        }
        get name() { return this.#name; }
        get lastModified() { return this.#lastModified; }
        get webkitRelativePath() { return ""; }
        get [Symbol.toStringTag]() { return "File"; }
    }

    let mayCreateList = false;
    class FileList {
        constructor(files) {
            if (!mayCreateList) throw new TypeError("Illegal constructor");
            files.forEach((file, index) => {
                Object.defineProperty(this, index, { value: file, enumerable: true, configurable: true });
            });
            this.#length = files.length;
        }
        #length;
        get length() { return this.#length; }
        item(index) { return this[index] ?? null; }
        [Symbol.iterator]() { return Array.prototype[Symbol.iterator].call(this); }
        get [Symbol.toStringTag]() { return "FileList"; }
    }
    // What `input.files` has returned last, by the input
    const fileLists = new WeakMap();
    const typesByName = {
        css: "text/css", csv: "text/csv", gif: "image/gif", htm: "text/html", html: "text/html",
        jpeg: "image/jpeg", jpg: "image/jpeg", js: "text/javascript", json: "application/json",
        md: "text/markdown", mp3: "audio/mpeg", mp4: "video/mp4", pdf: "application/pdf",
        png: "image/png", svg: "image/svg+xml", txt: "text/plain", webp: "image/webp",
        xml: "text/xml", zip: "application/zip",
    };
    const filesOf = (input) => {
        const selected = selectedFiles(input);
        const files = [];
        for (let i = 0; i < selected.length; i += 3) {
            const [name, lastModified, buffer] = selected.slice(i, i + 3);
            const type = typesByName[/\.(\w+)$/.exec(name)?.[1].toLowerCase()] ?? "";
            files.push(new File([buffer], name, { type, lastModified }));
        }
        const last = fileLists.get(input);
        const isSame = last && last.length === files.length && files.every((file, i) =>
            file.name === last[i].name && file.lastModified === last[i].lastModified && file.size === last[i].size);
        if (isSame) return last;
        mayCreateList = true;
        const list = new FileList(files);
        mayCreateList = false;
        fileLists.set(input, list);
        return list;
    };

    for (const constructor of [Blob, File, FileList]) {
        Object.defineProperty(globalThis, constructor.name, {
            value: constructor, writable: true, enumerable: false, configurable: true,
        });
    }
    Object.defineProperty(globalThis, "__blitz_blobs", {
        value: {
            bytesOf: (blob) => blobBytes.get(blob),
            create(bytes, { type, name, lastModified }) {
                return name === undefined
                    ? new Blob([bytes], { type }) : new File([bytes], name, { type, lastModified });
            },
        },
        configurable: true,
    });
    for (const [name, value] of Object.entries({
        createObjectURL(blob) {
            if (!blobBytes.has(blob)) throw new TypeError("The argument is not a blob");
            return createObjectUrl(blobBytes.get(blob).slice().buffer, blob.type);
        },
        revokeObjectURL(url) { revokeObjectUrl(String(url)); },
    })) {
        Object.defineProperty(URL, name, { value, writable: true, enumerable: true, configurable: true });
    }

    // https://w3c.github.io/webcrypto/, except for keys
    {
        const secret = {};
        class SubtleCrypto {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            async digest(algorithm, data) {
                const name = typeof algorithm === "object" ? algorithm?.name : algorithm;
                if (!isBuffer(data)) throw new TypeError("The data must be a buffer");
                const result = digest(String(name), bytesOfBuffer(data).slice().buffer);
                if (!result) throw new DOMException("The algorithm isn't supported", "NotSupportedError");
                return result;
            }
        }
        const subtle = new SubtleCrypto(secret);
        const integers = [
            Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array,
            BigInt64Array, BigUint64Array,
        ];
        class Crypto {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            get subtle() { return subtle; }
            getRandomValues(array) {
                if (!integers.some((type) => array instanceof type)) {
                    throw new DOMException("The argument must be an array of integers", "TypeMismatchError");
                }
                if (array.byteLength > 65536) {
                    throw new DOMException("These are too many bytes", "QuotaExceededError");
                }
                bytesOfBuffer(array).set(new Uint8Array(randomValues(array.byteLength)));
                return array;
            }
            randomUUID() { return randomUuid(); }
        }
        const crypto = new Crypto(secret);
        for (const constructor of [SubtleCrypto, Crypto]) {
            Object.defineProperty(constructor.prototype, Symbol.toStringTag, {
                value: constructor.name, configurable: true,
            });
            Object.defineProperty(globalThis, constructor.name, {
                value: constructor, writable: true, enumerable: false, configurable: true,
            });
        }
        Object.defineProperty(globalThis, "crypto", {
            get: () => crypto, enumerable: true, configurable: true,
        });
    }
