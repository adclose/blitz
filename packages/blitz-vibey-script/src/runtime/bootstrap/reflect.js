    // Properties that say what an attribute does
    // https://html.spec.whatwg.org/multipage/common-dom-interfaces.html#reflecting-content-attributes-in-idl-attributes
    const defineProperties = (names, properties) => {
        const descriptors = Object.getOwnPropertyDescriptors(properties);
        for (const key of Reflect.ownKeys(descriptors)) descriptors[key].enumerable = false;
        for (const name of names) Object.defineProperties(globalThis[name].prototype, descriptors);
    };
    const parseInteger = (text) => {
        const match = /^[\t\n\f\r ]*([+-]?\d+)/.exec(text ?? "");
        return match ? Number(match[1]) + 0 : NaN;
    };
    const parseNumber = (text) => {
        const match = /^[\t\n\f\r ]*([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)/.exec(text ?? "");
        return match ? Number(match[1]) : NaN;
    };
    {
        const string = (attribute) => ({
            get() { return this.getAttribute(attribute) ?? ""; },
            set(value) { this.setAttribute(attribute, value); },
        });
        const boolean = (attribute) => ({
            get() { return this.hasAttribute(attribute); },
            set(value) { this.toggleAttribute(attribute, Boolean(value)); },
        });
        const url = (attribute) => ({
            get() {
                const value = this.getAttribute(attribute);
                if (value === null) return "";
                try { return new URL(value, this.baseURI).href; } catch { return value; }
            },
            set(value) { this.setAttribute(attribute, value); },
        });
        // `invalid` is for values that aren't known, and `missing` is for when there is none.
        const oneOf = (attribute, values, missing = "", invalid = missing) => ({
            get() {
                const value = this.getAttribute(attribute);
                if (value === null) return missing;
                const lower = value.toLowerCase();
                return values.includes(lower) ? lower : invalid;
            },
            set(value) {
                if (value === null && missing === null) this.removeAttribute(attribute);
                else this.setAttribute(attribute, value);
            },
        });
        const integer = (attribute, { initial = 0, min = -2147483648, max = 2147483647, error, clamp } = {}) => ({
            get() {
                const value = parseInteger(this.getAttribute(attribute));
                if (Number.isNaN(value)) return initial;
                if (value >= min && value <= max) return value;
                return clamp ? Math.min(Math.max(value, min), max) : initial;
            },
            set(value) {
                value = min >= 0 && !error ? value >>> 0 : value | 0;
                if (error && value < min) {
                    throw new DOMException("The number is too low", "IndexSizeError");
                }
                if (value > 2147483647 || (min === 1 && value === 0)) value = initial;
                this.setAttribute(attribute, value);
            },
        });
        const nullable = (attribute) => ({
            get() { return this.getAttribute(attribute); },
            set(value) {
                if (value === null || value === undefined) this.removeAttribute(attribute);
                else this.setAttribute(attribute, value);
            },
        });
        const tokens = (attribute) => {
            const lists = new WeakMap();
            return {
                get() {
                    let list = lists.get(this);
                    if (!list) lists.set(this, list = new DOMTokenList(this, attribute));
                    return list;
                },
                set(value) { this.setAttribute(attribute, value); },
            };
        };

        // Of each interface, the properties by the kind of the attribute. The attribute has the
        // name of the property in lower case unless it is given.
        const reflect = (names, kinds, replaces = false) => {
            const descriptors = {};
            for (const [make, properties] of kinds) {
                const list = Array.isArray(properties) ? properties : properties.split(" ");
                for (const property of list) {
                    const [name, attribute = name.toLowerCase(), ...rest] =
                        Array.isArray(property) ? property : property.split(":");
                    descriptors[name] = { ...make(attribute, ...rest), configurable: true };
                }
            }
            for (const name of names.split(" ")) {
                const { prototype } = globalThis[name];
                for (const [property, descriptor] of Object.entries(descriptors)) {
                    if (replaces || !(property in prototype)) Object.defineProperty(prototype, property, descriptor);
                }
            }
        };
        const enctypes = ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"];
        const methods = ["get", "post", "dialog"];
        const referrerPolicies = ["", "no-referrer", "no-referrer-when-downgrade", "same-origin", "origin",
            "strict-origin", "origin-when-cross-origin", "strict-origin-when-cross-origin", "unsafe-url"];
        const natural = { min: 0 };
        const positive = { min: 1, initial: 1 };
        const length = { min: 0, initial: -1, error: true };

        reflect("HTMLElement", [[oneOf, [["dir", "dir", ["ltr", "rtl", "auto"]]]]]);
        reflect("HTMLInputElement", [
            [string, "accept max min pattern step dirName defaultValue:value useMap"],
            [boolean, "multiple formNoValidate:formnovalidate defaultChecked:checked"],
            [url, "src"],
            [integer, [["maxLength", "maxlength", length], ["minLength", "minlength", length],
                ["size", "size", { min: 1, initial: 20 }]]],
        ]);
        reflect("HTMLInputElement HTMLButtonElement", [
            [string, "formTarget"],
            [boolean, "formNoValidate"],
            [oneOf, [["formEnctype", "formenctype", enctypes, "", enctypes[0]],
                ["formMethod", "formmethod", methods, "", "get"],
                ["popoverTargetAction", "popovertargetaction", ["toggle", "show", "hide"], "toggle"]]],
        ]);
        for (const name of ["HTMLInputElement", "HTMLButtonElement"]) {
            Object.defineProperty(globalThis[name].prototype, "formAction", {
                get() {
                    const action = this.getAttribute("formaction");
                    if (!action) return this.ownerDocument.URL;
                    try { return new URL(action, this.baseURI).href; } catch { return action; }
                },
                set(value) { this.setAttribute("formaction", value); },
                configurable: true,
            });
        }
        reflect("HTMLFormElement", [[oneOf, [["autocomplete", "autocomplete", ["on", "off"], "on"]]]]);
        reflect("HTMLInputElement HTMLTextAreaElement HTMLSelectElement", [[string, "autocomplete"]]);
        reflect("HTMLInputElement", [[string, "align"], [boolean, "switch"]]);
        reflect("HTMLTextAreaElement", [
            [string, "wrap dirName"],
            [integer, [["maxLength", "maxlength", length], ["minLength", "minlength", length],
                ["rows", "rows", { min: 1, initial: 2 }], ["cols", "cols", { min: 1, initial: 20 }]]],
        ]);
        reflect("HTMLSelectElement", [
            [boolean, "multiple"], [integer, [["size", "size", natural]]],
        ]);
        reflect("HTMLOptionElement", [[boolean, "defaultSelected:selected"]]);
        reflect("HTMLOptGroupElement HTMLTrackElement", [[string, "label"]]);
        reflect("HTMLFormElement", [
            [string, "acceptCharset:accept-charset"],
            [boolean, "noValidate"],
            [oneOf, [["enctype", "enctype", enctypes, enctypes[0]],
                ["encoding", "enctype", enctypes, enctypes[0]],
                ["method", "method", methods, "get"]]],
            [tokens, "relList:rel"],
        ]);
        reflect("HTMLAnchorElement HTMLAreaElement", [
            [string, "download ping"], [tokens, "relList:rel"],
            [oneOf, [["referrerPolicy", "referrerpolicy", referrerPolicies]]],
        ]);
        reflect("HTMLAnchorElement", [[string, "hreflang charset coords rev shape"]]);
        reflect("HTMLAreaElement", [[string, "coords shape hreflang type"], [boolean, "noHref"]]);
        reflect("HTMLLinkElement", [
            [string, "hreflang charset rev imageSrcset imageSizes"], [tokens, "relList:rel sizes blocking"],
            [oneOf, [["referrerPolicy", "referrerpolicy", referrerPolicies],
                ["fetchPriority", "fetchpriority", ["high", "low", "auto"], "auto"]]],
        ]);
        reflect("HTMLLinkElement", [
            [oneOf, [["as", "as", ["fetch", "audio", "document", "embed", "font", "image", "manifest", "object",
                "report", "script", "sharedworker", "style", "track", "video", "worker", "xslt"]]]],
        ], true);
        reflect("HTMLScriptElement", [
            [string, "charset event"], [boolean, "noModule"], [tokens, "blocking"],
            [oneOf, [["referrerPolicy", "referrerpolicy", referrerPolicies],
                ["fetchPriority", "fetchpriority", ["high", "low", "auto"], "auto"]]],
        ]);
        reflect("HTMLImageElement", [
            [string, "srcset sizes useMap align border"], [boolean, "isMap"], [url, "longDesc lowsrc"],
            [oneOf, [["loading", "loading", ["lazy", "eager"], "eager"],
                ["decoding", "decoding", ["sync", "async", "auto"], "auto"],
                ["referrerPolicy", "referrerpolicy", referrerPolicies],
                ["fetchPriority", "fetchpriority", ["high", "low", "auto"], "auto"]]],
            [integer, [["hspace", "hspace", natural], ["vspace", "vspace", natural]]],
        ]);
        reflect("HTMLSourceElement", [[string, "srcset sizes"], [url, "src"]]);
        reflect("HTMLIFrameElement", [
            [string, "allow align frameBorder scrolling marginHeight marginWidth"],
            [boolean, "allowFullscreen"], [url, "longDesc"],
            [oneOf, [["loading", "loading", ["lazy", "eager"], "eager"]]],
        ]);
        reflect("HTMLIFrameElement", [[oneOf, [["referrerPolicy", "referrerpolicy", referrerPolicies]]]], true);
        reflect("HTMLFrameElement", [
            [string, "scrolling frameBorder marginHeight marginWidth"], [url, "src longDesc"], [boolean, "noResize"],
        ]);
        reflect("HTMLFrameSetElement", [[string, "cols rows"]]);
        reflect("HTMLMediaElement", [
            [boolean, "autoplay controls loop defaultMuted:muted"], [url, "src"],
            [oneOf, [["preload", "preload", ["none", "metadata", "auto"], "metadata"],
                ["loading", "loading", ["lazy", "eager"], "eager"]]],
        ]);
        reflect("HTMLVideoElement", [[url, "poster"], [boolean, "playsInline"]]);
        reflect("HTMLTrackElement", [
            [string, "srclang"], [boolean, "default"], [url, "src"],
            [oneOf, [["kind", "kind", ["subtitles", "captions", "descriptions", "chapters", "metadata"],
                "subtitles", "metadata"]]],
        ]);
        reflect("HTMLMetaElement", [[string, "content httpEquiv:http-equiv scheme"]]);
        reflect("HTMLTableCellElement", [
            [string, "headers abbr align axis height width ch:char chOff:charoff vAlign bgColor"],
            [boolean, "noWrap"],
            [oneOf, [["scope", "scope", ["row", "col", "rowgroup", "colgroup"]]]],
            [integer, [["colSpan", "colspan", { min: 1, max: 1000, initial: 1, clamp: true }],
                ["rowSpan", "rowspan", { min: 0, max: 65534, initial: 1, clamp: true }]]],
        ]);
        reflect("HTMLTableElement", [
            [string, "align bgColor border cellPadding cellSpacing frame rules summary width"],
        ]);
        reflect("HTMLTableSectionElement HTMLTableRowElement HTMLTableColElement", [
            [string, "align ch:char chOff:charoff vAlign"],
        ]);
        reflect("HTMLTableRowElement", [[string, "bgColor"]]);
        reflect("HTMLTableColElement", [
            [string, "width"],
            [integer, [["span", "span", { min: 1, max: 1000, initial: 1, clamp: true }]]],
        ]);
        reflect("HTMLOListElement", [
            [boolean, "reversed compact"], [integer, [["start", "start", { initial: 1 }]]],
        ]);
        reflect("HTMLUListElement HTMLMenuElement HTMLDListElement HTMLDirectoryElement", [[boolean, "compact"]]);
        reflect("HTMLQuoteElement HTMLModElement", [[url, "cite"]]);
        reflect("HTMLModElement HTMLTimeElement", [[string, "dateTime"]]);
        reflect("HTMLObjectElement", [
            [string, "useMap align archive code codeType standby border"], [boolean, "declare"], [url, "data codeBase"],
            [integer, [["hspace", "hspace", natural], ["vspace", "vspace", natural]]],
        ]);
        reflect("HTMLEmbedElement", [[string, "align"]]);
        reflect("HTMLObjectElement HTMLEmbedElement", [[string, "width height"]], true);
        reflect("HTMLParamElement", [[string, "valueType"]]);
        reflect("HTMLMarqueeElement", [
            [string, "bgColor height width"], [boolean, "trueSpeed"],
            [oneOf, [["behavior", "behavior", ["scroll", "slide", "alternate"], "scroll"],
                ["direction", "direction", ["up", "right", "down", "left"], "left"]]],
            [integer, [["hspace", "hspace", natural], ["vspace", "vspace", natural],
                ["scrollAmount", "scrollamount", { min: 0, initial: 6 }],
                ["scrollDelay", "scrolldelay", { min: 0, initial: 85 }]]],
        ]);
        reflect("HTMLHRElement", [[string, "align color size width"], [boolean, "noShade"]]);
        reflect("HTMLDivElement HTMLHeadingElement HTMLParagraphElement HTMLLegendElement HTMLTableCaptionElement", [
            [string, "align"],
        ]);
        reflect("HTMLPreElement", [[integer, "width"]]);
        reflect("HTMLBRElement", [[string, "clear"]]);
        reflect("HTMLFontElement", [[string, "color face size"]]);
        reflect("HTMLBodyElement", [[string, "text link vLink aLink bgColor background"]]);
        reflect("HTMLHtmlElement", [[string, "version"]]);

        reflect("HTMLElement", [
            [string, "accessKey"],
            [boolean, "inert"],
            [oneOf, [["enterKeyHint", "enterkeyhint",
                ["enter", "done", "go", "next", "previous", "search", "send"]],
            ["inputMode", "inputmode",
                ["none", "text", "tel", "url", "email", "numeric", "decimal", "search"]],
            ["autocapitalize", "autocapitalize", ["none", "sentences", "words", "characters"]]]],
        ]);
        // Of those with only some values, the values, and what an unknown and an empty one are.
        // There is no default, as scripts test for `null`. https://w3c.github.io/aria/#ARIAMixin
        const ariaValues = (attribute, values, invalid, empty) => ({
            get() {
                const value = this.getAttribute(attribute);
                if (value === null) return null;
                const lower = value.toLowerCase();
                return lower === "" ? empty : values.includes(lower) ? lower : invalid;
            },
            set: nullable(attribute).set,
        });
        const yesOrNo = ["true", "false"];
        const aria = (names, ...rest) =>
            names.split(" ").map((name) => [`aria${name}`, `aria-${name.toLowerCase()}`, ...rest]);
        reflect("Element", [[ariaValues, [
            ...aria("Atomic", yesOrNo, "false", "false"),
            ...aria("Busy Disabled Hidden Modal MultiLine MultiSelectable ReadOnly Required",
                yesOrNo, "false", "false"),
            ...aria("Expanded Selected", yesOrNo, null, null),
            ...aria("Checked Pressed", [...yesOrNo, "mixed"], null, null),
            ...aria("AutoComplete", ["inline", "list", "both", "none"], "none", "none"),
            ...aria("Current", [...yesOrNo, "page", "step", "location", "date", "time"], "true", "false"),
            ...aria("HasPopup", [...yesOrNo, "menu", "dialog", "listbox", "tree", "grid"], "false", "false"),
            ...aria("Invalid", [...yesOrNo, "spelling", "grammar"], "true", "false"),
            ...aria("Live", ["polite", "assertive", "off"], "off", "off"),
            ...aria("Orientation", ["horizontal", "vertical"], null, null),
            ...aria("Sort", ["ascending", "descending", "other", "none"], "none", "none"),
        ]]]);
        reflect("Element", [
            [string, "slot"],
            [nullable, ["role"].concat(("Atomic AutoComplete BrailleLabel BrailleRoleDescription Busy Checked " +
                "ColCount ColIndex ColIndexText ColSpan Current Description Disabled Expanded HasPopup Hidden " +
                "Invalid KeyShortcuts Label Level Live Modal MultiLine MultiSelectable Orientation Placeholder " +
                "PosInSet Pressed ReadOnly Relevant Required RoleDescription RowCount RowIndex RowIndexText " +
                "RowSpan Selected SetSize Sort ValueMax ValueMin ValueNow ValueText").split(" ")
                .map((name) => [`aria${name}`, `aria-${name.toLowerCase()}`]))],
        ]);
    }
