    // https://html.spec.whatwg.org/#custom-elements
    let hasDisabledShadow;
    {
        const [
            setCallbacks, isValidName, prototypeFor, define, create, startUpgrade, finish, fail, upgrade,
        ] = __blitz_custom_elements;
        const report = __blitz_report_exception;
        const byName = new Map();
        const byClass = new Map();
        // What `whenDefined()` has returned for names that aren't defined yet
        const waiting = new Map();
        const definitionOf = new WeakMap();
        const callbackNames = [
            "connectedCallback", "disconnectedCallback", "adoptedCallback", "attributeChangedCallback",
        ];
        const constructed = Symbol();
        const setPrototypeOf = Object.setPrototypeOf;
        const call = Reflect.apply;
        let isDefining = false;

        // `super()` in the class of a custom element, or the constructor of any other element
        constructElement = (target, parent) => {
            if (target === undefined) throw new TypeError("Constructor requires 'new'");
            const definition = target === parent ? undefined : byClass.get(target);
            if (!definition || prototypeFor(definition.localName) !== parent.prototype) {
                throw new TypeError("Illegal constructor");
            }
            let proto = target.prototype;
            if (Object(proto) !== proto) proto = parent.prototype;
            const { upgrading } = definition;
            const index = upgrading.length - 1;
            if (index < 0) {
                const element = create(definition.localName, definition.name);
                setPrototypeOf(element, proto);
                definitionOf.set(element, definition);
                return element;
            }
            const element = upgrading[index];
            if (element === constructed) throw new TypeError("The element has been constructed already");
            setPrototypeOf(element, proto);
            upgrading[index] = constructed;
            return element;
        };

        hasDisabledShadow = (element) =>
            Boolean((definitionOf.get(element) ?? byName.get(element.localName))?.disabled.includes("shadow"));

        // For `createElement()`
        const construct = (name) => {
            const definition = byName.get(name);
            try {
                const element = new definition.constructor();
                if (!(element instanceof HTMLElement)) throw new TypeError("The result is not an HTML element");
                const isValid = !element.hasAttributes() && !element.hasChildNodes() &&
                    !element.parentNode && element.localName === definition.localName;
                if (!isValid) {
                    throw new DOMException(
                        "A constructor must not add attributes, children or a parent", "NotSupportedError");
                }
                return element;
            } catch (error) {
                report(error);
                const element = create(definition.localName);
                fail(element, name);
                return setPrototypeOf(element, HTMLUnknownElement.prototype);
            }
        };

        const upgradeElement = (element) => {
            const name = startUpgrade(element);
            if (name === null) return;
            const definition = byName.get(name);
            definition.upgrading.push(element);
            try {
                if (new definition.constructor() !== element) {
                    throw new TypeError("The constructor returned another element");
                }
                definitionOf.set(element, definition);
                finish(element, name);
            } catch (error) {
                fail(element, name);
                report(error);
            } finally {
                definition.upgrading.pop();
            }
        };

        const react = (element, reaction, ...details) => {
            if (reaction === "upgrade") return upgradeElement(element);
            const callback = definitionOf.get(element)?.callbacks[reaction];
            if (!callback) return;
            try {
                call(callback, element, details);
            } catch (error) {
                report(error);
            }
        };
        setCallbacks(construct, react);

        // Without looking at the properties of the value
        const isConstructor = (value) => {
            try {
                new (new Proxy(value, { construct: () => ({}) }))();
                return true;
            } catch {
                return false;
            }
        };

        const secret = {};
        class CustomElementRegistry {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            define(name, constructor, options) {
                if (arguments.length < 2) throw new TypeError("A name and a class are required");
                name = String(name);
                if (!isConstructor(constructor)) throw new TypeError("The class is not a constructor");
                const parent = options?.extends;
                if (!isValidName(name)) {
                    throw new DOMException(`"${name}" is not a valid name for a custom element`, "SyntaxError");
                }
                const notSupported = (message) => new DOMException(message, "NotSupportedError");
                if (byName.has(name)) throw notSupported(`"${name}" has been defined already`);
                if (byClass.has(constructor)) throw notSupported("The class has been used already");
                let localName = name;
                if (parent !== undefined && parent !== null) {
                    localName = String(parent);
                    if (isValidName(localName) || prototypeFor(localName) === HTMLUnknownElement.prototype) {
                        throw notSupported(`"${localName}" can't be extended`);
                    }
                }
                if (isDefining) throw notSupported("An element is being defined already");
                isDefining = true;
                const callbacks = {};
                let observed = [];
                let disabled = [];
                try {
                    const proto = constructor.prototype;
                    if (Object(proto) !== proto) throw new TypeError("The class has no prototype");
                    for (const callbackName of callbackNames) {
                        const callback = proto[callbackName];
                        if (callback === undefined) continue;
                        if (typeof callback !== "function") {
                            throw new TypeError(`${callbackName} is not a function`);
                        }
                        callbacks[callbackName] = callback;
                    }
                    const strings = (list) => list === undefined ? [] : [...list].map(String);
                    if (callbacks.attributeChangedCallback) {
                        observed = strings(constructor.observedAttributes);
                    }
                    disabled = strings(constructor.disabledFeatures);
                    // This is for `ElementInternals`, which doesn't exist yet.
                    Boolean(constructor.formAssociated);
                } finally {
                    isDefining = false;
                }
                const definition = { name, localName, constructor, callbacks, disabled, upgrading: [] };
                byName.set(name, definition);
                byClass.set(constructor, definition);
                // This upgrades the elements in the document.
                define(name, localName, observed);
                waiting.get(name)?.resolve(constructor);
                waiting.delete(name);
            }
            get(name) {
                return byName.get(String(name))?.constructor;
            }
            getName(constructor) {
                if (!isConstructor(constructor)) throw new TypeError("The class is not a constructor");
                return byClass.get(constructor)?.name ?? null;
            }
            whenDefined(name) {
                name = String(name);
                if (!isValidName(name)) {
                    return Promise.reject(new DOMException(
                        `"${name}" is not a valid name for a custom element`, "SyntaxError"));
                }
                const definition = byName.get(name);
                if (definition) return Promise.resolve(definition.constructor);
                if (!waiting.has(name)) waiting.set(name, Promise.withResolvers());
                return waiting.get(name).promise;
            }
            upgrade(root) {
                if (!(root instanceof Node)) throw new TypeError("The argument is not a node");
                upgrade(root);
            }
        }
        for (const name of ["define", "get", "getName", "whenDefined", "upgrade"]) {
            Object.defineProperty(CustomElementRegistry.prototype, name, { enumerable: true });
        }
        Object.defineProperty(CustomElementRegistry.prototype, Symbol.toStringTag, {
            value: "CustomElementRegistry", configurable: true,
        });
        Object.defineProperty(globalThis, "CustomElementRegistry", {
            value: CustomElementRegistry, writable: true, enumerable: false, configurable: true,
        });
        const registry = new CustomElementRegistry(secret);
        Object.defineProperty(globalThis, "customElements", {
            get: () => registry, enumerable: true, configurable: true,
        });

        // Unlike a clone within the contents of a template, an imported one belongs to the document.
        documentProto.importNode = function (node, isDeep = false) {
            if (!(node instanceof Node)) throw new TypeError("The argument is not a node");
            if (node.nodeType === 9) {
                throw new DOMException("A document can't be imported", "NotSupportedError");
            }
            const copy = node.cloneNode(typeof isDeep === "object" ? !isDeep?.selfOnly : isDeep);
            if (this === document) upgrade(copy);
            return copy;
        };
    }
