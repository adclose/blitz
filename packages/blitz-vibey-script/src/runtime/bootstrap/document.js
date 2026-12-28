    // What documents and elements have besides the tree
    {
        const [, , , , , capture, imageState, doctypeOf] = __blitz_environment;
        const define = (proto, properties) => {
            const descriptors = Object.getOwnPropertyDescriptors(properties);
            for (const [name, descriptor] of Object.entries(descriptors)) {
                descriptor.enumerable = false;
                Object.defineProperty(proto, name, descriptor);
            }
        };
        const notSupported = (message) => Promise.reject(new TypeError(message));

        // The parser doesn't keep these in the tree.
        class DocumentType {
            #document; #name; #publicId; #systemId;
            constructor(document, name, publicId, systemId) {
                if (!(document instanceof Document)) throw new TypeError("Illegal constructor");
                [this.#document, this.#name, this.#publicId, this.#systemId] = [document, name, publicId, systemId];
            }
            get name() { return this.#name; }
            get publicId() { return this.#publicId; }
            get systemId() { return this.#systemId; }
            get nodeName() { return this.#name; }
            get nodeType() { return 10; }
            get nodeValue() { return null; }
            get textContent() { return null; }
            get ownerDocument() { return this.#document; }
            get parentNode() { return this.#document; }
            get parentElement() { return null; }
            get childNodes() { return []; }
            get firstChild() { return null; }
            get lastChild() { return null; }
            get previousSibling() { return null; }
            get nextSibling() { return this.#document.documentElement; }
            get isConnected() { return true; }
            hasChildNodes() { return false; }
            contains(node) { return node === this; }
            isSameNode(node) { return node === this; }
            isEqualNode(node) {
                return node instanceof DocumentType && node.name === this.name &&
                    node.publicId === this.publicId && node.systemId === this.systemId;
            }
            cloneNode() { return new DocumentType(this.#document, this.#name, this.#publicId, this.#systemId); }
            remove() { doctypes.set(this.#document, null); }
        }
        Object.setPrototypeOf(DocumentType, Node);
        Object.setPrototypeOf(DocumentType.prototype, Node.prototype);
        Object.defineProperty(DocumentType.prototype, Symbol.toStringTag, { value: "DocumentType", configurable: true });
        Object.defineProperty(globalThis, "DocumentType", { value: DocumentType, writable: true, configurable: true });
        const doctypes = new WeakMap();

        const two = (number) => String(number).padStart(2, "0");
        const noCommand = () => false;
        define(documentProto, {
            get doctype() {
                if (!doctypes.has(this)) {
                    const fields = this === document ? doctypeOf()
                        : this.contentType === "text/html" ? ["html", "", ""] : null;
                    doctypes.set(this, fields && new DocumentType(this, ...fields));
                }
                return doctypes.get(this);
            },
            get hidden() { return false; },
            get visibilityState() { return "visible"; },
            get webkitHidden() { return false; },
            get webkitVisibilityState() { return "visible"; },
            get prerendering() { return false; },
            hasFocus() { return this === document; },
            get dir() { return this.documentElement?.dir ?? ""; },
            set dir(value) { if (this.documentElement) this.documentElement.dir = value; },
            get domain() { try { return new URL(this.URL).hostname; } catch { return ""; } },
            // Origins don't change by means of this.
            set domain(value) {
                const { domain } = this;
                if (value !== domain && !domain.endsWith(`.${value}`)) {
                    throw new DOMException("The domain isn't a part of this one", "SecurityError");
                }
            },
            get lastModified() {
                const date = new Date();
                return `${two(date.getMonth() + 1)}/${two(date.getDate())}/${date.getFullYear()} ` +
                    `${two(date.getHours())}:${two(date.getMinutes())}:${two(date.getSeconds())}`;
            },
            get designMode() { return "off"; },
            set designMode(_) {},
            execCommand(...args) { return selections().execCommand(...args); },
            queryCommandEnabled(name) { return selections().isSupported(name) && Boolean(selections().editable()); },
            queryCommandIndeterm: noCommand,
            queryCommandState(name) { return selections().commandState(name); },
            queryCommandSupported(name) { return selections().isSupported(name); },
            getSelection() { return selections().selection; },
            caretPositionFromPoint(x, y) { return selections().caretPositionFromPoint(x, y); },
            caretRangeFromPoint(x, y) {
                const position = selections().caretPositionFromPoint(x, y);
                if (!position) return null;
                const range = document.createRange();
                range.setStart(position.offsetNode, position.offset);
                range.collapse(true);
                return range;
            },
            queryCommandValue() { return ""; },
            get fullscreenElement() { return null; },
            get fullscreenEnabled() { return false; },
            get fullscreen() { return false; },
            exitFullscreen() { return notSupported("Nothing is shown in full screen"); },
            get pictureInPictureElement() { return null; },
            get pictureInPictureEnabled() { return false; },
            get pointerLockElement() { return null; },
            exitPointerLock() {},
            hasStorageAccess() { return Promise.resolve(true); },
            requestStorageAccess() { return Promise.resolve(); },
            createCDATASection() {
                throw new DOMException("HTML documents don't have these", "NotSupportedError");
            },
            clear() {}, captureEvents() {}, releaseEvents() {},
            lookupNamespaceURI(prefix) { return this.documentElement?.lookupNamespaceURI(prefix) ?? null; },
            lookupPrefix(namespace) { return this.documentElement?.lookupPrefix(namespace) ?? null; },
            isDefaultNamespace(namespace) { return this.lookupNamespaceURI(null) === (namespace || null); },
        });

        const XML = "http://www.w3.org/XML/1998/namespace";
        const XMLNS = "http://www.w3.org/2000/xmlns/";
        define(Element.prototype, {
            get prefix() {
                const { tagName, localName } = this;
                return tagName.length > localName.length ? tagName.slice(0, -localName.length - 1) : null;
            },
            lookupNamespaceURI(prefix) {
                prefix = prefix === undefined || prefix === "" ? null : prefix;
                if (prefix === "xml") return XML;
                if (prefix === "xmlns") return XMLNS;
                for (let element = this; element; element = element.parentElement) {
                    if (element.namespaceURI !== null && element.prefix === prefix) return element.namespaceURI;
                    const name = prefix === null ? "xmlns" : `xmlns:${prefix}`;
                    const value = element.getAttribute(name);
                    if (value !== null) return value || null;
                }
                return null;
            },
            lookupPrefix(namespace) {
                if (!namespace) return null;
                for (let element = this; element; element = element.parentElement) {
                    if (element.namespaceURI === namespace && element.prefix !== null) return element.prefix;
                    for (const { name, value } of element.attributes) {
                        if (name.startsWith("xmlns:") && value === namespace) return name.slice(6);
                    }
                }
                return null;
            },
            isDefaultNamespace(namespace) { return this.lookupNamespaceURI(null) === (namespace || null); },
            checkVisibility({
                opacityProperty = false, visibilityProperty = false, checkOpacity = false, checkVisibilityCSS = false,
            } = {}) {
                if (!this.isConnected) return false;
                for (let element = this; element; element = element.parentElement) {
                    const style = getComputedStyle(element);
                    if (style.display === "none" || (element === this && style.display === "contents")) return false;
                    if (element !== this && style.getPropertyValue("content-visibility") === "hidden") return false;
                    if ((opacityProperty || checkOpacity) && Number(style.opacity) === 0) return false;
                    if (element === this && (visibilityProperty || checkVisibilityCSS) &&
                        style.visibility !== "visible") return false;
                }
                return true;
            },
            getHTML() { return this.innerHTML; },
            setHTMLUnsafe(html) { this.innerHTML = html; },
            setPointerCapture(id) { capture(this, "set", id); },
            releasePointerCapture(id) { capture(this, "release", id); },
            hasPointerCapture(id) { return capture(this, "has", id); },
            requestFullscreen() { return notSupported("Pages can't fill the screen"); },
            requestPointerLock() { return notSupported("Pages can't lock the pointer"); },
            scrollIntoViewIfNeeded() { this.scrollIntoView({ block: "center" }); },
            get currentCSSZoom() { return 1; },
        });

        const enumerated = (attribute, property, initial) => ({
            get() {
                const value = this.getAttribute(attribute)?.toLowerCase();
                if (value === "true" || value === "") return true;
                return value === "false" ? false : initial(this);
            },
            set(value) { this.setAttribute(attribute, Boolean(value)); },
            configurable: true,
        });
        const inherited = (property, last) => (element) => {
            const parent = element.parentElement;
            return parent instanceof HTMLElement ? parent[property] : last;
        };
        Object.defineProperties(HTMLElement.prototype, {
            draggable: enumerated("draggable", "draggable", (element) =>
                element.localName === "img" || (element.localName === "a" && element.hasAttribute("href"))),
            spellcheck: enumerated("spellcheck", "spellcheck", inherited("spellcheck", true)),
            translate: {
                get() {
                    const value = this.getAttribute("translate")?.toLowerCase();
                    if (value === "yes" || value === "") return true;
                    return value === "no" ? false : inherited("translate", true)(this);
                },
                set(value) { this.setAttribute("translate", value ? "yes" : "no"); },
                configurable: true,
            },
        });
        const editable = ["true", "false", "plaintext-only"];
        define(HTMLElement.prototype, {
            get contentEditable() {
                const value = this.getAttribute("contenteditable")?.toLowerCase();
                if (value === "") return "true";
                return editable.includes(value) ? value : "inherit";
            },
            set contentEditable(value) {
                value = String(value).toLowerCase();
                if (value === "inherit") this.removeAttribute("contenteditable");
                else if (editable.includes(value)) this.setAttribute("contenteditable", value);
                else throw new DOMException("This isn't a way to edit", "SyntaxError");
            },
            get isContentEditable() {
                const element = this.closest("[contenteditable]:not([contenteditable=inherit i])");
                return element !== null && element.contentEditable !== "false";
            },
        });
        // Pages can't read the nonce of a script by means of CSS or the attribute, but scripts can.
        const nonces = new WeakMap();
        for (const name of ["HTMLElement", "SVGElement", "MathMLElement"]) {
            define(globalThis[name].prototype, {
                get nonce() { return nonces.get(this) ?? this.getAttribute("nonce") ?? ""; },
                set nonce(value) { nonces.set(this, String(value)); },
            });
        }
        const targets = new WeakMap();
        const elementReference = (names, property, attribute) => {
            const descriptor = {
                get() {
                    const element = targets.get(this)?.get(attribute);
                    if (element?.isConnected) return element;
                    const id = this.getAttribute(attribute);
                    return id ? this.getRootNode().getElementById?.(id) ?? null : null;
                },
                set(element) {
                    if (!targets.has(this)) targets.set(this, new Map());
                    if (element === null || element === undefined) {
                        targets.get(this).delete(attribute);
                        this.removeAttribute(attribute);
                    } else {
                        targets.get(this).set(attribute, element);
                        this.setAttribute(attribute, element.id);
                    }
                },
                configurable: true,
            };
            for (const name of names) Object.defineProperty(globalThis[name].prototype, property, descriptor);
        };
        elementReference(["HTMLButtonElement", "HTMLInputElement"], "popoverTargetElement", "popovertarget");
        elementReference(["HTMLButtonElement"], "commandForElement", "commandfor");

        // What is drawn to canvases is handled by a script that is only loaded for them.
        const canvasElement = () => canvas().element;
        const { prototype: canvasPrototype } = HTMLCanvasElement;
        define(canvasPrototype, {
            getContext(type, options) {
                if (arguments.length === 0) throw new TypeError("A type of context is required");
                return canvasElement().getContext(this, type, options);
            },
            toDataURL(type, quality) { return canvasElement().toDataURL(this, type, quality); },
            toBlob(callback, type, quality) { canvasElement().toBlob(this, callback, type, quality); },
            transferControlToOffscreen() { return canvasElement().transferControlToOffscreen(this); },
        });
        const resetCanvas = (element) => { if (canvas.isLoaded()) canvasElement().reset(element); };
        for (const name of ["width", "height"]) {
            let holder = canvasPrototype;
            while (holder && !Object.hasOwn(holder, name)) holder = Object.getPrototypeOf(holder);
            const { get, set } = Object.getOwnPropertyDescriptor(holder, name);
            Object.defineProperty(canvasPrototype, name, {
                configurable: true, enumerable: true, get,
                set(value) { set.call(this, value); resetCanvas(this); },
            });
        }
        for (const name of ["setAttribute", "removeAttribute"]) {
            Object.defineProperty(canvasPrototype, name, {
                configurable: true, writable: true,
                value: { [name](attribute) {
                    const result = Element.prototype[name].apply(this, arguments);
                    if (/^(width|height)$/i.test(attribute)) resetCanvas(this);
                    return result;
                } }[name],
            });
        }

        // Images. The state is whether it is done, and the natural size.
        const imageSize = (image, name, index) => {
            if (image.isConnected && image.getClientRects().length > 0) {
                const size = parseFloat(getComputedStyle(image)[name]);
                if (!Number.isNaN(size)) return Math.round(size);
            }
            return imageState(image)[index];
        };
        define(HTMLImageElement.prototype, {
            get complete() { return imageState(this)[0]; },
            get width() { return imageSize(this, "width", 1); },
            set width(value) { this.setAttribute("width", Number(value) >>> 0); },
            get height() { return imageSize(this, "height", 2); },
            set height(value) { this.setAttribute("height", Number(value) >>> 0); },
            get naturalWidth() { return imageState(this)[1]; },
            get naturalHeight() { return imageState(this)[2]; },
            get currentSrc() { return imageState(this)[3]; },
            get x() { return Math.round(this.getBoundingClientRect().x + scrollX); },
            get y() { return Math.round(this.getBoundingClientRect().y + scrollY); },
            decode() {
                const error = () => new DOMException("The image can't be decoded", "EncodingError");
                return new Promise((resolve, reject) => {
                    const [isComplete, width] = imageState(this);
                    if (isComplete) return width > 0 ? resolve() : reject(error());
                    this.addEventListener("load", () => resolve(), { once: true });
                    this.addEventListener("error", () => reject(error()), { once: true });
                });
            },
        });

        // https://w3c.github.io/DOM-Parsing/#the-xmlserializer-interface
        const HTML = "http://www.w3.org/1999/xhtml";
        const escapeText = (text) => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
        const escapeAttribute = (text) => escapeText(text).replaceAll('"', "&quot;")
            .replaceAll("\t", "&#9;").replaceAll("\n", "&#10;").replaceAll("\r", "&#13;");
        const empty = ["area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
            "keygen", "link", "menuitem", "meta", "param", "source", "track", "wbr"];
        const serialize = (node, namespace, output) => {
            const children = (parent, namespace) => {
                for (let child = parent.firstChild; child; child = child.nextSibling) {
                    serialize(child, namespace, output);
                }
            };
            switch (node.nodeType) {
                case 1: {
                    const { prefix, localName, namespaceURI } = node;
                    const name = prefix ? `${prefix}:${localName}` : localName;
                    output.push("<", name);
                    const names = new Set();
                    const attributes = [...node.attributes];
                    const declared = attributes.find((attribute) => attribute.name === "xmlns");
                    let current = namespace;
                    if (!prefix && !declared && namespaceURI !== namespace) {
                        output.push(` xmlns="${escapeAttribute(namespaceURI ?? "")}"`);
                        current = namespaceURI;
                    } else if (declared) {
                        current = declared.value || null;
                    }
                    if (prefix && node.parentElement?.lookupNamespaceURI(prefix) !== namespaceURI &&
                        !attributes.some((attribute) => attribute.name === `xmlns:${prefix}`)) {
                        output.push(` xmlns:${prefix}="${escapeAttribute(namespaceURI ?? "")}"`);
                    }
                    for (const attribute of attributes) {
                        if (names.has(attribute.name)) continue;
                        names.add(attribute.name);
                        output.push(` ${attribute.name}="${escapeAttribute(attribute.value)}"`);
                    }
                    const content = node.localName === "template" && node.content ? node.content : node;
                    if (!content.hasChildNodes()) {
                        if (namespaceURI !== HTML) output.push("/>");
                        else if (empty.includes(localName)) output.push(" />");
                        else output.push(`></${name}>`);
                        return;
                    }
                    output.push(">");
                    children(content, current);
                    output.push(`</${name}>`);
                    return;
                }
                case 3: output.push(escapeText(node.data)); return;
                case 8: output.push(`<!--${node.data}-->`); return;
                case 9:
                    if (node.doctype) output.push(`<!DOCTYPE ${node.doctype.name}>`);
                    // fallthrough
                case 11: children(node, namespace); return;
                case 10: output.push(`<!DOCTYPE ${node.name}>`); return;
                case 2: output.push(escapeAttribute(node.value)); return;
            }
        };
        class XMLSerializer {
            serializeToString(node) {
                if (!(node instanceof Node)) throw new TypeError("The argument has to be a node");
                const output = [];
                serialize(node, null, output);
                return output.join("");
            }
        }
        Object.defineProperty(XMLSerializer.prototype, Symbol.toStringTag, { value: "XMLSerializer", configurable: true });
        Object.defineProperty(globalThis, "XMLSerializer", { value: XMLSerializer, writable: true, configurable: true });
    }
