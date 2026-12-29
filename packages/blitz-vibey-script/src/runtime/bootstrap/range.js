    // https://dom.spec.whatwg.org/#ranges
    {
        const create = __blitz_create_range;
        const getPoints = __blitz_range_points;
        const setStart = __blitz_set_range_start;
        const setEnd = __blitz_set_range_end;
        const compare = __blitz_compare_points;
        const indexOf = __blitz_node_index;
        const getRects = __blitz_range_rects;
        const getBounds = __blitz_range_bounds;
        const parseFragment = __blitz_parse_fragment;
        const registry = customElements;

        const isText = (node) => node.nodeType === 3;
        const isCharacterData = (node) => isText(node) || node.nodeType === 8 || node.nodeType === 7;
        const lengthOf = (node) => isCharacterData(node) ? node.length : node.childNodes.length;
        const fail = (name, message) => { throw new DOMException(message, name); };
        const parentOf = (node) => node.parentNode ?? fail("InvalidNodeTypeError", "The node has no parent");
        // The node after `node` and its descendants
        const nextOutside = (node) => {
            while (node && !node.nextSibling) node = node.parentNode;
            return node?.nextSibling ?? null;
        };
        const next = (node) => node.firstChild ?? nextOutside(node);
        // The first node at or after a point
        const nodeAt = (node, offset) =>
            isCharacterData(node) ? node : node.childNodes[offset] ?? nextOutside(node);

        class AbstractRange {
            constructor() {
                if (new.target === AbstractRange) throw new TypeError("Illegal constructor");
            }
        }

        class StaticRange extends AbstractRange {
            constructor(init) {
                super();
                for (const name of ["startContainer", "startOffset", "endContainer", "endOffset"]) {
                    if (init?.[name] === undefined) throw new TypeError(`${name} is required`);
                    Object.defineProperty(this, name, { value: init[name], enumerable: true });
                }
            }
            get collapsed() {
                return this.startContainer === this.endContainer && this.startOffset === this.endOffset;
            }
        }

        class Range extends AbstractRange {
            #range = create(document, 0);
            get #points() { return getPoints(this.#range); }

            get startContainer() { return this.#points[0]; }
            get startOffset() { return this.#points[1]; }
            get endContainer() { return this.#points[2]; }
            get endOffset() { return this.#points[3]; }
            get collapsed() {
                const [start, startOffset, end, endOffset] = this.#points;
                return start === end && startOffset === endOffset;
            }
            get commonAncestorContainer() {
                let [node, , end] = this.#points;
                while (!node.contains(end)) node = node.parentNode;
                return node;
            }

            setStart(node, offset) { setStart(this.#range, node, offset); }
            setEnd(node, offset) { setEnd(this.#range, node, offset); }
            setStartBefore(node) { this.setStart(parentOf(node), indexOf(node)); }
            setStartAfter(node) { this.setStart(parentOf(node), indexOf(node) + 1); }
            setEndBefore(node) { this.setEnd(parentOf(node), indexOf(node)); }
            setEndAfter(node) { this.setEnd(parentOf(node), indexOf(node) + 1); }
            collapse(toStart = false) {
                const [start, startOffset, end, endOffset] = this.#points;
                if (toStart) this.setEnd(start, startOffset);
                else this.setStart(end, endOffset);
            }
            selectNode(node) {
                const parent = parentOf(node);
                const index = indexOf(node);
                this.setStart(parent, index);
                this.setEnd(parent, index + 1);
            }
            selectNodeContents(node) {
                this.setStart(node, 0);
                this.setEnd(node, lengthOf(node));
            }

            compareBoundaryPoints(how, source) {
                how = Number(how) & 0xffff;
                if (how > 3) fail("NotSupportedError", "The comparison is not one of the constants");
                const own = this.#points;
                const other = source.#points;
                const [a, b] = [[0, 0], [2, 0], [2, 2], [0, 2]][how];
                return compare(own[a], own[a + 1], other[b], other[b + 1])
                    ?? fail("WrongDocumentError", "The ranges are in different trees");
            }
            comparePoint(node, offset) {
                const [start, startOffset, end, endOffset] = this.#points;
                if (node.getRootNode() !== start.getRootNode()) {
                    fail("WrongDocumentError", "The node is in a different tree");
                }
                if (compare(node, offset, start, startOffset) < 0) return -1;
                return compare(node, offset, end, endOffset) > 0 ? 1 : 0;
            }
            isPointInRange(node, offset) {
                if (node.getRootNode() !== this.startContainer.getRootNode()) return false;
                return this.comparePoint(node, offset) === 0;
            }
            intersectsNode(node) {
                const [start, startOffset, end, endOffset] = this.#points;
                if (node.getRootNode() !== start.getRootNode()) return false;
                const parent = node.parentNode;
                if (!parent) return true;
                const index = indexOf(node);
                return compare(parent, index, end, endOffset) < 0
                    && compare(parent, index + 1, start, startOffset) > 0;
            }

            // Take the contents out, or copy them.
            #extract(isCopy) {
                const [start, startOffset, end, endOffset] = this.#points;
                const fragment = document.createDocumentFragment();
                if (this.collapsed) return fragment;
                const takeText = (node, from, to) => {
                    const copy = node.cloneNode();
                    copy.data = node.substringData(from, to - from);
                    fragment.appendChild(copy);
                    if (!isCopy) node.replaceData(from, to - from, "");
                };
                if (start === end && isCharacterData(start)) {
                    takeText(start, startOffset, endOffset);
                    return fragment;
                }

                const common = this.commonAncestorContainer;
                // The child of the common ancestor that a boundary is in
                const childWith = (node) => {
                    if (node === common) return null;
                    while (node.parentNode !== common) node = node.parentNode;
                    return node;
                };
                const first = childWith(start);
                const last = childWith(end);
                const contained = [...common.childNodes].slice(
                    first ? indexOf(first) + 1 : startOffset,
                    last ? indexOf(last) : endOffset,
                );
                const position = first ? [common, indexOf(first) + 1] : [start, startOffset];

                const takePart = (node, startOfPart, endOfPart) => {
                    if (isCharacterData(node)) return takeText(node, startOfPart[1], endOfPart[1]);
                    const copy = fragment.appendChild(node.cloneNode());
                    const part = new Range();
                    part.setStart(...startOfPart);
                    part.setEnd(...endOfPart);
                    copy.appendChild(part.#extract(isCopy));
                };
                if (first) takePart(first, [start, startOffset], [first, lengthOf(first)]);
                for (const node of contained) {
                    fragment.appendChild(isCopy ? node.cloneNode(true) : node);
                }
                if (last) takePart(last, [last, 0], [end, endOffset]);
                if (!isCopy) {
                    this.setStart(...position);
                    this.setEnd(...position);
                }
                return fragment;
            }
            cloneContents() { return this.#extract(true); }
            extractContents() { return this.#extract(false); }
            deleteContents() { this.#extract(false); }

            insertNode(node) {
                if (!(node instanceof Node)) throw new TypeError("The argument is not a node");
                const [start, startOffset] = this.#points;
                if (start.nodeType === 8 || start.nodeType === 7 || (isText(start) && !start.parentNode) || node === start) {
                    fail("HierarchyRequestError", "The node can't be inserted here");
                }
                let reference = isText(start) ? start : start.childNodes[startOffset] ?? null;
                const parent = reference ? reference.parentNode : start;
                if (node.contains(parent)) {
                    fail("HierarchyRequestError", "The node contains the start of the range");
                }
                if (isText(start)) reference = start.splitText(startOffset);
                if (node === reference) reference = reference.nextSibling;
                node.parentNode?.removeChild(node);
                const index = reference ? indexOf(reference) : lengthOf(parent);
                const count = node.nodeType === 11 ? lengthOf(node) : 1;
                parent.insertBefore(node, reference);
                if (this.collapsed) this.setEnd(parent, index + count);
            }
            surroundContents(newParent) {
                const [start, , end] = this.#points;
                const elementOf = (node) => isText(node) ? node.parentNode : node;
                if (start !== end && elementOf(start) !== elementOf(end)) {
                    fail("InvalidStateError", "The range contains a part of an element");
                }
                if (newParent.nodeType === 9 || newParent.nodeType === 11) {
                    fail("InvalidNodeTypeError", "The new parent must be an element");
                }
                const contents = this.extractContents();
                newParent.replaceChildren?.();
                this.insertNode(newParent);
                newParent.appendChild(contents);
                this.selectNode(newParent);
            }
            cloneRange() {
                const [start, startOffset, end, endOffset] = this.#points;
                const range = new Range();
                range.setStart(start, startOffset);
                range.setEnd(end, endOffset);
                return range;
            }
            detach() {}

            createContextualFragment(html) {
                const start = this.startContainer;
                const context = isCharacterData(start) ? start.parentNode : start;
                const fragment = parseFragment(context, String(html));
                if ((start.ownerDocument ?? start) === document) registry.upgrade(fragment);
                return fragment;
            }

            toString() {
                const [start, startOffset, end, endOffset] = this.#points;
                if (start === end && isText(start)) return start.substringData(startOffset, endOffset - startOffset);
                let text = "";
                let node = nodeAt(start, startOffset);
                if (isText(start)) text += start.data.slice(startOffset);
                if (isCharacterData(start)) node = next(start);
                const last = nodeAt(end, endOffset);
                for (; node && node !== last; node = next(node)) {
                    if (isText(node)) text += node.data;
                }
                if (isText(end)) text += end.data.slice(0, endOffset);
                return text;
            }

            getClientRects() { return getRects(this.#range); }
            getBoundingClientRect() { return getBounds(this.#range); }
        }
        for (const [value, name] of ["START_TO_START", "START_TO_END", "END_TO_END", "END_TO_START"].entries()) {
            for (const target of [Range, Range.prototype]) {
                Object.defineProperty(target, name, { value, enumerable: true });
            }
        }
        documentProto.createRange = () => new Range();
        documentProto.createExpression = (expression, resolver) => xpath().createExpression(expression, resolver);
        documentProto.createNSResolver = (node) => node;
        documentProto.evaluate = (...args) => xpath().evaluate(...args);

        // https://dom.spec.whatwg.org/#interface-treewalker
        const NodeFilter = {
            FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
            SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 0x1, SHOW_ATTRIBUTE: 0x2, SHOW_TEXT: 0x4,
            SHOW_CDATA_SECTION: 0x8, SHOW_ENTITY_REFERENCE: 0x10, SHOW_ENTITY: 0x20,
            SHOW_PROCESSING_INSTRUCTION: 0x40, SHOW_COMMENT: 0x80, SHOW_DOCUMENT: 0x100,
            SHOW_DOCUMENT_TYPE: 0x200, SHOW_DOCUMENT_FRAGMENT: 0x400, SHOW_NOTATION: 0x800,
        };
        const { FILTER_ACCEPT, FILTER_REJECT, FILTER_SKIP } = NodeFilter;
        const secret = {};
        class TreeWalker {
            #root; #whatToShow; #filter; #current; #isActive = false;
            constructor(key, root, whatToShow, filter) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#root = this.#current = root;
                this.#whatToShow = whatToShow;
                this.#filter = filter;
            }
            get root() { return this.#root; }
            get whatToShow() { return this.#whatToShow; }
            get filter() { return this.#filter; }
            get currentNode() { return this.#current; }
            set currentNode(node) {
                if (!(node instanceof Node)) throw new TypeError("The value is not a node");
                this.#current = node;
            }
            #test(node) {
                if (this.#isActive) fail("InvalidStateError", "The filter is running already");
                if (!((this.#whatToShow >>> (node.nodeType - 1)) & 1)) return FILTER_SKIP;
                const filter = this.#filter;
                if (filter === null) return FILTER_ACCEPT;
                this.#isActive = true;
                try {
                    return Number(typeof filter === "function" ? filter(node) : filter.acceptNode(node));
                } finally {
                    this.#isActive = false;
                }
            }
            #accept(node) { return this.#current = node; }
            parentNode() {
                let node = this.#current;
                while (node && node !== this.#root) {
                    node = node.parentNode;
                    if (node && this.#test(node) === FILTER_ACCEPT) return this.#accept(node);
                }
                return null;
            }
            #child(first, sibling) {
                let node = this.#current[first];
                while (node) {
                    const result = this.#test(node);
                    if (result === FILTER_ACCEPT) return this.#accept(node);
                    if (result === FILTER_SKIP && node[first]) {
                        node = node[first];
                        continue;
                    }
                    while (!node[sibling]) {
                        node = node.parentNode;
                        if (!node || node === this.#root || node === this.#current) return null;
                    }
                    node = node[sibling];
                }
                return null;
            }
            firstChild() { return this.#child("firstChild", "nextSibling"); }
            lastChild() { return this.#child("lastChild", "previousSibling"); }
            #sibling(first, sibling) {
                let node = this.#current;
                if (node === this.#root) return null;
                while (true) {
                    let other = node[sibling];
                    while (other) {
                        node = other;
                        const result = this.#test(node);
                        if (result === FILTER_ACCEPT) return this.#accept(node);
                        other = result === FILTER_REJECT ? null : node[first];
                        other ??= node[sibling];
                    }
                    node = node.parentNode;
                    if (!node || node === this.#root || this.#test(node) === FILTER_ACCEPT) return null;
                }
            }
            nextSibling() { return this.#sibling("firstChild", "nextSibling"); }
            previousSibling() { return this.#sibling("lastChild", "previousSibling"); }
            nextNode() {
                let node = this.#current;
                let result = FILTER_ACCEPT;
                while (true) {
                    while (result !== FILTER_REJECT && node.firstChild) {
                        node = node.firstChild;
                        result = this.#test(node);
                        if (result === FILTER_ACCEPT) return this.#accept(node);
                    }
                    while (node && node !== this.#root && !node.nextSibling) node = node.parentNode;
                    if (!node || node === this.#root) return null;
                    node = node.nextSibling;
                    result = this.#test(node);
                    if (result === FILTER_ACCEPT) return this.#accept(node);
                }
            }
            previousNode() {
                let node = this.#current;
                while (node !== this.#root) {
                    let sibling = node.previousSibling;
                    while (sibling) {
                        node = sibling;
                        let result = this.#test(node);
                        while (result !== FILTER_REJECT && node.lastChild) {
                            node = node.lastChild;
                            result = this.#test(node);
                        }
                        if (result === FILTER_ACCEPT) return this.#accept(node);
                        sibling = node.previousSibling;
                    }
                    if (node === this.#root || !node.parentNode) return null;
                    node = node.parentNode;
                    if (this.#test(node) === FILTER_ACCEPT) return this.#accept(node);
                }
                return null;
            }
        }
        documentProto.createTreeWalker = (root, whatToShow = 0xffffffff, filter = null) => {
            if (!(root instanceof Node)) throw new TypeError("The root is not a node");
            return new TreeWalker(secret, root, whatToShow >>> 0, filter ?? null);
        };

        const createPointer = __blitz_create_pointer;
        const getPointer = __blitz_get_pointer;
        const setPointer = __blitz_set_pointer;
        class NodeIterator {
            #root; #whatToShow; #filter; #pointer; #isActive = false;
            constructor(key, root, whatToShow, filter) {
                if (key !== secret) throw new TypeError("Illegal constructor");
                this.#root = root;
                this.#whatToShow = whatToShow;
                this.#filter = filter;
                // This follows the changes of the tree.
                this.#pointer = createPointer(root);
            }
            get root() { return this.#root; }
            get whatToShow() { return this.#whatToShow; }
            get filter() { return this.#filter; }
            get referenceNode() { return getPointer(this.#pointer)[0]; }
            get pointerBeforeReferenceNode() { return getPointer(this.#pointer)[1]; }
            #accepts(node) {
                if (this.#isActive) fail("InvalidStateError", "The filter is running already");
                if (!((this.#whatToShow >>> (node.nodeType - 1)) & 1)) return false;
                const filter = this.#filter;
                if (filter === null) return true;
                this.#isActive = true;
                try {
                    const result = typeof filter === "function" ? filter(node) : filter.acceptNode(node);
                    return Number(result) === FILTER_ACCEPT;
                } finally {
                    this.#isActive = false;
                }
            }
            nextNode() {
                let [node, isBefore] = getPointer(this.#pointer);
                do {
                    if (isBefore) {
                        isBefore = false;
                    } else {
                        let following = node.firstChild;
                        while (!following && node && node !== this.#root) {
                            following = node.nextSibling;
                            node = node.parentNode;
                        }
                        if (!following) return null;
                        node = following;
                    }
                } while (!this.#accepts(node));
                setPointer(this.#pointer, node, false);
                return node;
            }
            previousNode() {
                let [node, isBefore] = getPointer(this.#pointer);
                do {
                    if (!isBefore) {
                        isBefore = true;
                    } else {
                        if (node === this.#root) return null;
                        let preceding = node.previousSibling;
                        while (preceding?.lastChild) preceding = preceding.lastChild;
                        node = preceding ?? node.parentNode;
                        if (!node) return null;
                    }
                } while (!this.#accepts(node));
                setPointer(this.#pointer, node, true);
                return node;
            }
            // It does nothing, according to the standard.
            detach() {}
        }
        documentProto.createNodeIterator = (root, whatToShow = 0xffffffff, filter = null) => {
            if (!(root instanceof Node)) throw new TypeError("The root is not a node");
            return new NodeIterator(secret, root, whatToShow >>> 0, filter ?? null);
        };

        documentProto.adoptNode = (node) => {
            if (!(node instanceof Node)) throw new TypeError("The argument is not a node");
            if (node.nodeType === 9) fail("NotSupportedError", "A document can't be adopted");
            if (node instanceof ShadowRoot) fail("HierarchyRequestError", "A shadow root can't be adopted");
            node.parentNode?.removeChild(node);
            return node;
        };

        for (const [name, value] of Object.entries({
            AbstractRange, StaticRange, Range, TreeWalker, NodeIterator, NodeFilter,
        })) {
            if (value.prototype) {
                Object.defineProperty(value.prototype, Symbol.toStringTag, { value: name, configurable: true });
            }
            Object.defineProperty(globalThis, name, {
                value, writable: true, enumerable: false, configurable: true,
            });
        }
    }
