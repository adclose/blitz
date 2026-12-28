// The selection, and what keys do in elements whose content can be edited.
// https://w3c.github.io/selection-api/ and https://w3c.github.io/editing/
(function ({ natives, document, compare }) {
    const [select, clear, read, text, positionAt, caretRect] = natives;
    const fail = (name, message) => { throw new DOMException(message, name); };
    const isText = (node) => node.nodeType === 3;
    const lengthOf = (node) => (node.nodeType === 3 || node.nodeType === 8 ? node.length : node.childNodes.length);
    const indexOf = (node) => [].indexOf.call(node.parentNode.childNodes, node);
    const comparePoints = (a, b) => compare(a[0], a[1], b[0], b[1]) ?? 0;

    // --- The selection ---
    let range = null;
    let isBackward = false;
    // The user can have changed it.
    const update = () => {
        const points = read();
        if (points === undefined) return;
        if (points.length === 0) {
            range = null;
            return;
        }
        const [anchor, anchorOffset, focus, focusOffset] = points;
        setPoints([anchor, anchorOffset], [focus, focusOffset]);
    };
    const setPoints = (anchor, focus) => {
        isBackward = comparePoints(anchor, focus) > 0;
        const [start, end] = isBackward ? [focus, anchor] : [anchor, focus];
        range = document.createRange();
        range.setStart(...start);
        range.setEnd(...end);
    };
    const ends = () => {
        const start = [range.startContainer, range.startOffset];
        const end = [range.endContainer, range.endOffset];
        return isBackward ? [end, start] : [start, end];
    };
    const show = () => {
        if (range) {
            const [anchor, focus] = ends();
            select(...anchor, ...focus);
        } else clear();
    };
    const check = (node, offset) => {
        if (typeof node?.nodeType !== "number") throw new TypeError("This isn't a Node");
        if (node.nodeType === 10) fail("InvalidNodeTypeError", "A doctype can't be selected");
        offset = Number(offset) >>> 0;
        if (offset > lengthOf(node)) fail("IndexSizeError", "Selection offset exceeds the node's length");
        return [node, offset];
    };
    const isInDocument = (node) => node.isConnected && node.ownerDocument === document || node === document;
    const secret = {};
    class Selection {
        constructor(key) { if (key !== secret) throw new TypeError("Illegal constructor"); }
        #ends() {
            update();
            return range && isInDocument(range.startContainer) ? ends() : [[null, 0], [null, 0]];
        }
        get anchorNode() { return this.#ends()[0][0]; }
        get anchorOffset() { return this.#ends()[0][1]; }
        get focusNode() { return this.#ends()[1][0]; }
        get focusOffset() { return this.#ends()[1][1]; }
        get baseNode() { return this.anchorNode; }
        get baseOffset() { return this.anchorOffset; }
        get extentNode() { return this.focusNode; }
        get extentOffset() { return this.focusOffset; }
        get isCollapsed() { update(); return range === null || range.collapsed; }
        get rangeCount() { update(); return range && isInDocument(range.startContainer) ? 1 : 0; }
        get type() { return this.rangeCount === 0 ? "None" : range.collapsed ? "Caret" : "Range"; }
        get direction() { return this.isCollapsed ? "none" : isBackward ? "backward" : "forward"; }
        getRangeAt(index) {
            if (Number(index) !== 0 || this.rangeCount === 0) fail("IndexSizeError", "There is no such range");
            return range;
        }
        addRange(added) {
            if (!(added instanceof Range)) throw new TypeError("This isn't a Range");
            // Only one range is supported, as in most browsers, and the first one stays.
            if (this.rangeCount > 0 || !isInDocument(added.startContainer)) return;
            range = added;
            isBackward = false;
            show();
        }
        removeRange(removed) {
            if (!(removed instanceof Range)) throw new TypeError("This isn't a Range");
            if (this.rangeCount === 0 || range !== removed) fail("NotFoundError", "The range isn't selected");
            this.removeAllRanges();
        }
        removeAllRanges() {
            range = null;
            clear();
        }
        empty() { this.removeAllRanges(); }
        setBaseAndExtent(...args) {
            if (args.length < 4) throw new TypeError("setBaseAndExtent requires four arguments");
            const [anchor, focus] = [check(args[0], args[1]), check(args[2], args[3])];
            if (!isInDocument(anchor[0]) || !isInDocument(focus[0])) return;
            setPoints(anchor, focus);
            show();
        }
        collapse(node, offset = 0) {
            if (node === null) return this.removeAllRanges();
            const point = check(node, offset);
            if (!isInDocument(node)) return;
            setPoints(point, point);
            show();
        }
        setPosition(node, offset) { this.collapse(node, offset); }
        collapseToStart() {
            if (this.rangeCount === 0) fail("InvalidStateError", "Nothing is selected");
            this.collapse(range.startContainer, range.startOffset);
        }
        collapseToEnd() {
            if (this.rangeCount === 0) fail("InvalidStateError", "Nothing is selected");
            this.collapse(range.endContainer, range.endOffset);
        }
        extend(node, offset = 0) {
            const point = check(node, offset);
            if (!isInDocument(node)) return;
            if (this.rangeCount === 0) fail("InvalidStateError", "Nothing is selected");
            setPoints(ends()[0], point);
            show();
        }
        selectAllChildren(node) {
            const [end] = [check(node, lengthOf(node))];
            this.setBaseAndExtent(node, 0, ...end);
        }
        containsNode(node, allowPartial = false) {
            if (this.rangeCount === 0 || !isInDocument(node)) return false;
            if (allowPartial) return range.intersectsNode(node);
            const parent = node.parentNode;
            if (!parent) return false;
            const index = indexOf(node);
            return range.isPointInRange(parent, index) && range.isPointInRange(parent, index + 1);
        }
        deleteFromDocument() {
            if (this.rangeCount === 0) return;
            range.deleteContents();
            show();
        }
        modify(alter, direction, granularity) {
            if (this.rangeCount === 0) return;
            const isForward = /^(forward|right)$/i.test(direction);
            granularity = String(granularity).toLowerCase();
            const isExtending = String(alter).toLowerCase() === "extend";
            if (!isExtending && !range.collapsed && granularity === "character") {
                return isForward ? this.collapseToEnd() : this.collapseToStart();
            }
            const point = moved(ends()[1], isForward, granularity);
            if (isExtending) this.extend(...point);
            else this.collapse(...point);
        }
        toString() {
            update();
            return range === null ? "" : text();
        }
    }
    Object.defineProperty(Selection.prototype, Symbol.toStringTag, { value: "Selection", configurable: true });
    const selection = new Selection(secret);

    // --- Moving through text ---
    const inlineNames = /^(a|abbr|b|bdi|bdo|big|cite|code|data|dfn|em|font|i|kbd|label|mark|q|s|samp|small|span|strike|strong|sub|sup|time|tt|u|var)$/;
    const isBlock = (node) => {
        if (node.nodeType !== 1 || node.localName === "br") return false;
        const { display } = getComputedStyle(node);
        return display ? !/^(inline|contents|none|ruby)/.test(display) : !inlineNames.test(node.localName);
    };
    const hostOf = (node) => {
        let host = null;
        const element = node.nodeType === 1 ? node : node.parentElement;
        for (let it = element?.isContentEditable ? element : null; it?.isContentEditable; it = it.parentElement) host = it;
        return host;
    };
    const blockOf = (node, host) => {
        for (let it = node; it && it !== host; it = it.parentNode) if (isBlock(it)) return it;
        return host;
    };
    const keepsSpaces = (node) => /pre|break-spaces/.test(getComputedStyle(node.nodeType === 1 ? node : node.parentElement).whiteSpace);
    const isShown = (node) => /[^\s]|\u00a0/.test(node.data) || (node.length > 0 && caretRect(node, 0) !== null && (keepsSpaces(node) || /^ +$/.test(node.data)));
    // The next or previous text or line break from a node, and whether another block began in between
    const neighbor = (node, isForward, host) => {
        const block = blockOf(node, host);
        const walker = document.createTreeWalker(host ?? document.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
        walker.currentNode = node;
        for (;;) {
            const next = isForward ? walker.nextNode() : walker.previousNode();
            if (!next) return null;
            if (isText(next) ? isShown(next) : /^(br|img|hr)$/.test(next.localName)) {
                return { node: next, isOtherBlock: blockOf(next, host) !== block };
            }
        }
    };
    // The text node and offset for a point, if there is text at it
    const inText = (node, offset, isForward) => {
        if (isText(node)) return [node, offset];
        const child = node.childNodes[isForward ? offset : offset - 1];
        const walker = child && document.createTreeWalker(child, NodeFilter.SHOW_TEXT);
        const found = child && (isText(child) ? child : isForward ? walker.nextNode() : (walker.lastChild(), walker.currentNode));
        return found && isText(found) ? [found, isForward ? 0 : found.length] : [node, offset];
    };
    const characterSize = (data, offset, isForward) => {
        const code = data.charCodeAt(isForward ? offset : offset - 1);
        let size = (code & 0xfc00) === (isForward ? 0xd800 : 0xdc00) ? 2 : 1;
        // Marks and joined emoji belong to what they follow.
        const rest = () => (isForward ? data.slice(offset + size) : data.slice(0, offset - size));
        if (code > 0x2ff || rest().charCodeAt(0) > 0x2ff) {
            const segments = [...new Intl.Segmenter().segment(data)];
            const segment = segments.find(({ index, segment }) => (isForward
                ? index + segment.length > offset : index + segment.length >= offset));
            if (segment) size = isForward ? segment.index + segment.segment.length - offset : offset - segment.index;
        }
        return size;
    };
    const wordEnd = (data, offset, isForward) => {
        const pattern = isForward ? /^[^\p{L}\p{N}_]*[\p{L}\p{N}_]*/u : /[\p{L}\p{N}_]*[^\p{L}\p{N}_]*$/u;
        const [match] = pattern.exec(isForward ? data.slice(offset) : data.slice(0, offset));
        return Math.max(match.length, 1);
    };
    const moved = (point, isForward, granularity) => {
        const host = hostOf(point[0]);
        let [node, offset] = inText(...point, isForward);
        const root = host ?? document.body;
        if (granularity === "documentboundary") return isForward ? [root, lengthOf(root)] : [root, 0];
        if (granularity === "line" || granularity === "lineboundary") {
            const caret = caretRect(node, offset);
            if (!caret) return point;
            const [x, y, height] = caret;
            const box = blockOf(node, host).getBoundingClientRect();
            const middle = y + height / 2;
            if (granularity === "lineboundary") return positionAt(isForward ? box.right - 1 : box.left + 1, middle) ?? point;
            // Boxes between the lines can have margins.
            for (let distance = height; distance < height * 5; distance += height / 2) {
                const found = positionAt(Math.max(x, box.left) + 0.5, middle + (isForward ? distance : -distance));
                if (found && root.contains(found[0])) {
                    const other = caretRect(...found);
                    if (other && Math.abs(other[1] - y) > 1) return found;
                }
            }
            return isForward ? [root, lengthOf(root)] : [root, 0];
        }
        if (/^(sentence|paragraph)/.test(granularity)) {
            const block = blockOf(node, host);
            return isForward ? [block, lengthOf(block)] : [block, 0];
        }
        if (isText(node) && (isForward ? offset < node.length : offset > 0)) {
            const size = granularity === "word" ? wordEnd(node.data, offset, isForward) : characterSize(node.data, offset, isForward);
            return [node, isForward ? offset + size : offset - size];
        }
        const next = neighbor(node.childNodes[offset] ?? node, isForward, root);
        if (!next) return point;
        if (!isText(next.node)) {
            const index = indexOf(next.node);
            return [next.node.parentNode, isForward && !next.isOtherBlock ? index + 1 : index];
        }
        const edge = [next.node, isForward ? 0 : next.node.length];
        return next.isOtherBlock ? edge : moved(edge, isForward, granularity);
    };

    // --- Editing ---
    const fire = (host, type, inputType, data, isCancelable, target) => {
        const event = new InputEvent(type, { bubbles: true, cancelable: isCancelable, composed: true, inputType, data });
        const ranges = target ? [new StaticRange(target)] : [];
        Object.defineProperty(event, "getTargetRanges", { value: () => ranges, configurable: true });
        return host.dispatchEvent(event);
    };
    const place = (node, offset) => selection.collapse(node, offset);
    const placeholder = (block) => {
        // An empty block has no height without this.
        if (!block.textContent && !block.querySelector("br, img, hr, input, video, canvas, svg")) {
            block.append(document.createElement("br"));
        }
    };
    const removeContents = (host) => {
        const blocks = [blockOf(range.startContainer, host), blockOf(range.endContainer, host)];
        // This stays, while the range would move out of both blocks.
        const point = [range.startContainer, range.startOffset];
        range.deleteContents();
        const [first, last] = blocks;
        if (first !== last && first !== host && last.isConnected && !last.contains(first)) {
            if (first.lastChild?.localName === "br") first.lastChild.remove();
            first.append(...last === host ? [] : last.childNodes);
            if (last !== host) last.remove();
            place(point[0], Math.min(point[1], lengthOf(point[0])));
        }
        placeholder(first);
        show();
    };
    const insertText = (text, host) => {
        if (!range.collapsed) removeContents(host);
        let [node, offset] = [range.startContainer, range.startOffset];
        if (!isText(node)) {
            const [before, after] = [node.childNodes[offset - 1], node.childNodes[offset]];
            if (before && isText(before)) [node, offset] = [before, before.length];
            else if (after && isText(after)) [node, offset] = [after, 0];
            else {
                const created = document.createTextNode("");
                // The text takes the place of what kept the block open.
                if (after?.localName === "br" && !after.nextSibling && !before) after.replaceWith(created);
                else node.insertBefore(created, after ?? null);
                [node, offset] = [created, 0];
            }
        }
        if (!keepsSpaces(node)) {
            // Spaces at the ends of lines and next to others would vanish.
            const { data } = node;
            text = text.replace(/ {2,}/g, (spaces) => "\u00a0".repeat(spaces.length));
            const isAtStart = offset === 0 || /\s/.test(data[offset - 1]);
            const isAtEnd = offset === data.length || /\s/.test(data[offset]);
            if (text === " " && (isAtStart || isAtEnd)) text = "\u00a0";
            else if (data[offset - 1] === "\u00a0" && offset > 1 && !/\s/.test(data[offset - 2]) && !/^\s/.test(text)) {
                node.replaceData(offset - 1, 1, " ");
            }
        }
        node.insertData(offset, text);
        place(node, offset + text.length);
    };
    const insertBreak = (host) => {
        if (!range.collapsed) removeContents(host);
        if (keepsSpaces(range.startContainer) && isText(range.startContainer)) {
            const isLast = range.startOffset === range.startContainer.length && !range.startContainer.nextSibling;
            return insertText(isLast && !range.startContainer.data.endsWith("\n") ? "\n\n" : "\n", host),
                isLast && place(range.startContainer, range.startOffset - (range.startContainer.data.endsWith("\n\n") ? 1 : 0));
        }
        const line = document.createElement("br");
        range.insertNode(line);
        // A line break at the end of a block shows nothing by itself.
        let next = line.nextSibling;
        while (next && isText(next) && next.length === 0) next = next.nextSibling;
        if (!next) line.after(document.createElement("br"));
        place(line.parentNode, indexOf(line) + 1);
    };
    const insertParagraph = (host) => {
        if (!range.collapsed) removeContents(host);
        let block = blockOf(range.startContainer, host);
        if (block === host) {
            // Text directly in the element gets a block of its own first.
            const marker = document.createTextNode("");
            range.insertNode(marker);
            let [first, last] = [marker, marker];
            while (first.parentNode !== host) first = last = first.parentNode;
            while (first.previousSibling && !isBlock(first.previousSibling)) first = first.previousSibling;
            while (last.nextSibling && !isBlock(last.nextSibling)) last = last.nextSibling;
            block = document.createElement("div");
            first.before(block);
            for (let node = first; node;) {
                const next = node === last ? null : node.nextSibling;
                block.append(node);
                node = next;
            }
            place(marker.parentNode, indexOf(marker));
            marker.remove();
        }
        if (block.localName === "li" && !block.textContent && !block.querySelector("img")) {
            // An empty item ends the list.
            const list = block.parentNode;
            const paragraph = document.createElement("div");
            paragraph.append(document.createElement("br"));
            list.after(paragraph);
            block.remove();
            if (!list.querySelector("li")) list.remove();
            return place(paragraph, 0);
        }
        const rest = document.createRange();
        rest.setStart(range.startContainer, range.startOffset);
        rest.setEnd(block, lengthOf(block));
        const content = rest.extractContents();
        const isAtEnd = !content.textContent && !content.querySelector("img, input");
        const isHeading = /^h[1-6]$/.test(block.localName);
        const added = isAtEnd && isHeading ? document.createElement("div") : block.cloneNode(false);
        added.removeAttribute("id");
        added.append(content);
        // Splitting leaves empty text behind.
        added.normalize();
        block.normalize();
        block.after(added);
        placeholder(block);
        placeholder(added);
        place(...inText(added, 0, true));
    };
    const remove = (isForward, granularity, host) => {
        if (!range.collapsed) return removeContents(host);
        const point = [range.startContainer, range.startOffset];
        const block = blockOf(point[0], host);
        const target = moved(point, isForward, granularity);
        if (!host.contains(target[0]) || comparePoints(point, target) === 0) return;
        const [start, end] = isForward ? [point, target] : [target, point];
        range.setStart(...start);
        range.setEnd(...end);
        if (blockOf(target[0], host) !== block && !block.textContent && block !== host) {
            // Only the empty block goes.
            block.remove();
            return place(...target);
        }
        removeContents(host);
    };
    const wrap = (name, host) => {
        const same = { b: "b, strong", i: "i, em", u: "u", s: "s, strike" }[name];
        const element = (node) => (node.nodeType === 1 ? node : node.parentElement);
        const outer = element(range.commonAncestorContainer).closest(same);
        if (range.collapsed) return;
        const content = range.extractContents();
        for (const inner of content.querySelectorAll(same)) inner.replaceWith(...inner.childNodes);
        let nodes = [...content.childNodes];
        if (outer && host.contains(outer)) {
            // The part leaves the element, which is split in two.
            const rest = document.createRange();
            rest.setStart(range.startContainer, range.startOffset);
            rest.setEnd(outer, lengthOf(outer));
            const after = outer.cloneNode(false);
            after.append(rest.extractContents());
            outer.after(...nodes);
            if (after.textContent) nodes.at(-1)?.after(after);
            if (!outer.textContent) outer.remove();
        } else {
            const wrapper = document.createElement(name);
            wrapper.append(...nodes);
            range.insertNode(wrapper);
            nodes = [wrapper];
        }
        if (nodes.length === 0) return;
        const [first, last] = [inText(nodes[0], 0, true), inText(nodes.at(-1), lengthOf(nodes.at(-1)), false)];
        selection.setBaseAndExtent(...first, ...last);
    };
    const insertHtml = (html, host) => {
        if (!range.collapsed) removeContents(host);
        const content = range.createContextualFragment(html);
        const last = content.lastChild;
        range.insertNode(content);
        if (last) place(last.parentNode, indexOf(last) + 1);
    };
    const insertPlainText = (text, host) => {
        const lines = text.replace(/\r\n?/g, "\n").split("\n");
        if (keepsSpaces(host)) return insertText(lines.join("\n"), host);
        lines.forEach((line, index) => {
            if (index > 0) insertParagraph(host);
            if (line) insertText(line, host);
        });
    };

    const actions = {
        insertText: (host, data) => insertText(data, host),
        insertParagraph,
        insertLineBreak: insertBreak,
        insertFromPaste: (host, data) => insertPlainText(data, host),
        deleteContentBackward: (host) => remove(false, "character", host),
        deleteContentForward: (host) => remove(true, "character", host),
        deleteWordBackward: (host) => remove(false, "word", host),
        deleteWordForward: (host) => remove(true, "word", host),
        deleteSoftLineBackward: (host) => remove(false, "lineboundary", host),
        deleteSoftLineForward: (host) => remove(true, "lineboundary", host),
        deleteByCut: (host) => { if (!range.collapsed) removeContents(host); },
        formatBold: (host) => wrap("b", host),
        formatItalic: (host) => wrap("i", host),
        formatUnderline: (host) => wrap("u", host),
        formatStrikeThrough: (host) => wrap("s", host),
        insertHTML: (host, data) => insertHtml(data, host),
    };
    const perform = (host, inputType, data = null) => {
        update();
        if (selection.rangeCount === 0 || !host.contains(range.startContainer)) place(...inText(host, 0, true));
        let target = range;
        if (range.collapsed && inputType.startsWith("delete")) {
            const kind = /Word/.test(inputType) ? "word" : /Line/.test(inputType) ? "lineboundary" : "character";
            const point = [range.startContainer, range.startOffset];
            const other = moved(point, /Forward$/.test(inputType), kind);
            const [start, end] = comparePoints(point, other) > 0 ? [other, point] : [point, other];
            target = { startContainer: start[0], startOffset: start[1], endContainer: end[0], endOffset: end[1] };
        }
        const eventType = inputType === "insertHTML" ? "insertFromPaste" : inputType;
        if (!fire(host, "beforeinput", eventType, data, true, target)) return false;
        update();
        if (selection.rangeCount === 0 || !host.contains(range.startContainer)) return false;
        actions[inputType](host, data);
        fire(host, "input", eventType, data, false);
        return true;
    };

    // What a key does. `flags` has 1 for Shift, 2 for Control or Command, and 4 for Alt.
    const edit = (target, type, key, flags) => {
        const host = hostOf(target);
        if (!host) return false;
        const [isShift, isControl, isAlt] = [flags & 1, flags & 2, flags & 4].map(Boolean);
        if (type === "keypress") {
            if (key === "Enter") return perform(host, isShift ? "insertLineBreak" : "insertParagraph"), true;
            return perform(host, "insertText", key), true;
        }
        if (type === "paste") return perform(host, "insertFromPaste", key), true;
        if (type === "cut") return perform(host, "deleteByCut"), true;
        const movements = {
            ArrowLeft: [false, isControl ? "word" : "character"], ArrowRight: [true, isControl ? "word" : "character"],
            ArrowUp: [false, "line"], ArrowDown: [true, "line"],
            Home: [false, isControl ? "documentboundary" : "lineboundary"], End: [true, isControl ? "documentboundary" : "lineboundary"],
        };
        if (movements[key]) {
            const [isForward, granularity] = movements[key];
            update();
            if (selection.rangeCount === 0) place(...inText(host, 0, true));
            selection.modify(isShift ? "extend" : "move", isForward ? "forward" : "backward", granularity);
            return true;
        }
        if (key === "Backspace") return perform(host, isControl || isAlt ? "deleteWordBackward" : "deleteContentBackward"), true;
        if (key === "Delete") return perform(host, isControl || isAlt ? "deleteWordForward" : "deleteContentForward"), true;
        if (isControl && !isAlt) {
            const format = { b: "formatBold", i: "formatItalic", u: "formatUnderline" }[key.toLowerCase()];
            if (format) return perform(host, format), true;
            if (key.toLowerCase() === "a") return selection.selectAllChildren(host), true;
        }
        return false;
    };

    // --- document.execCommand() ---
    const commands = {
        inserttext: "insertText", inserthtml: "insertHTML", insertparagraph: "insertParagraph", insertlinebreak: "insertLineBreak",
        delete: "deleteContentBackward", forwarddelete: "deleteContentForward", bold: "formatBold", italic: "formatItalic",
        underline: "formatUnderline", strikethrough: "formatStrikeThrough",
    };
    const editable = () => {
        const { activeElement } = document;
        update();
        return hostOf(range?.startContainer ?? activeElement ?? document.body) ?? (activeElement && hostOf(activeElement));
    };
    const execCommand = (name, showsInterface = false, value = "") => {
        name = String(name).toLowerCase();
        if (name === "selectall") {
            selection.selectAllChildren(editable() ?? document.body);
            return true;
        }
        const host = editable();
        if (!Object.hasOwn(commands, name) || !host) return false;
        perform(host, commands[name], /^insert(text|html)$/.test(name) ? String(value) : null);
        return true;
    };
    const isSupported = (name) => {
        name = String(name).toLowerCase();
        return name === "selectall" || Object.hasOwn(commands, name);
    };
    const commandState = (name) => {
        const elements = { bold: "b, strong", italic: "i, em", underline: "u", strikethrough: "s, strike" }[String(name).toLowerCase()];
        update();
        const node = range?.startContainer;
        return Boolean(elements && node && (node.nodeType === 1 ? node : node.parentElement)?.closest(elements));
    };

    const caretPositionFromPoint = (x, y) => {
        const point = positionAt(Number(x), Number(y));
        if (!point) return null;
        const [offsetNode, offset] = point;
        return { offsetNode, offset, getClientRect: () => { const it = caretRect(offsetNode, offset); return it && new DOMRect(it[0], it[1], 0, it[2]); } };
    };
    return { Selection, selection, edit, execCommand, isSupported, commandState, editable, caretPositionFromPoint };
})
