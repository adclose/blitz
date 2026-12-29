    // DOM interface objects (`Node`, `Element`, ...) wired up to the native
    // wrapper prototypes so that constants and `instanceof` checks work.
    const makeInterface = (name, proto, construct) => {
        const iface = function (...args) {
            if (!construct || !new.target) throw new TypeError("Illegal constructor");
            const node = construct(...args);
            if (new.target !== iface) Object.setPrototypeOf(node, new.target.prototype);
            return node;
        };
        Object.defineProperty(iface, "name", { value: name, configurable: true });
        iface.prototype = proto;
        Object.defineProperty(proto, "constructor", {
            value: iface,
            writable: true,
            configurable: true,
        });
        return iface;
    };

    // A list of nodes for text in which `<br>` elements stand for line breaks
    const linesOf = (text, document) => {
        const nodes = [];
        for (const [index, line] of text.split(/\r\n|\r|\n/).entries()) {
            if (index > 0) nodes.push(document.createElement("br"));
            if (line !== "") nodes.push(document.createTextNode(line));
        }
        return nodes;
    };
    const textArgument = (value) => value === null ? "" : `${value}`;
    const defineTextSetters = (proto) => {
        // https://html.spec.whatwg.org/#dom-innertext
        const { get } = Object.getOwnPropertyDescriptor(proto, "innerText");
        const setInnerText = function (value) {
            const text = textArgument(value);
            if (/[\r\n]/.test(text)) this.replaceChildren(...linesOf(text, this.ownerDocument));
            else this.textContent = text;
        };
        const setOuterText = function (value) {
            const { parentNode: parent, previousSibling: previous, nextSibling: next } = this;
            if (!parent) throw new DOMException("The element has no parent", "NoModificationAllowedError");
            const nodes = linesOf(textArgument(value), this.ownerDocument);
            if (nodes.length === 0) nodes.push(this.ownerDocument.createTextNode(""));
            this.replaceWith(...nodes);
            const isText = (node) => node?.nodeType === Node.TEXT_NODE;
            const merge = (first, second) => {
                if (!isText(first) || !isText(second)) return;
                first.appendData(second.data);
                second.remove();
            };
            if (next) merge(next.previousSibling, next);
            merge(previous, previous?.nextSibling);
        };
        for (const [name, set] of [["innerText", setInnerText], ["outerText", setOuterText]]) {
            Object.defineProperty(proto, name, { get, set, configurable: true });
        }
    };

    const documentProto = Object.getPrototypeOf(document);
    const nodeProto = Object.getPrototypeOf(documentProto);
    globalThis.Node = makeInterface("Node", nodeProto);
    globalThis.Document = makeInterface("Document", documentProto);
    globalThis.HTMLDocument = globalThis.Document;

    // `Window`: the global object's interface (`window instanceof Window`).
    // Feature-detection code (and WPT's idlharness) uses `'Window' in self`
    // to tell a window global from a worker or ShadowRealm global.
    if (typeof globalThis.Window === "undefined") {
        const windowProto = Object.create(Object.getPrototypeOf(globalThis));
        Object.setPrototypeOf(globalThis, windowProto);
        globalThis.Window = makeInterface("Window", windowProto);
    }

    if (typeof globalThis.DataTransfer === "undefined") {
        globalThis.DataTransfer = makeInterface("DataTransfer", {});
    }

    // The interfaces of elements. Those of HTML elements are what the classes of custom elements
    // extend: see `custom_elements.js`.
    let constructElement;
    const nodeConstructors = {
        DocumentFragment: () => document.createDocumentFragment(),
        Text: (data = "") => document.createTextNode(data),
        Comment: (data = "") => document.createComment(data),
        ProcessingInstruction: (...args) => document.createProcessingInstruction(...args, ...(args.length === 1 ? [""] : [])),
    };
    for (const [name, proto, parent] of __blitz_interfaces) {
        if (name === "HTMLElement") defineTextSetters(proto);
        const isHtml = name.startsWith("HTML");
        const iface = isHtml
            ? function () { return constructElement(new.target, iface); }
            : makeInterface(name, proto, nodeConstructors[name]);
        if (isHtml) {
            Object.defineProperty(iface, "name", { value: name, configurable: true });
            Object.defineProperty(proto, "constructor", {
                value: iface, writable: true, configurable: true,
            });
        }
        Object.defineProperty(iface, "prototype", { value: proto, writable: false });
        Object.setPrototypeOf(iface, globalThis[parent]);
        Object.defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
        Object.defineProperty(globalThis, name, {
            value: iface, writable: true, enumerable: false, configurable: true,
        });
    }
    {
        const elementProto = Element.prototype;
        const defineOn = (names, properties) => {
            const descriptors = Object.getOwnPropertyDescriptors(properties);
            for (const descriptor of Object.values(descriptors)) descriptor.enumerable = false;
            for (const name of names) Object.defineProperties(globalThis[name].prototype, descriptors);
        };

        // Lists of the tokens in an attribute (`classList` and `part`)
        class DOMTokenList {
            #element;
            #attribute;
            constructor(element, attribute) {
                if (element?.nodeType !== 1 || !attribute) throw new TypeError("Illegal constructor");
                this.#element = element;
                this.#attribute = attribute;
            }
            #tokens() {
                const value = this.#element.getAttribute(this.#attribute);
                return value ? [...new Set(value.split(/[\t\n\f\r ]+/).filter(Boolean))] : [];
            }
            #write(list) {
                if (list.length > 0 || this.#element.hasAttribute(this.#attribute)) {
                    this.#element.setAttribute(this.#attribute, list.join(" "));
                }
            }
            #check(tokens) {
                return tokens.map((token) => {
                    token = String(token);
                    if (token === "") throw new DOMException("The token must not be empty", "SyntaxError");
                    if (/[\t\n\f\r ]/.test(token)) {
                        throw new DOMException("The token must not contain spaces", "InvalidCharacterError");
                    }
                    return token;
                });
            }
            add(...tokens) {
                tokens = this.#check(tokens);
                this.#write([...new Set([...this.#tokens(), ...tokens])]);
            }
            remove(...tokens) {
                tokens = this.#check(tokens);
                this.#write(this.#tokens().filter((token) => !tokens.includes(token)));
            }
            toggle(token, force) {
                [token] = this.#check([token]);
                const has = this.#tokens().includes(token);
                const shouldHave = force !== undefined ? Boolean(force) : !has;
                if (has !== shouldHave) this[shouldHave ? "add" : "remove"](token);
                return shouldHave;
            }
            replace(token, newToken) {
                [token, newToken] = this.#check([token, newToken]);
                const list = this.#tokens();
                if (!list.includes(token)) return false;
                const first = list.findIndex((other) => other === token || other === newToken);
                this.#write(list.flatMap((other, index) => {
                    if (index === first) return [newToken];
                    return other === token || other === newToken ? [] : [other];
                }));
                return true;
            }
            contains(token) { return this.#tokens().includes(String(token)); }
            item(index) { return this.#tokens()[index] ?? null; }
            get length() { return this.#tokens().length; }
            get value() { return this.#element.getAttribute(this.#attribute) ?? ""; }
            set value(value) { this.#element.setAttribute(this.#attribute, value); }
            toString() { return this.value; }
            forEach(callback, thisArg) {
                this.#tokens().forEach((token, index) => callback.call(thisArg, token, index, this));
            }
            entries() { return this.#tokens().entries(); }
            keys() { return this.#tokens().keys(); }
            values() { return this.#tokens().values(); }
            [Symbol.iterator]() { return this.#tokens().values(); }
        }
        Object.defineProperty(DOMTokenList.prototype, Symbol.toStringTag, {
            value: "DOMTokenList", configurable: true,
        });
        // Only what isn't found in a list itself gets here, so methods stay fast.
        const isIndex = (key) => typeof key === "string" && /^\d+$/.test(key);
        Object.setPrototypeOf(DOMTokenList.prototype, new Proxy(Object.create(Object.prototype), {
            get(target, key, list) {
                return isIndex(key) ? list.item(Number(key)) ?? undefined : Reflect.get(target, key, list);
            },
        }));
        globalThis.DOMTokenList = DOMTokenList;
        for (const [proto, property, attribute] of [
            [elementProto, "classList", "class"],
            [elementProto, "part", "part"],
            [HTMLIFrameElement.prototype, "sandbox", "sandbox"],
        ]) {
            const lists = new WeakMap();
            Object.defineProperty(proto, property, {
                configurable: true,
                get() {
                    let list = lists.get(this);
                    if (!list) lists.set(this, list = new DOMTokenList(this, attribute));
                    return list;
                },
                set(value) { this.setAttribute(attribute, value); },
            });
        }

        elementProto.toggleAttribute = function (name, force) {
            const has = this.hasAttribute(name);
            const wanted = force === undefined ? !has : Boolean(force);
            if (wanted && !has) this.setAttribute(name, "");
            if (!wanted && has) this.removeAttribute(name);
            return wanted;
        };

        // Constraint validation
        const checkValidity = (el, onInvalid) => {
            const controls = el.localName === "form"
                ? controlsOf(el).map((control) => internalsOf.get(control) ?? control)
                : [el];
            let valid = true;
            for (const control of controls) {
                if (!control.willValidate || control.validity.valid) continue;
                valid = false;
                if (control instanceof ElementInternals) {
                    control.checkValidity();
                    continue;
                }
                const event = new Event("invalid", { cancelable: true });
                if (control.dispatchEvent(event)) onInvalid?.(control);
            }
            return valid;
        };
        defineOn([
            "HTMLFormElement", "HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement",
            "HTMLButtonElement", "HTMLOutputElement", "HTMLFieldSetElement", "HTMLObjectElement",
        ], {
            get form() {
                const id = this.localName === "form" ? null : this.getAttribute("form");
                const form = id === null
                    ? (this.localName === "form" ? null : parsedOwner(this)) ?? this.parentNode?.closest?.("form")
                    : document.getElementById(id);
                return form?.localName === "form" ? form : null;
            },
            checkValidity() {
                return checkValidity(this);
            },
            reportValidity() {
                let first = null;
                const valid = checkValidity(this, (control) => { first ??= control; });
                first?.focus();
                return valid;
            },
        });
        defineOn(["HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement"], {
            get required() { return this.hasAttribute("required"); },
            set required(value) { this.toggleAttribute("required", Boolean(value)); },
        });
        defineOn(["HTMLInputElement", "HTMLTextAreaElement"], {
            get readOnly() { return this.hasAttribute("readonly"); },
            set readOnly(value) { this.toggleAttribute("readonly", Boolean(value)); },
        });
        defineOn(["HTMLElement", "SVGElement", "MathMLElement"], {
            get tabIndex() {
                const value = parseInt(this.getAttribute("tabindex") ?? "", 10);
                if (!Number.isNaN(value)) return value;
                const isFocusable = ["button", "input", "select", "textarea", "iframe", "summary"]
                    .includes(this.localName) || (["a", "area"].includes(this.localName) && this.hasAttribute("href"));
                return isFocusable ? 0 : -1;
            },
            set tabIndex(value) { this.setAttribute("tabindex", String(value | 0)); },
        });

        // `dataset` (DOMStringMap), backed by `data-*` attributes
        defineOn(["HTMLElement", "SVGElement", "MathMLElement"], {
            get dataset() {
                const el = this;
                const toAttr = (prop) =>
                    "data-" + prop.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
                return new Proxy(Object.create(null), {
                    get(_, prop) {
                        if (typeof prop !== "string") return undefined;
                        const value = el.getAttribute(toAttr(prop));
                        return value === null ? undefined : value;
                    },
                    set(_, prop, value) {
                        if (typeof prop === "string") el.setAttribute(toAttr(prop), String(value));
                        return true;
                    },
                    has(_, prop) {
                        return typeof prop === "string" && el.getAttribute(toAttr(prop)) !== null;
                    },
                    deleteProperty(_, prop) {
                        if (typeof prop === "string") el.removeAttribute(toAttr(prop));
                        return true;
                    },
                });
            },
        });
    }
    // SVG elements. What they do is in `svg.js`, which runs once something needs it.
    {
        const natives = __blitz_svg;
        delete globalThis.__blitz_svg;
        const svg = loadLazily(5, () => ({ natives }));
        const define = (name, properties, methods = "") => {
            const { prototype } = globalThis[name];
            for (const property of properties.split(" ").filter(Boolean)) {
                Object.defineProperty(prototype, property, {
                    configurable: true, enumerable: true,
                    get: { get() { return svg().get[property](this); } }.get,
                });
            }
            for (const method of methods.split(" ").filter(Boolean)) {
                Object.defineProperty(prototype, method, {
                    configurable: true, enumerable: true, writable: true,
                    value: { [method](...args) { return svg().call[method](this, ...args); } }[method],
                });
            }
        };
        define("SVGElement", "ownerSVGElement viewportElement className");
        define("SVGGraphicsElement", "transform nearestViewportElement farthestViewportElement", "getBBox getCTM getScreenCTM");
        define("SVGGeometryElement", "pathLength", "getTotalLength getPointAtLength");
        define("SVGTextContentElement", "", "getNumberOfChars getComputedTextLength getSubStringLength");
        define("SVGSVGElement", "x y width height viewBox currentScale currentTranslate",
            "createSVGPoint createSVGMatrix createSVGRect createSVGNumber createSVGLength createSVGTransform " +
            "createSVGTransformFromMatrix getElementById pauseAnimations unpauseAnimations animationsPaused getCurrentTime " +
            "setCurrentTime suspendRedraw unsuspendRedraw unsuspendRedrawAll forceRedraw");
        define("SVGRectElement", "x y width height rx ry");
        define("SVGCircleElement", "cx cy r");
        define("SVGEllipseElement", "cx cy rx ry");
        define("SVGLineElement", "x1 y1 x2 y2");
        for (const name of ["SVGUseElement", "SVGImageElement"]) define(name, "x y width height href");
        define("SVGForeignObjectElement", "x y width height");
        define("SVGAElement", "href");
        define("SVGGradientElement", "href");
        define("SVGLinearGradientElement", "x1 y1 x2 y2");
        define("SVGRadialGradientElement", "cx cy r fx fy");
        define("SVGPatternElement", "x y width height viewBox href");
        define("SVGSymbolElement", "viewBox");
        define("SVGMarkerElement", "viewBox");
        defineLazily(["SVGLength", "SVGTransform", "SVGTransformList"], svg);
    }
