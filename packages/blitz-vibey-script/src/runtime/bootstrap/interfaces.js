    // DOM interface objects (`Node`, `Element`, ...) wired up to the native
    // wrapper prototypes so that constants and `instanceof` checks work.
    const makeInterface = (name, proto) => {
        const iface = function () {
            throw new TypeError("Illegal constructor");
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

    const documentProto = Object.getPrototypeOf(document);
    const nodeProto = Object.getPrototypeOf(documentProto);
    globalThis.Node = makeInterface("Node", nodeProto);
    globalThis.Document = makeInterface("Document", documentProto);
    globalThis.HTMLDocument = globalThis.Document;

    // Stub constructors for interfaces referenced by `instanceof` probes
    // (e.g. React probes `x instanceof HTMLInputElement`); without them such
    // probes throw "right-hand side of 'instanceof' is not an object". All
    // blitz-vibey-script elements share a single prototype, so tag-specific
    // interfaces cannot be truthfully modelled: these always answer false.
    // `Window`: the global object's interface (`window instanceof Window`).
    // Feature-detection code (and WPT's idlharness) uses `'Window' in self`
    // to tell a window global from a worker or ShadowRealm global.
    if (typeof globalThis.Window === "undefined") {
        const windowProto = Object.create(Object.getPrototypeOf(globalThis));
        Object.setPrototypeOf(globalThis, windowProto);
        globalThis.Window = makeInterface("Window", windowProto);
    }

    for (const name of [
        "CharacterData", "Text", "Comment", "DocumentFragment",
        "HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement",
        "HTMLButtonElement", "HTMLAnchorElement", "HTMLIFrameElement",
        "HTMLImageElement", "SVGElement",
        "DataTransfer",
    ]) {
        if (typeof globalThis[name] === "undefined") {
            globalThis[name] = makeInterface(name, {});
        }
    }
    // These share a prototype too, but can be told apart.
    for (const [name, types] of Object.entries({
        CharacterData: [3, 8], Text: [3], Comment: [8], DocumentFragment: [11],
    })) {
        Object.defineProperty(globalThis[name], Symbol.hasInstance, {
            value: (node) => node instanceof Node && types.includes(node.nodeType),
        });
    }
    if (document.documentElement) {
        const elementProto = Object.getPrototypeOf(document.documentElement);
        globalThis.Element = makeInterface("Element", elementProto);
        globalThis.HTMLElement = globalThis.Element;

        // `classList` (DOMTokenList), backed by the `class` attribute
        Object.defineProperty(elementProto, "classList", {
            configurable: true,
            get() {
                const el = this;
                const classes = () =>
                    (el.getAttribute("class") || "").split(/\s+/).filter(Boolean);
                const write = (list) => {
                    if (list.length > 0 || el.hasAttribute("class")) el.setAttribute("class", list.join(" "));
                };
                const check = (names) => names.map((name) => {
                    name = String(name);
                    if (name === "") throw new DOMException("The class must not be empty", "SyntaxError");
                    if (/[\t\n\f\r ]/.test(name)) {
                        throw new DOMException("The class must not contain spaces", "InvalidCharacterError");
                    }
                    return name;
                });
                return {
                    add(...names) {
                        names = check(names);
                        const list = classes();
                        for (const name of names) {
                            if (!list.includes(name)) list.push(name);
                        }
                        write(list);
                    },
                    remove(...names) {
                        const removed = check(names);
                        write(classes().filter((name) => !removed.includes(name)));
                    },
                    toggle(name, force) {
                        [name] = check([name]);
                        const list = classes();
                        const has = list.includes(name);
                        const shouldHave = force !== undefined ? Boolean(force) : !has;
                        if (has === shouldHave) return has;
                        if (shouldHave && !has) list.push(name);
                        if (!shouldHave && has) list.splice(list.indexOf(name), 1);
                        write(list);
                        return shouldHave;
                    },
                    replace(token, newToken) {
                        [token, newToken] = check([token, newToken]);
                        const list = classes();
                        if (!list.includes(token)) return false;
                        const first = list.findIndex((name) => name === token || name === newToken);
                        write(list.flatMap((name, index) => {
                            if (index === first) return [newToken];
                            return name === token || name === newToken ? [] : [name];
                        }));
                        return true;
                    },
                    contains(name) {
                        return classes().includes(String(name));
                    },
                    item(index) {
                        return classes()[index] ?? null;
                    },
                    get length() {
                        return classes().length;
                    },
                    get value() {
                        return el.getAttribute("class") || "";
                    },
                    toString() {
                        return el.getAttribute("class") || "";
                    },
                    forEach(callback, thisArg) {
                        classes().forEach(callback, thisArg);
                    },
                };
            },
        });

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
                ? [...el.querySelectorAll("input, select, textarea, button")]
                : [el];
            let valid = true;
            for (const control of controls) {
                if (!control.willValidate || control.validity.valid) continue;
                valid = false;
                const event = new Event("invalid", { cancelable: true });
                if (control.dispatchEvent(event)) onInvalid?.(control);
            }
            return valid;
        };
        elementProto.checkValidity = function () {
            return checkValidity(this);
        };
        elementProto.reportValidity = function () {
            let first = null;
            const valid = checkValidity(this, (control) => { first ??= control; });
            first?.focus();
            return valid;
        };
        for (const [property, attribute] of [["required", "required"], ["readOnly", "readonly"]]) {
            Object.defineProperty(elementProto, property, {
                configurable: true,
                get() {
                    return this.hasAttribute(attribute);
                },
                set(value) {
                    this.toggleAttribute(attribute, Boolean(value));
                },
            });
        }

        // `dataset` (DOMStringMap), backed by `data-*` attributes
        Object.defineProperty(elementProto, "dataset", {
            configurable: true,
            get() {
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
