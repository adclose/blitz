    // https://dom.spec.whatwg.org/#interface-shadowroot
    let shadowRootOf;
    {
        const [
            attach, describe, claim, assignedSlot, assignedNodes, assign, activeElement, adopt,
            constructSheet, replaceSheet, sheetOwners,
        ] = __blitz_shadow;
        shadowRootOf = (element) => describe(element)?.[0] ?? null;
        const elementsAt = __blitz_elements_from_point;
        const define = (proto, properties) => {
            const descriptors = Object.getOwnPropertyDescriptors(properties);
            for (const descriptor of Object.values(descriptors)) descriptor.enumerable = true;
            Object.defineProperties(proto, descriptors);
        };
        const notSupported = (message) => new DOMException(message, "NotSupportedError");

        define(Element.prototype, {
            attachShadow(init) {
                const mode = init?.mode;
                if (mode !== "open" && mode !== "closed") throw new TypeError("The mode must be open or closed");
                const slots = init.slotAssignment ?? "named";
                if (slots !== "named" && slots !== "manual") {
                    throw new TypeError("slotAssignment must be named or manual");
                }
                if (hasDisabledShadow(this)) throw notSupported("The class of the element has disabled shadow roots");
                const existing = describe(this);
                if (existing) {
                    const [root, isOpen, , , isDeclarative] = existing;
                    if (!isDeclarative || isOpen !== (mode === "open")) {
                        throw notSupported("The element has a shadow root already");
                    }
                    claim(this);
                    return root;
                }
                const root = attach(this, mode === "open", Boolean(init.delegatesFocus), slots === "manual");
                if (!root) throw notSupported(`<${this.localName}> can't have a shadow root`);
                return root;
            },
            get shadowRoot() {
                const [root, isOpen] = describe(this) ?? [];
                return isOpen ? root : null;
            },
        });
        for (const { prototype } of [Element, Text]) {
            define(prototype, { get assignedSlot() { return assignedSlot(this); } });
        }

        define(ShadowRoot.prototype, {
            get host() { return describe(this)[0]; },
            get mode() { return describe(this)[1] ? "open" : "closed"; },
            get delegatesFocus() { return describe(this)[2]; },
            get slotAssignment() { return describe(this)[3] ? "manual" : "named"; },
            get clonable() { return false; },
            get serializable() { return false; },
            get activeElement() { return activeElement(this); },
            get styleSheets() { return makeStyleSheetList(sheetOwners(this)); },
            elementFromPoint(x, y) {
                return this.elementsFromPoint(x, y)[0] ?? null;
            },
            elementsFromPoint(x, y) {
                return elementsAt(this, Number(x), Number(y));
            },
            getSelection() { return document.getSelection(); },
        });

        define(HTMLSlotElement.prototype, {
            assignedNodes(options) { return assignedNodes(this, options?.flatten); },
            assignedElements(options) {
                return assignedNodes(this, options?.flatten).filter((node) => node.nodeType === 1);
            },
            assign(...nodes) {
                if (!nodes.every((node) => node instanceof Element || node instanceof Text)) {
                    throw new TypeError("Only elements and texts can be assigned");
                }
                assign(this, [...new Set(nodes)]);
            },
        });

        // `adoptedStyleSheets`, an array whose changes take effect right away
        const lists = new WeakMap();
        const listFor = (root) => {
            let list = lists.get(root);
            if (list) return list;
            const target = [];
            const update = () => {
                const owners = target.filter(Boolean).map(ownerOfSheet);
                // Of the same stylesheet, only the last one counts.
                adopt(root === document ? null : root, owners.filter((o, i) => owners.lastIndexOf(o) === i));
            };
            list = new Proxy(target, {
                set(target, property, value) {
                    if (typeof property === "string" && /^\d+$/.test(property)) checkAdoptable(value);
                    target[property] = value;
                    update();
                    return true;
                },
                deleteProperty(target, property) {
                    delete target[property];
                    update();
                    return true;
                },
            });
            lists.set(root, list);
            replacers.set(list, (sheets) => {
                sheets.forEach(checkAdoptable);
                target.splice(0, target.length, ...sheets);
                update();
            });
            return list;
        };
        const replacers = new WeakMap();
        const checkAdoptable = (sheet) => {
            if (!(sheet instanceof CSSStyleSheet)) throw new TypeError("The value is not a CSSStyleSheet");
            if (!isConstructedSheet(sheet)) {
                throw new DOMException("Only constructed stylesheets can be adopted", "NotAllowedError");
            }
        };
        for (const { prototype } of [Document, ShadowRoot]) {
            define(prototype, {
                get adoptedStyleSheets() { return listFor(this); },
                set adoptedStyleSheets(sheets) { replacers.get(listFor(this))([...sheets]); },
            });
        }
        constructStyleSheet = (init) => {
            const { media = "", disabled = false } = init ?? {};
            return [constructSheet("", String(media.mediaText ?? media)), Boolean(disabled)];
        };
        replaceStyleSheet = replaceSheet;
    }
