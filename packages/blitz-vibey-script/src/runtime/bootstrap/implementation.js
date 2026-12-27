    // Documents apart from the one that is shown. No scripts run in them, and nothing is loaded.
    // https://html.spec.whatwg.org/#dom-parsing-and-serialization
    {
        const parse = __blitz_parse_document;
        const create = __blitz_create_document;
        const xmlTypes = ["text/xml", "application/xml", "application/xhtml+xml", "image/svg+xml"];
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
                return parse(markup, type);
            }
        }
        Object.defineProperty(DOMParser.prototype, "parseFromString", { enumerable: true });
        Object.defineProperty(DOMParser.prototype, Symbol.toStringTag, {
            value: "DOMParser", configurable: true,
        });
        expose("DOMParser", DOMParser);

        const secret = {};
        class DOMImplementation {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            createHTMLDocument(title) {
                const result = parse("", "text/html");
                if (title !== undefined) {
                    result.head.appendChild(result.createElement("title")).textContent = String(title);
                }
                return result;
            }
            createDocument(namespace, name) {
                if (arguments.length < 2) throw new TypeError("A namespace and a name are required");
                const type = {
                    "http://www.w3.org/1999/xhtml": "application/xhtml+xml",
                    "http://www.w3.org/2000/svg": "image/svg+xml",
                }[namespace] ?? "application/xml";
                const result = create(type);
                name = name === null ? "" : String(name);
                if (name !== "") result.appendChild(result.createElementNS(namespace, name));
                return result;
            }
            hasFeature() {
                return true;
            }
        }
        expose("DOMImplementation", DOMImplementation);
        const implementation = new DOMImplementation(secret);
        Object.defineProperty(documentProto, "implementation", {
            get: () => implementation, configurable: true,
        });
        const Document = function () {
            if (new.target === undefined) throw new TypeError("Constructor requires 'new'");
            return create("application/xml");
        };
        Object.defineProperty(Document, "prototype", { value: documentProto, writable: false });
        Object.setPrototypeOf(Document, Node);
        Object.defineProperty(documentProto, "constructor", {
            value: Document, writable: true, configurable: true,
        });
        expose("Document", Document);
        expose("HTMLDocument", Document);
        Object.defineProperty(documentProto, "location", {
            get() { return this === document ? location : null; },
            set(url) { if (this === document) location.href = url; },
            configurable: true,
        });
    }
