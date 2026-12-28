// IndexedDB. The data and everything that is shared with other documents is in `databases.rs`.
// https://w3c.github.io/IndexedDB/
(function ({ dispatchAlong, natives, prepare, restore, listen }) {
    const [
        connect, takeEvents, listDatabases, requestTurn, isTurn, finishTurn, versionOf, openConnection,
        closeConnection, announce, acknowledge, usersOf, deleteData, schemaOf, beginTransaction, canStart,
        commitTransaction, abortNatively, setVersion, createStore, createIndex, dropPart, rename, addIndexKeys,
        nextNumber, put, remove, countEntries, find, seek, afterJobs,
    ] = natives;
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
        const buffer = ArrayBuffer.isView(value) ? value.buffer : value;
        if (buffer instanceof ArrayBuffer) return buffer.detached ? INVALID : { type: 4, value: bytesOf(value) };
        if (buffer !== value) return INVALID;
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
        const define = (name, value_) => {
            Object.defineProperty(value, name, { value: value_, writable: true, enumerable: true, configurable: true });
            return value_;
        };
        for (const name of names) value = Object.hasOwn(value, name) ? value[name] : define(name, {});
        define(last, key);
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

    // What connections know about the stores of their database, which only they can change
    class Store {
        indexes = new Map();
        // Those that exist once the requests so far have been done
        active = new Set();
        constructor(id, name, keyPath, autoIncrement) { Object.assign(this, { id, name, keyPath, autoIncrement }); }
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
    }
    const readStores = (database) => new Map(schemaOf(database).map(([id, name, keyPath, autoIncrement, indexes]) => {
        const store = new Store(id, name, JSON.parse(keyPath), autoIncrement);
        for (const [id, name, keyPath, unique, multiEntry] of indexes) {
            const index = { id, name, keyPath: JSON.parse(keyPath), unique, multiEntry };
            store.indexes.set(name, index);
            store.active.add(index);
        }
        return [name, store];
    }));

    // Open connections by their number
    const connections = new Map();
    // What waits for others, also in other documents. These return whether they are done.
    const waiting = new Set();
    const checkWaiting = () => {
        for (const check of [...waiting]) if (check()) waiting.delete(check);
    };
    const waitFor = (condition, then) => {
        const check = () => {
            if (!condition()) return false;
            then();
            return true;
        };
        if (!check()) waiting.add(check);
    };
    let willCheck = false;
    // Something has happened here that could be waited for. Others are told by the store.
    const hasChanged = () => {
        if (willCheck || waiting.size === 0) return;
        willCheck = true;
        setTimeout(() => { willCheck = false; checkWaiting(); });
    };
    let isConnected = false;
    const ensureConnected = () => {
        if (isConnected) return;
        listen(connect(), () => {
            for (const [id, oldVersion, newVersion] of takeEvents()) {
                const state = connections.get(id);
                if (!state) continue;
                if (oldVersion === undefined) {
                    state.isClosed = true;
                    connections.delete(id);
                    fire(state.object, new Event("close"));
                    continue;
                }
                if (!state.isClosed) fire(state.object, new IDBVersionChangeEvent("versionchange", { oldVersion, newVersion }));
                acknowledge(state.database.id, id);
            }
            checkWaiting();
        });
        isConnected = true;
    };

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

    const schedule = (state) => {
        if (state.isScheduled) return;
        state.isScheduled = true;
        setTimeout(() => { state.isScheduled = false; run(state); });
    };
    // Between tasks, transactions are inactive: only the handlers of their requests can add others.
    const deactivate = (state) => { if (state.status === "active") state.status = "inactive"; };
    const run = (state) => {
        deactivate(state);
        if (state.status === "finished" || state.isWaiting) return;
        const isReady = () => state.isStarted ||= state.mode === "versionchange" || canStart(state.database.id, state.id);
        if (!isReady()) {
            state.isWaiting = true;
            waitFor(() => state.status === "finished" || isReady(), () => {
                state.isWaiting = false;
                schedule(state);
            });
            return;
        }
        const item = state.queue.shift();
        if (!item) {
            finishTransaction(state);
            return;
        }
        const { request, operate } = item;
        if (!request) {
            try {
                operate();
            } catch (reason) {
                abortTransaction(state, reason);
                return;
            }
            schedule(state);
            return;
        }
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
        afterJobs(() => {
            if (state.status === "finished") return;
            if (canUse) deactivate(state);
            // After `commit()`, only requests that fail stop it.
            if (state.hasThrown && state.status !== "committing") {
                abortTransaction(state, error("AbortError", "A handler has thrown an exception"));
            } else if (event.type === "error" && isAccepted) {
                abortTransaction(state, result.error);
            } else {
                if (state.queue.length === 0) state.status = "committing";
                schedule(state);
            }
        });
    };
    // Something that comes after the requests before it, but isn't one
    const enqueueStep = (state, operate) => {
        state.queue.push({ operate });
        schedule(state);
    };
    const enqueue = (state, source, operate, request) => {
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        request ??= new IDBRequest(secret, source, state.object);
        requestState(request).readyState = "pending";
        state.queue.push({ request, operate });
        schedule(state);
        return request;
    };
    const finishTransaction = (state) => {
        if (state.status === "finished") return;
        try {
            commitTransaction(state.database.id, state.id);
        } catch (reason) {
            abortTransaction(state, reason);
            return;
        }
        state.status = "finished";
        hasChanged();
        fireAt([state.object, state.db], new Event("complete"));
        state.onFinish?.(true);
    };
    const abortTransaction = (state, reason) => {
        if (state.status === "finished") return;
        state.status = "finished";
        state.error = reason;
        abortNatively(state.database.id, state.id);
        // This is only about what the connection knows of the stores.
        for (const undo of state.undo.reverse()) undo();
        state.undo = [];
        const { queue } = state;
        state.queue = [];
        setTimeout(() => {
            for (const { request } of queue) {
                if (!request) continue;
                const result = requestState(request);
                Object.assign(result, {
                    readyState: "done", result: undefined, error: error("AbortError", "The transaction was aborted"),
                });
                fireAt([request, state.object, state.db], new Event("error", { bubbles: true, cancelable: true }));
            }
            hasChanged();
            fireAt([state.object, state.db], new Event("abort", { bubbles: true }));
            state.onFinish?.(false);
        });
    };

    const checkWritable = (state) => {
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        if (state.mode === "readonly") throw error("ReadOnlyError", "The transaction can only read");
    };
    const checkUpgrade = (state, isDeleted) => {
        if (state.mode !== "versionchange") throw error("InvalidStateError", "This is only possible during an upgrade");
        if (isDeleted) throw error("InvalidStateError", "It has been deleted");
        if (state.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
    };
    const cloneFor = (state, value) => {
        // Getters of the value can't use the transaction.
        const { status } = state;
        state.status = "inactive";
        try { return structuredClone(value); } finally { state.status = status; }
    };
    const count = (value) => {
        if (value === undefined) return undefined;
        value = Number(value);
        if (!Number.isFinite(value) || value < 0 || value > 0xffffffff) throw new TypeError("The count is invalid");
        return Math.trunc(value) || undefined;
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
    // The numbers that natives find it by
    const placeOf = ({ transaction, store, index }) => [transaction.database.id, transaction.id, store.id, index?.id];
    // What is found can also be described by an object, which isn't a key.
    const OPTIONS = Symbol("options");
    const getAll = (source, query, limit, hasValues, convertEntry) => {
        const parts = readable(source);
        let direction = "next";
        const isOptions = query?.[OPTIONS] ||
            (Object(query) === query && !(query instanceof IDBKeyRange) && convert(query) === INVALID &&
                !Array.isArray(query) && !(query instanceof Date) && !(query instanceof ArrayBuffer) && !ArrayBuffer.isView(query));
        if (isOptions) {
            limit = query.count;
            direction = checkDirection(query.direction);
            query = query.query;
        }
        const range = toRange(query);
        limit = count(limit);
        const [isBackward, isUnique] = [direction.startsWith("prev"), direction.endsWith("unique")];
        return enqueue(parts.transaction, source,
            () => find(...placeOf(parts), range, limit, isBackward, isUnique, hasValues).map(convertEntry));
    };
    const checkDirection = (direction = "next") => {
        direction = String(direction);
        if (!["next", "nextunique", "prev", "prevunique"].includes(direction)) {
            throw new TypeError(`Invalid direction: ${direction}`);
        }
        return direction;
    };
    class IDBRecord {
        #entry;
        #parts = [];
        constructor(key, entry) {
            if (key !== secret) throw illegal();
            this.#entry = entry;
        }
        get key() { return this.#parts[0] ??= fromKey(this.#entry[0]); }
        get primaryKey() { return this.#parts[1] ??= fromKey(this.#entry[1]); }
        get value() {
            if (this.#entry[2] !== this) {
                this.#parts[2] = restore(this.#entry[2]);
                this.#entry[2] = this;
            }
            return this.#parts[2];
        }
    }
    const queries = {
        get(query) {
            need(arguments, 1);
            const parts = readable(this);
            const range = toRange(query, false);
            return enqueue(parts.transaction, this, () => {
                const [entry] = find(...placeOf(parts), range, 1, false, false, true);
                return entry && restore(entry[2]);
            });
        },
        getKey(query) {
            need(arguments, 1);
            const parts = readable(this);
            const range = toRange(query, false);
            return enqueue(parts.transaction, this, () => {
                const [entry] = find(...placeOf(parts), range, 1);
                return entry && fromKey(entry[1]);
            });
        },
        getAll(query, limit) { return getAll(this, query, limit, true, (it) => restore(it[2])); },
        getAllKeys(query, limit) { return getAll(this, query, limit, false, (it) => fromKey(it[1])); },
        getAllRecords(options) {
            return getAll(this, { ...options, [OPTIONS]: true }, undefined, true, (it) => new IDBRecord(secret, it));
        },
        count(query) {
            const parts = readable(this);
            const range = toRange(query);
            return enqueue(parts.transaction, this, () => countEntries(...placeOf(parts), range));
        },
        openCursor(query, direction) { return openCursor(this, query, direction, true); },
        openKeyCursor(query, direction) { return openCursor(this, query, direction, false); },
    };

    const openCursor = (source, query, direction = "next", hasValue) => {
        const { transaction } = readable(source);
        const range = toRange(query);
        direction = checkDirection(direction);
        const state = { source, range, direction, transaction, hasValue, entry: null, isWaiting: true };
        const cursor = hasValue ? new IDBCursorWithValue(secret, state) : new IDBCursor(secret, state);
        state.cursor = cursor;
        state.request = enqueue(transaction, source, () => advanceCursor(state, 1));
        return state.request;
    };
    const advanceCursor = (state, steps, key, primary) => {
        const { source, range, direction, entry: old, hasValue } = state;
        const entry = seek(
            ...placeOf(partsOf(source)), range, direction.startsWith("prev"), direction.endsWith("unique"), steps,
            old?.key, old?.primary, key, primary, hasValue,
        );
        if (!entry) {
            state.entry = null;
            state.isDone = true;
            return null;
        }
        state.entry = { key: entry[0], primary: entry[1] };
        state.key = fromKey(entry[0]);
        state.primaryKey = fromKey(entry[1]);
        state.value = hasValue ? restore(entry[2]) : undefined;
        state.isWaiting = false;
        return state.cursor;
    };

    // Unlike for other requests, whether the transaction is active comes first.
    const checkSource = ({ source, transaction }) => {
        if (transaction.status !== "active") throw error("TransactionInactiveError", "The transaction isn't active");
        readable(source);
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
            checkSource(this.#state);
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
            checkSource(this.#state);
            if (!partsOf(this.#state.source).index || this.#state.direction.endsWith("unique")) {
                throw error("InvalidAccessError", "This only works for some cursors of indexes");
            }
            this.#check();
            [key, primary] = [toKey(key), toKey(primary)];
            const difference = this.#checkKey(key) || compare(primary, this.#state.entry.primary);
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
            const { primary } = entry;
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
            const { primary } = entry;
            const range = { lower: primary, upper: primary, lowerOpen: false, upperOpen: false };
            return enqueue(transaction, this, () => remove(...placeOf({ transaction, store }).slice(0, 3), range));
        }
    }
    const cursorState = IDBCursor.state;
    delete IDBCursor.state;
    class IDBCursorWithValue extends IDBCursor {
        get value() { return cursorState(this).value; }
    }

    const MAX_NUMBER = 2 ** 53;
    const putRecord = (transaction, store, key, value, canReplace) => {
        const place = [transaction.database.id, transaction.id, store.id];
        if (!key) {
            const number = nextNumber(...place);
            if (number === undefined) throw error("ConstraintError", "There are no numbers left");
            key = { type: 1, value: number };
            if (store.keyPath !== null) inject(value, store.keyPath, number);
        }
        const indexKeys = [];
        for (const index of store.active) {
            for (const key of store.keysFor(index, value)) indexKeys.push([index.id, key]);
        }
        const conflict = put(...place, key, prepare(value, []), indexKeys, canReplace);
        if (conflict === true) throw error("ConstraintError", "There is a value with this key already");
        if (conflict !== undefined) {
            const { name } = [...store.active].find(({ id }) => id === conflict);
            throw error("ConstraintError", `The index "${name}" has this key already`);
        }
        return fromKey(key);
    };

    class IDBObjectStore extends Source {
        #parts;
        constructor(key, parts) {
            if (key !== secret) throw illegal();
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
            rename(transaction.database.id, transaction.id, store.id, undefined, name);
            const move = (from, to) => { stores.delete(from); stores.set(to, store); store.name = to; };
            move(old, name);
            // What has been created by the transaction keeps its last name.
            if (store.creator !== transaction) transaction.undo.push(() => move(name, old));
        }
        get keyPath() {
            const { keyPath } = this.#parts.store;
            return Array.isArray(keyPath) ? (this.#parts.keyPath ??= [...keyPath]) : keyPath;
        }
        get indexNames() {
            const { store } = this.#parts;
            return names(store.isDeleted ? [] : store.indexes.keys());
        }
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
            return enqueue(transaction, this, () => remove(transaction.database.id, transaction.id, store.id, range));
        }
        clear() {
            const { transaction, store } = this.#parts;
            if (store.isDeleted) throw error("InvalidStateError", "The store has been deleted");
            checkWritable(transaction);
            return enqueue(transaction, this, () => remove(transaction.database.id, transaction.id, store.id, EVERYTHING));
        }
        index(name) {
            need(arguments, 1);
            const { transaction, store, indexes } = this.#parts;
            if (store.isDeleted || transaction.status === "finished") throw error("InvalidStateError", "The store can't be used");
            const index = store.indexes.get(String(name));
            if (!index) throw error("NotFoundError", `There is no index "${name}"`);
            if (!indexes.has(index)) {
                indexes.set(index, new IDBIndex(secret, { transaction, store, index, objectStore: this }));
            }
            return indexes.get(index);
        }
        createIndex(name, keyPath, options) {
            need(arguments, 2);
            const { transaction, store } = this.#parts;
            name = String(name);
            checkUpgrade(transaction, store.isDeleted);
            if (store.indexes.has(name)) throw error("ConstraintError", `There is an index "${name}" already`);
            keyPath = checkKeyPath(keyPath);
            const [unique, multiEntry] = [!!options?.unique, !!options?.multiEntry];
            if (Array.isArray(keyPath) && multiEntry) {
                throw error("InvalidAccessError", "An index with several paths can't have several entries");
            }
            const place = [transaction.database.id, transaction.id, store.id];
            const id = createIndex(...place, name, JSON.stringify(keyPath), unique, multiEntry);
            const index = { id, name, keyPath, unique, multiEntry, creator: transaction };
            store.indexes.set(name, index);
            transaction.undo.push(() => { index.isDeleted = true; store.indexes.delete(index.name); });
            enqueueStep(transaction, () => {
                store.active.add(index);
                // A few at a time, as the values can be large
                for (let range = EVERYTHING, entries; range; ) {
                    entries = find(...place, undefined, range, 100, false, false, true);
                    for (const [key, , value] of entries) {
                        const keys = store.keysFor(index, restore(value));
                        if (keys.length > 0 && !addIndexKeys(...place, id, key, keys)) {
                            throw error("ConstraintError", `Values have the same key in the index "${name}"`);
                        }
                    }
                    range = entries.length > 0 && { lower: entries.at(-1)[0], lowerOpen: true, upperOpen: true };
                }
            });
            return this.index(name);
        }
        deleteIndex(name) {
            need(arguments, 1);
            const { transaction, store } = this.#parts;
            checkUpgrade(transaction, store.isDeleted);
            const index = store.indexes.get(String(name));
            if (!index) throw error("NotFoundError", `There is no index "${name}"`);
            enqueueStep(transaction, () => {
                dropPart(transaction.database.id, transaction.id, store.id, index.id);
                store.active.delete(index);
            });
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
            rename(transaction.database.id, transaction.id, store.id, index.id, name);
            const move = (from, to) => { store.indexes.delete(from); store.indexes.set(to, index); index.name = to; };
            move(old, name);
            // What has been created by the transaction keeps its last name.
            if (index.creator !== transaction) transaction.undo.push(() => move(name, old));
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
            const id = createStore(this.#state.database.id, upgrade.id, name, JSON.stringify(keyPath), autoIncrement);
            const store = Object.assign(new Store(id, name, keyPath, autoIncrement), { creator: upgrade });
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
            enqueueStep(upgrade, () => dropPart(upgrade.database.id, upgrade.id, store.id));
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
            const ids = [...new Set(scope)].map((name) => stores.get(name).id);
            transaction.id = beginTransaction(state.database.id, state.id, mode === "readwrite" ? 1 : 0, ids);
            const object = new IDBTransaction(secret, transaction);
            afterJobs(() => deactivate(transaction));
            schedule(transaction);
            return object;
        }
        close() { closeDatabase(this.#state); }
    }
    const closeDatabase = (state) => {
        if (state.isClosed) return;
        state.isClosed = true;
        connections.delete(state.id);
        closeConnection(state.database.id, state.id);
        hasChanged();
    };

    // Requests to open or delete a database run one after the other, also those of other documents.
    // `then` gets the number of the database, its version, and a function to let the next one run.
    const takeTurn = (request, name, then) => {
        ensureConnected();
        const [id, turn] = requestTurn(name);
        const finish = () => {
            finishTurn(id, turn);
            hasChanged();
        };
        const start = () => {
            try {
                then(id, versionOf(id), finish);
            } catch (reason) {
                // All data has been removed.
                finish();
                fail(request, reason);
            }
        };
        setTimeout(() => waitFor(() => isTurn(id, turn), start));
    };
    // Calls `then` once nobody uses the database any more.
    const closeOthers = (request, id, oldVersion, newVersion, then) => {
        announce(id, newVersion);
        waitFor(() => usersOf(id) !== 1, () => {
            if (usersOf(id) === 2) fire(request, new IDBVersionChangeEvent("blocked", { oldVersion, newVersion }));
            waitFor(() => usersOf(id) === 0, then);
        });
    };
    const connectTo = (request, id, name, version) => {
        const database = { id, name, stores: readStores(id) };
        const state = { id: openConnection(id), database, version, isClosed: false };
        state.object = new IDBDatabase(secret, state);
        connections.set(state.id, state);
        return state;
    };
    const complete = (request, values, event) => {
        Object.assign(requestState(request), { readyState: "done", error: null, result: undefined }, values);
        fire(request, event);
    };
    const fail = (request, error) => complete(request, { error }, new Event("error", { bubbles: true, cancelable: true }));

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
            takeTurn(request, name, (id, current, finish) => {
                const wanted = version ?? (current || 1);
                if (wanted < current) {
                    finish();
                    fail(request, error("VersionError", `The version of the database is ${current}`));
                } else if (wanted === current) {
                    const { object } = connectTo(request, id, name, wanted);
                    finish();
                    complete(request, { result: object }, new Event("success"));
                } else {
                    closeOthers(request, id, current, wanted, () => {
                        upgrade(connectTo(request, id, name, wanted), request, current, wanted, finish);
                    });
                }
            });
            return request;
        }
        deleteDatabase(name) {
            need(arguments, 1);
            name = String(name);
            const request = new IDBOpenDBRequest(secret);
            takeTurn(request, name, (id, version, finish) => {
                const done = () => {
                    deleteData(id);
                    finish();
                    complete(request, {}, new IDBVersionChangeEvent("success", { oldVersion: version, newVersion: null }));
                };
                if (version === 0) done();
                else closeOthers(request, id, version, null, done);
            });
            return request;
        }
        async databases() {
            ensureConnected();
            return listDatabases().map(([name, version]) => ({ name, version }));
        }
        cmp(first, second) {
            need(arguments, 2);
            return compare(toKey(first), toKey(second));
        }
    }
    const upgrade = (state, request, oldVersion, version, finish) => {
        const { database } = state;
        const transaction = { db: state.object, database, scope: [], mode: "versionchange" };
        transaction.id = beginTransaction(database.id, state.id, 2, []);
        const object = new IDBTransaction(secret, transaction);
        state.upgrade = transaction;
        setVersion(database.id, transaction.id, version);
        transaction.undo.push(() => { state.version = oldVersion; });
        const result = requestState(request);
        Object.assign(result, { readyState: "done", result: state.object, error: null, transaction: object });
        transaction.onFinish = (isComplete) => {
            state.upgrade = null;
            result.transaction = null;
            if (isComplete && !state.isClosed) {
                finish();
                complete(request, { result: state.object }, new Event("success"));
                return;
            }
            closeDatabase(state);
            finish();
            fail(request, error("AbortError", "The upgrade was aborted"));
        };
        let failure;
        const event = new IDBVersionChangeEvent("upgradeneeded", { oldVersion, newVersion: version });
        fire(request, event, (error) => {
            failure = true;
            reportError(error);
        });
        afterJobs(() => {
            deactivate(transaction);
            if (failure) abortTransaction(transaction, error("AbortError", "A handler has thrown an exception"));
            else schedule(transaction);
        });
    };

    finish(IDBRequest, ["success", "error"]);
    finish(IDBOpenDBRequest, ["blocked", "upgradeneeded"]);
    finish(IDBVersionChangeEvent);
    finish(IDBTransaction, ["abort", "complete", "error"]);
    finish(IDBDatabase, ["abort", "close", "error", "versionchange"]);
    for (const constructor of [IDBKeyRange, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBRecord, IDBFactory]) finish(constructor);
    return {
        IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, IDBTransaction, IDBDatabase,
        IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBRecord, IDBFactory, indexedDB: new IDBFactory(secret),
    };
})
