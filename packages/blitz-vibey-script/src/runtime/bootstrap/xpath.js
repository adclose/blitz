// XPath 1.0 queries. https://www.w3.org/TR/1999/REC-xpath-19991116/
(function () {
    const syntaxError = (expression) => new DOMException(`'${expression}' isn't a valid XPath expression`, "SyntaxError");
    const HTML = "http://www.w3.org/1999/xhtml";
    const axes = new Set([
        "ancestor", "ancestor-or-self", "attribute", "child", "descendant", "descendant-or-self", "following",
        "following-sibling", "namespace", "parent", "preceding", "preceding-sibling", "self",
    ]);
    const nodeTypes = new Set(["comment", "text", "processing-instruction", "node"]);
    const operators = ["or", "and", "=", "!=", "<=", "<", ">=", ">", "+", "-", "*", "div", "mod", "|"];

    const tokenize = (expression) => {
        const pattern = /\s*(?:(\d+(?:\.\d*)?|\.\d+)|("[^"]*"|'[^']*')|(\$?[\p{L}_][\p{L}\p{N}_.\-]*(?::(?!:)(?:[\p{L}_][\p{L}\p{N}_.\-]*|\*))?)|(::|\/\/|\.\.|!=|<=|>=|[()[\].@,/|+\-=<>*])|($))/uy;
        const tokens = [];
        for (;;) {
            const match = pattern.exec(expression);
            if (!match) throw syntaxError(expression);
            const [, number, string, name, symbol] = match;
            if (number !== undefined) tokens.push({ type: "number", value: Number(number) });
            else if (string !== undefined) tokens.push({ type: "string", value: string.slice(1, -1) });
            else if (name !== undefined || symbol !== undefined) {
                // Whether `*`, `and` and the like are operators depends on what is before.
                const last = tokens.at(-1);
                const isAfterOperand = last && !(last.type === "operator" ||
                    (last.type === "symbol" && ["@", "::", "(", "[", ",", "/", "//"].includes(last.value)));
                const text = name ?? symbol;
                const isOperator = operators.includes(text) && (isAfterOperand || (symbol && symbol !== "*"));
                tokens.push({ type: isOperator ? "operator" : name ? "name" : "symbol", value: text });
            } else return tokens;
        }
    };

    // Node sets are arrays in document order. Other values are strings, numbers and booleans.
    const isAttribute = (node) => node.nodeType === 2;
    const parentOf = (node) => (isAttribute(node) ? node.ownerElement : node.parentNode);
    const compare = (a, b) => {
        if (a === b) return 0;
        const [first, second] = [isAttribute(a) ? a.ownerElement : a, isAttribute(b) ? b.ownerElement : b];
        if (first === second) {
            if (!isAttribute(a)) return -1;
            if (!isAttribute(b)) return 1;
            const all = [...first.attributes];
            return all.indexOf(a) - all.indexOf(b);
        }
        return first.compareDocumentPosition(second) & 4 ? -1 : 1;
    };
    const sorted = (nodes) => [...new Set(nodes)].sort(compare);
    const stringOf = (node) => (isAttribute(node) ? node.value : node.nodeType === 9 ? node.documentElement?.textContent : node.textContent) ?? "";
    const toString = (value) => {
        if (Array.isArray(value)) return value.length > 0 ? stringOf(value[0]) : "";
        return String(value);
    };
    const toNumber = (value) => {
        if (typeof value === "number") return value;
        if (typeof value === "boolean") return Number(value);
        const text = toString(value).trim();
        return /^-?(\d+(\.\d*)?|\.\d+)$/.test(text) ? Number(text) : NaN;
    };
    const toBoolean = (value) => (Array.isArray(value) ? value.length > 0 : Boolean(value));
    const compareValues = (a, b, operator) => {
        const test = {
            "=": (a, b) => a === b, "!=": (a, b) => a !== b,
            "<": (a, b) => a < b, "<=": (a, b) => a <= b, ">": (a, b) => a > b, ">=": (a, b) => a >= b,
        }[operator];
        const isEquality = operator === "=" || operator === "!=";
        const convert = (a, b) => {
            if (!isEquality) return test(toNumber(a), toNumber(b));
            if (typeof a === "boolean" || typeof b === "boolean") return test(toBoolean(a), toBoolean(b));
            if (typeof a === "number" || typeof b === "number") return test(toNumber(a), toNumber(b));
            return test(toString(a), toString(b));
        };
        const [first, second] = [a, b].map((value, index) => {
            const other = index === 0 ? b : a;
            return Array.isArray(value) && typeof other !== "boolean" ? value.map(stringOf) : [value];
        });
        return first.some((a) => second.some((b) => convert(a, b)));
    };

    const functions = {
        last: [0, 0, ({ size }) => size],
        position: [0, 0, ({ position }) => position],
        count: [1, 1, (context, nodes) => nodes.length],
        id: [1, 1, ({ node }, value) => {
            const ids = (Array.isArray(value) ? value.map(stringOf).join(" ") : toString(value)).split(/\s+/);
            const owner = node.nodeType === 9 ? node : node.ownerDocument;
            return sorted(ids.map((id) => id && owner.getElementById(id)).filter(Boolean));
        }],
        "local-name": [0, 1, ({ node }, nodes = [node]) => nodes[0]?.localName ?? nodes[0]?.target ?? ""],
        "namespace-uri": [0, 1, ({ node }, nodes = [node]) => nodes[0]?.namespaceURI ?? ""],
        name: [0, 1, ({ node }, nodes = [node]) => {
            const [first] = nodes;
            if (!first) return "";
            return first.nodeType === 1 || isAttribute(first) ? first.nodeName : first.target ?? "";
        }],
        string: [0, 1, ({ node }, value = [node]) => toString(value)],
        concat: [2, Infinity, (context, ...values) => values.map(toString).join("")],
        "starts-with": [2, 2, (context, text, start) => toString(text).startsWith(toString(start))],
        contains: [2, 2, (context, text, part) => toString(text).includes(toString(part))],
        "substring-before": [2, 2, (context, text, part) => {
            text = toString(text);
            const index = text.indexOf(toString(part));
            return index < 0 ? "" : text.slice(0, index);
        }],
        "substring-after": [2, 2, (context, text, part) => {
            [text, part] = [toString(text), toString(part)];
            const index = text.indexOf(part);
            return index < 0 ? "" : text.slice(index + part.length);
        }],
        substring: [2, 3, (context, text, start, length = Infinity) => {
            const round = (value) => Math.floor(toNumber(value) + 0.5);
            const first = round(start);
            const end = first + round(length);
            return [...toString(text)].filter((_, index) => index + 1 >= first && index + 1 < end).join("");
        }],
        "string-length": [0, 1, ({ node }, value = [node]) => [...toString(value)].length],
        "normalize-space": [0, 1, ({ node }, value = [node]) => toString(value).replace(/[ \t\r\n]+/g, " ").replace(/^ | $/g, "")],
        translate: [3, 3, (context, text, from, to) => {
            [from, to] = [[...toString(from)], [...toString(to)]];
            return [...toString(text)].map((character) => {
                const index = from.indexOf(character);
                return index < 0 ? character : to[index] ?? "";
            }).join("");
        }],
        boolean: [1, 1, (context, value) => toBoolean(value)],
        not: [1, 1, (context, value) => !toBoolean(value)],
        true: [0, 0, () => true],
        false: [0, 0, () => false],
        lang: [1, 1, ({ node }, value) => {
            const wanted = toString(value).toLowerCase();
            const language = (node.nodeType === 1 ? node : parentOf(node))?.closest?.("[lang]")?.getAttribute("lang").toLowerCase();
            return language === wanted || Boolean(language?.startsWith(`${wanted}-`));
        }],
        number: [0, 1, ({ node }, value = [node]) => toNumber(value)],
        sum: [1, 1, (context, nodes) => nodes.reduce((sum, node) => sum + toNumber([node]), 0)],
        floor: [1, 1, (context, value) => Math.floor(toNumber(value))],
        ceiling: [1, 1, (context, value) => Math.ceil(toNumber(value))],
        round: [1, 1, (context, value) => Math.floor(toNumber(value) + 0.5)],
    };

    // Each part becomes a function from the context to its value.
    const compile = (expression, resolver) => {
        const tokens = tokenize(expression);
        let index = 0;
        const fail = () => { throw syntaxError(expression); };
        const is = (value, offset = 0) => {
            const token = tokens[index + offset];
            return token !== undefined && token.type !== "string" && token.type !== "number" && token.value === value;
        };
        const accept = (value) => is(value) && Boolean(++index);
        const expect = (value) => accept(value) || fail();

        const binary = (names, next, apply) => () => {
            let left = next();
            for (;;) {
                const token = tokens[index];
                if (token?.type !== "operator" || !names.includes(token.value)) return left;
                index += 1;
                const [first, second] = [left, next()];
                left = (context) => apply(token.value, first, second, context);
            }
        };
        const union = binary(["|"], () => parsePath(), (_, a, b, context) => {
            const [first, second] = [a(context), b(context)];
            if (!Array.isArray(first) || !Array.isArray(second)) throw new TypeError("Only sets of nodes can be united");
            return sorted([...first, ...second]);
        });
        const unary = () => {
            let count = 0;
            while (accept("-")) count += 1;
            const value = union();
            if (count === 0) return value;
            return (context) => (count % 2 ? -1 : 1) * toNumber(value(context));
        };
        const product = binary(["*", "div", "mod"], unary, (operator, a, b, context) => {
            const [first, second] = [toNumber(a(context)), toNumber(b(context))];
            return operator === "*" ? first * second : operator === "div" ? first / second : first % second;
        });
        const sum = binary(["+", "-"], product, (operator, a, b, context) => {
            const second = toNumber(b(context));
            return toNumber(a(context)) + (operator === "+" ? second : -second);
        });
        const relation = binary(["<", "<=", ">", ">="], sum, (operator, a, b, context) => compareValues(a(context), b(context), operator));
        const equality = binary(["=", "!="], relation, (operator, a, b, context) => compareValues(a(context), b(context), operator));
        const and = binary(["and"], equality, (_, a, b, context) => toBoolean(a(context)) && toBoolean(b(context)));
        const parseExpression = binary(["or"], and, (_, a, b, context) => toBoolean(a(context)) || toBoolean(b(context)));

        const parsePredicates = () => {
            const predicates = [];
            while (accept("[")) {
                predicates.push(parseExpression());
                expect("]");
            }
            return predicates;
        };
        const filter = (nodes, predicates) => predicates.reduce((nodes, predicate) => nodes.filter((node, index) => {
            const value = predicate({ node, position: index + 1, size: nodes.length });
            return typeof value === "number" ? value === index + 1 : toBoolean(value);
        }), nodes);

        const parseTest = (axis) => {
            const token = tokens[index++] ?? fail();
            if (token.type === "name" && nodeTypes.has(token.value) && is("(")) {
                index += 1;
                const target = token.value === "processing-instruction" && tokens[index]?.type === "string" ? tokens[index++].value : null;
                expect(")");
                const types = { comment: [8], text: [3, 4], "processing-instruction": [7] }[token.value];
                return (node) => !types || (types.includes(node.nodeType) && (target === null || node.target === target));
            }
            const principal = axis === "attribute" ? 2 : 1;
            if (token.value === "*") return (node) => node.nodeType === principal;
            if (token.type !== "name" || token.value.startsWith("$")) fail();
            const [local, prefix] = token.value.split(":").reverse();
            let namespace = null;
            if (prefix !== undefined) {
                namespace = typeof resolver === "function" ? resolver(prefix) : resolver?.lookupNamespaceURI?.(prefix);
                if (!namespace) throw new DOMException(`The prefix '${prefix}' isn't known`, "NamespaceError");
            }
            return (node) => {
                if (node.nodeType !== principal) return false;
                if (prefix !== undefined) return node.namespaceURI === namespace && (local === "*" || node.localName === local);
                // The names of HTML elements ignore the case.
                const isHtml = node.ownerDocument?.contentType === "text/html" &&
                    (principal === 2 ? node.ownerElement : node)?.namespaceURI === HTML;
                if (isHtml) return node.localName === local.toLowerCase();
                return !node.namespaceURI && node.localName === local;
            };
        };

        const descendants = (node, result) => {
            for (let child = node.firstChild; child; child = child.nextSibling) {
                result.push(child);
                descendants(child, result);
            }
            return result;
        };
        // In the order of the axis, which goes backwards for some
        const along = (node, axis) => {
            const result = [];
            switch (axis) {
                case "self": return [node];
                case "child": return isAttribute(node) ? [] : [...node.childNodes];
                case "parent": return [parentOf(node)].filter(Boolean);
                case "attribute": return node.nodeType === 1 ? [...node.attributes] : [];
                case "descendant": return isAttribute(node) ? [] : descendants(node, result);
                case "descendant-or-self": return isAttribute(node) ? [node] : descendants(node, [node]);
                case "ancestor-or-self":
                    result.push(node);
                // falls through
                case "ancestor":
                    for (let parent = parentOf(node); parent; parent = parentOf(parent)) result.push(parent);
                    return result;
                case "following-sibling":
                    if (isAttribute(node)) return [];
                    for (let next = node.nextSibling; next; next = next.nextSibling) result.push(next);
                    return result;
                case "preceding-sibling":
                    if (isAttribute(node)) return [];
                    for (let next = node.previousSibling; next; next = next.previousSibling) result.push(next);
                    return result;
                case "following":
                    if (isAttribute(node)) descendants(node = node.ownerElement, result);
                    for (; node; node = node.parentNode) {
                        for (let next = node.nextSibling; next; next = next.nextSibling) {
                            result.push(next);
                            descendants(next, result);
                        }
                    }
                    return result;
                case "preceding":
                    if (isAttribute(node)) node = node.ownerElement;
                    for (; node; node = node.parentNode) {
                        for (let next = node.previousSibling; next; next = next.previousSibling) {
                            result.push(...descendants(next, [next]).reverse());
                        }
                    }
                    return result;
                default: return [];
            }
        };
        const step = (axis, test, predicates) => (nodes) => {
            const all = nodes.flatMap((node) => filter(along(node, axis).filter(test), predicates));
            return nodes.length === 1 && !/^(ancestor|preceding)/.test(axis) ? all : sorted(all);
        };
        const everything = step("descendant-or-self", () => true, []);
        const parseStep = () => {
            if (accept(".")) return step("self", () => true, []);
            if (accept("..")) return step("parent", () => true, []);
            let axis = "child";
            if (accept("@")) axis = "attribute";
            else if (is("::", 1)) {
                axis = tokens[index].value;
                if (!axes.has(axis)) fail();
                index += 2;
            }
            const test = parseTest(axis);
            return step(axis, test, parsePredicates());
        };
        const startsStep = () => {
            const token = tokens[index];
            return token !== undefined && (token.type === "name" || ["*", ".", "..", "@"].includes(token.value)) &&
                token.type !== "string" && token.type !== "operator";
        };
        const parseSteps = (steps) => {
            for (;;) {
                steps.push(parseStep());
                if (accept("//")) steps.push(everything);
                else if (!accept("/")) return steps;
            }
        };
        const run = (nodes, steps) => steps.reduce((nodes, step) => step(nodes), nodes);
        const rootOf = (node) => {
            for (let parent; (parent = parentOf(node)); node = parent);
            return node;
        };

        const parsePrimary = () => {
            const token = tokens[index];
            if (token === undefined) fail();
            if (token.type === "string" || token.type === "number") {
                index += 1;
                return () => token.value;
            }
            if (accept("(")) {
                const value = parseExpression();
                expect(")");
                return value;
            }
            if (token.type === "name" && is("(", 1) && !nodeTypes.has(token.value)) {
                index += 2;
                const values = [];
                if (!accept(")")) {
                    do values.push(parseExpression()); while (accept(","));
                    expect(")");
                }
                if (!Object.hasOwn(functions, token.value)) fail();
                const [least, most, call] = functions[token.value];
                if (values.length < least || values.length > most) fail();
                return (context) => call(context, ...values.map((value) => value(context)));
            }
            return null;
        };
        const parsePath = () => {
            if (accept("//")) {
                const steps = parseSteps([everything]);
                return ({ node }) => run([rootOf(node)], steps);
            }
            if (accept("/")) {
                const steps = startsStep() ? parseSteps([]) : [];
                return ({ node }) => run([rootOf(node)], steps);
            }
            const primary = parsePrimary();
            if (primary === null) {
                const steps = parseSteps([]);
                return ({ node }) => run([node], steps);
            }
            const predicates = parsePredicates();
            const steps = accept("//") ? parseSteps([everything]) : accept("/") ? parseSteps([]) : [];
            if (predicates.length === 0 && steps.length === 0) return primary;
            return (context) => {
                const nodes = primary(context);
                if (!Array.isArray(nodes)) throw new TypeError("This isn't a set of nodes");
                return run(filter(nodes, predicates), steps);
            };
        };

        const value = parseExpression();
        if (index !== tokens.length) fail();
        return value;
    };

    const types = [
        "ANY_TYPE", "NUMBER_TYPE", "STRING_TYPE", "BOOLEAN_TYPE", "UNORDERED_NODE_ITERATOR_TYPE", "ORDERED_NODE_ITERATOR_TYPE",
        "UNORDERED_NODE_SNAPSHOT_TYPE", "ORDERED_NODE_SNAPSHOT_TYPE", "ANY_UNORDERED_NODE_TYPE", "FIRST_ORDERED_NODE_TYPE",
    ];
    const secret = {};
    class XPathResult {
        #type;
        #value;
        #index = 0;
        constructor(key, type, value) {
            if (key !== secret) throw new TypeError("Illegal constructor");
            if (type === 0) {
                type = { number: 1, string: 2, boolean: 3 }[typeof value] ?? 4;
            }
            if (type > 3 && !Array.isArray(value)) throw new TypeError("The result isn't a set of nodes");
            this.#type = type;
            this.#value = type === 1 ? toNumber(value) : type === 2 ? toString(value) : type === 3 ? toBoolean(value) : value;
        }
        #get(...types) {
            if (!types.includes(this.#type)) throw new TypeError("The result has another type");
            return this.#value;
        }
        get resultType() { return this.#type; }
        get numberValue() { return this.#get(1); }
        get stringValue() { return this.#get(2); }
        get booleanValue() { return this.#get(3); }
        get singleNodeValue() { return this.#get(8, 9)[0] ?? null; }
        get invalidIteratorState() { return false; }
        get snapshotLength() { return this.#get(6, 7).length; }
        iterateNext() { return this.#get(4, 5)[this.#index++] ?? null; }
        snapshotItem(index) { return this.#get(6, 7)[index] ?? null; }
    }
    types.forEach((name, value) => {
        for (const target of [XPathResult, XPathResult.prototype]) Object.defineProperty(target, name, { value, enumerable: true });
    });
    class XPathExpression {
        #evaluate;
        constructor(key, evaluate) {
            if (key !== secret) throw new TypeError("Illegal constructor");
            this.#evaluate = evaluate;
        }
        evaluate(node, type = 0) {
            if (typeof node?.nodeType !== "number") throw new TypeError("The context has to be a node");
            type = Number(type);
            if (!types[type]) throw new TypeError("There is no such type of result");
            return new XPathResult(secret, type, this.#evaluate({ node, position: 1, size: 1 }));
        }
    }
    const createExpression = (expression, resolver = null) => new XPathExpression(secret, compile(String(expression), resolver));
    const evaluate = (expression, node, resolver = null, type = 0) => createExpression(expression, resolver).evaluate(node, type);
    class XPathEvaluator {
        createExpression(expression, resolver) { return createExpression(expression, resolver); }
        createNSResolver(node) { return node; }
        evaluate(expression, node, resolver, type) { return evaluate(expression, node, resolver, type); }
    }
    for (const constructor of [XPathResult, XPathExpression, XPathEvaluator]) {
        Object.defineProperty(constructor.prototype, Symbol.toStringTag, { value: constructor.name, configurable: true });
    }
    return { XPathResult, XPathExpression, XPathEvaluator, createExpression, evaluate };
})
