// What the engine's `Intl` doesn't have: currencies, percentages and units, relative times and
// names of things. The words are English, and those of a few other languages for relative times.
// https://tc39.es/ecma402/
(function ({ native }) {
    const NativeNumberFormat = native.NumberFormat;
    const NativeDateTimeFormat = native.DateTimeFormat;
    const rangeError = (message) => new RangeError(message);
    const NBSP = "\u00a0";

    const finish = (constructor, name) => {
        const { prototype } = constructor;
        for (const key of Object.getOwnPropertyNames(prototype)) Object.defineProperty(prototype, key, { enumerable: false });
        Object.defineProperty(prototype, Symbol.toStringTag, { value: `Intl.${name}`, configurable: true });
        Object.defineProperty(constructor, "name", { value: name, configurable: true });
        return constructor;
    };
    // Some constructors can be called without `new`.
    const callable = (constructor, name) => {
        const result = function (...args) { return Reflect.construct(constructor, args, new.target || constructor); };
        result.prototype = constructor.prototype;
        Object.defineProperty(constructor.prototype, "constructor", { value: result, writable: true, configurable: true });
        Object.defineProperty(result, "prototype", { writable: false });
        Object.defineProperty(result, "supportedLocalesOf", {
            value: (locales, options) => NativeNumberFormat.supportedLocalesOf(locales, options),
            writable: true, configurable: true,
        });
        Object.defineProperty(result, "length", { value: 0, configurable: true });
        Object.defineProperty(result, "name", { value: name, configurable: true });
        return result;
    };
    const choose = (options, name, allowed, fallback) => {
        const value = options[name];
        if (value === undefined) return fallback;
        const text = String(value);
        if (!allowed.includes(text)) throw rangeError(`Invalid ${name}: ${text}`);
        return text;
    };

    // The symbol, how many decimal places it has if not 2, and the names for one and more
    const currencies = {
        USD: ["$", 2, "US dollar", "US dollars"], EUR: ["€", 2, "euro", "euros"], GBP: ["£", 2, "British pound", "British pounds"],
        JPY: ["¥", 0, "Japanese yen", "Japanese yen"], CNY: ["¥", 2, "Chinese yuan", "Chinese yuan"],
        INR: ["₹", 2, "Indian rupee", "Indian rupees"], KRW: ["₩", 0, "South Korean won", "South Korean won"],
        CAD: ["$", 2, "Canadian dollar", "Canadian dollars"], AUD: ["$", 2, "Australian dollar", "Australian dollars"],
        NZD: ["$", 2, "New Zealand dollar", "New Zealand dollars"], HKD: ["$", 2, "Hong Kong dollar", "Hong Kong dollars"],
        SGD: ["$", 2, "Singapore dollar", "Singapore dollars"], TWD: ["$", 2, "New Taiwan dollar", "New Taiwan dollars"],
        MXN: ["$", 2, "Mexican peso", "Mexican pesos"], BRL: ["R$", 2, "Brazilian real", "Brazilian reals"],
        CHF: ["CHF", 2, "Swiss franc", "Swiss francs"], SEK: ["kr", 2, "Swedish krona", "Swedish kronor"],
        NOK: ["kr", 2, "Norwegian krone", "Norwegian kroner"], DKK: ["kr", 2, "Danish krone", "Danish kroner"],
        PLN: ["zł", 2, "Polish zloty", "Polish zlotys"], CZK: ["Kč", 2, "Czech koruna", "Czech korunas"],
        HUF: ["Ft", 2, "Hungarian forint", "Hungarian forints"], RON: ["RON", 2, "Romanian leu", "Romanian lei"],
        RUB: ["₽", 2, "Russian ruble", "Russian rubles"], UAH: ["₴", 2, "Ukrainian hryvnia", "Ukrainian hryvnias"],
        TRY: ["₺", 2, "Turkish lira", "Turkish Lira"], ILS: ["₪", 2, "Israeli new shekel", "Israeli new shekels"],
        VND: ["₫", 0, "Vietnamese dong", "Vietnamese dong"], PHP: ["₱", 2, "Philippine peso", "Philippine pesos"],
        THB: ["฿", 2, "Thai baht", "Thai baht"], IDR: ["Rp", 2, "Indonesian rupiah", "Indonesian rupiahs"],
        MYR: ["RM", 2, "Malaysian ringgit", "Malaysian ringgits"], ZAR: ["R", 2, "South African rand", "South African rand"],
        NGN: ["₦", 2, "Nigerian naira", "Nigerian nairas"], KES: ["Ksh", 2, "Kenyan shilling", "Kenyan shillings"],
        EGP: ["E£", 2, "Egyptian pound", "Egyptian pounds"], AED: ["AED", 2, "United Arab Emirates dirham", "UAE dirhams"],
        SAR: ["SAR", 2, "Saudi riyal", "Saudi riyals"], KWD: ["KWD", 3, "Kuwaiti dinar", "Kuwaiti dinars"],
        BHD: ["BHD", 3, "Bahraini dinar", "Bahraini dinars"], JOD: ["JOD", 3, "Jordanian dinar", "Jordanian dinars"],
        OMR: ["OMR", 3, "Omani rial", "Omani rials"], TND: ["TND", 3, "Tunisian dinar", "Tunisian dinars"],
        CLP: ["$", 0, "Chilean peso", "Chilean pesos"], COP: ["$", 2, "Colombian peso", "Colombian pesos"],
        ARS: ["$", 2, "Argentine peso", "Argentine pesos"], PEN: ["S/", 2, "Peruvian sol", "Peruvian soles"],
        ISK: ["kr", 0, "Icelandic króna", "Icelandic krónur"], PKR: ["Rs", 2, "Pakistani rupee", "Pakistani rupees"],
        BDT: ["৳", 2, "Bangladeshi taka", "Bangladeshi takas"], LKR: ["Rs", 2, "Sri Lankan rupee", "Sri Lankan rupees"],
        BGN: ["BGN", 2, "Bulgarian lev", "Bulgarian leva"], UYU: ["$", 2, "Uruguayan peso", "Uruguayan pesos"],
        PYG: ["₲", 0, "Paraguayan guarani", "Paraguayan guaranis"], XAF: ["FCFA", 0, "Central African CFA franc", "Central African CFA francs"],
        XOF: ["F\u202fCFA", 0, "West African CFA franc", "West African CFA francs"], UGX: ["USh", 0, "Ugandan shilling", "Ugandan shillings"],
    };
    // These could be taken for others.
    const clearSymbols = {
        CAD: "CA$", AUD: "A$", NZD: "NZ$", HKD: "HK$", TWD: "NT$", MXN: "MX$", CNY: "CN¥", SGD: "SGD", SEK: "SEK", NOK: "NOK",
        DKK: "DKK", PLN: "PLN", CZK: "CZK", HUF: "HUF", RUB: "RUB", UAH: "UAH", TRY: "TRY", THB: "THB", IDR: "IDR", MYR: "MYR",
        ZAR: "ZAR", NGN: "NGN", KES: "KES", EGP: "EGP", CLP: "CLP", COP: "COP", ARS: "ARS", PEN: "PEN", ISK: "ISK", PKR: "PKR",
        BDT: "BDT", LKR: "LKR", UYU: "UYU", PYG: "PYG", UGX: "UGX",
    };
    const regionCurrencies = {
        US: "USD", CA: "CAD", AU: "AUD", NZ: "NZD", HK: "HKD", SG: "SGD", TW: "TWD", MX: "MXN", CN: "CNY", SE: "SEK", NO: "NOK",
        DK: "DKK", PL: "PLN", CZ: "CZK", HU: "HUF", RU: "RUB", UA: "UAH", TR: "TRY", TH: "THB", ID: "IDR", MY: "MYR", ZA: "ZAR",
        NG: "NGN", KE: "KES", EG: "EGP", CL: "CLP", CO: "COP", AR: "ARS", PE: "PEN", IS: "ISK", PK: "PKR", BD: "BDT", LK: "LKR",
        UY: "UYU", PY: "PYG", UG: "UGX", BR: "BRL", JP: "JPY", IN: "INR", KR: "KRW", IL: "ILS", VN: "VND", PH: "PHP",
    };
    const likelyRegions = {
        en: "US", sv: "SE", nb: "NO", nn: "NO", no: "NO", da: "DK", pl: "PL", cs: "CZ", hu: "HU", ru: "RU", uk: "UA", tr: "TR",
        th: "TH", id: "ID", ms: "MY", ja: "JP", ko: "KR", zh: "CN", pt: "BR", vi: "VN", hi: "IN", he: "IL", bn: "BD", is: "IS",
    };
    const partsOfLocale = (locale) => {
        const [language, ...rest] = locale.split("-u-")[0].split("-");
        return { language, region: rest.find((part) => /^([A-Z]{2}|\d{3})$/.test(part)) ?? likelyRegions[language] };
    };
    const symbolOf = (currency, display, { region }) => {
        if (display === "code") return currency;
        const narrow = currencies[currency]?.[0] ?? currency;
        if (display === "narrowSymbol" || regionCurrencies[region] === currency) return narrow;
        // Where people have dollars of their own
        if (currency === "USD" && ["CA", "AU", "NZ", "SG", "HK", "MX", "TW"].includes(region)) return "US$";
        return clearSymbols[currency] ?? narrow;
    };
    // Where the symbol goes: before the number or after it, and whether there is a space
    const placeOf = ({ language, region }) => {
        if (["en", "ja", "zh", "ko", "th", "hi", "bn", "ta", "te", "mr", "gu", "tr", "ms", "fil", "sw", "ur"].includes(language)) {
            return ["before", false];
        }
        if (language === "es") {
            if (["MX", "US", "CO", "CL", "PE", "GT", "PR", "PA", "SV", "HN", "NI", "DO"].includes(region)) return ["before", false];
            if (["AR", "UY", "PY", "VE", "EC", "BO", "CR"].includes(region)) return ["before", true];
        }
        const isBefore = (language === "pt" && region === "BR") || language === "nl" || language === "id" ||
            (language === "de" && ["CH", "AT", "LI"].includes(region)) || (language === "it" && region === "CH");
        return isBefore ? ["before", true] : ["after", true];
    };

    // Short, narrow, and the long names for one and more
    const units = {
        acre: ["ac", "ac", "acre", "acres"], bit: ["bit", "bit", "bit", "bits"], byte: ["byte", "B", "byte", "bytes"],
        celsius: ["°C", "°C", "degree Celsius", "degrees Celsius"], centimeter: ["cm", "cm", "centimeter", "centimeters"],
        day: ["day", "d", "day", "days"], degree: ["deg", "°", "degree", "degrees"],
        fahrenheit: ["°F", "°", "degree Fahrenheit", "degrees Fahrenheit"], "fluid-ounce": ["fl oz", "fl oz", "fluid ounce", "fluid ounces"],
        foot: ["ft", "′", "foot", "feet"], gallon: ["gal", "gal", "gallon", "gallons"], gigabit: ["Gb", "Gb", "gigabit", "gigabits"],
        gigabyte: ["GB", "GB", "gigabyte", "gigabytes"], gram: ["g", "g", "gram", "grams"], hectare: ["ha", "ha", "hectare", "hectares"],
        hour: ["hr", "h", "hour", "hours"], inch: ["in", "″", "inch", "inches"], kilobit: ["kb", "kb", "kilobit", "kilobits"],
        kilobyte: ["kB", "kB", "kilobyte", "kilobytes"], kilogram: ["kg", "kg", "kilogram", "kilograms"],
        kilometer: ["km", "km", "kilometer", "kilometers"], liter: ["L", "L", "liter", "liters"], megabit: ["Mb", "Mb", "megabit", "megabits"],
        megabyte: ["MB", "MB", "megabyte", "megabytes"], meter: ["m", "m", "meter", "meters"], mile: ["mi", "mi", "mile", "miles"],
        "mile-scandinavian": ["smi", "smi", "mile-scandinavian", "miles-scandinavian"],
        milliliter: ["mL", "mL", "milliliter", "milliliters"], millimeter: ["mm", "mm", "millimeter", "millimeters"],
        millisecond: ["ms", "ms", "millisecond", "milliseconds"], microsecond: ["μs", "μs", "microsecond", "microseconds"],
        nanosecond: ["ns", "ns", "nanosecond", "nanoseconds"], minute: ["min", "m", "minute", "minutes"],
        month: ["mth", "m", "month", "months"], ounce: ["oz", "oz", "ounce", "ounces"], percent: ["%", "%", "percent", "percent"],
        petabyte: ["PB", "PB", "petabyte", "petabytes"], pound: ["lb", "#", "pound", "pounds"], second: ["sec", "s", "second", "seconds"],
        stone: ["st", "st", "stone", "stones"], terabit: ["Tb", "Tb", "terabit", "terabits"], terabyte: ["TB", "TB", "terabyte", "terabytes"],
        week: ["wk", "w", "week", "weeks"], yard: ["yd", "yd", "yard", "yards"], year: ["yr", "y", "year", "years"],
    };
    const isUnit = (unit) => {
        const names = unit.split("-per-");
        return names.length <= 2 && names.every((name) => Object.hasOwn(units, name));
    };
    const unitText = (unit, display, isOne) => {
        const special = { "mile-per-hour": ["mph", "mph"], "mile-per-gallon": ["mpg", "mpg"] }[unit];
        const [name, per] = unit.split("-per-");
        if (display === "long") return units[name][isOne ? 2 : 3] + (per ? ` per ${units[per][2]}` : "");
        const index = display === "narrow" ? 1 : 0;
        if (special) return special[index];
        let text = units[name][index];
        // Those that are shortened words get a plural.
        if (index === 0 && !isOne && ["day", "month", "week", "year"].includes(name)) text += "s";
        return text + (per ? `/${units[per][per === "hour" || per === "second" ? 1 : index]}` : "");
    };

    // The parts of a plain number
    const splitNumber = (text, decimal) => {
        const parts = [];
        let isFraction = false;
        for (const [, digits, other] of text.matchAll(/(\p{Nd}+|∞|NaN)|([^\p{Nd}∞]+?(?=\p{Nd}|∞|NaN|$))/gu)) {
            if (digits !== undefined) {
                const type = digits === "∞" ? "infinity" : digits === "NaN" ? "nan" : isFraction ? "fraction" : "integer";
                parts.push({ type, value: digits });
            } else if (/^[-\u2212\u200e\u061c]+$/.test(other)) {
                parts.push({ type: "minusSign", value: other });
            } else if (other === "+") {
                parts.push({ type: "plusSign", value: other });
            } else if (parts.length > 0 && other === decimal) {
                isFraction = true;
                parts.push({ type: "decimal", value: other });
            } else if (/^[.,'’\s\u00a0\u202f٬]$/.test(other)) {
                parts.push({ type: "group", value: other });
            } else {
                const [, space, word] = /^(\s*)(.*)$/s.exec(other);
                if (space) parts.push({ type: "literal", value: space });
                if (word) parts.push({ type: "compact", value: word });
            }
        }
        return parts;
    };

    class NumberFormat {
        #native;
        #options;
        #bound;
        #decimal;

        constructor(locales, options) {
            options = options === undefined ? {} : Object(options);
            const style = choose(options, "style", ["decimal", "percent", "currency", "unit"], "decimal");
            const own = { style };
            let { currency, unit } = options;
            if (currency !== undefined) {
                currency = String(currency).toUpperCase();
                if (!/^[A-Z]{3}$/.test(currency)) throw rangeError(`Invalid currency code: ${currency}`);
            }
            if (style === "currency" && currency === undefined) throw new TypeError("Currency code is required with currency style.");
            const currencyDisplay = choose(options, "currencyDisplay", ["code", "symbol", "narrowSymbol", "name"], "symbol");
            const currencySign = choose(options, "currencySign", ["standard", "accounting"], "standard");
            if (unit !== undefined) {
                unit = String(unit);
                if (!isUnit(unit)) throw rangeError(`Invalid unit: ${unit}`);
            }
            if (style === "unit" && unit === undefined) throw new TypeError("Unit is required with unit style.");
            const unitDisplay = choose(options, "unitDisplay", ["short", "narrow", "long"], "short");
            if (style === "currency") Object.assign(own, { currency, currencyDisplay, currencySign });
            if (style === "unit") Object.assign(own, { unit, unitDisplay });

            const plain = {};
            for (const name of [
                "localeMatcher", "numberingSystem", "notation", "compactDisplay", "useGrouping", "signDisplay",
                "minimumIntegerDigits", "minimumFractionDigits", "maximumFractionDigits", "minimumSignificantDigits",
                "maximumSignificantDigits", "roundingIncrement", "roundingMode", "roundingPriority", "trailingZeroDisplay",
            ]) {
                if (options[name] !== undefined) plain[name] = options[name];
            }
            const isCompact = plain.notation === "compact";
            const hasSignificant = plain.minimumSignificantDigits !== undefined || plain.maximumSignificantDigits !== undefined;
            if (!hasSignificant && !isCompact && (style === "currency" || style === "percent")) {
                const digits = style === "percent" ? 0 : currencies[currency]?.[1] ?? 2;
                const { minimumFractionDigits: least, maximumFractionDigits: most } = plain;
                if (least === undefined) plain.minimumFractionDigits = Math.min(digits, most ?? digits);
                if (most === undefined) plain.maximumFractionDigits = Math.max(digits, plain.minimumFractionDigits);
            }
            this.#native = new NativeNumberFormat(locales, plain);
            const { locale } = this.#native.resolvedOptions();
            this.#options = { ...own, locale: partsOfLocale(locale) };
            // 1.5 has the decimal separator between its digits.
            this.#decimal = new NativeNumberFormat(locale).format(1.5).replace(/\p{Nd}/gu, "");
        }
        #parts(value) {
            const { style, currency, currencyDisplay, currencySign, unit, unitDisplay, locale } = this.#options;
            if (typeof value !== "bigint") value = Number(value);
            if (style === "percent") value = typeof value === "bigint" ? value * 100n : Number((value * 100).toPrecision(15));
            const parts = splitNumber(this.#native.format(value), this.#decimal);
            const signs = [];
            while (parts.length > 0 && ["minusSign", "plusSign"].includes(parts[0].type)) signs.push(parts.shift());
            const isOne = parts.length === 1 && parts[0].value === "1";
            if (style === "percent") {
                if (!["en", "ja", "zh", "ko", "it", "pt", "nl", "hi", "id", "th", "pl", "vi", "el", "ms"].includes(locale.language)) {
                    parts.push({ type: "literal", value: NBSP });
                }
                parts.push({ type: "percentSign", value: "%" });
            } else if (style === "unit") {
                const text = unitText(unit, unitDisplay, isOne);
                const isTight = /^[°′″%#]/.test(text) || (unitDisplay === "narrow" && /^\w+(\/\w+)?$/.test(text));
                if (!isTight) parts.push({ type: "literal", value: " " });
                parts.push(text === "%" ? { type: "percentSign", value: "%" } : { type: "unit", value: text });
            } else if (style === "currency" && currencyDisplay === "name") {
                const name = currencies[currency]?.[isOne ? 2 : 3] ?? currency;
                parts.push({ type: "literal", value: " " }, { type: "currency", value: name });
            } else if (style === "currency") {
                const symbol = { type: "currency", value: symbolOf(currency, currencyDisplay, locale) };
                const [place, hasSpace] = placeOf(locale);
                const space = { type: "literal", value: NBSP };
                if (place === "after") parts.push(...hasSpace ? [space, symbol] : [symbol]);
                else parts.unshift(...hasSpace || /\p{L}$/u.test(symbol.value) ? [symbol, space] : [symbol]);
                if (currencySign === "accounting" && signs[0]?.type === "minusSign") {
                    return [{ type: "literal", value: "(" }, ...parts, { type: "literal", value: ")" }];
                }
            }
            return [...signs, ...parts];
        }
        get format() {
            return (this.#bound ??= (value) => (this.#options.style === "decimal"
                ? this.#native.format(value) : this.#parts(value).map(({ value }) => value).join("")));
        }
        formatToParts(value) { return this.#parts(value); }
        formatRange(start, end) {
            if (start === undefined || end === undefined) throw new TypeError("Two numbers are required");
            const [first, second] = [this.format(start), this.format(end)];
            return first === second ? `~${first}` : `${first}${/^\d/.test(second) ? "–" : " – "}${second}`;
        }
        resolvedOptions() {
            const { locale, ...own } = this.#options;
            const native = this.#native.resolvedOptions();
            return { locale: native.locale, numberingSystem: native.numberingSystem ?? "latn", ...native, ...own };
        }
    }
    finish(NumberFormat, "NumberFormat");

    // Dates only miss a few things.
    const nativeResolved = NativeDateTimeFormat.prototype.resolvedOptions;
    Object.defineProperty(NativeDateTimeFormat.prototype, "resolvedOptions", {
        writable: true, configurable: true,
        value: function resolvedOptions() {
            const options = { ...nativeResolved.call(this) };
            if (options.timeZone === "Etc/UTC") options.timeZone = "UTC";
            const hour = this.formatToParts(new Date(Date.UTC(2020, 0, 1, 13))).find(({ type }) => type === "hour");
            if (!hour) {
                delete options.hourCycle;
                delete options.hour12;
            } else if (options.hourCycle === "h12") {
                // The engine doesn't know what the language prefers.
                const all = Array.from({ length: 24 }, (_, hour) => new Date(Date.UTC(2020, 0, 1, hour)));
                const is24 = all.some((date) => this.formatToParts(date).some(({ type, value }) => type === "hour" && Number(value) > 12));
                [options.hourCycle, options.hour12] = is24 ? ["h23", false] : ["h12", true];
            }
            return options;
        },
    });

    // For each language: "now", what comes before and after numbers for the past and for the future,
    // and the units for one and more
    const relative = {
        en: { past: "{0} ago", future: "in {0}", units: "second seconds minute minutes hour hours day days week weeks month months quarter quarters year years",
            special: { second: { 0: "now" }, day: { "-1": "yesterday", 0: "today", 1: "tomorrow" } },
            word: { "-1": "last {0}", 0: "this {0}", 1: "next {0}" },
            short: { second: "sec.", minute: "min.", hour: "hr.", week: "wk.", month: "mo.", quarter: "qtr.", year: "yr." } },
        de: { past: "vor {0}", future: "in {0}", units: "Sekunde Sekunden Minute Minuten Stunde Stunden Tag Tagen Woche Wochen Monat Monaten Quartal Quartalen Jahr Jahren",
            special: { second: { 0: "jetzt" }, day: { "-2": "vorgestern", "-1": "gestern", 0: "heute", 1: "morgen", 2: "übermorgen" } } },
        fr: { past: "il y a {0}", future: "dans {0}", units: "seconde secondes minute minutes heure heures jour jours semaine semaines mois mois trimestre trimestres an ans",
            special: { second: { 0: "maintenant" }, day: { "-2": "avant-hier", "-1": "hier", 0: "aujourd’hui", 1: "demain", 2: "après-demain" } } },
        es: { past: "hace {0}", future: "dentro de {0}", units: "segundo segundos minuto minutos hora horas día días semana semanas mes meses trimestre trimestres año años",
            special: { second: { 0: "ahora" }, day: { "-2": "anteayer", "-1": "ayer", 0: "hoy", 1: "mañana", 2: "pasado mañana" } } },
        it: { past: "{0} fa", future: "tra {0}", units: "secondo secondi minuto minuti ora ore giorno giorni settimana settimane mese mesi trimestre trimestri anno anni",
            special: { second: { 0: "ora" }, day: { "-2": "l’altro ieri", "-1": "ieri", 0: "oggi", 1: "domani", 2: "dopodomani" } } },
        pt: { past: "há {0}", future: "em {0}", units: "segundo segundos minuto minutos hora horas dia dias semana semanas mês meses trimestre trimestres ano anos",
            special: { second: { 0: "agora" }, day: { "-2": "anteontem", "-1": "ontem", 0: "hoje", 1: "amanhã", 2: "depois de amanhã" } } },
        nl: { past: "{0} geleden", future: "over {0}", units: "seconde seconden minuut minuten uur uur dag dagen week weken maand maanden kwartaal kwartalen jaar jaar",
            special: { second: { 0: "nu" }, day: { "-2": "eergisteren", "-1": "gisteren", 0: "vandaag", 1: "morgen", 2: "overmorgen" } } },
    };
    const relativeUnits = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
    class RelativeTimeFormat {
        #options;
        #numbers;
        #words;
        constructor(locales, options) {
            options = options === undefined ? {} : Object(options);
            const style = choose(options, "style", ["long", "short", "narrow"], "long");
            const numeric = choose(options, "numeric", ["always", "auto"], "always");
            this.#numbers = new NativeNumberFormat(locales);
            const { locale } = this.#numbers.resolvedOptions();
            this.#options = { locale, style, numeric, numberingSystem: "latn" };
            this.#words = relative[partsOfLocale(locale).language] ?? relative.en;
        }
        #split(value, unit) {
            value = Number(value);
            unit = String(unit).replace(/s$/, "");
            if (!Number.isFinite(value)) throw rangeError("The value has to be finite");
            const index = relativeUnits.indexOf(unit);
            if (index < 0) throw rangeError(`Invalid unit: ${unit}`);
            const { special, word, short, past, future } = this.#words;
            const words = this.#words.units.split(" ");
            const { style, numeric } = this.#options;
            if (numeric === "auto") {
                const key = Object.is(value, -0) ? 0 : value;
                const text = special[unit]?.[key] ??
                    (word && !["second", "minute", "hour"].includes(unit) ? word[key]?.replace("{0}", unit) : undefined) ??
                    (word && key === 0 ? `this ${unit}` : undefined);
                if (text !== undefined) return [text];
            }
            const amount = Math.abs(value);
            const isPast = value < 0 || Object.is(value, -0);
            const isOne = amount === 1 || (this.#words === relative.fr && amount < 2);
            let name = words[index * 2 + (isOne ? 0 : 1)];
            if (style !== "long" && short?.[unit]) {
                name = style === "narrow" ? short[unit].replace(".", "").replace(/^(sec|min|hr|yr|wk)$/, (it) => it[0]) : short[unit];
                if (unit === "quarter" && !isOne && style === "short") name = "qtrs.";
            }
            const [before, after] = (isPast ? past : future).split("{0}");
            const space = style === "narrow" && short?.[unit] ? "" : " ";
            return [before, amount, `${space}${name}${after}`, unit];
        }
        format(value, unit) {
            const [before, amount, after] = this.#split(value, unit);
            return amount === undefined ? before : before + this.#numbers.format(amount) + after;
        }
        formatToParts(value, unit) {
            const [before, amount, after, name] = this.#split(value, unit);
            if (amount === undefined) return [{ type: "literal", value: before }];
            const decimal = this.#numbers.format(1.5).replace(/\p{Nd}/gu, "");
            return [
                ...before ? [{ type: "literal", value: before }] : [],
                ...splitNumber(this.#numbers.format(amount), decimal).map((part) => ({ ...part, unit: name })),
                { type: "literal", value: after },
            ];
        }
        resolvedOptions() { return { ...this.#options }; }
        static supportedLocalesOf(locales, options) { return NativeNumberFormat.supportedLocalesOf(locales, options); }
    }
    finish(RelativeTimeFormat, "RelativeTimeFormat");

    const table = (text) => Object.fromEntries(text.trim().split(/\s*;\s*/).map((entry) => {
        const index = entry.indexOf(" ");
        return [entry.slice(0, index), entry.slice(index + 1)];
    }));
    const languageNames = table(`ar Arabic;bg Bulgarian;bn Bangla;ca Catalan;cs Czech;cy Welsh;da Danish;de German;el Greek;en English;en-US American English;
        en-GB British English;en-CA Canadian English;en-AU Australian English;es Spanish;es-ES European Spanish;es-MX Mexican Spanish;es-419 Latin American Spanish;
        et Estonian;eu Basque;fa Persian;fi Finnish;fil Filipino;fr French;fr-CA Canadian French;fr-CH Swiss French;ga Irish;gl Galician;gu Gujarati;he Hebrew;
        hi Hindi;hr Croatian;hu Hungarian;hy Armenian;id Indonesian;is Icelandic;it Italian;ja Japanese;ka Georgian;kk Kazakh;km Khmer;kn Kannada;ko Korean;
        lt Lithuanian;lv Latvian;mk Macedonian;ml Malayalam;mn Mongolian;mr Marathi;ms Malay;my Burmese;nb Norwegian Bokmål;ne Nepali;nl Dutch;nn Norwegian Nynorsk;
        no Norwegian;pa Punjabi;pl Polish;pt Portuguese;pt-BR Brazilian Portuguese;pt-PT European Portuguese;ro Romanian;ru Russian;si Sinhala;sk Slovak;
        sl Slovenian;sq Albanian;sr Serbian;sv Swedish;sw Swahili;ta Tamil;te Telugu;th Thai;tr Turkish;uk Ukrainian;ur Urdu;uz Uzbek;vi Vietnamese;zh Chinese;
        zh-Hans Simplified Chinese;zh-Hant Traditional Chinese;zh-CN Chinese (China);zh-TW Chinese (Taiwan);af Afrikaans;zu Zulu`);
    const regionNames = table(`AE United Arab Emirates;AF Afghanistan;AL Albania;AM Armenia;AO Angola;AR Argentina;AT Austria;AU Australia;AZ Azerbaijan;
        BA Bosnia & Herzegovina;BD Bangladesh;BE Belgium;BG Bulgaria;BH Bahrain;BO Bolivia;BR Brazil;BY Belarus;CA Canada;CD Congo - Kinshasa;CH Switzerland;
        CI Côte d’Ivoire;CL Chile;CM Cameroon;CN China;CO Colombia;CR Costa Rica;CU Cuba;CY Cyprus;CZ Czechia;DE Germany;DK Denmark;DO Dominican Republic;DZ Algeria;
        EC Ecuador;EE Estonia;EG Egypt;ES Spain;ET Ethiopia;FI Finland;FR France;GB United Kingdom;GE Georgia;GH Ghana;GR Greece;GT Guatemala;HK Hong Kong SAR China;
        HN Honduras;HR Croatia;HU Hungary;ID Indonesia;IE Ireland;IL Israel;IN India;IQ Iraq;IR Iran;IS Iceland;IT Italy;JM Jamaica;JO Jordan;JP Japan;KE Kenya;
        KH Cambodia;KR South Korea;KW Kuwait;KZ Kazakhstan;LB Lebanon;LI Liechtenstein;LK Sri Lanka;LT Lithuania;LU Luxembourg;LV Latvia;LY Libya;MA Morocco;
        MC Monaco;MD Moldova;ME Montenegro;MK North Macedonia;MM Myanmar (Burma);MN Mongolia;MO Macao SAR China;MT Malta;MX Mexico;MY Malaysia;MZ Mozambique;
        NG Nigeria;NI Nicaragua;NL Netherlands;NO Norway;NP Nepal;NZ New Zealand;OM Oman;PA Panama;PE Peru;PH Philippines;PK Pakistan;PL Poland;PR Puerto Rico;
        PS Palestinian Territories;PT Portugal;PY Paraguay;QA Qatar;RO Romania;RS Serbia;RU Russia;SA Saudi Arabia;SE Sweden;SG Singapore;SI Slovenia;SK Slovakia;
        SN Senegal;SV El Salvador;SY Syria;TH Thailand;TN Tunisia;TR Türkiye;TW Taiwan;TZ Tanzania;UA Ukraine;UG Uganda;US United States;UY Uruguay;UZ Uzbekistan;
        VE Venezuela;VN Vietnam;YE Yemen;ZA South Africa;ZM Zambia;ZW Zimbabwe;419 Latin America;001 world;150 Europe`);
    const scriptNames = table("Arab Arabic;Cyrl Cyrillic;Deva Devanagari;Grek Greek;Hans Simplified Han;Hant Traditional Han;Hebr Hebrew;Jpan Japanese;Kore Korean;Latn Latin;Thai Thai");
    class DisplayNames {
        #options;
        constructor(locales, options) {
            if (options === undefined || Object(options) !== options) throw new TypeError("The options are required");
            const type = choose(options, "type", ["language", "region", "script", "currency", "calendar", "dateTimeField"]);
            if (type === undefined) throw new TypeError("The type is required");
            this.#options = {
                locale: new NativeNumberFormat(locales).resolvedOptions().locale,
                style: choose(options, "style", ["narrow", "short", "long"], "long"), type,
                fallback: choose(options, "fallback", ["code", "none"], "code"),
            };
            if (type === "language") {
                this.#options.languageDisplay = choose(options, "languageDisplay", ["dialect", "standard"], "dialect");
            }
        }
        of(code) {
            code = String(code);
            const { type, fallback } = this.#options;
            const valid = {
                language: /^[a-z]{2,8}(-[a-z\d]{2,8})*$/i, region: /^([a-z]{2}|\d{3})$/i, script: /^[a-z]{4}$/i, currency: /^[a-z]{3}$/i,
                calendar: /^[a-z\d]{3,8}(-[a-z\d]{3,8})*$/i,
                dateTimeField: /^(era|year|quarter|month|weekOfYear|weekday|day|dayPeriod|hour|minute|second|timeZoneName)$/,
            }[type];
            if (!valid.test(code)) throw rangeError(`Invalid ${type}: ${code}`);
            let name;
            if (type === "language") {
                [code] = native.getCanonicalLocales(code);
                const { language, region } = partsOfLocale(code);
                name = languageNames[code];
                if (!name && languageNames[language] && code.includes("-") && regionNames[region]) {
                    name = `${languageNames[language]} (${regionNames[region]})`;
                }
            } else if (type === "region") name = regionNames[code = code.toUpperCase()];
            else if (type === "script") name = scriptNames[code = code[0].toUpperCase() + code.slice(1).toLowerCase()];
            else if (type === "currency") {
                name = currencies[code = code.toUpperCase()]?.[3]?.replace(/(?:^|\s)\p{L}/gu, (it) => it.toUpperCase());
                if (this.#options.style !== "long" && currencies[code]) name = clearSymbols[code] ?? currencies[code][0];
            } else if (type === "dateTimeField") {
                name = { dayPeriod: "AM/PM", weekOfYear: "week", weekday: "day of the week", timeZoneName: "time zone" }[code] ?? code;
            }
            return name ?? (fallback === "code" ? code : undefined);
        }
        resolvedOptions() { return { ...this.#options }; }
        static supportedLocalesOf(locales, options) { return NativeNumberFormat.supportedLocalesOf(locales, options); }
    }
    finish(DisplayNames, "DisplayNames");

    const timeZones = `Africa/Cairo Africa/Casablanca Africa/Johannesburg Africa/Lagos Africa/Nairobi America/Anchorage America/Argentina/Buenos_Aires
        America/Bogota America/Caracas America/Chicago America/Denver America/Edmonton America/Halifax America/Havana America/Lima America/Los_Angeles
        America/Mexico_City America/New_York America/Panama America/Phoenix America/Puerto_Rico America/Regina America/Santiago America/Sao_Paulo
        America/St_Johns America/Tijuana America/Toronto America/Vancouver America/Winnipeg Asia/Almaty Asia/Baghdad Asia/Baku Asia/Bangkok Asia/Beirut
        Asia/Calcutta Asia/Colombo Asia/Damascus Asia/Dhaka Asia/Dubai Asia/Hong_Kong Asia/Jakarta Asia/Jerusalem Asia/Kabul Asia/Karachi Asia/Katmandu
        Asia/Kuala_Lumpur Asia/Kuwait Asia/Manila Asia/Novosibirsk Asia/Qatar Asia/Rangoon Asia/Riyadh Asia/Saigon Asia/Seoul Asia/Shanghai Asia/Singapore
        Asia/Taipei Asia/Tashkent Asia/Tbilisi Asia/Tehran Asia/Tokyo Asia/Vladivostok Asia/Yekaterinburg Atlantic/Azores Atlantic/Reykjavik
        Australia/Adelaide Australia/Brisbane Australia/Darwin Australia/Hobart Australia/Melbourne Australia/Perth Australia/Sydney Europe/Amsterdam
        Europe/Athens Europe/Belgrade Europe/Berlin Europe/Brussels Europe/Bucharest Europe/Budapest Europe/Copenhagen Europe/Dublin Europe/Helsinki
        Europe/Istanbul Europe/Kiev Europe/Lisbon Europe/London Europe/Madrid Europe/Minsk Europe/Moscow Europe/Oslo Europe/Paris Europe/Prague
        Europe/Riga Europe/Rome Europe/Sofia Europe/Stockholm Europe/Tallinn Europe/Vienna Europe/Vilnius Europe/Warsaw Europe/Zurich Pacific/Apia
        Pacific/Auckland Pacific/Fiji Pacific/Guam Pacific/Honolulu Pacific/Tongatapu UTC`.split(/\s+/);
    const supported = {
        calendar: ["buddhist", "chinese", "coptic", "dangi", "ethioaa", "ethiopic", "gregory", "hebrew", "indian", "islamic-civil",
            "islamic-tbla", "islamic-umalqura", "iso8601", "japanese", "persian", "roc"],
        collation: ["compat", "emoji", "eor", "phonebk", "pinyin", "searchjl", "stroke", "trad", "zhuyin"],
        currency: Object.keys(currencies).sort(),
        numberingSystem: ["arab", "arabext", "beng", "deva", "fullwide", "gujr", "guru", "hanidec", "khmr", "knda", "laoo", "latn", "mlym",
            "mymr", "orya", "tamldec", "telu", "thai", "tibt"],
        timeZone: timeZones, unit: Object.keys(units).sort(),
    };
    const define = (name, value) => Object.defineProperty(native, name, { value, writable: true, configurable: true });
    define("NumberFormat", callable(NumberFormat, "NumberFormat"));
    define("RelativeTimeFormat", RelativeTimeFormat);
    define("DisplayNames", DisplayNames);
    define("supportedValuesOf", function supportedValuesOf(key) {
        key = String(key);
        if (!Object.hasOwn(supported, key)) throw rangeError(`Invalid key: ${key}`);
        return [...supported[key]];
    });
    return { Intl: native };
})
