// The 2D context of canvases, and what goes with it
// https://html.spec.whatwg.org/#the-canvas-element
(function ({ blobBytes, natives }) {
    const [
        create, resize, newPath, makeBitmap, decodeBitmap, closeBitmap, bitmapSize, encode,
        readPixels, writePixels, transfer,
    ] = natives.functions;
    const helpers = {};
    const illegal = () => new TypeError("Illegal constructor");
    const secret = {};
    const need = (args, count, name) => {
        if (args.length < count) throw new TypeError(`${name} requires ${count} arguments, but only got ${args.length}`);
    };
    const finish = (constructor, name = constructor.name) => {
        const { prototype } = constructor;
        for (const key of Object.getOwnPropertyNames(prototype)) {
            if (key !== "constructor") Object.defineProperty(prototype, key, { enumerable: true });
        }
        Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
        return constructor;
    };
    // The entries are flat lists of a name, a number and a function.
    const addMethods = (prototype, list) => {
        for (let i = 0; i < list.length; i += 3) {
            Object.defineProperty(prototype, list[i], {
                value: list[i + 2], writable: true, enumerable: true, configurable: true,
            });
        }
    };
    for (let i = 0; i < natives.helpers.length; i += 3) helpers[natives.helpers[i]] = natives.helpers[i + 2];

    class ImageData {
        #data;
        #width;
        #height;
        constructor(first, second, third) {
            need(arguments, 2, "ImageData");
            const integer = (value) => Number(value) >>> 0;
            const fail = (message, name = "IndexSizeError") => { throw new DOMException(message, name); };
            if (typeof first === "object" && first !== null) {
                if (!(first instanceof Uint8ClampedArray)) throw new TypeError("The data has to be a Uint8ClampedArray");
                this.#width = integer(second);
                if (first.length === 0 || first.length % 4 !== 0) {
                    fail("The length of the data has to be a multiple of 4", "InvalidStateError");
                }
                if (this.#width === 0) fail("The width is 0");
                this.#height = first.length / 4 / this.#width;
                if (!Number.isInteger(this.#height)) fail("The length of the data doesn't fit the width");
                if (third !== undefined && integer(third) !== this.#height) fail("The height doesn't fit the data");
                this.#data = first;
            } else {
                this.#width = integer(first);
                this.#height = integer(second);
                if (this.#width === 0 || this.#height === 0) fail("The width and the height have to be more than 0");
                this.#data = new Uint8ClampedArray(this.#width * this.#height * 4);
            }
        }
        get width() { return this.#width; }
        get height() { return this.#height; }
        get data() { return this.#data; }
        get colorSpace() { return "srgb"; }
        get pixelFormat() { return "rgba-unorm8"; }
    }
    finish(ImageData);

    class CanvasGradient {
        constructor(key) { if (key !== secret) throw illegal(); }
        addColorStop(offset, color) {
            need(arguments, 2, "addColorStop");
            helpers.addColorStop.call(this, offset, color);
        }
    }
    class CanvasPattern {
        constructor(key) { if (key !== secret) throw illegal(); }
        setTransform(transform) { helpers.setPatternTransform.call(this, transform); }
    }
    class TextMetrics {
        #values;
        constructor(key, values) {
            if (key !== secret) throw illegal();
            this.#values = values;
        }
        static value(metrics, index) { return metrics.#values[index]; }
    }
    const metric = TextMetrics.value;
    delete TextMetrics.value;
    [
        "width", "actualBoundingBoxLeft", "actualBoundingBoxRight", "fontBoundingBoxAscent",
        "fontBoundingBoxDescent", "actualBoundingBoxAscent", "actualBoundingBoxDescent",
        "emHeightAscent", "emHeightDescent", "hangingBaseline", "alphabeticBaseline",
        "ideographicBaseline",
    ].forEach((name, index) => {
        Object.defineProperty(TextMetrics.prototype, name, {
            configurable: true, enumerable: true,
            get() { return metric(this, index); },
        });
    });
    [CanvasGradient, CanvasPattern, TextMetrics].forEach((constructor) => finish(constructor));

    class Path2D {
        constructor(path) {
            return newPath.call(new.target.prototype, path);
        }
        addPath(path, transform) { need(arguments, 1, "addPath"); helpers.addPath.call(this, path, transform ?? {}); }
    }
    finish(Path2D);
    addMethods(Path2D.prototype, natives.pathMethods);

    // What the native functions know an image by, if that isn't the object itself
    const images = new WeakMap();
    const imageOf = (image) => images.get(image) ?? image;
    // Workers don't have elements.
    const isElement = (image, name) => typeof globalThis[name] === "function" && image instanceof globalThis[name];
    const isSource = (image) => images.has(image) || isElement(image, "HTMLImageElement") ||
        isElement(image, "HTMLCanvasElement") || isElement(image, "SVGImageElement") || isElement(image, "HTMLVideoElement");
    const checkSource = (image) => {
        if (!isSource(image)) throw new TypeError("This isn't an image");
        if (isElement(image, "HTMLImageElement") && image.complete && image.src && image.naturalWidth === 0) {
            throw new DOMException("The image is broken", "InvalidStateError");
        }
        return imageOf(image);
    };

    // The canvas and the settings of a context
    const contexts = new WeakMap();
    const integer = (value, name) => {
        value = Number(value);
        if (!Number.isFinite(value)) throw new TypeError(`${name} isn't a number`);
        value = Math.trunc(value);
        if (Math.abs(value) > 0x7fffffff) throw new TypeError(`${name} is too large`);
        return value;
    };
    const area = (x, y, width, height) => {
        [x, y] = [integer(x, "x"), integer(y, "y")];
        [width, height] = [integer(width, "width"), integer(height, "height")];
        if (width === 0 || height === 0) throw new DOMException("The width and the height can't be 0", "IndexSizeError");
        return [width < 0 ? x + width : x, height < 0 ? y + height : y, Math.abs(width), Math.abs(height)];
    };
    const drawing = {
        getTransform() { return new DOMMatrix(helpers.getTransform.call(this)); },
        measureText(text) {
            need(arguments, 1, "measureText");
            return new TextMetrics(secret, helpers.measureText.call(this, text));
        },
        drawImage(image, ...args) {
            need(arguments, 3, "drawImage");
            helpers.drawImage.call(this, checkSource(image), ...args);
        },
        createPattern(image, repetition) {
            need(arguments, 2, "createPattern");
            const pattern = helpers.createPattern.call(this, checkSource(image), repetition);
            return pattern && Object.setPrototypeOf(pattern, CanvasPattern.prototype);
        },
        createImageData(width, height) {
            need(arguments, 1, "createImageData");
            if (arguments.length === 1) {
                if (!(width instanceof ImageData)) throw new TypeError("This isn't an ImageData");
                return new ImageData(width.width, width.height);
            }
            [, , width, height] = area(0, 0, width, height);
            return new ImageData(width, height);
        },
        getImageData(x, y, width, height) {
            need(arguments, 4, "getImageData");
            [x, y, width, height] = area(x, y, width, height);
            if (width * height > 0x7fffffff / 4) throw new RangeError("The area is too large");
            return new ImageData(new Uint8ClampedArray(readPixels(this, x, y, width, height)), width);
        },
        putImageData(image, x, y, partX = 0, partY = 0, partWidth = image.width, partHeight = image.height) {
            need(arguments, 3, "putImageData");
            if (!(image instanceof ImageData)) throw new TypeError("This isn't an ImageData");
            [x, y, partX, partY, partWidth, partHeight] =
                [x, y, partX, partY, partWidth, partHeight].map((it) => integer(it, "An argument"));
            if (partWidth < 0) [partX, partWidth] = [partX + partWidth, -partWidth];
            if (partHeight < 0) [partY, partHeight] = [partY + partHeight, -partHeight];
            const [right, bottom] = [
                Math.min(partX + partWidth, image.width), Math.min(partY + partHeight, image.height),
            ];
            [partX, partY] = [Math.max(partX, 0), Math.max(partY, 0)];
            const { buffer, byteOffset } = image.data;
            writePixels(this, buffer, byteOffset, image.width, x, y, partX, partY, right - partX, bottom - partY);
        },
        getContextAttributes() {
            const { alpha, desynchronized, willReadFrequently } = contexts.get(this).settings;
            return { alpha, colorSpace: "srgb", colorType: "unorm8", desynchronized, willReadFrequently };
        },
    };
    const makeContextClass = (name) => {
        const constructor = { [name]: class {
            constructor(key) { if (key !== secret) throw illegal(); }
            get canvas() { return contexts.get(this).canvas; }
        } }[name];
        const { prototype } = constructor;
        Object.defineProperties(prototype, Object.getOwnPropertyDescriptors(drawing));
        addMethods(prototype, natives.methods);
        addMethods(prototype, natives.pathMethods);
        for (const name of ["createLinearGradient", "createRadialGradient", "createConicGradient"]) {
            const native = prototype[name];
            prototype[name] = { [name](...args) {
                need(args, native.length, name);
                return Object.setPrototypeOf(native.apply(this, args), CanvasGradient.prototype);
            } }[name];
        }
        const { attributes } = natives;
        for (let i = 0; i < attributes.length; i += 3) {
            Object.defineProperty(prototype, attributes[i], {
                configurable: true, enumerable: true, get: attributes[i + 1], set: attributes[i + 2],
            });
        }
        return finish(constructor, name);
    };
    const CanvasRenderingContext2D = makeContextClass("CanvasRenderingContext2D");
    const OffscreenCanvasRenderingContext2D = makeContextClass("OffscreenCanvasRenderingContext2D");
    const newContext = (canvas, node, options, { prototype }) => {
        const settings = {
            alpha: options?.alpha === undefined ? true : !!options.alpha,
            desynchronized: !!options?.desynchronized,
            willReadFrequently: !!options?.willReadFrequently,
        };
        const context = create(node, canvas.width, canvas.height, !settings.alpha, prototype);
        contexts.set(context, { canvas, settings });
        return context;
    };

    class ImageBitmap {
        #native;
        constructor(key, native) {
            if (key !== secret) throw illegal();
            this.#native = native;
            images.set(this, native);
        }
        get width() { return bitmapSize(this.#native)[0]; }
        get height() { return bitmapSize(this.#native)[1]; }
        close() { closeBitmap(this.#native); }
    }
    finish(ImageBitmap);
    const createImageBitmap = async function createImageBitmap(image, ...args) {
        need(arguments, 1, "createImageBitmap");
        let part;
        let options = args[0];
        if (args.length >= 4) {
            part = args.slice(0, 4).map((it) => integer(it, "An argument"));
            if (part[2] === 0 || part[3] === 0) throw new RangeError("The width and the height can't be 0");
            if (part[2] < 0) [part[0], part[2]] = [part[0] + part[2], -part[2]];
            if (part[3] < 0) [part[1], part[3]] = [part[1] + part[3], -part[3]];
            options = args[4];
        }
        const invalid = () => new DOMException("The image can't be decoded", "InvalidStateError");
        let native;
        if (blobBytes.has(image)) {
            const bytes = blobBytes.get(image);
            const { buffer, byteOffset, byteLength } = bytes;
            native = decodeBitmap(byteLength === buffer.byteLength ? buffer : buffer.slice(byteOffset, byteOffset + byteLength));
        } else if (image instanceof ImageData) {
            native = decodeBitmap(new Uint8Array(image.data).buffer, image.width, image.height);
        } else {
            native = makeBitmap(checkSource(image));
        }
        if (!native) throw invalid();
        const [width, height] = bitmapSize(native);
        const { resizeWidth, resizeHeight, resizeQuality, imageOrientation } = options ?? {};
        if (resizeWidth === undefined && resizeHeight === undefined && imageOrientation !== "flipY") {
            return new ImageBitmap(secret, part ? makeBitmap(native, ...part) : native);
        }
        if (resizeWidth === 0 || resizeHeight === 0) throw new DOMException("The size can't be 0", "InvalidStateError");
        const [x, y, partWidth, partHeight] = part ?? [0, 0, width, height];
        const newWidth = Math.ceil(resizeWidth ?? partWidth * (resizeHeight ?? partHeight) / partHeight);
        const newHeight = Math.ceil(resizeHeight ?? partHeight * (resizeWidth ?? partWidth) / partWidth);
        const context = create(null, newWidth, newHeight, false, CanvasRenderingContext2D.prototype);
        if (resizeQuality === "pixelated") context.imageSmoothingEnabled = false;
        if (imageOrientation === "flipY") context.setTransform(1, 0, 0, -1, 0, newHeight);
        helpers.drawImage.call(context, native, x, y, partWidth, partHeight, 0, 0, newWidth, newHeight);
        return new ImageBitmap(secret, transfer(context));
    };

    const encodeCanvas = (canvas, context, type, quality) => {
        context ??= create(null, canvas.width, canvas.height, false, null);
        return encode(context, type === undefined ? "image/png" : type, quality);
    };
    const toBlob = (encoded) => encoded && new Blob([encoded[1]], { type: encoded[0] });

    // The context of each canvas
    const own = new WeakMap();
    class ImageBitmapRenderingContext {
        #canvas;
        #context;
        constructor(key, canvas, context) {
            if (key !== secret) throw illegal();
            this.#canvas = canvas;
            this.#context = context;
        }
        get canvas() { return this.#canvas; }
        transferFromImageBitmap(bitmap) {
            this.#context.clearRect(0, 0, this.#canvas.width, this.#canvas.height);
            if (!bitmap) return;
            this.#context.drawImage(bitmap, 0, 0);
            bitmap.close();
        }
    }
    finish(ImageBitmapRenderingContext);
    const getContext = (canvas, node, type, options, constructor) => {
        type = String(type);
        const existing = own.get(canvas);
        if (existing) return existing.type === type ? existing.result : null;
        if (type !== "2d" && type !== "bitmaprenderer") return null;
        const context = newContext(canvas, node, options, constructor);
        const result = type === "2d" ? context : new ImageBitmapRenderingContext(secret, canvas, context);
        own.set(canvas, { type, result, context });
        return result;
    };
    const element = {
        getContext: (canvas, type, options) => getContext(canvas, canvas, type, options, CanvasRenderingContext2D),
        // The attributes have been set, even if they are the same as before.
        reset(canvas) {
            const context = own.get(canvas)?.context;
            if (context) resize(context, canvas.width, canvas.height);
        },
        toDataURL(canvas, type, quality) {
            const encoded = encodeCanvas(canvas, own.get(canvas)?.context, type, quality);
            if (!encoded) return "data:,";
            const bytes = new Uint8Array(encoded[1]);
            const parts = [];
            for (let i = 0; i < bytes.length; i += 0x6000) {
                parts.push(btoa(String.fromCharCode.apply(null, bytes.subarray(i, i + 0x6000))));
            }
            return `data:${encoded[0]};base64,${parts.join("")}`;
        },
        toBlob(canvas, callback, type, quality) {
            if (typeof callback !== "function") throw new TypeError("The callback has to be a function");
            const blob = toBlob(encodeCanvas(canvas, own.get(canvas)?.context, type, quality));
            setTimeout(() => callback(blob));
        },
        transferControlToOffscreen(canvas) {
            if (own.has(canvas)) throw new DOMException("The canvas has a context already", "InvalidStateError");
            const offscreen = new OffscreenCanvas(canvas.width, canvas.height);
            nodes.set(offscreen, canvas);
            own.set(canvas, { type: null, result: null, context: null });
            return offscreen;
        },
    };

    // The canvas that shows what is drawn to an offscreen canvas
    const nodes = new WeakMap();
    class OffscreenCanvas extends EventTarget {
        #width;
        #height;
        constructor(width, height) {
            need(arguments, 2, "OffscreenCanvas");
            super();
            this.#width = integer(width, "The width");
            this.#height = integer(height, "The height");
            if (this.#width < 0 || this.#height < 0) throw new TypeError("The size can't be negative");
        }
        #resize() {
            const context = own.get(this)?.context;
            if (context) resize(context, this.#width, this.#height);
        }
        get width() { return this.#width; }
        set width(width) { this.#width = Math.max(integer(width, "The width"), 0); this.#resize(); }
        get height() { return this.#height; }
        set height(height) { this.#height = Math.max(integer(height, "The height"), 0); this.#resize(); }
        getContext(type, options) {
            const context = getContext(this, nodes.get(this) ?? null, type, options, OffscreenCanvasRenderingContext2D);
            if (context) images.set(this, own.get(this).context);
            return context;
        }
        async convertToBlob({ type, quality } = {}) {
            if (this.#width === 0 || this.#height === 0) throw new DOMException("The canvas is empty", "IndexSizeError");
            return toBlob(encodeCanvas(this, own.get(this)?.context, type, quality));
        }
        transferToImageBitmap() {
            const context = own.get(this)?.context;
            if (!context) throw new DOMException("The canvas has no context", "InvalidStateError");
            return new ImageBitmap(secret, transfer(context));
        }
    }
    finish(OffscreenCanvas);
    return {
        CanvasRenderingContext2D, OffscreenCanvasRenderingContext2D, ImageBitmapRenderingContext,
        CanvasGradient, CanvasPattern, TextMetrics, Path2D, ImageData, ImageBitmap, OffscreenCanvas,
        createImageBitmap, element,
    };
})
