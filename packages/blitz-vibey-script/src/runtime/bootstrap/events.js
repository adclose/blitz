    // Constructors of events, for scripts to dispatch their own. Native events get the
    // prototypes of these too.
    {
        const createEvent = globalThis.__blitz_create_event;
        const resetEvent = globalThis.__blitz_init_event;
        delete globalThis.__blitz_create_event;
        const markEvent = globalThis.__blitz_mark_event;
        delete globalThis.__blitz_init_event;
        delete globalThis.__blitz_mark_event;

        const set = (event, name, value) =>
            Object.defineProperty(event, name, {
                value,
                writable: true,
                enumerable: true,
                configurable: true,
            });

        // `members` are the members of the init dictionary, with their default values
        const defineEvent = (name, parent, members, proto = {}) => {
            const defaults = { ...parent?.defaults, ...members };
            const constructor = function (type, init) {
                if (!new.target) {
                    throw new TypeError(`Please use the 'new' operator to construct a ${name}`);
                }
                if (arguments.length === 0) {
                    throw new TypeError(`${name} constructor requires a type`);
                }
                init ??= {};
                if (typeof init !== "object" && typeof init !== "function") {
                    throw new TypeError(`The options of a ${name} have to be an object`);
                }
                const event = createEvent(String(type), !!init.bubbles, !!init.cancelable);
                set(event, "composed", !!init.composed);
                for (const [member, value] of Object.entries(defaults)) {
                    const given = init[member];
                    if (member === "view" && given != null && given.window !== given) {
                        throw new TypeError("The view isn't a window");
                    }
                    set(event, member, given === undefined ? value : given);
                }
                return Object.setPrototypeOf(event, new.target.prototype);
            };
            Object.defineProperty(constructor, "name", { value: name, configurable: true });
            constructor.prototype = proto;
            Object.defineProperty(proto, "constructor", {
                value: constructor,
                writable: true,
                configurable: true,
            });
            if (parent) {
                Object.setPrototypeOf(proto, parent.constructor.prototype);
                Object.setPrototypeOf(constructor, parent.constructor);
            }
            globalThis[name] = constructor;
            return { constructor, defaults };
        };

        const eventProto = Object.getPrototypeOf(createEvent("", false, false));
        const event = defineEvent("Event", null, {}, eventProto);
        const phases = { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 };
        Object.assign(eventProto, phases);
        Object.assign(event.constructor, phases);
        const initialize = (event, args, members) => {
            if (args.length === 0) throw new TypeError("The type of the event is missing");
            const [type, bubbles, cancelable] = args;
            if (!resetEvent(event, !!cancelable)) return;
            set(event, "type", String(type));
            set(event, "bubbles", !!bubbles);
            set(event, "cancelable", !!cancelable);
            set(event, "isTrusted", false);
            set(event, "target", null);
            members.forEach(([name, value], index) => {
                const given = args[index + 3];
                const convert = { number: (it) => Number(it) | 0, string: String, boolean: Boolean }[typeof value];
                set(event, name, given === undefined ? value : convert ? convert(given) : given);
            });
        };
        // `initMouseEvent()` and so on, with the members after `cancelable`
        const defineInit = ({ constructor: { prototype } }, name, members) => {
            const method = { [name](...args) { initialize(this, args, members); } }[name];
            Object.defineProperty(prototype, name, { value: method, writable: true, configurable: true });
        };
        eventProto.initEvent = function (type, bubbles = false, cancelable = false) {
            if (arguments.length === 0) throw new TypeError("The type of the event is missing");
            if (!resetEvent(this, !!cancelable)) return;
            set(this, "type", String(type));
            set(this, "bubbles", !!bubbles);
            set(this, "cancelable", !!cancelable);
        };
        Object.defineProperty(eventProto, "returnValue", {
            configurable: true,
            get() {
                return !this.defaultPrevented;
            },
            set(value) {
                if (!value) this.preventDefault();
            },
        });
        const custom = defineEvent("CustomEvent", event, { detail: null });
        defineInit(custom, "initCustomEvent", [["detail", null]]);
        const ui = defineEvent("UIEvent", event, { view: null, detail: 0 });
        const uiMembers = [["view", null], ["detail", 0]];
        defineInit(ui, "initUIEvent", uiMembers);
        const modifiers = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
        const mouse = defineEvent("MouseEvent", ui, {
            ...modifiers, screenX: 0, screenY: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0,
            offsetX: 0, offsetY: 0, button: 0, buttons: 0, relatedTarget: null,
            movementX: 0, movementY: 0,
        });
        Object.defineProperty(mouse.constructor.prototype, "which", {
            configurable: true, enumerable: true, get() { return this.button + 1; },
        });
        const flags = ["ctrlKey", "altKey", "shiftKey", "metaKey"].map((name) => [name, false]);
        defineInit(mouse, "initMouseEvent", [
            ...uiMembers, ["screenX", 0], ["screenY", 0], ["clientX", 0], ["clientY", 0],
            ...flags, ["button", 0], ["relatedTarget", null],
        ]);
        defineEvent("PointerEvent", mouse, {
            pointerId: 0, width: 1, height: 1, pressure: 0, tangentialPressure: 0, tiltX: 0,
            tiltY: 0, twist: 0, pointerType: "", isPrimary: false,
        });
        defineEvent("WheelEvent", mouse, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
        defineEvent("DragEvent", mouse, { dataTransfer: null });
        const keyboard = defineEvent("KeyboardEvent", ui, {
            ...modifiers, key: "", code: "", location: 0, repeat: false, isComposing: false,
            keyCode: 0, charCode: 0, which: 0,
        });
        defineInit(keyboard, "initKeyboardEvent", [["view", null], ["key", ""], ["location", 0], ...flags]);
        const keyLocations = {
            DOM_KEY_LOCATION_STANDARD: 0, DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2,
            DOM_KEY_LOCATION_NUMPAD: 3,
        };
        Object.assign(keyboard.constructor, keyLocations);
        Object.assign(keyboard.constructor.prototype, keyLocations);
        defineEvent("InputEvent", ui, {
            data: null, inputType: "", isComposing: false, dataTransfer: null,
        });
        const composition = defineEvent("CompositionEvent", ui, { data: "" });
        defineInit(composition, "initCompositionEvent", [["view", null], ["data", ""]]);
        const text = defineEvent("TextEvent", ui, { data: "" });
        defineInit(text, "initTextEvent", [["view", null], ["data", "undefined"]]);
        const beforeUnload = defineEvent("BeforeUnloadEvent", event, {});
        const returnValues = new WeakMap();
        Object.defineProperty(beforeUnload.constructor.prototype, "returnValue", {
            configurable: true, enumerable: true,
            get() { return returnValues.get(this) ?? ""; },
            set(value) {
                returnValues.set(this, String(value));
                this.preventDefault();
            },
        });
        defineEvent("FocusEvent", ui, { relatedTarget: null });
        defineEvent("TouchEvent", ui, {
            ...modifiers, touches: [], targetTouches: [], changedTouches: [],
        });
        defineEvent("SubmitEvent", event, { submitter: null });
        defineEvent("AnimationEvent", event, {
            animationName: "", elapsedTime: 0, pseudoElement: "",
        });
        defineEvent("TransitionEvent", event, {
            propertyName: "", elapsedTime: 0, pseudoElement: "",
        });
        defineEvent("AnimationPlaybackEvent", event, { currentTime: null, timelineTime: null });
        defineEvent("ClipboardEvent", event, { clipboardData: null });
        defineEvent("ErrorEvent", event, {
            message: "", filename: "", lineno: 0, colno: 0, error: undefined,
        });
        const message = defineEvent("MessageEvent", event, {
            data: null, origin: "", lastEventId: "", source: null, ports: [],
        });
        defineInit(message, "initMessageEvent", [
            ["data", null], ["origin", ""], ["lastEventId", ""], ["source", null], ["ports", []],
        ]);
        defineEvent("CloseEvent", event, { wasClean: false, code: 0, reason: "" });
        defineEvent("PopStateEvent", event, { state: null });
        const storage = defineEvent("StorageEvent", event, {
            key: null, oldValue: null, newValue: null, url: "", storageArea: null,
        });
        defineInit(storage, "initStorageEvent", [
            ["key", null], ["oldValue", null], ["newValue", null], ["url", ""], ["storageArea", null],
        ]);
        defineEvent("HashChangeEvent", event, { oldURL: "", newURL: "" });
        defineEvent("SecurityPolicyViolationEvent", event, {
            documentURI: "", referrer: "", blockedURI: "", violatedDirective: "", effectiveDirective: "",
            originalPolicy: "", sourceFile: "", sample: "", disposition: "enforce", statusCode: 0,
            lineNumber: 0, columnNumber: 0,
        });
        defineEvent("PromiseRejectionEvent", event, { promise: null, reason: undefined });
        defineEvent("ToggleEvent", event, { oldState: "", newState: "" });
        defineEvent("MediaQueryListEvent", event, { media: "", matches: false });
        defineEvent("ProgressEvent", event, { lengthComputable: false, loaded: 0, total: 0 });

        Object.getPrototypeOf(document).createEvent = function (name) {
            const names = {
                event: "Event", events: "Event", htmlevents: "Event", svgevents: "Event",
                customevent: "CustomEvent", uievent: "UIEvent", uievents: "UIEvent",
                mouseevent: "MouseEvent", mouseevents: "MouseEvent", focusevent: "FocusEvent",
                keyboardevent: "KeyboardEvent", messageevent: "MessageEvent",
                beforeunloadevent: "BeforeUnloadEvent", compositionevent: "CompositionEvent",
                dragevent: "DragEvent", hashchangeevent: "HashChangeEvent",
                storageevent: "StorageEvent", textevent: "TextEvent",
            };
            const constructor = globalThis[names[String(name).toLowerCase()]];
            if (!constructor) throw new DOMException("Unknown event interface", "NotSupportedError");
            const created = new constructor("");
            markEvent(created, true);
            return created;
        };

        // Targets that aren't nodes. Nodes and the window have native implementations.
        const listenersOf = new WeakMap();
        const captureOf = (options) =>
            typeof options === "object" && options !== null ? !!options.capture : !!options;
        const checkCallback = (callback) => {
            if (callback != null && typeof callback !== "function" && typeof callback !== "object") {
                throw new TypeError("The callback is neither a function nor an object");
            }
        };
        const signalOf = (options) => {
            const signal = options?.signal;
            if (signal !== undefined && !(signal instanceof AbortSignal)) {
                throw new TypeError("The signal isn't an AbortSignal");
            }
            return signal;
        };
        globalThis.EventTarget = class EventTarget {
            constructor() {
                listenersOf.set(this, []);
            }
            addEventListener(type, callback, options) {
                checkCallback(callback);
                type = String(type);
                const capture = captureOf(options);
                const once = !!options?.once;
                const passive = !!options?.passive;
                const signal = signalOf(options);
                if (callback == null || signal?.aborted) return;
                const listeners = listenersOf.get(this);
                const exists = listeners.some((listener) =>
                    listener.type === type && listener.callback === callback &&
                    listener.capture === capture);
                if (exists) return;
                listeners.push({ type, callback, capture, once, passive });
                signal?.addEventListener("abort", () => {
                    this.removeEventListener(type, callback, options);
                });
            }
            removeEventListener(type, callback, options) {
                const capture = captureOf(options);
                const listeners = listenersOf.get(this);
                const index = listeners.findIndex((listener) =>
                    listener.type === String(type) && listener.callback === callback &&
                    listener.capture === capture);
                if (index >= 0) listeners.splice(index, 1);
            }
            dispatchEvent(event) { return dispatchAlong([this], event); }
        };
        // Dispatch `event` to the first target. The others are its parents, which the event also
        // passes on the way down, and on the way up if it bubbles.
        dispatchAlong = (path, event, onError = reportError) => {
            const [target] = path;
            let isStoppedNow = false;
            const { stopImmediatePropagation } = event;
            set(event, "target", target);
            set(event, "stopImmediatePropagation", function () {
                isStoppedNow = true;
                stopImmediatePropagation.call(this);
            });
            const visit = (current, phase, capture) => {
                set(event, "currentTarget", current);
                set(event, "eventPhase", phase);
                const call = (callback) => {
                    try {
                        if (typeof callback === "function") return callback.call(current, event);
                        const { handleEvent } = callback;
                        if (typeof handleEvent !== "function") {
                            throw new TypeError("handleEvent isn't a function");
                        }
                        handleEvent.call(callback, event);
                    } catch (error) {
                        onError(error);
                    }
                };
                const listeners = listenersOf.get(current);
                for (const listener of [...listeners]) {
                    if (listener.type !== event.type || listener.capture !== capture || !listeners.includes(listener)) continue;
                    if (listener.once) listeners.splice(listeners.indexOf(listener), 1);
                    if (listener.passive) set(event, "preventDefault", () => {});
                    call(listener.callback);
                    if (listener.passive) delete event.preventDefault;
                    if (isStoppedNow) return;
                }
                const handler = capture ? null : current[`on${event.type}`];
                if (typeof handler === "function") call(handler);
            };
            for (let i = path.length - 1; i >= 0 && !event.cancelBubble; i--) visit(path[i], i === 0 ? 2 : 1, true);
            for (let i = 0; i < path.length && !event.cancelBubble; i++) {
                if (i === 0 || event.bubbles) visit(path[i], i === 0 ? 2 : 3, false);
            }
            delete event.stopImmediatePropagation;
            markEvent(event, false);
            set(event, "currentTarget", null);
            set(event, "eventPhase", 0);
            return !event.defaultPrevented;
        };
        if (typeof globalThis.reportError !== "function") {
            // Timers report what is thrown in them.
            globalThis.reportError = (error) => {
                setTimeout(() => { throw error; });
            };
        }
        Object.setPrototypeOf(Node.prototype, EventTarget.prototype);
        Object.setPrototypeOf(Node, EventTarget);

        // Listeners of nodes and of the window that are removed by an `AbortSignal`
        for (const target of [Node.prototype, globalThis]) {
            const add = target.addEventListener;
            const remove = target.removeEventListener;
            target.addEventListener = function (type, callback, options) {
                checkCallback(callback);
                const signal = signalOf(options);
                if (signal?.aborted) return;
                add.call(this, type, callback, options);
                signal?.addEventListener("abort", () => {
                    remove.call(this, type, callback, options);
                });
            };
        }
        // Nodes and the window have these from `EventTarget`, where scripts replace or borrow them.
        for (const name of ["addEventListener", "removeEventListener", "dispatchEvent"]) {
            const { [name]: ofTarget } = EventTarget.prototype;
            const { [name]: ofNode } = Node.prototype;
            const { [name]: ofWindow } = globalThis;
            Object.defineProperty(EventTarget.prototype, name, {
                writable: true, configurable: true, enumerable: true,
                value: {
                    [name](...args) {
                        if (listenersOf.has(this)) return ofTarget.apply(this, args);
                        if (this == null || this === globalThis) return ofWindow.apply(globalThis, args);
                        return ofNode.apply(this, args);
                    },
                }[name],
            });
            delete Node.prototype[name];
        }

        if (typeof globalThis.AbortController === "undefined") {
            const secret = {};
            globalThis.AbortSignal = class AbortSignal extends EventTarget {
                constructor(key) {
                    if (key !== secret) throw new TypeError("Illegal constructor");
                    super();
                    this.aborted = false;
                    this.reason = undefined;
                    this.onabort = null;
                }
                throwIfAborted() {
                    if (this.aborted) throw this.reason;
                }
                static abort(reason) {
                    const controller = new AbortController();
                    controller.abort(reason);
                    return controller.signal;
                }
                static timeout(milliseconds) {
                    const controller = new AbortController();
                    const reason = new DOMException("The operation timed out.", "TimeoutError");
                    setTimeout(() => controller.abort(reason), milliseconds);
                    return controller.signal;
                }
                static any(signals) {
                    const controller = new AbortController();
                    for (const signal of signals) {
                        if (signal.aborted) {
                            controller.abort(signal.reason);
                            break;
                        }
                        signal.addEventListener("abort", () => controller.abort(signal.reason));
                    }
                    return controller.signal;
                }
            };
            globalThis.AbortController = class AbortController {
                constructor() {
                    this.signal = new AbortSignal(secret);
                }
                abort(reason) {
                    const signal = this.signal;
                    if (signal.aborted) return;
                    signal.aborted = true;
                    signal.reason = reason === undefined
                        ? new DOMException("The operation was aborted.", "AbortError")
                        : reason;
                    signal.dispatchEvent(new Event("abort"));
                }
            };
        }

        {
            const htmlProto = HTMLElement.prototype;
            const dialogProto = HTMLDialogElement.prototype;
            // Popovers and dialogs
            const setPopoverOpen = htmlProto.__setPopoverOpen;
            const showDialog = dialogProto.__showDialog;
            delete htmlProto.__setPopoverOpen;
            delete dialogProto.__showDialog;
            const checkPopover = (el) => {
                if (el.popover === null) {
                    throw new DOMException("The element is not a popover", "NotSupportedError");
                }
            };
            Object.defineProperty(htmlProto, "popover", {
                configurable: true,
                get() {
                    const value = this.getAttribute("popover")?.toLowerCase();
                    if (value === undefined) return null;
                    return { "": "auto", auto: "auto", hint: "hint" }[value] ?? "manual";
                },
                set(value) {
                    if (value === null || value === undefined) this.removeAttribute("popover");
                    else this.setAttribute("popover", value);
                },
            });
            htmlProto.showPopover = function (options) {
                checkPopover(this);
                if (!this.isConnected) {
                    throw new DOMException("The popover is not connected", "InvalidStateError");
                }
                if (this.matches(":popover-open")) return;
                const event = new ToggleEvent("beforetoggle", {
                    cancelable: true, oldState: "closed", newState: "open",
                });
                if (this.dispatchEvent(event)) setPopoverOpen.call(this, true, options?.source);
            };
            htmlProto.hidePopover = function () {
                checkPopover(this);
                if (!this.matches(":popover-open")) return;
                this.dispatchEvent(new ToggleEvent("beforetoggle", {
                    oldState: "open", newState: "closed",
                }));
                setPopoverOpen.call(this, false);
            };
            htmlProto.togglePopover = function (options) {
                const force = typeof options === "object" ? options?.force : options;
                const isOpen = this.matches(":popover-open");
                if (isOpen && force !== true) this.hidePopover();
                else if (!isOpen && force !== false) this.showPopover(options);
                return this.matches(":popover-open");
            };
            dialogProto.show = function () {
                showDialog.call(this, false);
            };
            dialogProto.showModal = function () {
                if (this.hasAttribute("open")) {
                    if (this.matches(":modal")) return;
                    throw new DOMException("The dialog is already open", "InvalidStateError");
                }
                if (!this.isConnected) {
                    throw new DOMException("The dialog is not connected", "InvalidStateError");
                }
                showDialog.call(this, true);
            };
            dialogProto.requestClose = function (value) {
                if (!this.hasAttribute("open")) return;
                if (this.dispatchEvent(new Event("cancel", { cancelable: true }))) {
                    this.close(value);
                }
            };
            for (const proto of [dialogProto, HTMLDetailsElement.prototype]) Object.defineProperty(proto, "open", {
                configurable: true,
                get() {
                    return this.hasAttribute("open");
                },
                set(value) {
                    this.toggleAttribute("open", Boolean(value));
                },
            });

            htmlProto.click = function () {
                if (this.disabled) return;
                this.dispatchEvent(new PointerEvent("click", {
                    bubbles: true, cancelable: true, composed: true, view: window,
                }));
            };
        }
    }
