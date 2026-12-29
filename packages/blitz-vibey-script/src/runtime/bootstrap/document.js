    // What documents and elements have besides the tree
    let createDocumentType;
    {
        const [, , , , , capture, imageState, createDoctype, createInstruction] = __blitz_environment;
        const define = (proto, properties) => {
            const descriptors = Object.getOwnPropertyDescriptors(properties);
            for (const [name, descriptor] of Object.entries(descriptors)) {
                descriptor.enumerable = false;
                Object.defineProperty(proto, name, descriptor);
            }
        };
        const notSupported = (message) => Promise.reject(new TypeError(message));

        // https://www.w3.org/TR/xml/#NT-Name
        const nameStart = ":A-Z_a-z\\u{C0}-\\u{D6}\\u{D8}-\\u{F6}\\u{F8}-\\u{2FF}\\u{370}-\\u{37D}\\u{37F}-\\u{1FFF}" +
            "\\u{200C}\\u{200D}\\u{2070}-\\u{218F}\\u{2C00}-\\u{2FEF}\\u{3001}-\\u{D7FF}\\u{F900}-\\u{FDCF}" +
            "\\u{FDF0}-\\u{FFFD}\\u{10000}-\\u{EFFFF}";
        const xmlName = `[${nameStart}][${nameStart}\\-.0-9\\u{B7}\\u{300}-\\u{36F}\\u{203F}\\u{2040}]*`;
        const isXmlName = (text) => new RegExp(`^${xmlName}$`, "u").test(text);
        const checkXmlName = (name) => {
            if (!isXmlName(name)) throw new DOMException("The name isn't valid", "InvalidCharacterError");
        };
        const isXmlText = (text) => /^[\t\n\r\u{20}-\u{D7FF}\u{E000}-\u{FFFD}\u{10000}-\u{10FFFF}]*$/u.test(text);

        // The data of a processing instruction as attributes. There are none if any of it is wrong.
        // https://www.w3.org/TR/xml-stylesheet/#dt-parsing
        const entities = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
        const parsePseudoAttributes = (data) => {
            const attributes = new Map();
            const pattern = new RegExp(`(^|[\\t\\n\\r ]+)(${xmlName})[\\t\\n\\r ]*=[\\t\\n\\r ]*(?:"([^"<]*)"|'([^'<]*)')`, "uy");
            const end = data.replace(/[\t\n\r ]+$/, "").length;
            const start = /^[\t\n\r ]*/.exec(data)[0].length;
            const text = data.slice(start, end);
            while (pattern.lastIndex < text.length) {
                const match = pattern.exec(text);
                if (!match || attributes.has(match[2])) return new Map();
                let isValid = true;
                const value = (match[3] ?? match[4]).replace(/&(?:#([0-9]+);|#x([0-9a-fA-F]+);|(amp|lt|gt|quot|apos);)?/g,
                    (reference, decimal, hexadecimal, name) => {
                        if (name) return entities[name];
                        const code = decimal ? Number(decimal) : hexadecimal ? parseInt(hexadecimal, 16) : NaN;
                        const character = code <= 0x10FFFF ? String.fromCodePoint(code) : "";
                        if (character === "" || !isXmlText(character)) isValid = false;
                        return character;
                    });
                if (!isValid) return new Map();
                attributes.set(match[2], value);
            }
            return attributes;
        };
        const updateData = (instruction, attributes) => {
            instruction.data = [...attributes].map(([name, value]) => `${name}="${value.replaceAll("&", "&amp;")
                .replaceAll('"', "&quot;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")}"`).join(" ");
        };
        const need = (args, count) => {
            if (args.length < count) throw new TypeError(`${count} arguments are required`);
        };
        define(ProcessingInstruction.prototype, {
            get target() { return this.nodeName; },
            hasAttributes() { return parsePseudoAttributes(this.data).size > 0; },
            getAttributeNames() { return [...parsePseudoAttributes(this.data).keys()]; },
            getAttribute(name) {
                need(arguments, 1);
                return parsePseudoAttributes(this.data).get(String(name)) ?? null;
            },
            hasAttribute(name) {
                need(arguments, 1);
                return parsePseudoAttributes(this.data).has(String(name));
            },
            setAttribute(name, value) {
                need(arguments, 2);
                [name, value] = [String(name), String(value)];
                checkXmlName(name);
                if (!isXmlText(value)) throw new DOMException("The value isn't valid", "InvalidCharacterError");
                updateData(this, parsePseudoAttributes(this.data).set(name, value));
            },
            removeAttribute(name) {
                need(arguments, 1);
                const attributes = parsePseudoAttributes(this.data);
                if (attributes.delete(String(name))) updateData(this, attributes);
            },
            toggleAttribute(name, force) {
                need(arguments, 1);
                name = String(name);
                checkXmlName(name);
                const attributes = parsePseudoAttributes(this.data);
                const has = attributes.has(name);
                const shouldHave = force === undefined ? !has : Boolean(force);
                if (has !== shouldHave) {
                    if (shouldHave) attributes.set(name, "");
                    else attributes.delete(name);
                    updateData(this, attributes);
                }
                return shouldHave;
            },
        });
        define(documentProto, {
            createProcessingInstruction(target, data) {
                need(arguments, 2);
                [target, data] = [String(target), String(data)];
                checkXmlName(target);
                if (data.includes("?>")) {
                    throw new DOMException("The data can't contain its end", "InvalidCharacterError");
                }
                return createInstruction.call(this, target, data);
            },
        });
        createDocumentType = (document, name, publicId, systemId) => {
            [name, publicId, systemId] = [String(name), String(publicId), String(systemId)];
            if (/[\t\n\f\r \0>]/.test(name)) {
                throw new DOMException("The name isn't valid", "InvalidCharacterError");
            }
            return createDoctype.call(document, name, publicId, systemId);
        };

        const two = (number) => String(number).padStart(2, "0");
        const noCommand = () => false;
        define(documentProto, {
            get doctype() {
                for (let node = this.firstChild; node; node = node.nextSibling) {
                    if (node.nodeType === 10) return node;
                }
                return null;
            },
            get hidden() { return false; },
            get visibilityState() { return "visible"; },
            get webkitHidden() { return false; },
            get webkitVisibilityState() { return "visible"; },
            get prerendering() { return false; },
            hasFocus() { return this === document; },
            get dir() { return this.documentElement?.dir ?? ""; },
            set dir(value) { if (this.documentElement) this.documentElement.dir = value; },
            get domain() { try { return new URL(document.URL).hostname; } catch { return ""; } },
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
                case 7: output.push(`<?${node.target} ${node.data}?>`); return;
                case 9:
                case 11: children(node, namespace); return;
                case 10: {
                    const { name, publicId, systemId } = node;
                    output.push(`<!DOCTYPE ${name}`);
                    if (publicId) output.push(` PUBLIC "${publicId}"`);
                    else if (systemId) output.push(" SYSTEM");
                    if (systemId) output.push(` "${systemId}"`);
                    output.push(">");
                    return;
                }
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
