// https://streams.spec.whatwg.org/
//
// Byte streams are treated like others, except that readers can bring their own buffers.
(function () {
    const secret = {};
    const typeError = (message) => new TypeError(message);
    const deferred = () => {
        const result = {};
        result.promise = new Promise((resolve, reject) => { result.resolve = resolve; result.reject = reject; });
        // Nobody has to look at these.
        result.promise.catch(() => {});
        return result;
    };
    const checkStrategy = (strategy = {}, initial = 1) => {
        const size = strategy.size;
        if (size !== undefined && typeof size !== "function") throw typeError("The size has to be a function");
        const highWaterMark = strategy.highWaterMark === undefined ? initial : Number(strategy.highWaterMark);
        if (Number.isNaN(highWaterMark) || highWaterMark < 0) throw new RangeError("Invalid high water mark");
        return { highWaterMark, size: size ? (chunk) => size.call(undefined, chunk) : () => 1 };
    };
    const callOf = (object, name) => {
        const method = object?.[name];
        if (method === undefined) return undefined;
        if (typeof method !== "function") throw typeError(`${name} has to be a function`);
        return (...args) => method.apply(object, args);
    };
    const attempt = (call, ...args) => {
        try { return Promise.resolve(call(...args)); } catch (error) { return Promise.reject(error); }
    };

    class ReadableState {
        constructor(stream) {
            this.stream = stream;
            this.state = "readable";
            this.queue = [];
            this.total = 0;
            this.reader = null;
            this.requests = [];
            this.isDisturbed = false;
            this.isClosing = false;
            this.isStarted = false;
            this.isPulling = false;
            this.pullAgain = false;
        }
        desiredSize() {
            if (this.state === "errored") return null;
            return this.state === "closed" ? 0 : this.highWaterMark - this.total;
        }
        enqueue(chunk) {
            if (this.isClosing || this.state !== "readable") throw typeError("The stream is closed");
            if (this.requests.length > 0) {
                this.requests.shift().resolve({ value: chunk, done: false });
            } else {
                let size;
                try {
                    size = Number(this.size(chunk));
                    if (!(size >= 0) || size === Infinity) throw new RangeError("Invalid size of a chunk");
                } catch (error) {
                    this.error(error);
                    throw error;
                }
                this.queue.push([chunk, size]);
                this.total += size;
            }
            this.pullIfNeeded();
        }
        close() {
            if (this.isClosing || this.state !== "readable") throw typeError("The stream is closed already");
            this.isClosing = true;
            if (this.queue.length === 0) this.finish();
        }
        finish() {
            this.state = "closed";
            this.forget();
            for (const request of this.requests.splice(0)) request.resolve({ value: undefined, done: true });
            this.reader?.closed.resolve();
        }
        error(error) {
            if (this.state !== "readable") return;
            this.state = "errored";
            this.storedError = error;
            this.queue = [];
            this.total = 0;
            this.forget();
            for (const request of this.requests.splice(0)) request.reject(error);
            this.reader?.closed.reject(error);
        }
        forget() { this.pull = this.cancelSource = undefined; }
        pullIfNeeded() {
            const isWanted = this.isStarted && this.state === "readable" && !this.isClosing &&
                (this.requests.length > 0 || this.desiredSize() > 0);
            if (!isWanted || !this.pull) return;
            if (this.isPulling) {
                this.pullAgain = true;
                return;
            }
            this.isPulling = true;
            attempt(this.pull, this.controller).then(() => {
                this.isPulling = false;
                if (this.pullAgain) {
                    this.pullAgain = false;
                    this.pullIfNeeded();
                }
            }, (error) => this.error(error));
        }
        read() {
            this.isDisturbed = true;
            if (this.queue.length > 0) {
                const [value, size] = this.queue.shift();
                this.total = Math.max(0, this.total - size);
                if (this.isClosing && this.queue.length === 0) this.finish();
                else this.pullIfNeeded();
                return Promise.resolve({ value, done: false });
            }
            if (this.state === "closed") return Promise.resolve({ value: undefined, done: true });
            if (this.state === "errored") return Promise.reject(this.storedError);
            const request = deferred();
            this.requests.push(request);
            this.pullIfNeeded();
            return request.promise;
        }
        cancel(reason) {
            this.isDisturbed = true;
            if (this.state === "closed") return Promise.resolve();
            if (this.state === "errored") return Promise.reject(this.storedError);
            const cancel = this.cancelSource;
            this.queue = [];
            this.total = 0;
            this.finish();
            return cancel ? attempt(cancel, reason).then(() => undefined) : Promise.resolve();
        }
    }
    const readables = new WeakMap();
    const stateOf = (stream) => {
        const state = readables.get(stream);
        if (!state) throw typeError("This isn't a ReadableStream");
        return state;
    };

    class ReadableStreamDefaultController {
        #state;
        constructor(key, state) {
            if (key !== secret) throw typeError("Illegal constructor");
            this.#state = state;
        }
        get desiredSize() { return this.#state.desiredSize(); }
        close() { this.#state.close(); }
        enqueue(chunk) { this.#state.enqueue(chunk); }
        error(error) { this.#state.error(error); }
    }
    class ReadableByteStreamController {
        #state;
        constructor(key, state) {
            if (key !== secret) throw typeError("Illegal constructor");
            this.#state = state;
        }
        get desiredSize() { return this.#state.desiredSize(); }
        get byobRequest() { return null; }
        close() { this.#state.close(); }
        enqueue(chunk) {
            if (!ArrayBuffer.isView(chunk)) throw typeError("The chunk has to be a view of a buffer");
            if (chunk.byteLength === 0) throw typeError("The chunk is empty");
            this.#state.enqueue(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength));
        }
        error(error) { this.#state.error(error); }
    }

    const lock = (reader, stream) => {
        const state = stateOf(stream);
        if (state.reader) throw typeError("The stream has a reader already");
        const lock = { state, closed: deferred() };
        state.reader = lock;
        if (state.state === "closed") lock.closed.resolve();
        else if (state.state === "errored") lock.closed.reject(state.storedError);
        return lock;
    };
    const release = (lock) => {
        const { state } = lock;
        if (!state) return;
        const error = typeError("The reader has been released");
        for (const request of state.requests.splice(0)) request.reject(error);
        if (state.state !== "readable") lock.closed = deferred();
        lock.closed.reject(error);
        state.reader = null;
        lock.state = null;
    };
    class ReadableStreamDefaultReader {
        #lock;
        constructor(stream) { this.#lock = lock(this, stream); }
        get closed() { return this.#lock.closed.promise; }
        read() {
            const { state } = this.#lock;
            return state ? state.read() : Promise.reject(typeError("The reader has been released"));
        }
        cancel(reason) {
            const { state } = this.#lock;
            return state ? state.cancel(reason) : Promise.reject(typeError("The reader has been released"));
        }
        releaseLock() { release(this.#lock); }
    }
    class ReadableStreamBYOBReader {
        #lock;
        constructor(stream) {
            if (!stateOf(stream).isByteStream) throw typeError("This isn't a stream of bytes");
            this.#lock = lock(this, stream);
        }
        get closed() { return this.#lock.closed.promise; }
        async read(view) {
            const { state } = this.#lock;
            if (!state) throw typeError("The reader has been released");
            if (!ArrayBuffer.isView(view) || view.byteLength === 0) throw typeError("The view is invalid");
            const { byteOffset, byteLength } = view;
            const buffer = view.buffer.transfer ? view.buffer.transfer() : view.buffer;
            const target = new Uint8Array(buffer, byteOffset, byteLength);
            const size = view.BYTES_PER_ELEMENT ?? 1;
            const Type = view.constructor;
            const { value, done } = await state.read();
            if (done) return { value: new Type(buffer, byteOffset, 0), done };
            const count = Math.min(value.byteLength, target.byteLength);
            target.set(value.subarray(0, count));
            if (count < value.byteLength) {
                // The next one gets the rest.
                const rest = value.subarray(count);
                state.queue.unshift([rest, rest.byteLength]);
                state.total += rest.byteLength;
            }
            return { value: new Type(buffer, byteOffset, Math.floor(count / size)), done: false };
        }
        cancel(reason) {
            const { state } = this.#lock;
            return state ? state.cancel(reason) : Promise.reject(typeError("The reader has been released"));
        }
        releaseLock() { release(this.#lock); }
    }

    const pipeOptions = (options) => {
        const { preventAbort, preventCancel, preventClose, signal } = options ?? {};
        if (signal !== undefined && !(signal instanceof AbortSignal)) throw typeError("Invalid signal");
        return { preventAbort: !!preventAbort, preventCancel: !!preventCancel, preventClose: !!preventClose, signal };
    };
    // https://streams.spec.whatwg.org/#readable-stream-pipe-to
    const pipe = (from, to, { preventAbort, preventCancel, preventClose, signal }) => new Promise((resolve, reject) => {
        const reader = from.getReader();
        const writer = to.getWriter();
        const source = stateOf(from);
        const target = writableOf(to);
        source.isDisturbed = true;
        let isEnding = false;
        let lastWrite = Promise.resolve();
        const settleWrites = async () => {
            for (let write; write !== lastWrite;) {
                write = lastWrite;
                await write;
            }
        };
        const isOpen = () => target.state === "writable" && !target.isClosing;
        // `failure` has the error that this ends with, if there is one.
        const end = async (failure, action) => {
            if (isEnding) return;
            isEnding = true;
            if (isOpen()) await settleWrites();
            try { await action?.(); } catch (error) { failure = { error }; }
            signal?.removeEventListener("abort", abort);
            reader.releaseLock();
            writer.releaseLock();
            if (failure) reject(failure.error);
            else resolve();
        };
        const abort = () => {
            const error = signal.reason;
            end({ error }, () => Promise.all([
                preventAbort || target.state !== "writable" ? undefined : target.abort(error),
                preventCancel || source.state !== "readable" ? undefined : source.cancel(error),
            ]));
        };
        if (signal?.aborted) return abort();
        signal?.addEventListener("abort", abort);

        const onSourceError = (error) => end({ error }, preventAbort ? undefined : () => target.abort(error));
        const onTargetError = (error) => end({ error }, preventCancel ? undefined : () => source.cancel(error));
        const onSourceEnd = () => end(null, preventClose ? undefined : () => {
            if (target.state === "erroring" || target.state === "errored") throw target.storedError;
            if (isOpen()) return target.close();
        });
        if (source.state === "errored") onSourceError(source.storedError);
        else reader.closed.catch(onSourceError);
        if (target.state === "errored") onTargetError(target.storedError);
        else writer.closed.catch(onTargetError);
        if (source.state === "closed") onSourceEnd();
        else reader.closed.then(onSourceEnd, () => {});
        if (target.isClosing || target.state === "closed") onTargetError(typeError("The destination is closed"));

        (async () => {
            while (!isEnding) {
                await writer.ready;
                if (isEnding) return;
                const { value, done } = await reader.read();
                if (done) return;
                lastWrite = target.write(value).catch(() => {});
            }
        })().catch(() => {});
    });

    const asyncIteratorProto = Object.getPrototypeOf(
        Object.getPrototypeOf(async function* () {}).prototype);
    class ReadableStream {
        constructor(source = {}, strategy = {}) {
            if (source === null) throw typeError("The source has to be an object");
            const state = new ReadableState(this);
            readables.set(this, state);
            const start = callOf(source, "start");
            state.pull = callOf(source, "pull");
            state.cancelSource = callOf(source, "cancel");
            if (source.type !== undefined && String(source.type) !== "bytes") throw typeError("Invalid type");
            state.isByteStream = source.type !== undefined;
            const { highWaterMark, size } = checkStrategy(strategy, state.isByteStream ? 0 : 1);
            state.highWaterMark = highWaterMark;
            state.size = state.isByteStream ? (chunk) => chunk.byteLength : size;
            const Controller = state.isByteStream ? ReadableByteStreamController : ReadableStreamDefaultController;
            state.controller = new Controller(secret, state);
            const started = start?.(state.controller);
            Promise.resolve(started).then(() => {
                state.isStarted = true;
                state.pullIfNeeded();
            }, (error) => state.error(error));
        }
        static from(iterable) {
            const method = iterable?.[Symbol.asyncIterator] ?? iterable?.[Symbol.iterator];
            if (typeof method !== "function") throw typeError("The argument can't be iterated over");
            const iterator = method.call(iterable);
            return new ReadableStream({
                async pull(controller) {
                    const { value, done } = await iterator.next();
                    if (done) controller.close();
                    else controller.enqueue(await value);
                },
                async cancel(reason) { await iterator.return?.(reason); },
            }, { highWaterMark: 0 });
        }
        get locked() { return stateOf(this).reader !== null; }
        cancel(reason) {
            const state = stateOf(this);
            if (state.reader) return Promise.reject(typeError("The stream is locked"));
            return state.cancel(reason);
        }
        getReader({ mode } = {}) {
            if (mode === undefined) return new ReadableStreamDefaultReader(this);
            if (String(mode) !== "byob") throw typeError("Invalid mode");
            return new ReadableStreamBYOBReader(this);
        }
        pipeThrough(transform, options) {
            const { readable, writable } = transform ?? {};
            if (!readables.has(readable) || !writables.has(writable)) throw typeError("Invalid transform");
            const checked = pipeOptions(options);
            if (this.locked || writable.locked) throw typeError("The stream is locked");
            pipe(this, writable, checked).catch(() => {});
            return readable;
        }
        pipeTo(destination, options) {
            try {
                stateOf(this);
                if (!writables.has(destination)) throw typeError("The destination isn't a WritableStream");
                const checked = pipeOptions(options);
                if (this.locked || destination.locked) throw typeError("The stream is locked");
                return pipe(this, destination, checked);
            } catch (error) {
                return Promise.reject(error);
            }
        }
        tee() {
            const reader = this.getReader();
            const { isByteStream } = stateOf(this);
            const branches = [];
            const canceled = [null, null];
            const bothCanceled = deferred();
            let isReading = false;
            let readAgain = false;
            const pull = () => {
                if (isReading) {
                    readAgain = true;
                    return Promise.resolve();
                }
                isReading = true;
                reader.read().then(({ value, done }) => {
                    isReading = false;
                    branches.forEach((branch, index) => {
                        if (canceled[index]) return;
                        if (done) branch.close();
                        else branch.enqueue(isByteStream && index === 1 ? value.slice() : value);
                    });
                    if (done && !(canceled[0] && canceled[1])) bothCanceled.resolve();
                    if (readAgain && !done) {
                        readAgain = false;
                        pull();
                    }
                }, () => { isReading = false; });
                return Promise.resolve();
            };
            const make = (index) => new ReadableStream({
                type: isByteStream ? "bytes" : undefined,
                start(controller) { branches[index] = controller; },
                pull,
                cancel(reason) {
                    canceled[index] = [reason];
                    if (canceled[0] && canceled[1]) {
                        bothCanceled.resolve(reader.cancel([canceled[0][0], canceled[1][0]]));
                    }
                    return bothCanceled.promise;
                },
            });
            const streams = [make(0), make(1)];
            reader.closed.catch((error) => {
                for (const branch of branches) branch.error(error);
                bothCanceled.resolve();
            });
            return streams;
        }
        values({ preventCancel = false } = {}) {
            const reader = this.getReader();
            let isDone = false;
            let last = Promise.resolve();
            const queue = (step) => (last = last.then(step, step));
            const iterator = Object.create(asyncIteratorProto);
            iterator.next = () => queue(async () => {
                if (isDone) return { value: undefined, done: true };
                try {
                    const result = await reader.read();
                    if (result.done) {
                        isDone = true;
                        reader.releaseLock();
                    }
                    return result;
                } catch (error) {
                    isDone = true;
                    reader.releaseLock();
                    throw error;
                }
            });
            iterator.return = (value) => queue(async () => {
                if (!isDone) {
                    isDone = true;
                    const cancel = preventCancel ? undefined : reader.cancel(value);
                    reader.releaseLock();
                    await cancel;
                }
                return { value, done: true };
            });
            return iterator;
        }
    }
    Object.defineProperty(ReadableStream.prototype, Symbol.asyncIterator, {
        value: ReadableStream.prototype.values, writable: true, configurable: true,
    });

    class WritableState {
        constructor() {
            this.state = "writable";
            this.queue = [];
            this.total = 0;
            this.isStarted = false;
            this.isWriting = false;
            this.isClosing = false;
            this.current = null;
            this.writer = null;
            this.closed = deferred();
            this.failed = deferred();
            this.abortController = new AbortController();
        }
        desiredSize() {
            if (this.state === "errored" || this.state === "erroring") return null;
            return this.state === "closed" ? 0 : this.highWaterMark - this.total;
        }
        pending() { return [this.current, ...this.queue].filter(Boolean).map(({ promise }) => promise); }
        updateReady() {
            const { writer } = this;
            if (!writer) return;
            const hasPressure = this.state === "writable" && !this.isClosing && this.desiredSize() <= 0;
            if (hasPressure && !writer.isWaiting) {
                writer.ready = deferred();
                writer.isWaiting = true;
            } else if (!hasPressure && writer.isWaiting) {
                writer.isWaiting = false;
                if (this.storedError === undefined) writer.ready.resolve();
                else writer.ready.reject(this.storedError);
            }
        }
        write(chunk) {
            if (this.state === "erroring" || this.state === "errored") return Promise.reject(this.storedError);
            if (this.isClosing || this.state === "closed") return Promise.reject(typeError("The stream is closed"));
            let size = 1;
            try { size = Number(this.size(chunk)); } catch (error) { this.fail(error); }
            if (this.state === "erroring" || this.state === "errored") return Promise.reject(this.storedError);
            const request = { ...deferred(), chunk, size };
            this.queue.push(request);
            this.total += size;
            this.updateReady();
            this.advance();
            return request.promise;
        }
        close() {
            if (this.isClosing || this.state === "closed") return Promise.reject(typeError("The stream is closed"));
            if (this.state === "errored" || this.state === "erroring") return Promise.reject(this.storedError);
            this.isClosing = true;
            const request = { ...deferred(), isClose: true, size: 0 };
            this.queue.push(request);
            this.updateReady();
            this.advance();
            return request.promise;
        }
        advance() {
            if (!this.isStarted || this.current) return;
            if (this.state === "erroring") return this.finishError();
            const request = this.queue.shift();
            if (!request || this.state !== "writable") return;
            this.current = request;
            const call = request.isClose ? this.closeSink : this.writeSink;
            const args = request.isClose ? [] : [request.chunk, this.controller];
            attempt(call ?? (() => {}), ...args).then(() => {
                this.current = null;
                this.total = Math.max(0, this.total - request.size);
                request.resolve();
                if (request.isClose) {
                    this.state = "closed";
                    this.closed.resolve();
                    this.writer?.closed.resolve();
                    this.abortRequest?.resolve();
                    return;
                }
                this.updateReady();
                this.advance();
            }, (error) => {
                this.current = null;
                request.reject(error);
                this.fail(error);
                if (this.state === "erroring") this.finishError();
            });
        }
        fail(error) {
            if (this.state !== "writable") return;
            this.state = "erroring";
            this.storedError = error;
            this.failed.resolve(error);
            this.updateReady();
            if (this.writer && !this.writer.isWaiting) {
                this.writer.ready = deferred();
                this.writer.ready.reject(error);
            }
            if (this.isStarted && !this.current) this.finishError();
        }
        finishError() {
            this.state = "errored";
            for (const request of this.queue.splice(0)) request.reject(this.storedError);
            const finish = () => {
                this.closed.reject(this.storedError);
                this.writer?.closed.reject(this.storedError);
            };
            if (this.abortRequest) {
                attempt(this.abortSink ?? (() => {}), this.abortRequest.reason).then(
                    () => { this.abortRequest.resolve(); finish(); },
                    (error) => { this.abortRequest.reject(error); finish(); });
            } else {
                finish();
            }
        }
        abort(reason) {
            if (this.state === "closed" || this.state === "errored") return Promise.resolve();
            this.abortController.abort(reason);
            if (this.abortRequest) return this.abortRequest.promise;
            this.abortRequest = { ...deferred(), reason };
            const { promise } = this.abortRequest;
            if (this.state === "writable") this.fail(reason);
            return promise;
        }
    }
    const writables = new WeakMap();
    const writableOf = (stream) => {
        const state = writables.get(stream);
        if (!state) throw typeError("This isn't a WritableStream");
        return state;
    };
    class WritableStreamDefaultController {
        #state;
        constructor(key, state) {
            if (key !== secret) throw typeError("Illegal constructor");
            this.#state = state;
        }
        get signal() { return this.#state.abortController.signal; }
        error(error) { this.#state.fail(error); }
    }
    class WritableStreamDefaultWriter {
        #lock;
        constructor(stream) {
            const state = writableOf(stream);
            if (state.writer) throw typeError("The stream has a writer already");
            this.#lock = { state, closed: deferred(), ready: deferred(), isWaiting: true };
            state.writer = this.#lock;
            if (state.state === "closed") this.#lock.closed.resolve();
            if (state.state === "errored" || state.state === "erroring") {
                this.#lock.closed.reject(state.storedError);
            }
            state.updateReady();
        }
        get closed() { return this.#lock.closed.promise; }
        get ready() { return this.#lock.ready.promise; }
        get desiredSize() {
            if (!this.#lock.state) throw typeError("The writer has been released");
            return this.#lock.state.desiredSize();
        }
        #call(name, ...args) {
            const { state } = this.#lock;
            return state ? state[name](...args) : Promise.reject(typeError("The writer has been released"));
        }
        write(chunk) { return this.#call("write", chunk); }
        close() { return this.#call("close"); }
        abort(reason) { return this.#call("abort", reason); }
        releaseLock() {
            const { state } = this.#lock;
            if (!state) return;
            const error = typeError("The writer has been released");
            this.#lock.closed.reject(error);
            this.#lock.ready.reject(error);
            state.writer = null;
            this.#lock.state = null;
        }
    }
    class WritableStream {
        constructor(sink = {}, strategy = {}) {
            if (sink === null) throw typeError("The sink has to be an object");
            if (sink.type !== undefined) throw new RangeError("Invalid type");
            const state = new WritableState();
            writables.set(this, state);
            const start = callOf(sink, "start");
            state.writeSink = callOf(sink, "write");
            state.closeSink = callOf(sink, "close");
            state.abortSink = callOf(sink, "abort");
            Object.assign(state, checkStrategy(strategy));
            state.controller = new WritableStreamDefaultController(secret, state);
            const started = start?.(state.controller);
            Promise.resolve(started).then(() => {
                state.isStarted = true;
                state.advance();
            }, (error) => {
                state.isStarted = true;
                if (state.state === "writable") state.fail(error);
                else state.advance();
            });
        }
        get locked() { return writableOf(this).writer !== null; }
        abort(reason) {
            const state = writableOf(this);
            return state.writer ? Promise.reject(typeError("The stream is locked")) : state.abort(reason);
        }
        close() {
            const state = writableOf(this);
            return state.writer ? Promise.reject(typeError("The stream is locked")) : state.close();
        }
        getWriter() { return new WritableStreamDefaultWriter(this); }
    }

    class TransformStreamDefaultController {
        #parts;
        constructor(key, parts) {
            if (key !== secret) throw typeError("Illegal constructor");
            this.#parts = parts;
        }
        get desiredSize() { return this.#parts.readable.desiredSize(); }
        enqueue(chunk) { this.#parts.readable.enqueue(chunk); }
        error(error) {
            this.#parts.readable.error(error);
            this.#parts.writable.fail(error);
        }
        terminate() {
            const { readable, writable } = this.#parts;
            if (readable.state === "readable" && !readable.isClosing) readable.close();
            writable.fail(typeError("The stream has been terminated"));
        }
    }
    class TransformStream {
        #readable;
        #writable;
        constructor(transformer = {}, writableStrategy, readableStrategy = { highWaterMark: 0 }) {
            const start = callOf(transformer, "start");
            const transform = callOf(transformer, "transform") ?? ((chunk, controller) => controller.enqueue(chunk));
            const flush = callOf(transformer, "flush");
            const cancel = callOf(transformer, "cancel");
            const parts = {};
            const controller = new TransformStreamDefaultController(secret, parts);
            const started = deferred();
            // Writes wait until someone reads.
            let room = deferred();
            this.#readable = new ReadableStream({
                start: () => started.promise,
                pull() { room.resolve(); },
                async cancel(reason) {
                    parts.writable.fail(reason);
                    room.resolve();
                    await cancel?.(reason);
                },
            }, readableStrategy);
            parts.readable = stateOf(this.#readable);
            this.#writable = new WritableStream({
                start: () => started.promise,
                async write(chunk) {
                    if (parts.readable.desiredSize() <= 0 && parts.readable.requests.length === 0) {
                        room = deferred();
                        parts.readable.pullIfNeeded();
                        await room.promise;
                        if (parts.writable.state !== "writable") throw parts.writable.storedError;
                    }
                    try { await transform(chunk, controller); } catch (error) {
                        parts.readable.error(error);
                        throw error;
                    }
                },
                async close() {
                    try { await flush?.(controller); } catch (error) {
                        parts.readable.error(error);
                        throw error;
                    }
                    const { readable } = parts;
                    if (readable.state === "errored") throw readable.storedError;
                    if (readable.state === "readable" && !readable.isClosing) readable.close();
                },
                async abort(reason) {
                    parts.readable.error(reason);
                    await cancel?.(reason);
                },
            }, writableStrategy);
            parts.writable = writables.get(this.#writable);
            parts.writable.failed.promise.then(() => room.resolve());
            try { started.resolve(start?.(controller)); } catch (error) {
                started.reject(error);
                throw error;
            }
        }
        get readable() { return this.#readable; }
        get writable() { return this.#writable; }
    }

    class ByteLengthQueuingStrategy {
        #mark;
        constructor({ highWaterMark }) { this.#mark = Number(highWaterMark); }
        get highWaterMark() { return this.#mark; }
        get size() { return (chunk) => chunk.byteLength; }
    }
    class CountQueuingStrategy {
        #mark;
        constructor({ highWaterMark }) { this.#mark = Number(highWaterMark); }
        get highWaterMark() { return this.#mark; }
        get size() { return () => 1; }
    }

    // https://encoding.spec.whatwg.org/#interface-textdecoderstream
    class TextDecoderStream {
        #decoder;
        #transform;
        constructor(label = "utf-8", options = {}) {
            this.#decoder = new TextDecoder(label, options);
            this.#transform = new TransformStream({
                transform: (chunk, controller) => {
                    const text = this.#decoder.decode(chunk, { stream: true });
                    if (text) controller.enqueue(text);
                },
                flush: (controller) => {
                    const text = this.#decoder.decode();
                    if (text) controller.enqueue(text);
                },
            });
        }
        get encoding() { return this.#decoder.encoding; }
        get fatal() { return this.#decoder.fatal; }
        get ignoreBOM() { return this.#decoder.ignoreBOM; }
        get readable() { return this.#transform.readable; }
        get writable() { return this.#transform.writable; }
    }
    class TextEncoderStream {
        #transform;
        #half = "";
        constructor() {
            const encoder = new TextEncoder();
            this.#transform = new TransformStream({
                transform: (chunk, controller) => {
                    let text = this.#half + String(chunk);
                    this.#half = "";
                    // The other half of a character may be in the next chunk.
                    const last = text.charCodeAt(text.length - 1);
                    if (last >= 0xd800 && last < 0xdc00) {
                        this.#half = text.slice(-1);
                        text = text.slice(0, -1);
                    }
                    if (text) controller.enqueue(encoder.encode(text));
                },
                flush: (controller) => {
                    if (this.#half) controller.enqueue(encoder.encode("\ufffd"));
                },
            });
        }
        get encoding() { return "utf-8"; }
        get readable() { return this.#transform.readable; }
        get writable() { return this.#transform.writable; }
    }
    const interfaces = {
        ReadableStream, ReadableStreamDefaultReader, ReadableStreamBYOBReader,
        ReadableStreamDefaultController, ReadableByteStreamController,
        WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController,
        TransformStream, TransformStreamDefaultController,
        ByteLengthQueuingStrategy, CountQueuingStrategy, TextDecoderStream, TextEncoderStream,
    };
    for (const [name, { prototype }] of Object.entries(interfaces)) {
        for (const key of Object.getOwnPropertyNames(prototype)) {
            if (key !== "constructor") Object.defineProperty(prototype, key, { enumerable: true });
        }
        Object.defineProperty(prototype, Symbol.toStringTag, { value: name, configurable: true });
    }

    // For bodies: `isUsed` is whether somebody has read from the stream or is about to.
    const streamOfBytes = {
        make: (source) => new ReadableStream({ type: "bytes", ...source }),
        is: (value) => readables.has(value),
        isUsed: (stream) => stateOf(stream).isDisturbed,
        isLocked: (stream) => stateOf(stream).reader !== null,
    };
    const bytesOfStream = async (stream) => {
        const reader = stream.getReader();
        const chunks = [];
        let length = 0;
        for (;;) {
            const { value, done } = await reader.read();
            if (done) break;
            if (!(value instanceof Uint8Array)) throw typeError("The stream has something else than bytes");
            chunks.push(value);
            length += value.byteLength;
        }
        if (chunks.length === 1 && chunks[0].byteLength === chunks[0].buffer.byteLength) return chunks[0];
        const bytes = new Uint8Array(length);
        let offset = 0;
        for (const chunk of chunks) {
            bytes.set(chunk, offset);
            offset += chunk.byteLength;
        }
        return bytes;
    };
    return { ...interfaces, streamOfBytes, bytesOfStream };
})
