    // Forms and their controls: https://html.spec.whatwg.org/multipage/forms.html
    let controlsOf;
    {
        const [optionsOf, selectedOptionsOf, setSelectedIndex, isSelected, setSelected, gauge,
            submit, reset, showValidity] = __blitz_forms;
        const fail = (name, message) => { throw new DOMException(message, name); };
        const listed = "button, fieldset, input, object, output, select, textarea";
        const labelable = "button, input:not([type=hidden i]), meter, output, progress, select, textarea";

        // Custom elements can be controls, too. Those that aren't upgraded yet have no form.
        const withCustom = (selector) => formAssociatedNames ? `${selector}, ${formAssociatedNames}` : selector;
        const isCustom = (element) => formAssociatedNames !== "" && isFormAssociated(element);
        const formOf = (control) => isCustom(control) ? internalsFormOf(control) : control.form;
        controlsOf = (form) => {
            const root = form.id || hasOuterControls(form) ? form.getRootNode() : form;
            return Array.prototype.filter.call(root.querySelectorAll(withCustom(listed)), (control) =>
                formOf(control) === form && control.type !== "image");
        };
        const formElements = (form) =>
            liveListOf(form, "elements", HTMLFormControlsCollection, () => controlsOf(form));

        const validate = (form) => form.noValidate || form.reportValidity();
        defineProperties(["HTMLFormElement"], {
            get elements() { return formElements(this); },
            get length() { return formElements(this).length; },
            get action() {
                const action = this.getAttribute("action");
                if (!action) return this.ownerDocument.URL;
                try { return new URL(action, this.baseURI).href; } catch { return action; }
            },
            set action(value) { this.setAttribute("action", value); },
            submit() { submit(this); },
            requestSubmit(submitter = null) {
                if (submitter !== null) {
                    if (!(submitter instanceof HTMLElement) || !["submit", "image"].includes(submitter.type)) {
                        throw new TypeError("It has to be a submit button");
                    }
                    if (submitter.form !== this) fail("NotFoundError", "The button is of another form");
                }
                if (!this.isConnected) return;
                if (!submitter?.formNoValidate && !this.noValidate) {
                    showValidity(this);
                    if (!validate(this)) return;
                }
                const event = new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter });
                if (this.dispatchEvent(event)) submit(this, submitter ?? this);
            },
            reset() {
                if (this.dispatchEvent(new Event("reset", { bubbles: true, cancelable: true }))) reset(this);
            },
            [Symbol.iterator]() { return formElements(this)[Symbol.iterator](); },
        });
        // Controls by their names and positions. Only what a form doesn't have itself gets here.
        const isIndex = (key) => /^(0|[1-9]\d*)$/.test(key);
        const controlNamed = (form, key) => {
            if (typeof key !== "string" || !(form instanceof HTMLFormElement)) return undefined;
            if (isIndex(key)) return formElements(form)[key];
            const control = formElements(form).namedItem(key);
            if (control) return control;
            return Array.prototype.find.call(form.querySelectorAll("img"), (image) =>
                image.id === key || image.name === key);
        };
        Object.setPrototypeOf(HTMLFormElement.prototype, new Proxy(Object.create(HTMLElement.prototype), {
            get(target, key, form) {
                if (key in target) return Reflect.get(target, key, form);
                return controlNamed(form, key);
            },
        }));

        defineProperties(["HTMLFieldSetElement"], {
            get type() { return "fieldset"; },
            get elements() {
                return liveListOf(this, "elements", HTMLCollection, () =>
                    Array.prototype.filter.call(this.querySelectorAll(withCustom(listed)), (element) =>
                        isCustom(element) || element.matches(listed)));
            },
        });
        defineProperties([
            "HTMLInputElement", "HTMLButtonElement", "HTMLSelectElement", "HTMLTextAreaElement",
            "HTMLOutputElement", "HTMLMeterElement", "HTMLProgressElement",
        ], {
            get labels() {
                if (!this.matches(labelable)) return null;
                return liveListOf(this, "labels", NodeList, () =>
                    Array.prototype.filter.call(this.getRootNode().querySelectorAll?.("label") ?? [],
                        (label) => label.control === this));
            },
        });
        defineProperties(["HTMLLabelElement"], {
            get control() {
                const id = this.getAttribute("for");
                const isLabelable = (element) => element.matches(labelable) || isCustom(element);
                if (id === null) {
                    return Array.prototype.find.call(this.querySelectorAll("*"), isLabelable) ?? null;
                }
                const element = this.getRootNode().getElementById?.(id);
                return element && isLabelable(element) ? element : null;
            },
            get form() { return this.control ? formOf(this.control) ?? null : null; },
        });
        defineProperties(["HTMLLegendElement"], {
            get form() { return this.parentElement?.localName === "fieldset" ? this.parentElement.form : null; },
        });

        // `<select>` and `<option>`
        defineProperties(["HTMLSelectElement"], {
            get options() {
                return liveListOf(this, "options", HTMLOptionsCollection, () => optionsOf(this));
            },
            // What is selected changes without the document changing.
            get selectedOptions() {
                const list = liveListOf(this, "selectedOptions", HTMLCollection, () => selectedOptionsOf(this));
                refreshList(list);
                return list;
            },
            get selectedIndex() {
                const [first] = selectedOptionsOf(this);
                return first ? optionsOf(this).indexOf(first) : -1;
            },
            set selectedIndex(index) { setSelectedIndex(this, index); },
            get length() { return optionsOf(this).length; },
            set length(length) {
                length = length >>> 0;
                const options = optionsOf(this);
                for (const option of options.slice(length)) option.remove();
                if (length > 100000) return;
                const added = this.ownerDocument.createDocumentFragment();
                for (let i = options.length; i < length; i++) {
                    added.append(this.ownerDocument.createElement("option"));
                }
                if (length > options.length) this.append(added);
            },
            get type() { return this.multiple ? "select-multiple" : "select-one"; },
            item(index) { return this.options.item(index); },
            namedItem(name) { return this.options.namedItem(name); },
            add(option, before = null) {
                if (!(option instanceof HTMLOptionElement || option instanceof HTMLOptGroupElement)) {
                    throw new TypeError("It has to be an <option> or <optgroup>");
                }
                if (before !== null && !(before instanceof HTMLElement)) before = optionsOf(this)[before | 0] ?? null;
                if (before && !this.contains(before)) fail("NotFoundError", "The other option isn't in the list");
                if (before === option) return;
                (before?.parentNode ?? this).insertBefore(option, before);
            },
            remove(index) {
                if (arguments.length === 0) return Element.prototype.remove.call(this);
                optionsOf(this)[index | 0]?.remove();
            },
            showPicker() {},
            [Symbol.iterator]() { return this.options[Symbol.iterator](); },
        });
        const selectProto = HTMLSelectElement.prototype;
        Object.setPrototypeOf(selectProto, new Proxy(Object.create(HTMLElement.prototype), {
            get(target, key, select) {
                if (typeof key === "string" && isIndex(key) && select instanceof HTMLSelectElement) {
                    return optionsOf(select)[key];
                }
                return Reflect.get(target, key, select);
            },
            set(target, key, value, select) {
                if (typeof key === "string" && isIndex(key) && select instanceof HTMLSelectElement) {
                    select.options[key] = value;
                    return true;
                }
                return Reflect.set(target, key, value, select);
            },
        }));
        const collapse = (text) => text.replace(/[\t\n\f\r ]+/g, " ").replace(/^ | $/g, "");
        const selectOf = (option) => {
            const select = option.parentElement?.closest("select");
            return select && optionsOf(select).includes(option) ? select : null;
        };
        defineProperties(["HTMLOptionElement"], {
            get selected() { return isSelected(this); },
            set selected(value) { setSelected(this, value); },
            get text() { return collapse(this.textContent); },
            set text(value) { this.textContent = value; },
            get label() { return this.getAttribute("label") || this.text; },
            set label(value) { this.setAttribute("label", value); },
            get value() { return this.getAttribute("value") ?? this.text; },
            set value(value) { this.setAttribute("value", value); },
            get index() {
                const select = selectOf(this);
                return select ? optionsOf(select).indexOf(this) : 0;
            },
            get form() { return selectOf(this)?.form ?? null; },
        });

        // Constructors with other names than their interfaces
        const defineConstructor = (name, iface, create) => {
            const constructor = { [name]: function (...args) {
                if (!new.target) throw new TypeError(`${name} is a constructor`);
                return create(...args);
            } }[name];
            Object.defineProperty(constructor, "prototype", { value: iface.prototype, writable: false });
            Object.defineProperty(globalThis, name, { value: constructor, writable: true, configurable: true });
        };
        defineConstructor("Option", HTMLOptionElement, (text = "", value, defaultSelected = false, selected = false) => {
            const option = document.createElement("option");
            if (text !== "") option.append(String(text));
            if (value !== undefined) option.setAttribute("value", value);
            if (defaultSelected) option.setAttribute("selected", "");
            setSelected(option, Boolean(selected));
            return option;
        });
        defineConstructor("Image", HTMLImageElement, (width, height) => {
            const image = document.createElement("img");
            if (width !== undefined) image.setAttribute("width", width >>> 0);
            if (height !== undefined) image.setAttribute("height", height >>> 0);
            return image;
        });
        defineConstructor("Audio", HTMLAudioElement, (src) => {
            const audio = document.createElement("audio");
            audio.setAttribute("preload", "auto");
            if (src !== undefined) audio.setAttribute("src", src);
            return audio;
        });

        // The numbers and dates that inputs hold, in the unit that their steps are in
        const DAY = 86400000;
        const two = (number) => String(number).padStart(2, "0");
        const year = (number) => String(number).padStart(4, "0");
        const parseDate = (text) => {
            const match = /^(\d{4,})-(\d\d)-(\d\d)$/.exec(text);
            if (!match) return NaN;
            const time = Date.UTC(+match[1], match[2] - 1, +match[3]);
            const date = new Date(time);
            return date.getUTCMonth() === match[2] - 1 && date.getUTCDate() === +match[3] ? time : NaN;
        };
        const parseTime = (text) => {
            const match = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d)(?:\.(\d{1,3}))?)?$/.exec(text);
            if (!match) return NaN;
            const milliseconds = (match[4] ?? "").padEnd(3, "0");
            return ((match[1] * 60 + +match[2]) * 60 + +(match[3] ?? 0)) * 1000 + +milliseconds;
        };
        const formatDate = (time) => {
            const date = new Date(time);
            return `${year(date.getUTCFullYear())}-${two(date.getUTCMonth() + 1)}-${two(date.getUTCDate())}`;
        };
        const formatTime = (time) => {
            time = ((time % DAY) + DAY) % DAY;
            const date = new Date(time);
            let text = `${two(date.getUTCHours())}:${two(date.getUTCMinutes())}`;
            if (time % 60000) text += `:${two(date.getUTCSeconds())}`;
            if (time % 1000) text += `.${String(time % 1000).padStart(3, "0")}`;
            return text;
        };
        // The Monday of the first week of a year
        const firstMonday = (number) => {
            const january4 = Date.UTC(number, 0, 4);
            return january4 - ((new Date(january4).getUTCDay() + 6) % 7) * DAY;
        };
        const kinds = {
            number: { parse: (text) => (parseNumber(text)), format: String, step: 1, unit: 1, base: 0 },
            range: { parse: (text) => (parseNumber(text)), format: String, step: 1, unit: 1, base: 0 },
            date: { parse: parseDate, format: formatDate, step: 1, unit: DAY, base: 0, isDate: true },
            time: { parse: parseTime, format: formatTime, step: 60, unit: 1000, base: 0, isDate: true },
            "datetime-local": {
                parse(text) {
                    const [date, time, rest] = text.split(/[T ]/);
                    return rest === undefined ? parseDate(date) + parseTime(time ?? "") : NaN;
                },
                format: (time) => `${formatDate(time)}T${formatTime(time)}`,
                step: 60, unit: 1000, base: 0,
            },
            month: {
                parse(text) {
                    const match = /^(\d{4,})-(0[1-9]|1[0-2])$/.exec(text);
                    return match ? (match[1] - 1970) * 12 + (match[2] - 1) : NaN;
                },
                format: (months) => `${year(1970 + Math.floor(months / 12))}-${two(((months % 12) + 12) % 12 + 1)}`,
                step: 1, unit: 1, base: 0, isDate: true,
                toDate: (months) => new Date(Date.UTC(1970, months, 1)),
                fromDate: (date) => (date.getUTCFullYear() - 1970) * 12 + date.getUTCMonth(),
            },
            week: {
                parse(text) {
                    const match = /^(\d{4,})-W(\d\d)$/.exec(text);
                    if (!match || +match[2] < 1) return NaN;
                    const time = firstMonday(+match[1]) + (match[2] - 1) * 7 * DAY;
                    return time < firstMonday(+match[1] + 1) ? time : NaN;
                },
                format(time) {
                    const number = new Date(time + 3 * DAY).getUTCFullYear();
                    return `${year(number)}-W${two(Math.round((time - firstMonday(number)) / (7 * DAY)) + 1)}`;
                },
                step: 1, unit: 7 * DAY, base: -259200000, isDate: true,
            },
        };
        const inputTypes = ["hidden", "text", "search", "tel", "url", "email", "password", "checkbox", "radio",
            "color", "file", "submit", "image", "reset", "button", ...Object.keys(kinds)];
        defineProperties(["HTMLButtonElement"], {
            get type() {
                const type = this.getAttribute("type")?.toLowerCase();
                return ["submit", "reset", "button"].includes(type) ? type : "submit";
            },
            set type(value) { this.setAttribute("type", value); },
        });
        const stepBy = (input, count) => {
            const kind = kinds[input.type];
            if (!kind) fail("InvalidStateError", "This type has no steps");
            const attribute = input.getAttribute("step");
            if (attribute?.toLowerCase() === "any") fail("InvalidStateError", "There are no steps");
            const given = parseNumber(attribute);
            const step = (given > 0 ? given : kind.step) * kind.unit;
            const limit = (name) => kind.parse(input.getAttribute(name) ?? "");
            const [min, max] = [limit("min"), limit("max")];
            if (min > max) return;
            const base = Number.isNaN(min) ? limit("value") : min;
            const from = Number.isNaN(base) ? kind.base : base;
            const current = kind.parse(input.value);
            const start = Number.isNaN(current) ? 0 : current;
            const steps = (start - from) / step;
            const isAligned = Math.abs(steps - Math.round(steps)) < 1e-9;
            let value = isAligned
                ? start + count * step
                : from + (count > 0 ? Math.floor(steps) + count : Math.ceil(steps) + count) * step;
            if (value < min) value = from + Math.ceil((min - from) / step) * step;
            if (value > max) value = from + Math.floor((max - from) / step + 1e-9) * step;
            if (count > 0 ? value < start : value > start) return;
            const digits = Math.max(...[step, from].map((n) => (String(n).split(".")[1] ?? "").length));
            input.value = kind.format(Number(value.toFixed(Math.min(digits, 20))));
        };
        defineProperties(["HTMLInputElement"], {
            get valueAsNumber() {
                const kind = kinds[this.type];
                return kind ? kind.parse(this.value) : NaN;
            },
            set valueAsNumber(number) {
                const kind = kinds[this.type];
                number = Number(number);
                if (Math.abs(number) === Infinity) throw new TypeError("The number has to be finite");
                if (!kind) fail("InvalidStateError", "This type doesn't hold a number");
                this.value = Number.isNaN(number) ? "" : kind.format(number);
            },
            get valueAsDate() {
                const kind = kinds[this.type];
                const number = kind?.isDate ? kind.parse(this.value) : NaN;
                if (Number.isNaN(number)) return null;
                return kind.toDate ? kind.toDate(number) : new Date(number);
            },
            set valueAsDate(date) {
                const kind = kinds[this.type];
                if (!kind?.isDate) fail("InvalidStateError", "This type doesn't hold a date");
                if (date !== null && !(date instanceof Date)) throw new TypeError("It has to be a date");
                if (date === null || Number.isNaN(date.getTime())) this.value = "";
                else this.value = kind.format(kind.fromDate ? kind.fromDate(date) : date.getTime());
            },
            stepUp(count = 1) { stepBy(this, count | 0); },
            stepDown(count = 1) { stepBy(this, -(count | 0)); },
            get type() {
                const type = this.getAttribute("type")?.toLowerCase();
                return inputTypes.includes(type) ? type : "text";
            },
            set type(value) { this.setAttribute("type", value); },
            get list() {
                const id = this.getAttribute("list");
                const list = id && this.getRootNode().getElementById?.(id);
                return list?.localName === "datalist" ? list : null;
            },
            showPicker() {},
        });
        defineProperties(["HTMLDataListElement"], {
            get options() {
                return liveListOf(this, "options", HTMLCollection, () => [...this.querySelectorAll("option")]);
            },
        });

        // Text controls
        const hasText = (control) => control.localName === "textarea" ||
            ["text", "search", "url", "tel", "password"].includes(control.type);
        const directions = new WeakMap();
        for (const name of ["HTMLInputElement", "HTMLTextAreaElement"]) {
            const { prototype } = globalThis[name];
            const setRange = prototype.setSelectionRange;
            defineProperties([name], {
                select() {
                    if (hasText(this) || this.type === "email" || this.type === "number") {
                        setRange.call(this, 0, this.value.length);
                    }
                },
                setSelectionRange(start, end, direction = "none") {
                    if (!hasText(this)) fail("InvalidStateError", "This type has no selection");
                    directions.set(this, ["forward", "backward"].includes(direction) ? direction : "none");
                    setRange.call(this, start ?? 0, end ?? 0);
                },
                get selectionDirection() { return hasText(this) ? directions.get(this) ?? "none" : null; },
                set selectionDirection(direction) {
                    this.setSelectionRange(this.selectionStart, this.selectionEnd, direction);
                },
                setRangeText(text, start, end, mode = "preserve") {
                    if (!hasText(this)) fail("InvalidStateError", "This type has no selection");
                    text = String(text);
                    if (arguments.length === 1) [start, end] = [this.selectionStart, this.selectionEnd];
                    else if (arguments.length === 2) throw new TypeError("The end is missing");
                    if (start > end) fail("IndexSizeError", "The start is after the end");
                    const { value } = this;
                    [start, end] = [Math.min(start, value.length), Math.min(end, value.length)];
                    let [from, to] = [this.selectionStart, this.selectionEnd];
                    this.value = value.slice(0, start) + text + value.slice(end);
                    const newEnd = start + text.length;
                    if (mode === "select") [from, to] = [start, newEnd];
                    else if (mode === "start") from = to = start;
                    else if (mode === "end") from = to = newEnd;
                    else {
                        const shift = newEnd - end;
                        from = from > end ? from + shift : from > start ? start : from;
                        to = to > end ? to + shift : to > start ? newEnd : to;
                    }
                    this.setSelectionRange(from, to);
                },
            });
        }
        defineProperties(["HTMLTextAreaElement"], {
            get type() { return "textarea"; },
            get defaultValue() { return this.textContent; },
            set defaultValue(value) { this.textContent = value; },
            get textLength() { return this.value.length; },
        });

        const outputs = new WeakMap();
        defineProperties(["HTMLOutputElement"], {
            get type() { return "output"; },
            get value() { return this.textContent; },
            set value(value) {
                if (!outputs.has(this)) outputs.set(this, this.textContent);
                this.textContent = value;
            },
            get defaultValue() { return outputs.get(this) ?? this.textContent; },
            set defaultValue(value) {
                if (outputs.has(this)) outputs.set(this, String(value));
                else this.textContent = value;
            },
        });

        // Gauges
        const setNumber = (element, name, value) => {
            value = Number(value);
            if (!Number.isFinite(value)) throw new TypeError("The number has to be finite");
            element.setAttribute(name, value);
        };
        defineProperties(["HTMLProgressElement"], {
            get value() { return gauge(this)[0] ?? 0; },
            set value(value) { setNumber(this, "value", value); },
            get max() { return gauge(this)[1]; },
            set max(value) { if (value > 0) setNumber(this, "max", value); },
            get position() {
                const [value, max] = gauge(this);
                return value === null ? -1 : value / max;
            },
        });
        for (const [index, name] of ["min", "max", "low", "high", "optimum", "value"].entries()) {
            Object.defineProperty(HTMLMeterElement.prototype, name, {
                get() { return gauge(this)[index]; },
                set(value) { setNumber(this, name, value); },
                configurable: true,
            });
        }
        Object.defineProperty(HTMLLIElement.prototype, "value", {
            get() { return parseInteger(this.getAttribute("value")) || 0; },
            set(value) { this.setAttribute("value", value | 0); },
            configurable: true,
        });
    }
