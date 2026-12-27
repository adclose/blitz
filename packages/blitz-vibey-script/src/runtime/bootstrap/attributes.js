    // Attributes as nodes: https://dom.spec.whatwg.org/#interface-attr
    //
    // Sanitizers find and remove attributes by means of these, so they have to be the real ones
    // rather than copies.
    {
        const list = __blitz_attributes;
        const set = __blitz_set_attribute;
        const remove = __blitz_remove_attribute;
        const secret = {};
        const fail = (name, message) => { throw new DOMException(message, name); };
        const keyOf = (namespace, localName) => `${namespace ?? ""} ${localName}`;
        // Per element: its `NamedNodeMap`, and the nodes of its attributes that scripts have seen
        const maps = new WeakMap();
        const nodes = new WeakMap();
        const elementOf = new WeakMap();

        class Attr {
            #namespace; #prefix; #localName; #value; #element = null; #document;
            constructor(key, namespace, prefix, localName, value, owner) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#namespace = namespace;
                this.#prefix = prefix;
                this.#localName = localName;
                this.#value = value;
                if (owner?.nodeType === 1) this.#element = owner;
                else this.#document = owner;
            }
            // Finds out whether the attribute still exists.
            #update() {
                const element = this.#element;
                if (!element) return;
                const found = list(element).find(([namespace, , localName]) =>
                    namespace === this.#namespace && localName === this.#localName);
                if (found) this.#value = found[3];
                else this.#detach();
            }
            #detach() {
                this.#document = this.#element.ownerDocument;
                nodes.get(this.#element)?.delete(keyOf(this.#namespace, this.#localName));
                this.#element = null;
            }
            static attach(attr, element) {
                const { value } = attr;
                attr.#element = element;
                nodesOf(element).set(keyOf(attr.#namespace, attr.#localName), attr);
                set(element, attr.#namespace, attr.#prefix, attr.#localName, value);
            }
            static detach(attr) {
                attr.#update();
                const element = attr.#element;
                attr.#detach();
                remove(element, attr.#namespace, attr.#localName);
            }
            get namespaceURI() { return this.#namespace; }
            get prefix() { return this.#prefix; }
            get localName() { return this.#localName; }
            get name() { return this.#prefix ? `${this.#prefix}:${this.#localName}` : this.#localName; }
            get nodeName() { return this.name; }
            get value() { this.#update(); return this.#value; }
            set value(value) {
                value = String(value);
                this.#update();
                this.#value = value;
                if (this.#element) set(this.#element, this.#namespace, this.#prefix, this.#localName, value);
            }
            get nodeValue() { return this.value; }
            set nodeValue(value) { this.value = value ?? ""; }
            get textContent() { return this.value; }
            set textContent(value) { this.value = value ?? ""; }
            get ownerElement() { this.#update(); return this.#element; }
            get ownerDocument() { return this.ownerElement?.ownerDocument ?? this.#document ?? document; }
            get specified() { return true; }
            get nodeType() { return 2; }
            get parentNode() { return null; }
            get parentElement() { return null; }
            get childNodes() { return []; }
            get firstChild() { return null; }
            get lastChild() { return null; }
            get previousSibling() { return null; }
            get nextSibling() { return null; }
            get isConnected() { return false; }
            get baseURI() { return this.ownerDocument.baseURI; }
            hasChildNodes() { return false; }
            contains(node) { return node === this; }
            getRootNode() { return this; }
            cloneNode() {
                return new Attr(
                    secret, this.#namespace, this.#prefix, this.#localName, this.value, this.ownerDocument);
            }
            isSameNode(node) { return node === this; }
            isEqualNode(node) {
                return node instanceof Attr && node.namespaceURI === this.namespaceURI &&
                    node.localName === this.localName && node.value === this.value;
            }
        }
        const { attach, detach } = Attr;
        delete Attr.attach;
        delete Attr.detach;
        Object.setPrototypeOf(Attr, Node);
        Object.setPrototypeOf(Attr.prototype, Node.prototype);

        const nodesOf = (element) => {
            if (!nodes.has(element)) nodes.set(element, new Map());
            return nodes.get(element);
        };
        const nodeFor = (element, fields) => {
            if (!fields) return null;
            const [namespace, prefix, localName, value] = fields;
            const known = nodesOf(element);
            const key = keyOf(namespace, localName);
            if (!known.has(key)) {
                known.set(key, new Attr(secret, namespace, prefix, localName, value, element));
            }
            return known.get(key);
        };
        const isHtml = (element) =>
            element.namespaceURI === "http://www.w3.org/1999/xhtml" &&
            element.ownerDocument.contentType === "text/html";
        const get = (element, name) => {
            name = String(name);
            if (isHtml(element)) name = name.toLowerCase();
            return nodeFor(element, list(element).find(([, prefix, localName]) =>
                (prefix ? `${prefix}:${localName}` : localName) === name));
        };
        const getNS = (element, namespace, name) => {
            namespace = namespace === "" || namespace === undefined ? null : namespace;
            return nodeFor(element, list(element).find(([other, , localName]) =>
                other === namespace && localName === String(name)));
        };
        const setNode = (element, attr) => {
            if (!(attr instanceof Attr)) throw new TypeError("The argument is not an attribute");
            const owner = attr.ownerElement;
            if (owner === element) return attr;
            if (owner) fail("InUseAttributeError", "The attribute belongs to another element");
            const old = getNS(element, attr.namespaceURI, attr.localName);
            // Its value has to be kept.
            old?.value;
            const replaced = old?.cloneNode() ?? null;
            attach(attr, element);
            return replaced;
        };
        const removeNode = (attr) => {
            if (!attr) fail("NotFoundError", "There is no such attribute");
            detach(attr);
            return attr;
        };

        class NamedNodeMap {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            get length() { return list(elementOf.get(this)).length; }
            item(index) {
                const element = elementOf.get(this);
                return nodeFor(element, list(element)[index >>> 0]);
            }
            getNamedItem(name) { return get(elementOf.get(this), name); }
            getNamedItemNS(namespace, name) { return getNS(elementOf.get(this), namespace, name); }
            setNamedItem(attr) { return setNode(elementOf.get(this), attr); }
            setNamedItemNS(attr) { return setNode(elementOf.get(this), attr); }
            removeNamedItem(name) { return removeNode(this.getNamedItem(name)); }
            removeNamedItemNS(namespace, name) { return removeNode(this.getNamedItemNS(namespace, name)); }
        }
        Object.defineProperty(NamedNodeMap.prototype, Symbol.iterator, {
            value: Array.prototype[Symbol.iterator], writable: true, configurable: true,
        });
        const isIndex = (property) => typeof property === "string" && /^(0|[1-9]\d{0,9})$/.test(property);
        const find = (map, property) => {
            if (typeof property !== "string") return undefined;
            return (isIndex(property) ? map.item(property) : map.getNamedItem(property)) ?? undefined;
        };
        const handler = {
            get(map, property) {
                if (!isIndex(property) && property in map) return Reflect.get(map, property);
                return find(map, property);
            },
            has: (map, property) => property in map || find(map, property) !== undefined,
            ownKeys(map) {
                const names = Array.from(map, (attr) => attr.name);
                return [...new Set([...names.keys()].map(String).concat(names, Reflect.ownKeys(map)))];
            },
            getOwnPropertyDescriptor(map, property) {
                const value = property in map && !isIndex(property) ? undefined : find(map, property);
                if (value === undefined) return Reflect.getOwnPropertyDescriptor(map, property);
                return { value, enumerable: isIndex(property), configurable: true, writable: false };
            },
        };

        for (const [name, value] of Object.entries({ Attr, NamedNodeMap })) {
            Object.defineProperty(value.prototype, Symbol.toStringTag, { value: name, configurable: true });
            Object.defineProperty(globalThis, name, {
                value, writable: true, enumerable: false, configurable: true,
            });
        }

        Object.defineProperty(Element.prototype, "attributes", {
            get() {
                let map = maps.get(this);
                if (!map) {
                    // This checks that it is an element.
                    list(this);
                    const target = new NamedNodeMap(secret);
                    map = new Proxy(target, handler);
                    elementOf.set(target, this);
                    elementOf.set(map, this);
                    maps.set(this, map);
                }
                return map;
            },
            configurable: true,
        });
        const methods = {
            getAttributeNode(name) { return get(this, name); },
            getAttributeNodeNS(namespace, name) { return getNS(this, namespace, name); },
            setAttributeNode(attr) { return setNode(this, attr); },
            setAttributeNodeNS(attr) { return setNode(this, attr); },
            removeAttributeNode(attr) {
                if (!(attr instanceof Attr)) throw new TypeError("The argument is not an attribute");
                return removeNode(attr.ownerElement === this ? attr : null);
            },
        };
        const defineMethods = (proto, methods) => {
            for (const [name, value] of Object.entries(methods)) {
                Object.defineProperty(proto, name, { value, writable: true, configurable: true });
            }
        };
        defineMethods(Element.prototype, methods);
        const isValid = (name) => name !== "" && !/[\t\n\f\r \0/=>]/.test(name);
        defineMethods(documentProto, {
            createAttribute(name) {
                name = String(name);
                if (!isValid(name)) fail("InvalidCharacterError", `"${name}" is not a valid name`);
                if (this.contentType === "text/html") name = name.toLowerCase();
                return new Attr(secret, null, null, name, "", this);
            },
            createAttributeNS(namespace, name) {
                // An element checks the names.
                const element = this.createElementNS(null, "a");
                element.setAttributeNS(namespace, name, "");
                return element.attributes[0].cloneNode();
            },
        });
    }
