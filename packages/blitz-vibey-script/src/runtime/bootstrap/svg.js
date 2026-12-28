// Geometry and attributes of SVG elements. https://svgwg.org/svg2-draft/
(function ({ natives }) {
    const [boundingBox, matrixOf, screenMatrixOf, lengthOf, pointAt] = natives;

    const toMatrix = (numbers) => (numbers ? new DOMMatrix(numbers) : null);
    const rect = (numbers) => new DOMRect(...(numbers ?? []));

    // Each property gives the same object every time.
    const cached = (create) => {
        const all = new WeakMap();
        return (element) => {
            let value = all.get(element);
            if (!value) all.set(element, value = create(element));
            return value;
        };
    };
    const animated = (name, base) => {
        const it = { get baseVal() { return base; }, get animVal() { return base; } };
        return Object.defineProperty(it, Symbol.toStringTag, { value: name });
    };

    const unitNames = ["", "", "%", "em", "ex", "px", "cm", "mm", "in", "pt", "pc"];
    const pixels = { "": 1, px: 1, cm: 96 / 2.54, mm: 96 / 25.4, in: 96, pt: 96 / 72, pc: 16 };
    const ownerOf = (element) => {
        const owner = element.parentNode?.closest?.("svg");
        return owner?.namespaceURI === element.namespaceURI ? owner : null;
    };
    class SVGLength {
        #element;
        #name;
        #text;
        constructor(element, name, text) {
            this.#element = element;
            this.#name = name;
            this.#text = text ?? "0";
        }
        get #parts() {
            const text = this.#name ? this.#element.getAttribute(this.#name) : null;
            const match = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)([a-z]{2}|%)?\s*$/i.exec(text ?? this.#text);
            return match ? [Number(match[1]), (match[2] ?? "").toLowerCase()] : [0, ""];
        }
        #scale(unit) {
            if (unit in pixels) return pixels[unit];
            if (unit === "em" || unit === "ex") {
                const size = parseFloat(getComputedStyle(this.#element).fontSize) || 16;
                return unit === "em" ? size : size / 2;
            }
            const svg = ownerOf(this.#element);
            const box = svg?.viewBox.baseVal;
            const size = box?.width ? box : svg ? { width: svg.clientWidth, height: svg.clientHeight }
                : this.#element.parentElement?.getBoundingClientRect() ?? { width: 0, height: 0 };
            const isVertical = /^(y\d?|cy|ry|height)$/.test(this.#name);
            const isOther = this.#name === "r";
            return (isOther ? Math.hypot(size.width, size.height) / Math.SQRT2 : isVertical ? size.height : size.width) / 100;
        }
        #write(text) {
            if (this.#name) this.#element.setAttribute(this.#name, text);
            else this.#text = text;
        }
        get unitType() { return Math.max(1, unitNames.lastIndexOf(this.#parts[1])); }
        get value() {
            const [number, unit] = this.#parts;
            return number * this.#scale(unit);
        }
        set value(value) {
            const [, unit] = this.#parts;
            this.#write(`${Number(value) / (this.#scale(unit) || 1)}${unit}`);
        }
        get valueInSpecifiedUnits() { return this.#parts[0]; }
        set valueInSpecifiedUnits(value) { this.#write(`${Number(value)}${this.#parts[1]}`); }
        get valueAsString() { return this.#parts.join(""); }
        set valueAsString(value) { this.#write(String(value)); }
        newValueSpecifiedUnits(type, value) { this.#write(`${Number(value)}${unitNames[type] ?? ""}`); }
        convertToSpecifiedUnits(type) {
            const { value } = this;
            const unit = unitNames[type] ?? "";
            this.#write(`${value / (this.#scale(unit) || 1)}${unit}`);
        }
    }

    const transformNames = ["", "matrix", "translate", "scale", "rotate", "skewX", "skewY"];
    class SVGTransform {
        #type = 1;
        #matrix = new DOMMatrix();
        #angle = 0;
        #text;
        #changed = () => {};
        get type() { return this.#type; }
        get matrix() { return this.#matrix; }
        get angle() { return this.#angle; }
        #set(type, matrix, angle, text) {
            this.#type = type;
            this.#matrix = matrix;
            this.#angle = angle;
            this.#text = text;
            this.#changed();
        }
        setMatrix(matrix) { this.#set(1, new DOMMatrix([matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f]), 0); }
        setTranslate(x, y) { this.#set(2, new DOMMatrix().translate(x, y), 0, [x, y]); }
        setScale(x, y) { this.#set(3, new DOMMatrix().scale(x, y), 0, [x, y]); }
        setRotate(angle, x = 0, y = 0) {
            this.#set(4, new DOMMatrix().translate(x, y).rotate(angle).translate(-x, -y), angle, x || y ? [angle, x, y] : [angle]);
        }
        setSkewX(angle) { this.#set(5, new DOMMatrix().skewX(angle), angle, [angle]); }
        setSkewY(angle) { this.#set(6, new DOMMatrix().skewY(angle), angle, [angle]); }
        toString() {
            const { a, b, c, d, e, f } = this.#matrix;
            return `${transformNames[this.#type]}(${(this.#text ?? [a, b, c, d, e, f]).join(" ")})`;
        }
        static watch(transform, changed) { transform.#changed = changed; }
    }
    transformNames.forEach((name, type) => {
        const constant = `SVG_TRANSFORM_${(name || "unknown").toUpperCase()}`;
        SVGTransform[constant] = SVGTransform.prototype[constant] = type;
    });
    const { watch } = SVGTransform;
    delete SVGTransform.watch;
    const parseTransforms = (text) => {
        const list = [];
        for (const [, name, values] of (text ?? "").matchAll(/(matrix|translate|scale|rotate|skewX|skewY)\s*\(([^)]*)\)/g)) {
            const numbers = (values.match(/[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi) ?? []).map(Number);
            const transform = new SVGTransform();
            const [x = 0, y] = numbers;
            if (name === "matrix") {
                if (numbers.length !== 6) return [];
                transform.setMatrix(new DOMMatrix(numbers));
            } else if (name === "translate") transform.setTranslate(x, y ?? 0);
            else if (name === "scale") transform.setScale(x, y ?? x);
            else if (name === "rotate") transform.setRotate(...numbers);
            else transform[name === "skewX" ? "setSkewX" : "setSkewY"](x);
            list.push(transform);
        }
        return list;
    };
    class SVGTransformList {
        #element;
        #attribute;
        #text = null;
        #items = [];
        constructor(element, attribute) {
            this.#element = element;
            this.#attribute = attribute;
        }
        get #current() {
            const text = this.#element.getAttribute(this.#attribute);
            if (text !== this.#text) {
                this.#text = text;
                this.#items = parseTransforms(text);
                for (const item of this.#items) watch(item, () => this.#write());
            }
            return this.#items;
        }
        #write() {
            for (const item of this.#items) watch(item, () => this.#write());
            this.#text = this.#items.join(" ");
            this.#element.setAttribute(this.#attribute, this.#text);
        }
        #check(index) {
            if (!(index >= 0 && index < this.#current.length)) {
                throw new DOMException("There is no such transform", "IndexSizeError");
            }
        }
        get numberOfItems() { return this.#current.length; }
        get length() { return this.#current.length; }
        getItem(index) { this.#check(index); return this.#current[index]; }
        clear() { this.#current.length = 0; this.#write(); }
        initialize(item) { this.#current.splice(0, Infinity, item); this.#write(); return item; }
        appendItem(item) { this.#current.push(item); this.#write(); return item; }
        insertItemBefore(item, index) { this.#current.splice(index, 0, item); this.#write(); return item; }
        replaceItem(item, index) { this.#check(index); this.#current[index] = item; this.#write(); return item; }
        removeItem(index) {
            this.#check(index);
            const [item] = this.#current.splice(index, 1);
            this.#write();
            return item;
        }
        createSVGTransformFromMatrix(matrix) {
            const transform = new SVGTransform();
            transform.setMatrix(matrix);
            return transform;
        }
        consolidate() {
            if (this.#current.length === 0) return null;
            const matrix = this.#current.reduce((all, { matrix }) => all.multiply(matrix), new DOMMatrix());
            return this.initialize(this.createSVGTransformFromMatrix(matrix));
        }
        [Symbol.iterator]() { return this.#current[Symbol.iterator](); }
    }
    for (const [name, constructor] of Object.entries({ SVGLength, SVGTransform, SVGTransformList })) {
        Object.defineProperty(constructor.prototype, Symbol.toStringTag, { value: name, configurable: true });
    }

    // Four numbers in an attribute
    const viewBox = cached((element) => {
        const read = () => (element.getAttribute("viewBox") ?? "").split(/[\s,]+/).filter(Boolean).map(Number);
        const box = {};
        ["x", "y", "width", "height"].forEach((name, index) => Object.defineProperty(box, name, {
            enumerable: true,
            get: () => read()[index] ?? 0,
            set(value) {
                const numbers = [0, 1, 2, 3].map((index) => read()[index] ?? 0);
                numbers[index] = Number(value);
                element.setAttribute("viewBox", numbers.join(" "));
            },
        }));
        return animated("SVGAnimatedRect", box);
    });
    const lengths = {};
    for (const name of ["x", "y", "width", "height", "cx", "cy", "r", "rx", "ry", "x1", "y1", "x2", "y2", "fx", "fy"]) {
        lengths[name] = cached((element) => animated("SVGAnimatedLength", new SVGLength(element, name,
            element.localName === "svg" && (name === "width" || name === "height") ? "100%" : "0")));
    }
    const strings = {};
    for (const [property, attribute] of [["className", "class"], ["href", "href"]]) {
        strings[property] = cached((element) => {
            const it = {
                get baseVal() {
                    return element.getAttribute(attribute) ??
                        (property === "href" ? element.getAttribute("xlink:href") : null) ?? "";
                },
                set baseVal(value) { element.setAttribute(attribute, value); },
                get animVal() { return it.baseVal; },
            };
            return Object.defineProperty(it, Symbol.toStringTag, { value: "SVGAnimatedString" });
        });
    }
    const transformOf = cached((element) => {
        const attribute = { linearGradient: "gradientTransform", radialGradient: "gradientTransform", pattern: "patternTransform" };
        return animated("SVGAnimatedTransformList", new SVGTransformList(element, attribute[element.localName] ?? "transform"));
    });
    const farthest = (element) => {
        let result = null;
        for (let svg = ownerOf(element); svg; svg = ownerOf(svg)) result = svg;
        return result;
    };
    const textLength = (element) => boundingBox(element)?.[2] ?? 0;

    return {
        get: {
            ownerSVGElement: ownerOf,
            viewportElement: ownerOf,
            nearestViewportElement: ownerOf,
            farthestViewportElement: farthest,
            transform: transformOf,
            viewBox,
            currentScale: () => 1,
            currentTranslate: () => new DOMPoint(),
            pathLength: (element) => {
                const it = { get baseVal() { return Number(element.getAttribute("pathLength")) || 0; } };
                return it;
            },
            ...lengths,
            ...strings,
        },
        call: {
            getBBox: (element) => rect(boundingBox(element)),
            getCTM: (element) => toMatrix(matrixOf(element)),
            getScreenCTM: (element) => toMatrix(screenMatrixOf(element)),
            getTotalLength: (element) => lengthOf(element)?.[0] ?? 0,
            getPointAtLength(element, distance) {
                const point = pointAt(element, Number(distance));
                if (!point) throw new DOMException("The element has no outline", "InvalidStateError");
                return new DOMPoint(...point);
            },
            getNumberOfChars: (element) => element.textContent.length,
            getComputedTextLength: textLength,
            getSubStringLength(element, start, count) {
                // All characters count as equally wide.
                const { length } = element.textContent;
                if (start >= length) throw new DOMException("There is no such character", "IndexSizeError");
                return textLength(element) * Math.min(count, length - start) / length;
            },
            createSVGPoint: () => new DOMPoint(),
            createSVGMatrix: () => new DOMMatrix(),
            createSVGRect: () => new DOMRect(),
            createSVGNumber: () => ({ value: 0 }),
            createSVGLength: (element) => new SVGLength(element),
            createSVGTransform: () => new SVGTransform(),
            createSVGTransformFromMatrix: (element, matrix) => transformOf(element).baseVal.createSVGTransformFromMatrix(matrix),
            getElementById: (element, id) => element.querySelector(`#${CSS.escape(id)}`),
            // There are no such animations.
            pauseAnimations() {},
            unpauseAnimations() {},
            animationsPaused: () => false,
            getCurrentTime: () => 0,
            setCurrentTime() {},
            suspendRedraw: () => 0,
            unsuspendRedraw() {},
            unsuspendRedrawAll() {},
            forceRedraw() {},
        },
        SVGLength, SVGTransform, SVGTransformList,
    };
})
