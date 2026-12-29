    // https://html.spec.whatwg.org/#custom-elements
    let hasDisabledShadow;
    // Selects the custom elements that are form controls. It is empty if there are none.
    let formAssociatedNames = "";
    // What `attachInternals()` has returned, which has what other controls have themselves
    const internalsOf = new WeakMap();
    // What `setFormValue()` has got
    const formValues = new WeakMap();
    let internalsFormOf;
    let isFormAssociated;
    // Controls that the parser has put outside of their form, as those in tables
    let parsedOwner, hasOuterControls;
    {
        const [
            setCallbacks, isValidName, prototypeFor, define, create, startUpgrade, finish, fail, upgrade,
            setFormValue, setValidity, setStates, formOwner, validityOf, willValidate, messageOf, showMessage, parsedFormOf, hasParsedControls,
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
        const formCallbackNames = ["formAssociatedCallback", "formResetCallback", "formDisabledCallback",
            "formStateRestoreCallback"];
        const secret = {};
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
            constructing.add(element);
            associate(element, definition);
            upgrading[index] = constructed;
            return element;
        };

        isFormAssociated = (element) => definitionOf.get(element)?.formAssociated ?? false;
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
                associated(element);
            } catch (error) {
                fail(element, name);
                report(error);
            } finally {
                constructing.delete(element);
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

        // https://html.spec.whatwg.org/#element-internals
        const flagNames = ["valueMissing", "typeMismatch", "patternMismatch", "tooLong", "tooShort",
            "rangeUnderflow", "rangeOverflow", "stepMismatch", "badInput", "customError"];
        internalsFormOf = (element) => formOwner(element);
        [parsedOwner, hasOuterControls] = [parsedFormOf, hasParsedControls];
        class CustomStateSet extends Set {
            #element;
            constructor(key, element) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                super();
                this.#element = element;
            }
            #update() { setStates(this.#element, [...this]); }
            add(state) { super.add(String(state)); this.#update(); return this; }
            delete(state) {
                const result = super.delete(String(state));
                this.#update();
                return result;
            }
            clear() { super.clear(); this.#update(); }
        }
        const notAssociated = () =>
            new DOMException("The element isn't form-associated", "NotSupportedError");
        class ElementInternals {
            #element; #states;
            constructor(key, element) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#element = element;
            }
            #control() {
                if (!definitionOf.get(this.#element)?.formAssociated && !upgradingForms.has(this.#element)) {
                    throw notAssociated();
                }
                return this.#element;
            }
            get shadowRoot() { return shadowRootOf(this.#element); }
            get form() { return formOwner(this.#control()); }
            setFormValue(value, state) {
                if (arguments.length === 0) throw new TypeError("A value is required");
                const element = this.#control();
                value ??= null;
                if (value !== null && !(value instanceof File) && !(value instanceof FormData)) value = String(value);
                if (value instanceof FormData) {
                    const copy = new FormData();
                    for (const [name, item] of value) copy.append(name, item);
                    value = copy;
                }
                formValues.set(element, value);
                const parts = (item) => typeof item === "string" ? [item]
                    : [item.name, item.type || "application/octet-stream", blobBytes.get(item)];
                const entries = value === null ? [] : value instanceof FormData
                    ? Array.from(value, ([name, item]) => [name, ...parts(item)]) : [[null, ...parts(value)]];
                const update = () => setFormValue(element, entries);
                if (upgradingForms.has(element)) upgradingForms.get(element).push(update);
                else update();
            }
            setValidity(flags = {}, message, anchor) {
                const element = this.#control();
                const values = flagNames.map((name) => Boolean(flags?.[name]));
                const isInvalid = values.includes(true);
                message = message === undefined ? "" : String(message);
                if (isInvalid && message === "") throw new TypeError("A message is required");
                if (anchor !== undefined) {
                    if (!(anchor instanceof HTMLElement)) throw new TypeError("The anchor has to be an element");
                    let node = anchor;
                    while (node && node !== element) node = node.parentNode ?? node.host;
                    if (!node) {
                        throw new DOMException("The anchor isn't in the element", "NotFoundError");
                    }
                }
                message = isInvalid ? message.replace(/\r\n?/g, "\n") : "";
                const update = () => setValidity(element, values, message);
                if (upgradingForms.has(element)) upgradingForms.get(element).push(update);
                else update();
            }
            get willValidate() { return willValidate.call(this.#control()); }
            get validity() { return liveValidity(this.#control()); }
            get validationMessage() { return messageOf.call(this.#control()); }
            checkValidity() {
                const element = this.#control();
                if (!this.willValidate || this.validity.valid) return true;
                element.dispatchEvent(new Event("invalid", { cancelable: true }));
                return false;
            }
            reportValidity() {
                const element = this.#control();
                if (!this.willValidate || this.validity.valid) return true;
                if (element.dispatchEvent(new Event("invalid", { cancelable: true }))) showMessage(element);
                return false;
            }
            get labels() {
                const element = this.#control();
                return liveListOf(element, "labels", NodeList, () =>
                    Array.prototype.filter.call(element.getRootNode().querySelectorAll?.("label") ?? [],
                        (label) => label.control === element));
            }
            get states() { return this.#states ??= new CustomStateSet(secret, this.#element); }
        }
        // What its constructor sets is applied once the element is a form control.
        const upgradingForms = new WeakMap();
        for (const value of [ElementInternals, CustomStateSet]) {
            Object.defineProperty(value.prototype, Symbol.toStringTag, { value: value.name, configurable: true });
            Object.defineProperty(globalThis, value.name, { value, writable: true, configurable: true });
        }
        // It stays up to date when scripts keep it.
        class ValidityState {
            #element;
            constructor(key, element) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#element = element;
            }
            static read(state, name) { return validityOf.call(state.#element)[name]; }
        }
        const { read } = ValidityState;
        delete ValidityState.read;
        for (const name of [...flagNames, "valid"]) {
            Object.defineProperty(ValidityState.prototype, name, {
                get() { return read(this, name); }, enumerable: true, configurable: true,
            });
        }
        Object.defineProperty(ValidityState.prototype, Symbol.toStringTag, { value: "ValidityState", configurable: true });
        Object.defineProperty(globalThis, "ValidityState", { value: ValidityState, writable: true, configurable: true });
        const validities = new WeakMap();
        const liveValidity = (element) => {
            if (!validities.has(element)) validities.set(element, new ValidityState(secret, element));
            return validities.get(element);
        };
        for (const name of ["Input", "TextArea", "Select", "Button", "Output", "FieldSet", "Object"]) {
            Object.defineProperty(globalThis[`HTML${name}Element`].prototype, "validity", {
                get() { return liveValidity(this); }, enumerable: true, configurable: true,
            });
        }
        Object.defineProperty(HTMLElement.prototype, "attachInternals", {
            value: { attachInternals() {
                const notSupported = (message) => new DOMException(message, "NotSupportedError");
                const definition = definitionOf.get(this) ?? byName.get(this.localName);
                if (!definition || definition.localName !== definition.name || this.hasAttribute("is") &&
                    definition.name !== this.localName) {
                    throw notSupported("The element isn't an autonomous custom element");
                }
                if (definition.disabled.includes("internals")) throw notSupported("The class has disabled internals");
                if (internalsOf.has(this)) throw notSupported("The element has internals already");
                if (!definitionOf.has(this) && !constructing.has(this)) {
                    throw notSupported("The element isn't custom yet");
                }
                const internals = new ElementInternals(secret, this);
                internalsOf.set(this, internals);
                return internals;
            } }.attachInternals,
            writable: true, configurable: true, enumerable: true,
        });
        const constructing = new WeakSet();
        const associate = (element, definition) => {
            if (definition.formAssociated) upgradingForms.set(element, []);
        };
        const associated = (element) => {
            const updates = upgradingForms.get(element) ?? [];
            upgradingForms.delete(element);
            for (const update of updates) update();
        };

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
                let formAssociated = false;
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
                    formAssociated = Boolean(constructor.formAssociated);
                    if (formAssociated) {
                        for (const callbackName of formCallbackNames) {
                            const callback = proto[callbackName];
                            if (callback === undefined) continue;
                            if (typeof callback !== "function") {
                                throw new TypeError(`${callbackName} is not a function`);
                            }
                            callbacks[callbackName] = callback;
                        }
                    }
                } finally {
                    isDefining = false;
                }
                const definition = { name, localName, constructor, callbacks, disabled, formAssociated, upgrading: [] };
                byName.set(name, definition);
                byClass.set(constructor, definition);
                if (formAssociated && name === localName) {
                    formAssociatedNames += `${formAssociatedNames ? ", " : ""}${CSS.escape(name)}`;
                }
                // This upgrades the elements in the document.
                define(name, localName, observed, formAssociated && name === localName);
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
