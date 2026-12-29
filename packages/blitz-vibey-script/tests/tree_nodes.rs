//! Doctypes and processing instructions

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn run(html: &str, script: &str) -> Vec<String> {
    let html = format!(
        "{html}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const fails = (callback) => {{
            try {{ callback(); return 'no error'; }} catch (error) {{ return error.name; }}
        }};
        {script}
        </script>"
    );
    let mut doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn doctypes_are_in_the_tree() {
    let messages = run(
        "<!--1--><!DOCTYPE html PUBLIC 'a' 'b'><p>",
        "const { doctype } = document;
        log([...document.childNodes].map((node) => node.nodeType));
        log(doctype === document.childNodes[1], doctype.name, doctype.publicId, doctype.systemId);
        log(doctype instanceof DocumentType, doctype.nodeName, doctype.nodeValue, doctype.nextSibling.nodeName);
        log(new XMLSerializer().serializeToString(doctype));
        const copy = doctype.cloneNode();
        log(copy.isEqualNode(doctype), copy.isConnected, copy.parentNode, copy.ownerDocument === document);
        doctype.remove();
        log(document.doctype, document.childNodes.length);
        document.insertBefore(copy, document.documentElement);
        log(document.doctype === copy);",
    );
    assert_eq!(
        messages,
        [
            "8,10,1",
            "true html a b",
            "true html  HTML",
            "<!DOCTYPE html PUBLIC \"a\" \"b\">",
            "true false  true",
            " 2",
            "true"
        ]
    );
}

#[test]
fn documents_have_one_doctype_and_one_element() {
    let messages = run(
        "<!DOCTYPE html>",
        "const { implementation } = document;
        const make = () => implementation.createHTMLDocument('');
        const type = (name = 'x') => implementation.createDocumentType(name, '', '');
        log(fails(() => make().append('text')));
        log(fails(() => make().append(document.createElement('p'))));
        log(fails(() => make().prepend(type())));
        log(fails(() => document.body.append(type())));
        log(fails(() => type('a b')));
        const other = make();
        log(fails(() => other.replaceChild(document.createElement('p'), other.doctype)));
        log(fails(() => other.replaceChild(type(), other.doctype)), other.doctype.name);
        log(fails(() => other.documentElement.replaceWith(document.createElement('p'))), other.documentElement.localName);
        log(fails(() => other.documentElement.before(document.createComment(''))), other.childNodes.length);
        other.replaceChildren(type('y'), document.createElement('q'));
        log(new XMLSerializer().serializeToString(other));
        const svg = implementation.createDocument('http://www.w3.org/2000/svg', 'svg', type('svg'));
        log(svg.childNodes.length, svg.doctype.name, svg.doctype.ownerDocument === svg, svg instanceof XMLDocument);",
    );
    assert_eq!(
        messages,
        [
            "HierarchyRequestError",
            "HierarchyRequestError",
            "HierarchyRequestError",
            "HierarchyRequestError",
            "InvalidCharacterError",
            "HierarchyRequestError",
            "no error x",
            "no error p",
            "no error 3",
            "<!DOCTYPE y><q xmlns=\"http://www.w3.org/1999/xhtml\"></q>",
            "2 svg true true"
        ]
    );
}

#[test]
fn processing_instructions_are_nodes() {
    let messages = run(
        "<!DOCTYPE html><div id=box><?a b='c' ?>text<?xml d?></div>",
        "const node = box.firstChild;
        log(node.nodeType, node.target, node.data, node instanceof ProcessingInstruction);
        log(box.textContent, box.lastChild.nodeType, box.lastChild.data);
        log(box.innerHTML);
        log(node.getAttribute('b'), node.hasAttribute('B'));
        node.setAttribute('e', '<\"');
        log(node.data, node.getAttribute('e'));
        node.data += ' e=\"\"';
        log(node.hasAttributes());
        log(fails(() => document.createProcessingInstruction('a', '?>')));
        log(fails(() => document.createProcessingInstruction('1', '')));
        const xml = new DOMParser().parseFromString('<a><?b c?></a>', 'text/xml');
        log(new XMLSerializer().serializeToString(xml));",
    );
    assert_eq!(
        messages,
        [
            "7 a b='c'  true",
            "text 8 ?xml d?",
            "<?a b='c' ?>text<!--?xml d?-->",
            "c false",
            "b=\"c\" e=\"&lt;&quot;\" <\"",
            "false",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "<a><?b c?></a>"
        ]
    );
}
