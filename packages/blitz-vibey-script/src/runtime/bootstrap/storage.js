    // `localStorage` and `sessionStorage`
    // https://html.spec.whatwg.org/#webstorage
    {
        class QuotaExceededError extends DOMException {
            #quota;
            #requested;
            constructor(message = "", { quota = null, requested = null } = {}) {
                super(message, "QuotaExceededError");
                this.#quota = quota;
                this.#requested = requested;
            }
            get quota() { return this.#quota; }
            get requested() { return this.#requested; }
        }
        define(globalThis, { QuotaExceededError });

        const [length, key, get, set, remove, clear, keys, check] = __blitz_storage;
        delete globalThis.__blitz_storage;
        const secret = {};
        const isLocal = new WeakMap();
        const kind = (storage) => {
            if (!isLocal.has(storage)) throw new TypeError("Illegal invocation");
            return isLocal.get(storage);
        };
        const need = (args, count) => {
            if (args.length < count) throw new TypeError(`${count} arguments are required`);
        };
        class Storage {
            constructor(key) {
                if (key !== secret) throw new TypeError("Illegal constructor");
            }
            get length() { return length(kind(this)); }
            key(index) { need(arguments, 1); return key(kind(this), index); }
            getItem(name) { need(arguments, 1); return get(kind(this), name); }
            setItem(name, value) { need(arguments, 2); set(kind(this), name, value); }
            removeItem(name) { need(arguments, 1); remove(kind(this), name); }
            clear() { clear(kind(this)); }
        }
        for (const name of ["length", "key", "getItem", "setItem", "removeItem", "clear"]) {
            Object.defineProperty(Storage.prototype, name, { enumerable: true });
        }
        Object.defineProperty(Storage.prototype, Symbol.toStringTag, { value: "Storage", configurable: true });
        define(globalThis, { Storage });

        // Everything else that is assigned to it is an item too.
        const create = (local) => {
            const storage = new Storage(secret);
            const isItem = (name) => typeof name === "string" && !(name in storage) && get(local, name) !== null;
            const proxy = new Proxy(storage, {
                get(target, name) {
                    if (typeof name === "symbol" || name in target) return Reflect.get(target, name, proxy);
                    return get(local, name) ?? undefined;
                },
                set(target, name, value) {
                    if (typeof name === "symbol") return Reflect.set(target, name, value);
                    set(local, name, value);
                    return true;
                },
                has: (target, name) => name in target || isItem(name),
                deleteProperty(target, name) {
                    if (typeof name === "symbol") return Reflect.deleteProperty(target, name);
                    remove(local, name);
                    return true;
                },
                defineProperty(target, name, descriptor) {
                    if (typeof name === "symbol") return Reflect.defineProperty(target, name, descriptor);
                    set(local, name, descriptor.value);
                    return true;
                },
                ownKeys: (target) => [
                    ...keys(local).filter((name) => !(name in target)),
                    ...Object.getOwnPropertySymbols(target),
                ],
                getOwnPropertyDescriptor(target, name) {
                    if (!isItem(name)) return Reflect.getOwnPropertyDescriptor(target, name);
                    return { value: get(local, name), writable: true, enumerable: true, configurable: true };
                },
            });
            isLocal.set(proxy, local);
            return proxy;
        };
        const storages = new Map();
        for (const [name, local] of [["localStorage", true], ["sessionStorage", false]]) {
            expose(name, () => {
                check(local);
                if (!storages.has(local)) storages.set(local, create(local));
                return storages.get(local);
            });
        }

        // Changes by other documents
        __blitz_set_storage_callback((changes) => {
            for (const [key, oldValue, newValue, url, local] of changes) {
                const storageArea = globalThis[local ? "localStorage" : "sessionStorage"];
                dispatchTrusted(new StorageEvent("storage", { key, oldValue, newValue, url, storageArea }));
            }
        });
        delete globalThis.__blitz_set_storage_callback;
    }
