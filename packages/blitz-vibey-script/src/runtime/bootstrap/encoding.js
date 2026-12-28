    // Decoding text that arrives in parts
    // https://encoding.spec.whatwg.org/#interface-textdecoder
    {
        const [nameOf, newDecoder, decode] = __blitz_encoding;
        delete globalThis.__blitz_encoding;
        class TextDecoder {
            #name;
            #fatal;
            #ignoreBOM;
            // Kept while the text continues
            #decoder = null;
            constructor(label = "utf-8", options = {}) {
                this.#name = nameOf(label);
                if (this.#name === null) throw new RangeError(`"${label}" is not an encoding`);
                this.#fatal = !!options?.fatal;
                this.#ignoreBOM = !!options?.ignoreBOM;
            }
            get encoding() { return this.#name; }
            get fatal() { return this.#fatal; }
            get ignoreBOM() { return this.#ignoreBOM; }
            decode(input, options) {
                let [buffer, offset, length] = [undefined, 0, 0];
                if (ArrayBuffer.isView(input)) {
                    ({ buffer, byteOffset: offset, byteLength: length } = input);
                } else if (input !== undefined) {
                    buffer = input;
                    length = input?.byteLength;
                }
                if (typeof SharedArrayBuffer === "function" && buffer instanceof SharedArrayBuffer) {
                    buffer = new Uint8Array(new Uint8Array(buffer)).buffer;
                }
                if (buffer !== undefined && !(buffer instanceof ArrayBuffer)) {
                    throw new TypeError("The input has to be a buffer or a view of one");
                }
                const isLast = !options?.stream;
                const decoder = this.#decoder ?? newDecoder(this.#name, this.#ignoreBOM);
                this.#decoder = isLast ? null : decoder;
                const text = decode(decoder, buffer, offset, length, isLast, this.#fatal);
                if (text === null) {
                    this.#decoder = null;
                    throw new TypeError("The data isn't valid text of this encoding");
                }
                return text;
            }
        }
        for (const name of ["encoding", "fatal", "ignoreBOM", "decode"]) {
            Object.defineProperty(TextDecoder.prototype, name, { enumerable: true });
        }
        Object.defineProperty(TextDecoder.prototype, Symbol.toStringTag, { value: "TextDecoder", configurable: true });
        Object.defineProperty(globalThis, "TextDecoder", { value: TextDecoder, writable: true, configurable: true });
    }
