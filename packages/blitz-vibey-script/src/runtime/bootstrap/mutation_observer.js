    // https://dom.spec.whatwg.org/#interface-mutationobserver
    if (typeof globalThis.MutationObserver !== "function") {
        const observe = __blitz_observe_mutations;
        const disconnect = __blitz_disconnect_mutation_observer;
        const take = __blitz_take_mutation_records;
        // Those that observe something, by their number
        const active = new Map();
        let count = 0;

        const secret = {};
        const fields = ["type", "target", "addedNodes", "removedNodes", "previousSibling", "nextSibling",
            "attributeName", "attributeNamespace", "oldValue"];
        class MutationRecord {
            #values;
            constructor(key, values) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#values = values;
            }
            static {
                fields.forEach((name, index) => Object.defineProperty(this.prototype, name, {
                    get() { return this.#values[index]; }, enumerable: true, configurable: true,
                }));
            }
        }
        const takeRecords = (id, isNotified) =>
            take(id, isNotified).map((values) => new MutationRecord(secret, values));

        class MutationObserver {
            #id = ++count;
            #callback;
            constructor(callback) {
                if (typeof callback !== "function") throw new TypeError("The callback must be a function");
                this.#callback = callback;
            }
            observe(target, options = {}) {
                if (!(target instanceof Node)) throw new TypeError("The target must be a node");
                options = options ?? {};
                const filter = options.attributeFilter === undefined
                    ? undefined
                    : [...options.attributeFilter].map(String);
                const childList = Boolean(options.childList);
                const attributes = options.attributes === undefined
                    ? options.attributeOldValue !== undefined || filter !== undefined
                    : Boolean(options.attributes);
                const characterData = options.characterData === undefined
                    ? options.characterDataOldValue !== undefined
                    : Boolean(options.characterData);
                if (!childList && !attributes && !characterData) {
                    throw new TypeError("One of childList, attributes and characterData must be true");
                }
                if (!attributes && (options.attributeOldValue || filter)) {
                    throw new TypeError("The options for attributes need attributes to be true");
                }
                if (!characterData && options.characterDataOldValue) {
                    throw new TypeError("characterDataOldValue needs characterData to be true");
                }
                observe(this.#id, target, [
                    childList, attributes, characterData, options.subtree,
                    options.attributeOldValue, options.characterDataOldValue,
                ], filter);
                active.set(this.#id, this);
            }
            disconnect() {
                disconnect(this.#id);
                active.delete(this.#id);
            }
            takeRecords() {
                return takeRecords(this.#id, false);
            }
            static {
                // Called with the numbers of the observers that have records
                __blitz_set_mutation_callback((id) => {
                    const observer = active.get(id);
                    const records = takeRecords(id, true);
                    if (observer && records.length > 0) {
                        observer.#callback.call(observer, records, observer);
                    }
                });
            }
        }
        for (const constructor of [MutationObserver, MutationRecord]) {
            Object.defineProperty(constructor.prototype, Symbol.toStringTag, {
                value: constructor.name, configurable: true,
            });
            Object.defineProperty(globalThis, constructor.name, {
                value: constructor, writable: true, enumerable: false, configurable: true,
            });
        }
        globalThis.WebKitMutationObserver = MutationObserver;
    }
