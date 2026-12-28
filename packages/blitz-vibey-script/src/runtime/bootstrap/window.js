    if (typeof globalThis.performance !== "object") {
        const timeOrigin = Date.now();
        globalThis.performance = {
            timeOrigin,
            now: __blitz_now,
            toJSON() {
                return { timeOrigin };
            },
        };
    }

    if (typeof globalThis.queueMicrotask !== "function") {
        globalThis.queueMicrotask = function (callback) {
            Promise.resolve().then(callback);
        };
    }
