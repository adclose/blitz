    // Documents apart from the one that is shown. No scripts run in them, and nothing is loaded.
    // https://html.spec.whatwg.org/#dom-parsing-and-serialization
    {
        const parse = __blitz_parse_document;
        const create = __blitz_create_document;
        const xmlTypes = ["text/xml", "application/xml", "application/xhtml+xml", "image/svg+xml"];
        // Those that aren't of a page have no address.
        const blank = new WeakSet();
        const markBlank = (result) => { blank.add(result); return result; };
        for (const name of ["URL", "documentURI"]) {
            const { get } = Object.getOwnPropertyDescriptor(documentProto, name);
            Object.defineProperty(documentProto, name, {
                get() { return blank.has(this) ? "about:blank" : get.call(this); }, configurable: true, enumerable: true,
            });
        }
        const expose = (name, value) => Object.defineProperty(globalThis, name, {
            value, writable: true, enumerable: false, configurable: true,
        });

        class DOMParser {
            parseFromString(markup, type) {
                if (arguments.length < 2) throw new TypeError("Markup and its type are required");
                markup = String(markup);
                type = String(type);
                if (type !== "text/html" && !xmlTypes.includes(type)) {
                    throw new TypeError(`"${type}" is not a type that can be parsed`);
                }
                const result = parse(markup, type);
                return type === "text/html" ? result : Object.setPrototypeOf(result, XMLDocument.prototype);
            }
        }
        Object.defineProperty(DOMParser.prototype, "parseFromString", { enumerable: true });
        Object.defineProperty(DOMParser.prototype, Symbol.toStringTag, {
            value: "DOMParser", configurable: true,
        });
        expose("DOMParser", DOMParser);

        const secret = {};
        class DOMImplementation {
            #document;
            constructor(key, document) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#document = document;
            }
            createDocumentType(name, publicId, systemId) {
                if (arguments.length < 3) throw new TypeError("A name and two identifiers are required");
                return createDocumentType(this.#document, name, publicId, systemId);
            }
            createHTMLDocument(title) {
                const result = markBlank(parse("<!DOCTYPE html>", "text/html"));
                if (title !== undefined) {
                    result.head.appendChild(result.createElement("title")).textContent = String(title);
                }
                return result;
            }
            createDocument(namespace, name, doctype = null) {
                if (arguments.length < 2) throw new TypeError("A namespace and a name are required");
                if (doctype !== null && !(doctype instanceof DocumentType)) {
                    throw new TypeError("This isn't a DocumentType");
                }
                const type = {
                    "http://www.w3.org/1999/xhtml": "application/xhtml+xml",
                    "http://www.w3.org/2000/svg": "image/svg+xml",
                }[namespace] ?? "application/xml";
                const result = markBlank(Object.setPrototypeOf(create(type), XMLDocument.prototype));
                name = name === null ? "" : String(name);
                const element = name === "" ? null : result.createElementNS(namespace, name);
                if (doctype) result.appendChild(doctype);
                if (element) result.appendChild(element);
                return result;
            }
            hasFeature() {
                return true;
            }
        }
        expose("DOMImplementation", DOMImplementation);
        const implementations = new WeakMap();
        Object.defineProperty(documentProto, "implementation", {
            get() {
                if (!implementations.has(this)) implementations.set(this, new DOMImplementation(secret, this));
                return implementations.get(this);
            },
            configurable: true,
        });
        const Document = function () {
            if (new.target === undefined) throw new TypeError("Constructor requires 'new'");
            return markBlank(create("application/xml"));
        };
        Object.defineProperty(Document, "prototype", { value: documentProto, writable: false });
        Object.setPrototypeOf(Document, Node);
        Object.defineProperty(documentProto, "constructor", {
            value: Document, writable: true, configurable: true,
        });
        expose("Document", Document);
        class XMLDocument extends Document {
            constructor() { throw new TypeError("Illegal constructor"); }
        }
        Object.defineProperty(XMLDocument.prototype, Symbol.toStringTag, { value: "XMLDocument", configurable: true });
        expose("XMLDocument", XMLDocument);
        expose("HTMLDocument", Document);

        // `on<event>` attributes can use functions of the page that are called like these methods.
        const unscopables = ["append", "prepend", "replaceChildren"];
        const ofChildren = ["after", "before", "remove", "replaceWith"];
        for (const [proto, names] of [
            [documentProto, unscopables],
            [DocumentFragment.prototype, unscopables],
            [Element.prototype, [...unscopables, ...ofChildren, "slot"]],
            [CharacterData.prototype, ofChildren],
            [DocumentType.prototype, ofChildren],
        ]) {
            const value = Object.assign(Object.create(null), Object.fromEntries(names.map((it) => [it, true])));
            Object.defineProperty(proto, Symbol.unscopables, { value, configurable: true });
        }
    }
