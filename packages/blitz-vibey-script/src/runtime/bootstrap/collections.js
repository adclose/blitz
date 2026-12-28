    // The interfaces of `NodeList`, `HTMLCollection` and so on. See `dom/collections.rs`.
    let liveListOf;
    // Make a list look again the next time.
    let refreshList;
    {
        const [setPrototypes, create, length, refresh, ownerOf, toArray] = __blitz_collections;
        const define = (name, value) => {
            Object.defineProperty(value.prototype, Symbol.toStringTag, { value: name, configurable: true });
            Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
        };
        const illegal = () => { throw new TypeError("Illegal constructor"); };
        class NodeList {
            constructor() { illegal(); }
            item(index) { return this[index >>> 0] ?? null; }
        }
        class HTMLCollection {
            constructor() { illegal(); }
            item(index) { return this[index >>> 0] ?? null; }
            namedItem(name) {
                name = String(name);
                if (name === "") return null;
                return toArray(this).find((element) => element.id === name ||
                    (element instanceof HTMLElement && element.getAttribute("name") === name)) ?? null;
            }
        }
        for (const method of ["forEach", "entries", "keys", "values"]) {
            Object.defineProperty(NodeList.prototype, method, {
                value: Array.prototype[method], writable: true, configurable: true,
            });
        }
        for (const iface of [NodeList, HTMLCollection]) {
            Object.defineProperty(iface.prototype, Symbol.iterator, {
                value: Array.prototype[Symbol.iterator], writable: true, configurable: true,
            });
        }
        class RadioNodeList extends NodeList {
            get value() {
                const checked = toArray(this).find((control) => control.type === "radio" && control.checked);
                return checked ? checked.getAttribute("value") ?? "on" : "";
            }
            set value(value) {
                value = String(value);
                const radio = toArray(this).find((control) =>
                    control.type === "radio" && (control.getAttribute("value") ?? "on") === value);
                if (radio) radio.checked = true;
            }
        }
        class HTMLFormControlsCollection extends HTMLCollection {
            namedItem(name) {
                name = String(name);
                if (name === "") return null;
                const query = () => toArray(this)
                    .filter((control) => control.id === name || control.getAttribute("name") === name);
                const found = query();
                if (found.length < 2) return found[0] ?? null;
                return create(RadioNodeList.prototype, ownerOf(this), query);
            }
        }
        class HTMLOptionsCollection extends HTMLCollection {
            get length() { return length.call(this); }
            set length(length) { ownerOf(this).length = length; }
            get selectedIndex() { return ownerOf(this).selectedIndex; }
            set selectedIndex(index) { ownerOf(this).selectedIndex = index; }
            add(option, before) { ownerOf(this).add(option, before); }
            remove(index) { ownerOf(this).remove(index); }
        }
        const setOption = function (index, value) {
            const { options } = this;
            if (value === null) this.remove(index);
            else if (index < options.length) options[index].replaceWith(value);
            else {
                this.length = index;
                this.add(value);
            }
        };
        setPrototypes(NodeList.prototype, HTMLCollection.prototype);
        for (const [name, iface] of Object.entries({
            NodeList, HTMLCollection, RadioNodeList, HTMLFormControlsCollection, HTMLOptionsCollection,
        })) define(name, iface);
        refreshList = refresh;

        // The same list again for the same question about the same node
        const known = new WeakMap();
        liveListOf = (node, key, iface, query) => {
            let lists = known.get(node);
            if (!lists) known.set(node, lists = new Map());
            let list = lists.get(key);
            if (!list) {
                const names = iface === NodeList ? undefined : iface === HTMLFormControlsCollection;
                const setter = iface === HTMLOptionsCollection ? setOption : undefined;
                lists.set(key, list = create(iface.prototype, node, query, names, setter));
            }
            return list;
        };

        const { filter } = Array.prototype;
        const getElementsByTagNameNS = function (namespace, name) {
            namespace = namespace === "" || namespace === undefined ? null : namespace;
            const local = String(name);
            return liveListOf(this, `ns ${namespace} ${local}`, HTMLCollection, () =>
                filter.call(this.querySelectorAll("*"), (element) =>
                    (namespace === "*" || element.namespaceURI === namespace) &&
                    (local === "*" || element.localName === local)));
        };
        for (const proto of [Element.prototype, documentProto]) {
            Object.defineProperty(proto, "getElementsByTagNameNS", {
                value: getElementsByTagNameNS, writable: true, configurable: true,
            });
        }
        const selectorList = (name, selector) => [name, {
            get() { return liveListOf(this, name, HTMLCollection, () => this.querySelectorAll(selector)); },
            configurable: true,
        }];
        Object.defineProperties(documentProto, Object.fromEntries([
            selectorList("forms", "form"),
            selectorList("images", "img"),
            selectorList("links", "a[href], area[href]"),
            selectorList("scripts", "script"),
            selectorList("anchors", "a[name]"),
            selectorList("embeds", "embed"),
            selectorList("plugins", "embed"),
        ]));
        Object.defineProperty(documentProto, "getElementsByName", {
            value: function getElementsByName(name) {
                name = String(name);
                return liveListOf(this, `name ${name}`, NodeList, () =>
                    filter.call(this.querySelectorAll("[name]"), (element) =>
                        element instanceof HTMLElement && element.getAttribute("name") === name));
            },
            writable: true,
            configurable: true,
        });
    }
