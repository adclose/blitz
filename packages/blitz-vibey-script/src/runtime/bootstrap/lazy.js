    // Scripts that define things which most pages don't use. They run when they are needed first.
    const evaluateLazily = __blitz_lazy;
    delete globalThis.__blitz_lazy;
    const loadLazily = (index, provide) => {
        let result;
        const load = () => (result ??= evaluateLazily(index)(provide?.() ?? {}));
        load.isLoaded = () => result !== undefined;
        return load;
    };
    const defineLazily = (names, load) => {
        for (const name of names) {
            const define = (value) => Object.defineProperty(globalThis, name, {
                value, writable: true, configurable: true, enumerable: false,
            });
            Object.defineProperty(globalThis, name, {
                configurable: true,
                get() {
                    define(undefined);
                    const value = load()[name];
                    define(value);
                    return value;
                },
                set: define,
            });
        }
    };

    // Set by `events.js`
    let dispatchAlong;
    // `messaging.js` calls this.
    let messages;
    globalThis.__blitz_set_messages = (functions) => { messages = functions; };

    const streams = loadLazily(0);
    defineLazily([
        "ReadableStream", "ReadableStreamDefaultReader", "ReadableStreamBYOBReader",
        "ReadableStreamDefaultController", "ReadableByteStreamController",
        "WritableStream", "WritableStreamDefaultWriter", "WritableStreamDefaultController",
        "TransformStream", "TransformStreamDefaultController",
        "ByteLengthQueuingStrategy", "CountQueuingStrategy", "TextDecoderStream", "TextEncoderStream",
    ], streams);

    const socketFunctions = __blitz_sockets;
    delete globalThis.__blitz_sockets;
    defineLazily(["WebSocket", "EventSource"],
        loadLazily(1, () => ({ document, blobBytes, internalFetch, natives: socketFunctions })));

    const canvasFunctions = __blitz_canvas;
    delete globalThis.__blitz_canvas;
    const canvas = loadLazily(2, () => ({ blobBytes, natives: canvasFunctions() }));
    defineLazily([
        "CanvasRenderingContext2D", "OffscreenCanvasRenderingContext2D", "ImageBitmapRenderingContext",
        "CanvasGradient", "CanvasPattern", "TextMetrics", "Path2D", "ImageData", "ImageBitmap",
        "OffscreenCanvas", "createImageBitmap",
    ], canvas);

    const databaseFunctions = __blitz_databases;
    delete globalThis.__blitz_databases;
    defineLazily([
        "indexedDB", "IDBKeyRange", "IDBRequest", "IDBOpenDBRequest", "IDBVersionChangeEvent", "IDBTransaction",
        "IDBDatabase", "IDBObjectStore", "IDBIndex", "IDBCursor", "IDBCursorWithValue", "IDBRecord",
        "IDBFactory",
    ], loadLazily(3, () => ({
        dispatchAlong, ...messages, natives: databaseFunctions,
    })));

    // The engine has `Intl`, and the script adds what is missing.
    const engineIntl = globalThis.Intl;
    defineLazily(["Intl"], loadLazily(4, () => ({ native: engineIntl })));
    for (const { prototype } of [Number, BigInt]) {
        const { toLocaleString: plain, valueOf } = prototype;
        Object.defineProperty(prototype, "toLocaleString", {
            writable: true, configurable: true,
            value: {
                toLocaleString(locales, options) {
                    const value = valueOf.call(this);
                    if (options?.style === undefined) return plain.call(value, locales, options);
                    return new Intl.NumberFormat(locales, options).format(value);
                },
            }.toLocaleString,
        });
    }

    const xpath = loadLazily(6);
    defineLazily(["XPathResult", "XPathExpression", "XPathEvaluator"], xpath);

    // Only the document of a page has a selection.
    const selectionFunctions = __blitz_selection;
    delete globalThis.__blitz_selection;
    const comparePoints = globalThis.__blitz_compare_points;
    const selections = loadLazily(7, () => ({ natives: selectionFunctions, document, compare: comparePoints }));
    defineLazily(["Selection"], selections);
    globalThis.getSelection = () => document.getSelection();
    selectionFunctions[6]((...args) => selections().edit(...args));
