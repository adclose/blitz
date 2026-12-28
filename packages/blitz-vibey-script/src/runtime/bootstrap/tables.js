    // https://html.spec.whatwg.org/multipage/tables.html
    {
        const childrenOf = (element, ...names) => {
            const found = [];
            for (let child = element.firstElementChild; child; child = child.nextElementSibling) {
                if (child instanceof HTMLElement && names.includes(child.localName)) found.push(child);
            }
            return found;
        };
        const create = (element, name) => element.ownerDocument.createElement(name);
        const check = (index, length) => {
            index = index === undefined ? -1 : index | 0;
            if (index < -1 || index > length) {
                throw new DOMException("There is no such row or cell", "IndexSizeError");
            }
            return index;
        };
        const remove = (list, index) => {
            index |= 0;
            if (index === -1) index = list.length - 1;
            else if (index < -1 || index >= list.length) {
                throw new DOMException("There is no such row or cell", "IndexSizeError");
            }
            list[index]?.remove();
        };
        const part = (name, before) => ({
            get() { return childrenOf(this, name)[0] ?? null; },
            set(value) {
                if (value !== null && value?.localName !== name) {
                    throw value instanceof Node
                        ? new DOMException(`It has to be a <${name}>`, "HierarchyRequestError")
                        : new TypeError(`It has to be a <${name}>`);
                }
                childrenOf(this, name)[0]?.remove();
                if (value) this.insertBefore(value, before(this));
            },
            configurable: true,
        });
        const afterHeader = (table) => {
            let child = table.firstElementChild;
            while (child && ["caption", "colgroup"].includes(child.localName)) child = child.nextElementSibling;
            return child;
        };
        Object.defineProperties(HTMLTableElement.prototype, {
            caption: part("caption", (table) => table.firstChild),
            tHead: part("thead", afterHeader),
            tFoot: part("tfoot", () => null),
        });
        defineProperties(["HTMLTableElement"], {
            createCaption() { return this.caption ?? (this.caption = create(this, "caption")); },
            deleteCaption() { this.caption?.remove(); },
            createTHead() { return this.tHead ?? (this.tHead = create(this, "thead")); },
            deleteTHead() { this.tHead?.remove(); },
            createTFoot() { return this.tFoot ?? (this.tFoot = create(this, "tfoot")); },
            deleteTFoot() { this.tFoot?.remove(); },
            get tBodies() {
                return liveListOf(this, "tBodies", HTMLCollection, () => childrenOf(this, "tbody"));
            },
            createTBody() {
                const body = create(this, "tbody");
                this.insertBefore(body, childrenOf(this, "tbody").at(-1)?.nextSibling ?? null);
                return body;
            },
            get rows() {
                return liveListOf(this, "rows", HTMLCollection, () => {
                    const groups = { thead: [], tbody: [], tfoot: [] };
                    for (const child of childrenOf(this, "thead", "tbody", "tfoot", "tr")) {
                        if (child.localName === "tr") groups.tbody.push(child);
                        else groups[child.localName].push(...childrenOf(child, "tr"));
                    }
                    return [...groups.thead, ...groups.tbody, ...groups.tfoot];
                });
            },
            insertRow(index) {
                const { rows } = this;
                index = check(index, rows.length);
                const row = create(this, "tr");
                if (rows.length === 0) {
                    (childrenOf(this, "tbody").at(-1) ?? this.createTBody()).append(row);
                } else if (index === -1 || index === rows.length) {
                    rows[rows.length - 1].parentNode.append(row);
                } else {
                    rows[index].before(row);
                }
                return row;
            },
            deleteRow(index) { remove(this.rows, index); },
        });
        defineProperties(["HTMLTableSectionElement"], {
            get rows() { return liveListOf(this, "rows", HTMLCollection, () => childrenOf(this, "tr")); },
            insertRow(index) {
                index = check(index, this.rows.length);
                return this.insertBefore(create(this, "tr"), index < 0 ? null : this.rows[index] ?? null);
            },
            deleteRow(index) { remove(this.rows, index); },
        });
        const position = (list, element) => Array.prototype.indexOf.call(list ?? [], element);
        defineProperties(["HTMLTableRowElement"], {
            get cells() { return liveListOf(this, "cells", HTMLCollection, () => childrenOf(this, "td", "th")); },
            insertCell(index) {
                index = check(index, this.cells.length);
                return this.insertBefore(create(this, "td"), index < 0 ? null : this.cells[index] ?? null);
            },
            deleteCell(index) { remove(this.cells, index); },
            get rowIndex() {
                let table = this.parentElement;
                if (["thead", "tbody", "tfoot"].includes(table?.localName)) table = table.parentElement;
                return table?.localName === "table" ? position(table.rows, this) : -1;
            },
            get sectionRowIndex() { return position(this.parentElement?.rows, this); },
        });
        defineProperties(["HTMLTableCellElement"], {
            get cellIndex() {
                const row = this.parentElement;
                return row?.localName === "tr" ? position(row.cells, this) : -1;
            },
        });
    }
