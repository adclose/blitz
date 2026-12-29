//! `customElements`, and the classes of elements

use blitz_dom::{Document as _, DocumentConfig, local_name};
use blitz_vibey_script::ScriptDocument;

/// Run `script` in a page with a class that logs what happens to its elements.
fn run_with_errors(body: &str, script: &str) -> (ScriptDocument, Vec<String>) {
    let html = format!(
        r#"<html><body>{body}<script>
            const log = __blitz_send_message;
            const describe = (el, what) => log(`${{el.id || el.localName}} ${{what}}`);
            class Logger extends HTMLElement {{
                static observedAttributes = ["a", "style"];
                constructor() {{ super(); describe(this, "constructed"); }}
                connectedCallback() {{ describe(this, `connected ${{this.isConnected}}`); }}
                disconnectedCallback() {{ describe(this, `disconnected ${{this.isConnected}}`); }}
                attributeChangedCallback(...args) {{ describe(this, args.join()); }}
            }}
            {script}
        </script></body></html>"#
    );
    let config = DocumentConfig {
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    let errors = doc.take_js_errors();
    (doc, errors)
}

fn run(body: &str, script: &str) -> Vec<String> {
    let (mut doc, errors) = run_with_errors(body, script);
    assert_eq!(errors, Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn elements_in_the_page_are_upgraded() {
    let messages = run(
        r#"<x-a id=1 a=0 b=0><x-a id=2></x-a></x-a><template><x-a id=t></x-a></template>"#,
        r#"
            const [first] = document.getElementsByTagName("x-a");
            log([first.matches(":defined"), first instanceof Logger, first.constructor.name].join());
            customElements.whenDefined("x-a").then((c) => log(`defined ${c === Logger}`));
            customElements.define("x-a", Logger);
            log([first.matches(":defined"), first instanceof Logger, first.constructor.name].join());
            log([customElements.get("x-a") === Logger, customElements.getName(Logger)].join());
        "#,
    );
    assert_eq!(
        messages,
        [
            "false,false,HTMLElement",
            "1 constructed",
            "1 a,,0,",
            "1 connected true",
            "2 constructed",
            "2 connected true",
            "true,true,Logger",
            "true,x-a",
            "defined true",
        ]
    );
}

#[test]
fn callbacks_run_before_the_function_returns() {
    let messages = run(
        "<div id=box></div>",
        r#"
            customElements.define("x-a", Logger);
            const el = document.createElement("x-a");
            log("created");
            el.setAttribute("a", 1);
            el.setAttribute("a", 1);
            el.setAttribute("b", 1);
            el.removeAttribute("a");
            el.removeAttribute("a");
            el.style.color = "red";
            log("append");
            box.append(el);
            log("move");
            document.body.append(el);
            log("remove");
            el.remove();
            log("markup");
            box.innerHTML = "<p><x-a id=m a=2></x-a></p>";
            box.innerHTML = "";
            log("done");
        "#,
    );
    assert_eq!(
        messages,
        [
            "x-a constructed",
            "created",
            "x-a a,,1,",
            "x-a a,1,1,",
            "x-a a,1,,",
            "x-a style,,color: red;,",
            "append",
            "x-a connected true",
            "move",
            // Both have happened when the first one is called.
            "x-a disconnected true",
            "x-a connected true",
            "remove",
            "x-a disconnected false",
            "markup",
            "m constructed",
            "m a,,2,",
            "m connected true",
            "m disconnected false",
            "done",
        ]
    );
}

#[test]
fn clones_and_templates() {
    let messages = run(
        r#"<template id=t><x-a id=in></x-a></template><div id=box></div>"#,
        r#"
            customElements.define("x-a", Logger);
            const copy = t.content.cloneNode(true);
            log("cloned");
            box.append(copy);
            log("inserted");
            const imported = document.importNode(t.content, true);
            log("imported");
            const again = imported.firstChild.cloneNode();
            log(again instanceof Logger);
            const loose = document.createElement("div");
            loose.innerHTML = "<x-a id=loose></x-a>";
            log("loose");
            customElements.upgrade(loose);
        "#,
    );
    assert_eq!(
        messages,
        [
            "cloned",
            "in constructed",
            "in connected true",
            "inserted",
            "in constructed",
            "imported",
            "in constructed",
            "true",
            "loose",
            "loose constructed",
        ]
    );
}

#[test]
fn classes_have_fields_and_own_properties() {
    let messages = run(
        "",
        r#"
            // Names that only some of the elements of HTML have
            class Card extends HTMLElement {
                #count = 1;
                value = { a: 1 };
                constructor() {
                    super();
                    this.content = [1, 2];
                    this.type = this.disabled = null;
                }
                get count() { return this.#count++; }
            }
            customElements.define("x-card", Card);
            const card = new Card();
            log([card.value.a, card.content.length, card.type, card.disabled, card.count, card.count].join());
            log([card.localName, card.ownerDocument === document, card.outerHTML].join());
            log([card instanceof HTMLElement, card instanceof Element, card instanceof Node].join());
        "#,
    );
    assert_eq!(
        messages,
        [
            "1,2,,,1,2",
            "x-card,true,<x-card></x-card>",
            "true,true,true"
        ]
    );
}

#[test]
fn built_in_elements_can_be_extended() {
    let messages = run(
        "<button is=x-b id=1></button><button id=2></button>",
        r#"
            class Button extends HTMLButtonElement {
                connectedCallback() { describe(this, "connected"); }
            }
            customElements.define("x-b", Button, { extends: "button" });
            const made = document.createElement("button", { is: "x-b" });
            log([made instanceof Button, new Button().localName].join());
            log(document.getElementById("2") instanceof Button);
            log(document.createElement("x-b") instanceof Button);
            made.id = "made";
            document.body.append(made.cloneNode());
        "#,
    );
    assert_eq!(
        messages,
        [
            "1 connected",
            "true,button",
            "false",
            "false",
            "made connected"
        ]
    );
}

#[test]
fn errors_are_reported() {
    let (mut doc, errors) = run_with_errors(
        "<x-a id=1></x-a><x-a id=2></x-a><x-b></x-b>",
        r#"
            let count = 0;
            customElements.define("x-a", class extends HTMLElement {
                constructor() { super(); if (++count % 2) throw new Error("constructor"); }
                connectedCallback() { describe(this, "connected"); throw new Error("callback"); }
            });
            log(document.getElementById("1").matches(":defined"));
            const el = document.createElement("x-a");
            log(el instanceof HTMLUnknownElement);
            customElements.define("x-b", class extends HTMLElement {
                constructor() { super(); this.append("allowed in an upgrade"); }
            });
            document.createElement("x-b");

            const fails = (f) => { try { f(); log("no error"); } catch (e) { log(e.name); } };
            fails(() => new HTMLElement());
            fails(() => HTMLElement());
            fails(() => new (class extends HTMLElement {}));
            fails(() => customElements.define("nodash", class extends HTMLElement {}));
            fails(() => customElements.define("x-a", class extends HTMLElement {}));
            fails(() => customElements.define("x-c", {}));
            fails(() => customElements.define("x-c", class extends HTMLElement {}, { extends: "bla" }));
        "#,
    );
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert_eq!(
        doc.take_messages(),
        [
            "2 connected",
            "false",
            "true",
            "TypeError",
            "TypeError",
            "TypeError",
            "SyntaxError",
            "NotSupportedError",
            "TypeError",
            "NotSupportedError",
        ]
    );
}

/// A page must not be able to crash the browser.
#[test]
fn endless_callbacks_end() {
    let (mut doc, _) = run_with_errors(
        "",
        r#"
            let count = 0;
            customElements.define("x-a", class extends HTMLElement {
                connectedCallback() { count++; document.body.append(this); }
            });
            document.body.append(document.createElement("x-a"));
            log(count > 10);
        "#,
    );
    assert_eq!(doc.take_messages(), ["true"]);
}

/// Many pages hide elements until they are defined.
#[test]
fn defining_an_element_restyles_it() {
    let (mut doc, errors) = run_with_errors(
        r#"<style>
            x-a { display: block; width: 10px } x-a:not(:defined) { width: 50px }
        </style><x-a id=el></x-a>"#,
        "",
    );
    assert_eq!(errors, Vec::<String>::new());
    let width = |doc: &mut ScriptDocument| {
        doc.inner_mut().resolve_at_frame_time();
        let doc = doc.inner();
        let id = doc.query_selector("x-a").unwrap().unwrap();
        doc.get_node(id).unwrap().final_layout().size.width
    };
    assert_eq!(width(&mut doc), 50.0);
    doc.eval(r#"customElements.define("x-a", Logger)"#);
    assert_eq!(width(&mut doc), 10.0);
}

/// The class also hears about changes that no script has made.
#[test]
fn changes_by_the_embedder() {
    let (mut doc, _) = run_with_errors(
        "<x-a id=el></x-a>",
        r#"customElements.define("x-a", Logger)"#,
    );
    doc.take_messages();
    let id = doc.inner().query_selector("x-a").unwrap().unwrap();
    let name = blitz_dom::QualName::new(None, blitz_dom::ns!(), local_name!("style"));
    doc.inner_mut().mutate().set_attribute(id, name, "top: 0");
    doc.poll(None);
    assert_eq!(doc.take_messages(), ["el style,,top: 0,"]);
}

#[test]
fn elements_have_their_interfaces() {
    let messages = run(
        "",
        r#"
            const is = (name, type) => document.createElement(name) instanceof type;
            log([is("div", HTMLDivElement), is("div", HTMLInputElement), is("input", HTMLInputElement),
                is("video", HTMLMediaElement), is("bla", HTMLUnknownElement), is("x-y", HTMLUnknownElement),
                is("section", HTMLUnknownElement)].join());
            log(document.body.constructor.name + Object.prototype.toString.call(document.body));
            const div = document.createElement("div");
            const input = document.createElement("input");
            log(["value" in div, "value" in input, "checked" in div, "href" in div, "src" in div].join());
            const svg = document.createElementNS("http://www.w3.org/2000/svg", "g");
            log([svg instanceof SVGElement, svg instanceof HTMLElement, svg instanceof Element].join());
            const fragment = document.createDocumentFragment();
            log([fragment instanceof DocumentFragment, fragment instanceof Element].join());
            div.innerHTML = "<p id=a></p>";
            fragment.append(div);
            log(fragment.getElementById("a") === div.firstChild);
        "#,
    );
    assert_eq!(
        messages,
        [
            "true,false,true,true,true,false,false",
            "HTMLBodyElement[object HTMLBodyElement]",
            "false,true,false,false,false",
            "true,false,true",
            "true,false",
            "true",
        ]
    );
}

/// Custom elements can be form controls with a value, a validity and states of their own.
#[test]
fn elements_can_be_form_controls() {
    let html = r#"<!DOCTYPE html><style>
        x-field { color: rgb(1, 1, 1) }
        x-field:invalid { color: rgb(2, 2, 2) }
        x-field:state(on) { color: rgb(3, 3, 3) }
        x-field:disabled { color: rgb(4, 4, 4) }
        </style>
        <form id=form><label id=label><x-field id=field name=a></x-field></label>
        <fieldset id=group><x-field id=other></x-field></fieldset></form>
        <script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        class Field extends HTMLElement {
            static formAssociated = true;
            constructor() {
                super();
                this.internals = this.attachInternals();
                this.internals.setFormValue('first');
                this.internals.setValidity({ valueMissing: true }, 'Missing');
            }
            formAssociatedCallback(form) { log(this.id, 'form', form?.id); }
            formDisabledCallback(isDisabled) { log(this.id, 'disabled', isDisabled); }
            formResetCallback() { log(this.id, 'reset'); }
        }
        customElements.define('x-field', Field);
        const { internals } = field;
        const color = () => getComputedStyle(field).color;
        log(internals.form === form, form.elements.length, internals.labels[0] === label, label.control === field);
        log(color(), internals.validity.valueMissing, internals.validationMessage, form.checkValidity());
        internals.setValidity({});
        log(color(), form.elements[0] === field, internals.validity.valid, form.checkValidity());
        internals.states.add('on');
        log(color());
        internals.states.delete('on');
        log([...new FormData(form)].join(), new URLSearchParams(new FormData(form)));
        const data = new FormData();
        data.append('b', '2');
        data.append('c', '3');
        internals.setFormValue(data);
        log([...new FormData(form)].join(';'));
        group.disabled = true;
        field.toggleAttribute('disabled');
        log(color(), internals.willValidate);
        form.reset();
        field.remove();
        log(internals.form);
        customElements.define('x-plain', class extends HTMLElement {});
        const plain = document.createElement('x-plain').attachInternals();
        try { plain.form; } catch (error) { log(error.name); }
        try { document.createElement('p').attachInternals(); } catch (error) { log(error.name); }
        </script>"#;
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        doc.take_messages(),
        [
            "field form form",
            "other form form",
            "true 3 true true",
            "rgb(2, 2, 2) true Missing false",
            "rgb(1, 1, 1) true true false",
            "rgb(3, 3, 3)",
            "a,first a=first",
            "b,2;c,3",
            "other disabled true",
            "field disabled true",
            "rgb(4, 4, 4) false",
            "field reset",
            "other reset",
            "field form ",
            "",
            "NotSupportedError",
            "NotSupportedError"
        ]
    );
}
