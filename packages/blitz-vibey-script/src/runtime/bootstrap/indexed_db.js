// IndexedDB, which only lasts as long as the page
// https://w3c.github.io/IndexedDB/
(function ({ dispatchAlong }) {
    // `on…` attributes, which are called like listeners
    const defineEventHandlers = (prototype, events) => {
        for (const event of events) {
            const handlers = new WeakMap();
            Object.defineProperty(prototype, `on${event}`, {
                configurable: true,
                enumerable: true,
                get() { return handlers.get(this) ?? null; },
                set(handler) { handlers.set(this, typeof handler === "function" ? handler : null); },
            });
        }
    };
    const secret = {};
    const error = (name, message) => new DOMException(message, name);
    const illegal = () => new TypeError("Illegal constructor");
    const finish = (constructor, handlers = []) => {
        const { prototype, name } = constructor;
        defineEventHandlers(prototype, handlers);
        for (const key of Object.getOwnPropertyNames(prototype)) {
            if (key !== "constructor") Object.defineProperty(prototype, key, { enumerable: true });
        }
        Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
    };
    const need = (args, count) => {
        if (args.length < count) throw new TypeError(`${count} arguments are required, but only ${args.length} are given`);
    };

    // Keys: numbers, dates, strings, buffers and arrays, in this order
    const INVALID = Symbol("invalid");
    const bytesOf = (value) => {
        const view = ArrayBuffer.isView(value) ? value : new Uint8Array(value);
        return new Uint8Array(view.buffer.slice(view.byteOffset, view.byteOffset + view.byteLength));
    };
    const convert = (value, seen = new Set()) => {
        if (typeof value === "number") return Number.isNaN(value) ? INVALID : { type: 1, value: value === 0 ? 0 : value };
        if (typeof value === "string") return { type: 3, value };
        if (value instanceof Date) {
            const time = value.getTime();
            return Number.isNaN(time) ? INVALID : { type: 2, value: time };
        }
        if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) return { type: 4, value: bytesOf(value) };
        if (!Array.isArray(value) || seen.has(value)) return INVALID;
        seen.add(value);
        const items = [];
        const { length } = value;
        for (let i = 0; i < length; i++) {
            if (!Object.hasOwn(value, i)) return INVALID;
            const item = convert(value[i], seen);
            if (item === INVALID) return INVALID;
            items.push(item);
        }
        seen.delete(value);
        return { type: 5, value: items };
    };
    const toKey = (value) => {
        const key = convert(value);
        if (key === INVALID) throw error("DataError", "This isn't a valid key");
        return key;
    };
    const fromKey = ({ type, value }) => {
        if (type === 2) return new Date(value);
        if (type === 4) return value.slice().buffer;
        return type === 5 ? value.map(fromKey) : value;
    };
    const compareValues = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
    const compare = (a, b) => {
        if (a.type !== b.type) return a.type - b.type < 0 ? -1 : 1;
        if (a.type < 4) return compareValues(a.value, b.value);
        const length = Math.min(a.value.length, b.value.length);
        for (let i = 0; i < length; i++) {
            const result = a.type === 5
                ? compare(a.value[i], b.value[i]) : compareValues(a.value[i], b.value[i]);
            if (result !== 0) return result;
        }
        return compareValues(a.value.length, b.value.length);
    };

    const isIdentifier = (text) => text === "" || /^[\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*(\.[\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*)*$/u.test(text);
    const checkKeyPath = (path) => {
        if (Array.isArray(path)) {
            path = path.map(String);
            if (path.length === 0 || !path.every(isIdentifier)) throw error("SyntaxError", "The key path is invalid");
            return path;
        }
        path = String(path);
        if (!isIdentifier(path)) throw error("SyntaxError", "The key path is invalid");
        return path;
    };
    // `undefined` if there is no such value
    const evaluate = (value, path) => {
        if (Array.isArray(path)) {
            const values = path.map((path) => evaluate(value, path));
            return values.includes(undefined) ? undefined : values;
        }
        if (path === "") return value;
        for (const name of path.split(".")) {
            if (typeof value === "string" && name === "length") { value = value.length; continue; }
            if (typeof Blob === "function" && value instanceof Blob && ["size", "type", "name", "lastModified"].includes(name)) {
                value = value[name];
                continue;
            }
            if (Object(value) !== value || !Object.hasOwn(value, name)) return undefined;
            value = value[name];
            if (value === undefined) return undefined;
        }
        return value;
    };
    const canInject = (value, path) => {
        const names = path.split(".");
        names.pop();
        for (const name of names) {
            if (Object(value) !== value) return false;
            if (!Object.hasOwn(value, name)) return true;
            value = value[name];
        }
        return Object(value) === value;
    };
    const inject = (value, path, key) => {
        const names = path.split(".");
        const last = names.pop();
        for (const name of names) value = Object.hasOwn(value, name) ? value[name] : (value[name] = {});
        value[last] = key;
    };

    class IDBKeyRange {
        #range;
        constructor(key, range) {
            if (key !== secret) throw illegal();
            this.#range = range;
        }
        static of(range) { return range.#range; }
        get lower() { return this.#range.lower && fromKey(this.#range.lower); }
        get upper() { return this.#range.upper && fromKey(this.#range.upper); }
        get lowerOpen() { return this.#range.lowerOpen; }
        get upperOpen() { return this.#range.upperOpen; }
        includes(key) { need(arguments, 1); return isIn(this.#range, toKey(key)); }
        static only(value) {
            need(arguments, 1);
            const key = toKey(value);
            return new IDBKeyRange(secret, { lower: key, upper: key, lowerOpen: false, upperOpen: false });
        }
        static lowerBound(value, open = false) {
            need(arguments, 1);
            return new IDBKeyRange(secret, { lower: toKey(value), upper: undefined, lowerOpen: !!open, upperOpen: true });
        }
        static upperBound(value, open = false) {
            need(arguments, 1);
            return new IDBKeyRange(secret, { lower: undefined, upper: toKey(value), lowerOpen: true, upperOpen: !!open });
        }
        static bound(lower, upper, lowerOpen = false, upperOpen = false) {
            need(arguments, 2);
            [lower, upper] = [toKey(lower), toKey(upper)];
            const order = compare(lower, upper);
            if (order > 0 || (order === 0 && (lowerOpen || upperOpen))) throw error("DataError", "The range is empty");
            return new IDBKeyRange(secret, { lower, upper, lowerOpen: !!lowerOpen, upperOpen: !!upperOpen });
        }
    }
    const internalRange = IDBKeyRange.of;
    delete IDBKeyRange.of;
    const isIn = ({ lower, upper, lowerOpen, upperOpen }, key) => {
        if (lower) {
            const order = compare(lower, key);
            if (order > 0 || (order === 0 && lowerOpen)) return false;
        }
        if (upper) {
            const order = compare(upper, key);
            if (order < 0 || (order === 0 && upperOpen)) return false;
        }
        return true;
    };
    const EVERYTHING = { lowerOpen: true, upperOpen: true };
    const toRange = (query, isOptional = true) => {
        if (query === undefined || query === null) {
            if (!isOptional) throw error("DataError", "A key or a range is required");
            return EVERYTHING;
        }
        if (query instanceof IDBKeyRange) return internalRange(query);
        const key = toKey(query);
        return { lower: key, upper: key, lowerOpen: false, upperOpen: false };
    };

    // Entries that are sorted by their keys, and then by what they are for
    const order = (a, b) => compare(a.key, b.key) || (a.primary ? compare(a.primary, b.primary) : 0);
    class Sorted {
        entries = [];
        // Where the first entry is for which `isBefore` is false
        find(isBefore) {
            let [low, high] = [0, this.entries.length];
            while (low < high) {
                const middle = (low + high) >> 1;
                if (isBefore(this.entries[middle])) low = middle + 1;
                else high = middle;
            }
            return low;
        }
        position(entry) { return this.find((other) => order(other, entry) < 0); }
        get(key) {
            const entry = this.entries[this.find((other) => compare(other.key, key) < 0)];
            return entry && compare(entry.key, key) === 0 ? entry : undefined;
        }
        insert(entry) { this.entries.splice(this.position(entry), 0, entry); }
        remove(entry) {
            const index = this.position(entry);
            if (this.entries[index] && order(this.entries[index], entry) === 0) this.entries.splice(index, 1);
        }
        // The start and the end of a range
        bounds({ lower, upper, lowerOpen, upperOpen }) {
            const start = !lower ? 0 : this.find(({ key }) => {
                const order = compare(key, lower);
                return order < 0 || (order === 0 && lowerOpen);
            });
            const end = !upper ? this.entries.length : this.find(({ key }) => {
                const order = compare(key, upper);
                return order < 0 || (order === 0 && !upperOpen);
            });
            return [start, Math.max(start, end)];
        }
        in(range) { return this.entries.slice(...this.bounds(range)); }
    }

    // What is stored
    class Store {
        records = new Sorted();
        indexes = new Map();
        next = 1;
        constructor(name, keyPath, autoIncrement) { Object.assign(this, { name, keyPath, autoIncrement }); }
        keysFor(index, value) {
            const found = evaluate(value, index.keyPath);
            if (found === undefined) return [];
            if (index.multiEntry && Array.isArray(found)) {
                const keys = [];
                for (const item of found) {
                    const key = convert(item);
                    if (key !== INVALID && !keys.some((other) => compare(other, key) === 0)) keys.push(key);
                }
                return keys;
            }
            const key = convert(found);
            return key === INVALID ? [] : [key];
        }
        addToIndex(index, record) {
            const keys = this.keysFor(index, record.value);
            if (index.unique && keys.some((key) => index.entries.get(key))) {
                throw error("ConstraintError", `The index "${index.name}" has this key already`);
            }
            for (const key of keys) index.entries.insert({ key, primary: record.key, record });
        }
        add(record, undo) {
            const done = [];
            try {
                for (const index of this.indexes.values()) {
                    this.addToIndex(index, record);
                    done.push(index);
                }
            } catch (error) {
                for (const index of done) this.removeFromIndex(index, record);
                throw error;
            }
            this.records.insert(record);
            undo?.push(() => this.remove(record));
        }
        removeFromIndex(index, record) {
            for (const key of this.keysFor(index, record.value)) index.entries.remove({ key, primary: record.key });
        }
        remove(record, undo) {
            this.records.remove(record);
            for (const index of this.indexes.values()) this.removeFromIndex(index, record);
            undo?.push(() => this.add(record));
        }
    }
    const databases = new Map();

    // Requests are in a transaction, which is in a database. `onError` gets what handlers throw.
    const fireAt = (path, event, onError) => {
        Object.defineProperty(event, "isTrusted", { value: true });
        return dispatchAlong(path, event, onError);
    };
    const fire = (target, event, onError) => fireAt([target], event, onError);

    class IDBRequest extends EventTarget {
        #state = { readyState: "pending", source: null, transaction: null };
        constructor(key, source = null, transaction = null) {
            super();
            if (key !== secret) throw illegal();
            Object.assign(this.#state, { source, transaction });
        }
        static state(request) { return request.#state; }
        #check() {
            if (this.#state.readyState === "pending") throw error("InvalidStateError", "The request isn't done yet");
        }
        get result() { this.#check(); return this.#state.result; }
        get error() { this.#check(); return this.#state.error ?? null; }
        get source() { return this.#state.source; }
        get transaction() { return this.#state.transaction; }
        get readyState() { return this.#state.readyState; }
    }
    const requestState = IDBRequest.state;
    delete IDBRequest.state;
    class IDBOpenDBRequest extends IDBRequest {}
    class IDBVersionChangeEvent extends Event {
        #oldVersion;
        #newVersion;
        constructor(type, init) {
            super(type, init);
            this.#oldVersion = Number(init?.oldVersion ?? 0);
            this.#newVersion = init?.newVersion ?? null;
        }
        get oldVersion() { return this.#oldVersion; }
        get newVersion() { return this.#newVersion; }
    }

    const names = (list) => {
        const sorted = [...new Set(list)].sort();
        const result = Object.create(DOMStringList.prototype);
        sorted.forEach((name, index) => { result[index] = name; });
        Object.defineProperties(result, {
            length: { value: sorted.length },
            item: { value: (index) => sorted[index] ?? null },
            contains: { value: (name) => sorted.includes(String(name)) },
            [Symbol.iterator]: { value: () => sorted[Symbol.iterator]() },
        });
        return result;
    };
    if (typeof globalThis.DOMStringList !== "function") {
        class DOMStringList { constructor() { throw illegal(); } }
        Object.defineProperty(globalThis, "DOMStringList", { value: DOMStringList, writable: true, configurable: true });
    }

    class IDBTransaction extends EventTarget {
        #state;
        constructor(key, state) {
            super();
            if (key !== secret) throw illegal();
            this.#state = Object.assign(state, {
                object: this, queue: [], undo: [], stores: new Map(), status: "active", error: null, isRunning: false,
            });
        }
        static state(transaction) { return transaction.#state; }
        get mode() { return this.#state.mode; }
        get durability() { return this.#state.durability ?? "default"; }
        get db() { return this.#state.db; }
        get error() { return this.#state.error; }
        get objectStoreNames() {
            const { mode, scope, database } = this.#state;
            return names(mode === "versionchange" ? database.stores.keys() : scope);
        }
        objectStore(name) {
            need(arguments, 1);
            const state = this.#state;
            name = String(name);
            if (state.status === "finished") throw error("InvalidStateError", "The transaction is finished");
            const store = state.database.stores.get(name);
            if (!store || (state.mode !== "versionchange" && !state.scope.includes(name))) {
                throw error("NotFoundError", `There is no object store "${name}"`);
            }
            return storeObject(state, store);
        }
        abort() {
            const state = this.#state;
            if (state.status === "finished" || state.status === "committing") {
                throw error("InvalidStateError", "The transaction is finished");
            }
            abortTransaction(state, null);
        }
        commit() {
            const state = this.#state;
            if (state.status !== "active") throw error("InvalidStateError", "The transaction isn't active");
            state.status = "committing";
            schedule(state);
        }
    }
    const transactionState = IDBTransaction.state;
    delete IDBTransaction.state;
    const storeObject = (transaction, store) => {
        let object = transaction.stores.get(store);
        if (!object) {
            object = new IDBObjectStore(secret, { transaction, store, indexes: new Map() });
            transaction.stores.set(store, object);
        }
        return object;
    };

    // Transactions wait for those before them that use the same stores, unless all only read.
    const canStart = (state) => {
        for (const other of state.database.transactions) {
            if (other === state) return true;
            const isShared = other.mode === "readonly" && state.mode === "readonly";
            if (!isShared && other.scope.some((name) => state.scope.includes(name))) return false;
        }
        return true;
    };
    const schedule = (state) => {
        if (state.isScheduled) return;
        state.isScheduled = true;
        setTimeout(() => { state.isScheduled = false; run(state); });
    };
    // Between tasks, transactions are inactive: only the handlers of their requests can add others.
    const deactivate = (state) => { if (state.status === "active") state.status = "inactive"; };
    const run = (state) => {
        deactivate(state);
        if (state.status === "finished" || (state.mode !== "versionchange" && !canStart(state))) return;
        const item = state.queue.shift();
        if (!item) {
            finishTransaction(state);
            return;
        }
        const { request, operate } = item;
        const result = requestState(request);
        let event;
        try {
            result.result = operate();
            result.error = null;
            event = new Event("success");
        } catch (error) {
            result.result = undefined;
            result.error = error;
            event = new Event("error", { bubbles: true, cancelable: true });
        }
        result.readyState = "done";
        const canUse = state.status === "inactive";
        if (canUse) state.status = "active";
        state.hasThrown = false;
        const isAccepted = fireAt([request, state.object, state.db], event, (error) => {
            state.hasThrown = true;
            reportError(error);
        });
        // Promises that have been resolved by the event can still use it.
        Promise.resolve().then(() => {}).then(() => {}).then(() => {
            if (state.status === "finished") return;
            if (canUse) deactivate(state);
            if (state.hasThrown) {
                abortTransaction(state, error("AbortError", "A handler has thrown an exception"));
            } else if (event.type === "error" && isAccepted) {
                abortTransaction(state, result.error);
            } else {
                schedule(state);
            }
        });
    };
    const enqueue = (state, source, operate, request) => {
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        request ??= new IDBRequest(secret, source, state.object);
        requestState(request).readyState = "pending";
        state.queue.push({ request, operate });
        schedule(state);
        return request;
    };
    const release = (state) => {
        const { database } = state;
        database.transactions = database.transactions.filter((other) => other !== state);
        for (const other of database.transactions) schedule(other);
    };
    const finishTransaction = (state) => {
        if (state.status === "finished") return;
        state.status = "finished";
        release(state);
        fireAt([state.object, state.db], new Event("complete"));
        state.onFinish?.(true);
    };
    const abortTransaction = (state, reason) => {
        if (state.status === "finished") return;
        state.status = "finished";
        state.error = reason;
        for (const undo of state.undo.reverse()) undo();
        state.undo = [];
        const { queue } = state;
        state.queue = [];
        setTimeout(() => {
            for (const { request } of queue) {
                const result = requestState(request);
                Object.assign(result, {
                    readyState: "done", result: undefined, error: error("AbortError", "The transaction was aborted"),
                });
                fireAt([request, state.object, state.db], new Event("error", { bubbles: true, cancelable: true }));
            }
            release(state);
            fireAt([state.object, state.db], new Event("abort", { bubbles: true }));
            state.onFinish?.(false);
        });
    };

    const checkWritable = (state) => {
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        if (state.mode === "readonly") throw error("ReadOnlyError", "The transaction can only read");
    };
    const checkUpgrade = (state) => {
        if (state.mode !== "versionchange") throw error("InvalidStateError", "This is only possible during an upgrade");
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
    };
    const cloneFor = (state, value) => {
        // Getters of the value can't use the transaction.
        const { status } = state;
        state.status = "inactive";
        try { return structuredClone(value); } finally { state.status = status; }
    };
    const count = (value) => {
        if (value === undefined) return Infinity;
        value = Number(value);
        if (!Number.isFinite(value) || value < 0 || value > 0xffffffff) throw new TypeError("The count is invalid");
        return Math.trunc(value) || Infinity;
    };

    // What object stores and indexes have in common
    class Source {
        #parts;
        constructor(parts) { this.#parts = parts; }
        static parts(source) { return source.#parts; }
    }
    const partsOf = Source.parts;
    const readable = (source) => {
        const parts = partsOf(source);
        const { transaction, store, index } = parts;
        const isDeleted = store.isDeleted || index?.isDeleted;
        if (isDeleted) throw error("InvalidStateError", "It has been deleted");
        if (transaction.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        return parts;
    };
    const valueOf = (entry) => structuredClone((entry.record ?? entry).value);
    const primaryOf = (entry) => entry.primary ?? entry.key;
    const queries = {
        get(query) {
            need(arguments, 1);
            const { transaction, sorted } = readable(this);
            const range = toRange(query, false);
            return enqueue(transaction, this, () => {
                const [start, end] = sorted.bounds(range);
                return start < end ? valueOf(sorted.entries[start]) : undefined;
            });
        },
        getKey(query) {
            need(arguments, 1);
            const { transaction, sorted } = readable(this);
            const range = toRange(query, false);
            return enqueue(transaction, this, () => {
                const [start, end] = sorted.bounds(range);
                return start < end ? fromKey(primaryOf(sorted.entries[start])) : undefined;
            });
        },
        getAll(query, limit) {
            const { transaction, sorted } = readable(this);
            const range = toRange(query);
            limit = count(limit);
            return enqueue(transaction, this, () => sorted.in(range).slice(0, limit).map(valueOf));
        },
        getAllKeys(query, limit) {
            const { transaction, sorted } = readable(this);
            const range = toRange(query);
            limit = count(limit);
            return enqueue(transaction, this, () => sorted.in(range).slice(0, limit).map((it) => fromKey(primaryOf(it))));
        },
        count(query) {
            const { transaction, sorted } = readable(this);
            const range = toRange(query);
            return enqueue(transaction, this, () => {
                const [start, end] = sorted.bounds(range);
                return end - start;
            });
        },
        openCursor(query, direction) { return openCursor(this, query, direction, true); },
        openKeyCursor(query, direction) { return openCursor(this, query, direction, false); },
    };

    const openCursor = (source, query, direction = "next", hasValue) => {
        const { transaction, sorted } = readable(source);
        const range = toRange(query);
        direction = String(direction);
        if (!["next", "nextunique", "prev", "prevunique"].includes(direction)) {
            throw new TypeError(`Invalid direction: ${direction}`);
        }
        const state = { source, sorted, range, direction, transaction, hasValue, entry: null, isWaiting: true };
        const cursor = hasValue ? new IDBCursorWithValue(secret, state) : new IDBCursor(secret, state);
        state.cursor = cursor;
        state.request = enqueue(transaction, source, () => advanceCursor(state, 1));
        return state.request;
    };
    const advanceCursor = (state, steps, key, primary) => {
        const { sorted, range, direction } = state;
        const isForward = direction.startsWith("next");
        const isUnique = direction.endsWith("unique");
        const [start, end] = sorted.bounds(range);
        const { entries } = sorted;
        const isAfter = (entry) => {
            if (key) {
                const difference = compare(entry.key, key) || (primary ? compare(primaryOf(entry), primary) : 0);
                if (isForward ? difference < 0 : difference > 0) return false;
            }
            if (!state.entry) return true;
            const difference = compare(entry.key, state.entry.key) ||
                (isUnique ? 0 : compare(primaryOf(entry), primaryOf(state.entry)));
            return isForward ? difference > 0 : difference < 0;
        };
        for (let step = 0; step < steps; step++) {
            // Everything that comes before is on one side.
            let [low, high] = [start, end];
            while (low < high) {
                const middle = (low + high) >> 1;
                if (isAfter(entries[middle]) === isForward) high = middle;
                else low = middle + 1;
            }
            let index = isForward ? low : low - 1;
            if (index < start || index >= end) {
                state.entry = null;
                state.isDone = true;
                return null;
            }
            if (direction === "prevunique") {
                // Of those with the same key, the first one counts.
                while (index > start && compare(entries[index - 1].key, entries[index].key) === 0) index--;
            }
            state.entry = entries[index];
        }
        const { entry } = state;
        state.key = fromKey(entry.key);
        state.primaryKey = fromKey(primaryOf(entry));
        state.value = state.hasValue ? valueOf(entry) : undefined;
        state.isWaiting = false;
        return state.cursor;
    };

    class IDBCursor {
        #state;
        constructor(key, state) {
            if (key !== secret) throw illegal();
            this.#state = state;
        }
        static state(cursor) { return cursor.#state; }
        get source() { return this.#state.source; }
        get direction() { return this.#state.direction; }
        get key() { return this.#state.key; }
        get primaryKey() { return this.#state.primaryKey; }
        get request() { return this.#state.request; }
        #move(steps, key, primary) {
            const state = this.#state;
            state.isWaiting = true;
            enqueue(state.transaction, state.source, () => advanceCursor(state, steps, key, primary), state.request);
        }
        #check() {
            readable(this.#state.source);
            if (this.#state.isWaiting || this.#state.isDone) throw error("InvalidStateError", "The cursor is moving");
        }
        #checkKey(key) {
            const difference = compare(key, this.#state.entry.key);
            const isForward = this.#state.direction.startsWith("next");
            if (isForward ? difference < 0 : difference > 0) throw error("DataError", "The key is behind the cursor");
            return difference;
        }
        advance(steps) {
            need(arguments, 1);
            steps = Number(steps);
            if (!Number.isFinite(steps) || steps < 1 || steps > 0xffffffff) throw new TypeError("The count is invalid");
            this.#check();
            this.#move(Math.trunc(steps));
        }
        continue(key) {
            this.#check();
            if (key !== undefined) {
                key = toKey(key);
                if (this.#checkKey(key) === 0) throw error("DataError", "The cursor is there already");
            }
            this.#move(1, key);
        }
        continuePrimaryKey(key, primary) {
            need(arguments, 2);
            readable(this.#state.source);
            if (!partsOf(this.#state.source).index || this.#state.direction.endsWith("unique")) {
                throw error("InvalidAccessError", "This only works for some cursors of indexes");
            }
            this.#check();
            [key, primary] = [toKey(key), toKey(primary)];
            const difference = this.#checkKey(key) || compare(primary, primaryOf(this.#state.entry));
            if (difference === 0 || (difference < 0) === this.#state.direction.startsWith("next")) {
                throw error("DataError", "The key is behind the cursor");
            }
            this.#move(1, key, primary);
        }
        update(value) {
            need(arguments, 1);
            const { source, transaction, entry, hasValue } = this.#state;
            const { store } = partsOf(source);
            checkWritable(transaction);
            this.#check();
            if (!hasValue) throw error("InvalidStateError", "The cursor has no value");
            const clone = cloneFor(transaction, value);
            const primary = primaryOf(entry);
            if (store.keyPath !== null) {
                const key = convert(evaluate(clone, store.keyPath));
                if (key === INVALID || compare(key, primary) !== 0) throw error("DataError", "The key can't be changed");
            }
            return enqueue(transaction, this, () => putRecord(transaction, store, primary, clone, true));
        }
        delete() {
            const { source, transaction, entry, hasValue } = this.#state;
            const { store } = partsOf(source);
            checkWritable(transaction);
            this.#check();
            if (!hasValue) throw error("InvalidStateError", "The cursor has no value");
            const primary = primaryOf(entry);
            return enqueue(transaction, this, () => {
                const record = store.records.get(primary);
                if (record) store.remove(record, transaction.undo);
            });
        }
    }
    const cursorState = IDBCursor.state;
    delete IDBCursor.state;
    class IDBCursorWithValue extends IDBCursor {
        get value() { return cursorState(this).value; }
    }

    const MAX_NUMBER = 2 ** 53;
    const putRecord = (transaction, store, key, value, canReplace) => {
        if (!key) {
            if (store.next > MAX_NUMBER) throw error("ConstraintError", "There are no numbers left");
            const { next } = store;
            transaction.undo.push(() => { store.next = next; });
            key = { type: 1, value: store.next++ };
            if (store.keyPath !== null) inject(value, store.keyPath, key.value);
        } else if (store.autoIncrement && key.type === 1 && key.value >= store.next) {
            const { next } = store;
            transaction.undo.push(() => { store.next = next; });
            store.next = Math.min(Math.floor(key.value), MAX_NUMBER) + 1;
        }
        const existing = store.records.get(key);
        if (existing) {
            if (!canReplace) throw error("ConstraintError", "There is a value with this key already");
            store.remove(existing, transaction.undo);
        }
        try {
            store.add({ key, value }, transaction.undo);
        } catch (error) {
            if (existing) transaction.undo.pop()();
            throw error;
        }
        return fromKey(key);
    };

    class IDBObjectStore extends Source {
        #parts;
        constructor(key, parts) {
            if (key !== secret) throw illegal();
            parts.sorted = parts.store.records;
            super(parts);
            this.#parts = parts;
        }
        get name() { return this.#parts.store.name; }
        set name(name) {
            const { transaction, store } = this.#parts;
            name = String(name);
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            checkUpgrade(transaction);
            if (name === store.name) return;
            const { stores } = transaction.database;
            if (stores.has(name)) throw error("ConstraintError", `There is a store "${name}" already`);
            const old = store.name;
            const rename = (from, to) => { stores.delete(from); stores.set(to, store); store.name = to; };
            rename(old, name);
            transaction.undo.push(() => rename(name, old));
        }
        get keyPath() {
            const { keyPath } = this.#parts.store;
            return Array.isArray(keyPath) ? (this.#parts.keyPath ??= [...keyPath]) : keyPath;
        }
        get indexNames() { return names(this.#parts.store.indexes.keys()); }
        get transaction() { return this.#parts.transaction.object; }
        get autoIncrement() { return this.#parts.store.autoIncrement; }
        #put(args, canReplace) {
            need(args, 1);
            const { transaction, store } = this.#parts;
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            checkWritable(transaction);
            let [value, key] = args;
            if (key !== undefined && store.keyPath !== null) throw error("DataError", "The store takes the key from the value");
            if (key === undefined && store.keyPath === null && !store.autoIncrement) throw error("DataError", "A key is required");
            if (key !== undefined) key = toKey(key);
            const clone = cloneFor(transaction, value);
            if (store.keyPath !== null) {
                const found = evaluate(clone, store.keyPath);
                if (found !== undefined) key = toKey(found);
                else if (!store.autoIncrement) throw error("DataError", "The value has no key");
                else if (!canInject(clone, store.keyPath)) throw error("DataError", "The value can't get a key");
            }
            return enqueue(transaction, this, () => putRecord(transaction, store, key, clone, canReplace));
        }
        put(value, key) { return this.#put(arguments, true); }
        add(value, key) { return this.#put(arguments, false); }
        delete(query) {
            need(arguments, 1);
            const { transaction, store } = this.#parts;
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            checkWritable(transaction);
            const range = toRange(query, false);
            return enqueue(transaction, this, () => {
                for (const record of store.records.in(range)) store.remove(record, transaction.undo);
            });
        }
        clear() {
            const { transaction, store } = this.#parts;
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            checkWritable(transaction);
            return enqueue(transaction, this, () => {
                const { records } = store;
                const old = [records.entries, [...store.indexes.values()].map((index) => [index, index.entries.entries])];
                transaction.undo.push(() => {
                    records.entries = old[0];
                    for (const [index, entries] of old[1]) index.entries.entries = entries;
                });
                records.entries = [];
                for (const index of store.indexes.values()) index.entries.entries = [];
            });
        }
        index(name) {
            need(arguments, 1);
            const { transaction, store, indexes } = this.#parts;
            if (store.isDeleted || transaction.status === "finished") throw error("InvalidStateError", "The store can't be used");
            const index = store.indexes.get(String(name));
            if (!index) throw error("NotFoundError", `There is no index "${name}"`);
            if (!indexes.has(index)) {
                indexes.set(index, new IDBIndex(secret, { transaction, store, index, sorted: index.entries, objectStore: this }));
            }
            return indexes.get(index);
        }
        createIndex(name, keyPath, options) {
            need(arguments, 2);
            const { transaction, store } = this.#parts;
            name = String(name);
            checkUpgrade(transaction);
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            if (store.indexes.has(name)) throw error("ConstraintError", `There is an index "${name}" already`);
            keyPath = checkKeyPath(keyPath);
            const index = {
                name, keyPath, unique: !!options?.unique, multiEntry: !!options?.multiEntry, entries: new Sorted(),
            };
            if (Array.isArray(keyPath) && index.multiEntry) {
                throw error("InvalidAccessError", "An index with several paths can't have several entries");
            }
            store.indexes.set(name, index);
            transaction.undo.push(() => { index.isDeleted = true; store.indexes.delete(index.name); });
            try {
                for (const record of store.records.entries) store.addToIndex(index, record);
            } catch (reason) {
                setTimeout(() => abortTransaction(transaction, reason));
            }
            return this.index(name);
        }
        deleteIndex(name) {
            need(arguments, 1);
            const { transaction, store } = this.#parts;
            checkUpgrade(transaction);
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            const index = store.indexes.get(String(name));
            if (!index) throw error("NotFoundError", `There is no index "${name}"`);
            store.indexes.delete(index.name);
            index.isDeleted = true;
            transaction.undo.push(() => { index.isDeleted = false; store.indexes.set(index.name, index); });
        }
    }
    class IDBIndex extends Source {
        #parts;
        constructor(key, parts) {
            if (key !== secret) throw illegal();
            super(parts);
            this.#parts = parts;
        }
        get name() { return this.#parts.index.name; }
        set name(name) {
            const { transaction, store, index } = this.#parts;
            name = String(name);
            checkUpgrade(transaction);
            if (index.isDeleted || store.isDeleted) throw error("InvalidStateError", "The index has been deleted");
            if (name === index.name) return;
            if (store.indexes.has(name)) throw error("ConstraintError", `There is an index "${name}" already`);
            const old = index.name;
            const rename = (from, to) => { store.indexes.delete(from); store.indexes.set(to, index); index.name = to; };
            rename(old, name);
            transaction.undo.push(() => rename(name, old));
        }
        get objectStore() { return this.#parts.objectStore; }
        get keyPath() {
            const { keyPath } = this.#parts.index;
            return Array.isArray(keyPath) ? (this.#parts.keyPath ??= [...keyPath]) : keyPath;
        }
        get multiEntry() { return this.#parts.index.multiEntry; }
        get unique() { return this.#parts.index.unique; }
    }
    for (const constructor of [IDBObjectStore, IDBIndex]) {
        Object.defineProperties(constructor.prototype, Object.getOwnPropertyDescriptors(queries));
        Object.setPrototypeOf(constructor.prototype, Object.prototype);
    }

    class IDBDatabase extends EventTarget {
        #state;
        constructor(key, state) {
            super();
            if (key !== secret) throw illegal();
            this.#state = state;
        }
        get name() { return this.#state.database.name; }
        get version() { return this.#state.version; }
        get objectStoreNames() { return names(this.#state.database.stores.keys()); }
        #upgrade() {
            const { upgrade } = this.#state;
            if (!upgrade) throw error("InvalidStateError", "This is only possible during an upgrade");
            if (upgrade.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
            return upgrade;
        }
        createObjectStore(name, options) {
            need(arguments, 1);
            const upgrade = this.#upgrade();
            name = String(name);
            const keyPath = options?.keyPath === undefined || options.keyPath === null ? null : checkKeyPath(options.keyPath);
            const { stores } = this.#state.database;
            if (stores.has(name)) throw error("ConstraintError", `There is a store "${name}" already`);
            const autoIncrement = !!options?.autoIncrement;
            if (autoIncrement && (keyPath === "" || Array.isArray(keyPath))) {
                throw error("InvalidAccessError", "Numbers can't be put at this path");
            }
            const store = new Store(name, keyPath, autoIncrement);
            stores.set(name, store);
            upgrade.undo.push(() => { store.isDeleted = true; stores.delete(store.name); });
            return storeObject(upgrade, store);
        }
        deleteObjectStore(name) {
            need(arguments, 1);
            const upgrade = this.#upgrade();
            const { stores } = this.#state.database;
            const store = stores.get(String(name));
            if (!store) throw error("NotFoundError", `There is no object store "${name}"`);
            stores.delete(store.name);
            store.isDeleted = true;
            upgrade.undo.push(() => { store.isDeleted = false; stores.set(store.name, store); });
        }
        transaction(scope, mode = "readonly", options) {
            need(arguments, 1);
            const state = this.#state;
            scope = typeof scope === "object" && scope !== null && Symbol.iterator in scope ? [...scope].map(String) : [String(scope)];
            if (state.upgrade && state.upgrade.status !== "finished") throw error("InvalidStateError", "The database is being upgraded");
            if (state.isClosed) throw error("InvalidStateError", "The database is closed");
            const { stores } = state.database;
            for (const name of scope) {
                if (!stores.has(name)) throw error("NotFoundError", `There is no object store "${name}"`);
            }
            if (scope.length === 0) throw error("InvalidAccessError", "At least one object store is required");
            mode = String(mode);
            if (mode !== "readonly" && mode !== "readwrite") throw new TypeError(`Invalid mode: ${mode}`);
            const transaction = { db: this, database: state.database, scope, mode, durability: options?.durability };
            const object = new IDBTransaction(secret, transaction);
            state.database.transactions.push(transaction);
            schedule(transaction);
            // It can be used until the current script has ended, which is before this runs.
            return object;
        }
        close() { closeDatabase(this.#state); }
    }
    const closeDatabase = (state) => {
        if (state.isClosed) return;
        state.isClosed = true;
        state.database.connections.delete(state);
        proceed(state.database);
    };

    // Requests to open or delete a database run one after the other.
    const proceed = (database) => setTimeout(() => {
        if (database.isBusy || database.waiting.length === 0) {
            database.recheck?.();
            return;
        }
        database.isBusy = true;
        database.waiting.shift()();
    });
    const finishOpening = (database) => {
        database.isBusy = false;
        if (database.waiting.length === 0 && database.version === 0 && database.connections.size === 0) {
            databases.delete(database.name);
        }
        proceed(database);
    };
    // Calls `then` once nobody uses the database any more.
    const closeOthers = (database, request, newVersion, then) => {
        const users = () => [...database.connections].filter((state) => !state.isClosed || hasTransactions(state));
        const hasTransactions = (state) => database.transactions.some((it) => it.db === state.object);
        const init = { oldVersion: database.version, newVersion };
        for (const state of [...database.connections]) {
            if (!state.isClosed) fire(state.object, new IDBVersionChangeEvent("versionchange", init));
        }
        const continueWhenFree = () => {
            if (users().length > 0 || database.transactions.length > 0) return false;
            database.recheck = null;
            then();
            return true;
        };
        if (continueWhenFree()) return;
        if (users().some((state) => !state.isClosed)) fire(request, new IDBVersionChangeEvent("blocked", init));
        database.recheck = continueWhenFree;
        proceed(database);
    };
    const databaseFor = (name) => {
        if (!databases.has(name)) {
            databases.set(name, {
                name, version: 0, stores: new Map(), transactions: [], connections: new Set(), waiting: [], isBusy: false,
            });
        }
        return databases.get(name);
    };
    const complete = (request, values, event) => {
        Object.assign(requestState(request), { readyState: "done", error: null, result: undefined }, values);
        fire(request, event);
    };

    class IDBFactory {
        constructor(key) { if (key !== secret) throw illegal(); }
        open(name, version) {
            need(arguments, 1);
            name = String(name);
            if (version !== undefined) {
                version = Number(version);
                if (!Number.isFinite(version) || version < 1 || version > MAX_NUMBER - 1) throw new TypeError("The version is invalid");
                version = Math.trunc(version);
            }
            const request = new IDBOpenDBRequest(secret);
            const database = databaseFor(name);
            database.waiting.push(() => {
                const wanted = version ?? (database.version || 1);
                if (wanted < database.version) {
                    finishOpening(database);
                    complete(request, { error: error("VersionError", `The version of the database is ${database.version}`) },
                        new Event("error", { bubbles: true, cancelable: true }));
                    return;
                }
                const state = { database, version: wanted, isClosed: false };
                const object = new IDBDatabase(secret, state);
                state.object = object;
                if (wanted === database.version) {
                    database.connections.add(state);
                    finishOpening(database);
                    complete(request, { result: object }, new Event("success"));
                    return;
                }
                closeOthers(database, request, wanted, () => upgrade(database, state, request, wanted));
            });
            proceed(database);
            return request;
        }
        deleteDatabase(name) {
            need(arguments, 1);
            name = String(name);
            const request = new IDBOpenDBRequest(secret);
            const database = databaseFor(name);
            database.waiting.push(() => closeOthers(database, request, null, () => {
                const { version } = database;
                database.version = 0;
                database.stores = new Map();
                finishOpening(database);
                complete(request, {}, new IDBVersionChangeEvent("success", { oldVersion: version, newVersion: null }));
            }));
            proceed(database);
            return request;
        }
        async databases() {
            // Upgrades that are still running don't count.
            return [...databases.values()]
                .map((it) => ({ name: it.name, version: it.oldVersion ?? it.version })).filter(({ version }) => version > 0);
        }
        cmp(first, second) {
            need(arguments, 2);
            return compare(toKey(first), toKey(second));
        }
    }
    const upgrade = (database, state, request, version) => {
        const oldVersion = database.version;
        const transaction = { db: state.object, database, scope: [], mode: "versionchange" };
        const object = new IDBTransaction(secret, transaction);
        database.connections.add(state);
        database.transactions.push(transaction);
        state.upgrade = transaction;
        database.version = version;
        database.oldVersion = oldVersion;
        transaction.undo.push(() => { database.version = state.version = oldVersion; });
        const result = requestState(request);
        Object.assign(result, { readyState: "done", result: state.object, error: null, transaction: object });
        transaction.onFinish = (isComplete) => {
            state.upgrade = null;
            result.transaction = null;
            database.oldVersion = undefined;
            if (isComplete && !state.isClosed) {
                finishOpening(database);
                complete(request, { result: state.object }, new Event("success"));
                return;
            }
            state.isClosed = true;
            database.connections.delete(state);
            finishOpening(database);
            complete(request, { error: error("AbortError", "The upgrade was aborted") },
                new Event("error", { bubbles: true, cancelable: true }));
        };
        let failure;
        const event = new IDBVersionChangeEvent("upgradeneeded", { oldVersion, newVersion: version });
        fire(request, event, (error) => {
            failure = true;
            reportError(error);
        });
        Promise.resolve().then(() => {}).then(() => {}).then(() => {
            if (failure) abortTransaction(transaction, error("AbortError", "A handler has thrown an exception"));
            else schedule(transaction);
        });
    };

    finish(IDBRequest, ["success", "error"]);
    finish(IDBOpenDBRequest, ["blocked", "upgradeneeded"]);
    finish(IDBVersionChangeEvent);
    finish(IDBTransaction, ["abort", "complete", "error"]);
    finish(IDBDatabase, ["abort", "close", "error", "versionchange"]);
    for (const constructor of [IDBKeyRange, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBFactory]) finish(constructor);
    return {
        IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, IDBTransaction, IDBDatabase,
        IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBFactory, indexedDB: new IDBFactory(secret),
    };
})
