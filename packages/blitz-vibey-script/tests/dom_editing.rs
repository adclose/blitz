//! Inserting markup, editing text, attributes with a namespace, comparing nodes, `Range` and
//! `TreeWalker`

use blitz_dom::{Document as _, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// The messages that `script` logs, after which nothing may have failed
fn run(script: &str) -> Vec<String> {
    let html = format!(
        r#"<html><body><div id="root"><p id="p">one <b id="b">two</b> three</p></div><script>
            const log = (...values) => __blitz_send_message(values.map(String).join(" "));
            const [root, p, b] = ["root", "p", "b"].map((id) => document.getElementById(id));
            const attempt = (f) => {{ try {{ f(); log("no error"); }} catch (e) {{ log(e.name); }} }};
            {script}
        </script></body></html>"#
    );
    let config = DocumentConfig {
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn insert_adjacent() {
    let messages = run(r#"
        root.innerHTML = "<i>x</i>";
        const i = root.firstChild;
        i.insertAdjacentHTML("beforebegin", "<u>1</u>");
        i.insertAdjacentHTML("afterBegin", "2<!--c-->");
        i.insertAdjacentHTML("beforeend", "3<script>log('never')<\/script>");
        i.insertAdjacentHTML("afterend", "4");
        i.insertAdjacentText("beforeend", "<5>");
        const s = document.createElement("s");
        log(i.insertAdjacentElement("afterend", s) === s, root.firstChild.nextSibling === i);
        log(root.innerHTML);

        // The markup is parsed as if it was in the element that it is inserted into.
        const body = document.createElement("tbody");
        body.insertAdjacentHTML("beforeend", "<tr><td>cell</td></tr>");
        log(body.innerHTML);

        const lone = document.createElement("div");
        log(lone.insertAdjacentElement("afterend", s));
        attempt(() => lone.insertAdjacentHTML("afterend", ""));
        attempt(() => lone.insertAdjacentHTML("middle", ""));
        attempt(() => b.insertAdjacentElement("beforeend", document.createTextNode("")));
    "#);
    assert_eq!(
        messages,
        [
            "true true",
            "<u>1</u><i>2<!--c-->x3<script>log('never')</script>&lt;5&gt;</i><s></s>4",
            "<tr><td>cell</td></tr>",
            "null",
            "NoModificationAllowedError",
            "SyntaxError",
            "TypeError",
        ]
    );
}

#[test]
fn outer_html() {
    let messages = run(r#"
        b.outerHTML = "<i>1</i>2";
        log(p.innerHTML, "|", b.parentNode, b.outerHTML);
        attempt(() => { document.documentElement.outerHTML = ""; });
        p.innerHTML = null;
        p.textContent = null;
        p.append("x");
        log(p.outerHTML);
    "#);
    assert_eq!(
        messages,
        [
            r#"one <i>1</i>2 three | null <b id="b">two</b>"#,
            "NoModificationAllowedError",
            r#"<p id="p">x</p>"#,
        ]
    );
}

#[test]
fn text_editing() {
    let messages = run(r#"
        const text = document.createTextNode("a😀c");
        log(text.length, text.substringData(3, 9), text.substringData(1, 2));
        text.appendData("d");
        text.insertData(1, "-");
        text.deleteData(2, 2);
        text.replaceData(0, 1, "A");
        log(text.data);
        attempt(() => text.insertData(9, ""));
        attempt(() => text.deleteData(0));

        root.replaceChildren(text);
        const rest = text.splitText(2);
        log(text.data, rest.data, root.childNodes.length, text.nextSibling === rest);
        rest.after("", "!");
        const nested = document.createElement("i");
        nested.append("", "n");
        root.append(nested, "");
        root.normalize();
        log(root.childNodes.length, root.firstChild === text, text.data, nested.childNodes.length);

        const comment = document.createComment("note");
        comment.appendData("s");
        log(comment.data, comment.nodeValue, comment.length, comment.cloneNode().data);
        comment.data = null;
        log(comment.length);
        attempt(() => comment.splitText(0));
    "#);
    assert_eq!(
        messages,
        [
            "4 c 😀",
            "A-cd",
            "IndexSizeError",
            "TypeError",
            "A- cd 2 true",
            "2 true A-cd! 1",
            "notes notes 5 notes",
            "0",
            "TypeError",
        ]
    );
}

#[test]
fn attributes_with_a_namespace() {
    let messages = run(r##"
        const SVG = "http://www.w3.org/2000/svg", XLINK = "http://www.w3.org/1999/xlink";
        const use = document.createElementNS(SVG, "use");
        use.setAttributeNS(XLINK, "xlink:href", "#a");
        log(use.getAttribute("xlink:href"), use.getAttribute("href"), use.getAttributeNS(XLINK, "href"));
        use.setAttribute("xlink:href", "#b");
        use.setAttribute("viewBox", "0 0 1 1");
        log(use.getAttributeNames(), use.getAttribute("viewBox"), use.getAttribute("viewbox"));
        log(use.outerHTML, use.tagName, use.nodeName);
        log(use.hasAttributeNS(XLINK, "href"), use.hasAttributeNS(null, "href"));
        use.removeAttributeNS(XLINK, "href");
        log(use.hasAttribute("xlink:href"), use.hasAttributes());
        p.setAttributeNS(null, "title", "t");
        p.setAttribute("LANG", "en");
        log(p.title, p.getAttribute("Title"), p.lang);
        attempt(() => p.setAttributeNS(null, "a:b", ""));
        attempt(() => p.setAttributeNS(SVG, "xmlns", ""));
        attempt(() => p.setAttributeNS(null, "a b", ""));
    "##);
    assert_eq!(
        messages,
        [
            "#a null #a",
            "xlink:href,viewBox 0 0 1 1 null",
            r##"<use xlink:href="#b" viewBox="0 0 1 1"></use> use use"##,
            "true false",
            "false true",
            "t t en",
            "NamespaceError",
            "NamespaceError",
            "InvalidCharacterError",
        ]
    );
}

#[test]
fn comparing_nodes() {
    let messages = run(r#"
        const lone = document.createElement("div");
        log(p.compareDocumentPosition(b), b.compareDocumentPosition(p), p.compareDocumentPosition(p));
        log(b.compareDocumentPosition(p.firstChild), b.compareDocumentPosition(p.lastChild));
        log(lone.compareDocumentPosition(p) + p.compareDocumentPosition(lone), lone.compareDocumentPosition(p) & 1);
        log(b.getRootNode() === document, lone.getRootNode() === lone);
        const copy = p.cloneNode(true);
        log(p.isEqualNode(copy), p.isSameNode(copy), p.isSameNode(p), p.isEqualNode(null));
        copy.lastChild.data += "!";
        log(p.isEqualNode(copy));
        attempt(() => b.appendChild(p));
        attempt(() => root.insertBefore(lone, b));
        attempt(() => root.removeChild(b));
    "#);
    assert_eq!(
        messages,
        [
            "20 10 0",
            "2 4",
            "72 1",
            "true true",
            "true false true false",
            "false",
            "HierarchyRequestError",
            "NotFoundError",
            "NotFoundError",
        ]
    );
}

#[test]
fn ranges() {
    let messages = run(r#"
        const show = (r) => log(r.startContainer.nodeName, r.startOffset, r.endContainer.nodeName, r.endOffset, r.collapsed);
        const range = document.createRange();
        show(range);
        range.setStart(p.firstChild, 2);
        range.setEnd(b.firstChild, 2);
        show(range);
        log(range, range.commonAncestorContainer === p, range instanceof Range);
        const copy = document.createElement("div");
        copy.append(range.cloneContents());
        log(copy.innerHTML, "|", p.innerHTML);
        copy.replaceChildren(range.extractContents());
        log(copy.innerHTML, "|", p.innerHTML);
        show(range);

        range.insertNode(document.createElement("hr"));
        range.selectNodeContents(b);
        range.surroundContents(document.createElement("u"));
        log(p.innerHTML);
        show(range);
        range.deleteContents();
        log(p.innerHTML);

        const other = range.cloneRange();
        other.selectNode(p);
        log(range.compareBoundaryPoints(Range.START_TO_START, other), other.compareBoundaryPoints(Range.END_TO_END, range));
        log(other.intersectsNode(b), other.isPointInRange(p, 0), other.comparePoint(document.body, 0));
        attempt(() => range.setStart(p, 99));
        attempt(() => range.selectNode(document.createElement("i")));

        // These scripts run.
        p.append(range.createContextualFragment("<script>log('contextual')<\/script>"));
    "#);
    assert_eq!(
        messages,
        [
            "#document 0 #document 0 true",
            "#text 2 #text 2 false",
            "e tw true true",
            r#"e <b id="b">tw</b> | one <b id="b">two</b> three"#,
            r#"e <b id="b">tw</b> | on<b id="b">o</b> three"#,
            "P 1 P 1 true",
            r#"on<hr><b id="b"><u>o</u></b> three"#,
            "B 0 B 1 false",
            r#"on<hr><b id="b"></b> three"#,
            "1 1",
            "true true -1",
            "IndexSizeError",
            "InvalidNodeTypeError",
            "contextual",
        ]
    );
}

/// The boundaries of a range follow the changes of the tree.
#[test]
fn ranges_are_live() {
    let messages = run(r#"
        const show = () => log(range.startContainer.nodeName, range.startOffset, range.endContainer.nodeName, range.endOffset);
        const range = document.createRange();
        range.setStart(p, 1);
        range.setEnd(p.lastChild, 4);
        p.prepend("0");
        show();
        p.lastChild.insertData(1, "--");
        show();
        p.lastChild.splitText(3);
        show();
        p.normalize();
        show();
        p.lastChild.data = "new";
        show();
        range.setEnd(b.firstChild, 1);
        b.replaceWith("x", "y");
        show();
        root.innerHTML = "";
        show();
    "#);
    assert_eq!(
        messages,
        [
            "P 2 #text 4",
            "P 2 #text 6",
            "P 2 #text 3",
            "P 1 #text 6",
            "P 1 #text 0",
            "P 1 P 1",
            "DIV 0 DIV 0",
        ]
    );
}

#[test]
fn range_geometry() {
    let messages = run(r#"
        document.body.style.margin = "0";
        p.style.cssText = "margin: 0; width: 1000px";
        const range = document.createRange();
        range.selectNodeContents(b);
        const [rect, box] = [range.getBoundingClientRect(), b.getBoundingClientRect()];
        log(["left", "right"].every((k) => Math.abs(rect[k] - box[k]) < 0.1), rect.height > 0);
        range.setStart(b.firstChild, 1);
        log(range.getBoundingClientRect().left > box.left, range.getClientRects().length);
        range.collapse();
        log(range.getBoundingClientRect().width);
        range.selectNode(p);
        log(range.getBoundingClientRect().width, range.getClientRects().length);
        const selection = getSelection();
        selection.addRange(range);
        log(selection.toString());
    "#);
    assert_eq!(
        messages,
        ["true true", "true 1", "0", "1000 1", "one two three"]
    );
}

#[test]
fn tree_walker() {
    let messages = run(r#"
        const names = (walker, step) => {
            const found = [];
            while (walker[step]()) found.push(walker.currentNode.id || walker.currentNode.data);
            return found.join();
        };
        root.append(document.createComment("lit$"));
        log(names(document.createTreeWalker(root), "nextNode"));
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_COMMENT);
        log(names(walker, "nextNode"), "|", names(walker, "previousNode"));
        const skip = (node) => node === b ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
        const filtered = document.createTreeWalker(p, NodeFilter.SHOW_ALL, skip);
        log(filtered.firstChild().data, filtered.nextSibling().data, filtered.nextSibling(), filtered.parentNode() === p);
        const imported = document.importNode(p, true);
        log(imported.isEqualNode(p), document.adoptNode(b) === b, b.parentNode);
    "#);
    assert_eq!(
        messages,
        [
            "p,one ,b,two, three,lit$",
            "one ,two, three,lit$ |  three,two,one ",
            "one   three null true",
            "true true null",
        ]
    );
}

#[test]
fn template_markup() {
    let messages = run(r#"
        const template = document.createElement("template");
        template.innerHTML = "<td>a</td><!--b-->";
        log(template.content.childNodes.length, template.childNodes.length, template.innerHTML);
        log(document.importNode(template.content, true).firstChild.outerHTML);
        root.innerHTML = "<template><i></i></template>";
        log(root.firstChild.content.firstChild.nodeName, root.innerHTML);
        const copy = root.firstChild.cloneNode(true);
        copy.content.append("only in the copy");
        log(copy.innerHTML, root.innerHTML);
        log(template.content instanceof DocumentFragment, p.firstChild instanceof Text, p instanceof Text);
    "#);
    assert_eq!(
        messages,
        [
            "2 0 <td>a</td><!--b-->",
            "<td>a</td>",
            "I <template><i></i></template>",
            "<i></i>only in the copy <template><i></i></template>",
            "true true false",
        ]
    );
}

/// Replacing a node moves the boundary points next to it as if it was removed first.
#[test]
fn ranges_next_to_a_replaced_node() {
    let messages = run(r#"
        const range = document.createRange();
        range.setStart(p, 1);
        range.setEnd(p, 2);
        p.replaceChild(document.createElement("i"), b);
        log(range.startOffset, range.endOffset);
        p.replaceChild(p.lastChild, p.lastChild);
        log(p.textContent);
        range.setEnd(p, 3);
        p.childNodes[1].replaceWith("x", "y");
        log(range.startOffset, range.endOffset);
    "#);
    assert_eq!(messages, ["1 1", "one  three", "1 4"]);
}

/// What sanitizers do: they walk through the attributes and remove the nodes of some.
#[test]
fn attribute_nodes() {
    let messages = run(r#"
        {
        const out = [];
        const el = document.createElement("a");
        el.innerHTML = `<i b="1" OnClick="x()" c='"&nbsp;&lt;&apos;'></i><svg><g/></svg>`;
        const i = el.firstChild;
        const { attributes } = i;
        out.push(attributes === i.attributes, attributes.length, attributes[1].name, attributes.b.value);
        for (let n = attributes.length; n--;) {
            const attr = attributes[n];
            if (attr.name.startsWith("on")) i.removeAttributeNode(attr);
        }
        out.push(attributes.length, i.hasAttribute("onclick"), el.innerHTML);

        const b = i.getAttributeNode("B");
        out.push(b instanceof Attr, b instanceof Node, b.nodeType, b === attributes[0], b.ownerElement === i);
        b.value = 2;
        out.push(i.getAttribute("b"));
        i.setAttribute("b", 3);
        out.push(b.value);
        i.removeAttribute("b");
        out.push(b.ownerElement, b.value);

        const made = document.createAttribute("New");
        made.value = "n";
        out.push(i.setAttributeNode(made), i.getAttribute("new"));
        const fails = (f) => { try { f(); return "no error"; } catch (e) { return e.name; } };
        out.push(fails(() => el.setAttributeNode(made)), fails(() => i.removeAttributeNode(b)));
        out.push(fails(() => attributes.removeNamedItem("none")), Array.from(attributes, (a) => a.name).join("+"));
        out.push(el.childNodes === el.childNodes);
        log(out.join());
        }
    "#);
    assert_eq!(
        messages,
        [concat!(
            "true,3,onclick,1,2,false,",
            r#"<i b="1" c="&quot;&nbsp;&lt;'"></i><svg><g></g></svg>,"#,
            "true,true,2,true,true,2,3,,3,,n,InUseAttributeError,NotFoundError,NotFoundError,c+new,true"
        )]
    );
}

#[test]
fn inner_text_has_lines_and_tabs() {
    let html = "<div id=box></div><pre id=code>\tone\n  two\t\tthree</pre><p id=words>a\t b</p>
        <script>
        const log = (...values) => __blitz_send_message(values.map(String).join('|'));
        box.innerText = 'first\\n\\r\\nsecond<';
        log(box.innerHTML, JSON.stringify(box.innerText));
        box.innerText = undefined;
        log(box.innerHTML);
        log(JSON.stringify(code.innerText), JSON.stringify(words.innerText));
        box.innerHTML = 'before <b>bold</b> after';
        box.querySelector('b').outerText = 'plain';
        log(box.innerHTML, box.childNodes.length);
        </script>";
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let expected = [
        "first<br><br>second&lt;|\"first\\n\\nsecond<\"",
        "undefined",
        "\"\\tone\\n  two\\t\\tthree\"|\"a b\"",
        "before plain after|1",
    ];
    assert_eq!(doc.take_messages(), expected);
}
