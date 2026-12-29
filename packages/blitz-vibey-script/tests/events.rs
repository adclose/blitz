//! Event handlers: the `on<event>` attributes and properties.

use blitz_dom::{Document as _, DocumentConfig};
use blitz_vibey_script::ScriptDocument;
#[test]
fn event_handlers_have_a_place_among_the_listeners() {
    let html = "<body onhashchange='log(\"body\")'>
        <button id=button onclick='log(\"attribute\", this.id, event.type)'></button>
        <button id=remover onclick='remove(this.id)'></button>
        <script>
        function remove(id) { log('removing', id); }
        const log = (...values) => __blitz_send_message(values.join(' '));
        const click = (name) => { log('--', name); button.dispatchEvent(new Event('click')); };
        const prototypes = [window, HTMLElement.prototype, SVGElement.prototype, Document.prototype];
        log(prototypes.every((it) => it.hasOwnProperty('onclick')), 'onclick' in Element.prototype);
        log(button.onclick.name, button.onfocus, HTMLElement.prototype.onclick);

        button.addEventListener('click', () => log('listener'));
        click('attribute first');
        button.onclick = () => log('property');
        click('keeps the place');
        button.onclick = null;
        button.onclick = () => log('property');
        click('new place');
        button.setAttribute('onclick', 'log(\"other\")');
        click('attribute');
        button.removeAttribute('onclick');
        log(button.onclick);
        const object = { handleEvent() { log('never'); } };
        button.onclick = object;
        log(button.onclick === object);
        click('object');
        button.onclick = 5;
        log(button.onclick);

        remover.click();

        log('--', 'window');
        dispatchEvent(new Event('hashchange'));
        const other = document.createElement('body');
        const handler = () => log('handler');
        document.body.onhashchange = handler;
        log(window.onhashchange === handler, other.onhashchange === handler);
        const { body } = document.implementation.createHTMLDocument();
        body.onhashchange = null;
        log(body.onhashchange, window.onhashchange === handler);

        window.onerror = (...args) => { log(args.length, args[0]); return true; };
        const event = new ErrorEvent('error', { message: 'oops', cancelable: true });
        log(dispatchEvent(event));
        window.onerror = (event) => log(event.type);
        dispatchEvent(new Event('error'));
        </script>";
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let expected = [
        "true false",
        "onclick  ",
        "-- attribute first",
        "attribute button click",
        "listener",
        "-- keeps the place",
        "property",
        "listener",
        "-- new place",
        "listener",
        "property",
        "-- attribute",
        "listener",
        "other",
        "",
        "true",
        "-- object",
        "listener",
        "",
        "removing remover",
        "-- window",
        "body",
        "true true",
        " true",
        "5 oops",
        "false",
        "error",
    ];
    assert_eq!(doc.take_messages(), expected);
}

fn run(html: &str) -> Vec<String> {
    let html = html.replace(
        "<script>",
        "<script>const log = (...values) => __blitz_send_message(values.map(String).join(' '));",
    );
    let mut doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    doc.execute_scripts();
    for _ in 0..5 {
        doc.poll(None);
        doc.inner_mut().resolve_at_frame_time();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn passive_listeners_do_not_prevent_the_default_action() {
    let messages = run("<body><p id=p></p><script>
        const options = { get passive() { log('asked'); return true; } };
        addEventListener('test', null, options);
        const isPrevented = (target, type, options) => {
            const listener = (event) => event.preventDefault();
            target.addEventListener(type, listener, options);
            const event = new Event(type, { cancelable: true });
            target.dispatchEvent(event);
            target.removeEventListener(type, listener);
            return event.defaultPrevented;
        };
        log(isPrevented(p, 'wheel'), isPrevented(p, 'wheel', { passive: true }));
        for (const target of [window, document, document.documentElement, document.body]) {
            log(isPrevented(target, 'wheel'), isPrevented(target, 'wheel', { passive: false }), isPrevented(target, 'click'));
        }
        const target = new EventTarget();
        log(isPrevented(target, 'x'), isPrevented(target, 'x', { passive: true }));
        </script>");
    let whole_page = ["false true true"; 4];
    let expected = [&["asked", "true false"], &whole_page[..], &["true false"]].concat();
    assert_eq!(messages, expected);
}

#[test]
fn clicks_by_scripts_finish_before_they_go_on() {
    let messages = run("<body><form id=form><input type=checkbox id=box name=box>
        <button id=submit><span id=inner>ok</span></button><button id=reset type=reset></button></form>
        <label id=label for=box>label</label>
        <script>
        for (const type of ['click', 'input', 'change', 'submit', 'reset']) {
            form.addEventListener(type, (event) => {
                log(type, event.target.id, box.checked);
                if (type === 'submit') event.preventDefault();
            });
        }
        log('-- box'); box.click();
        log('-- label'); label.click();
        log('-- inner'); inner.click();
        log('-- not bubbling'); inner.dispatchEvent(new MouseEvent('click'));
        log('-- reset'); box.checked = true; reset.click();
        log('-- others');
        const other = document.createElement('input');
        other.type = 'checkbox';
        other.onchange = () => log('not in the document');
        other.click();
        log(other.checked);
        other.disabled = true;
        other.click();
        log(other.checked);
        other.dispatchEvent(new MouseEvent('click'));
        log(other.checked);
        </script>");
    let expected = [
        "-- box",
        "click box true",
        "input box true",
        "change box true",
        "-- label",
        "click box false",
        "input box false",
        "change box false",
        "-- inner",
        "click inner false",
        "submit form false",
        "-- not bubbling",
        "-- reset",
        "click reset true",
        "reset form true",
        "-- others",
        "true",
        "true",
        "false",
    ];
    assert_eq!(messages, expected);
}

#[test]
fn links_and_forms_run_scripts() {
    let messages = run(
        "<body><a id=a href=\"javascript:log('link', 'a%20b', 1 ? 2 : 3) // #x\"><b id=b>x</b></a>
        <form id=form action=\"javascript:log('form')\"><button id=button></button></form>
        <script>
        b.click();
        button.click();
        location.href = 'javascript:log(\"location\")';
        log('first');
        </script>",
    );
    assert_eq!(messages[0], "first");
    let mut others = messages[1..].to_vec();
    others.sort();
    assert_eq!(others, ["form", "link a b 2", "location"]);
}

#[test]
fn created_events_have_to_be_initialized() {
    let messages = run("<body><script>
        const event = document.createEvent('MouseEvents');
        try { dispatchEvent(event); } catch (error) { log(error.name); }
        event.initMouseEvent('click', true, true, window, 1, 2, 3, 4, 5, true, false, true, false, 1, null);
        log(event.type, event.bubbles, event.view === window, event.detail, event.screenX, event.clientY,
            event.ctrlKey, event.shiftKey, event.button);
        onclick = (event) => { event.cancelBubble = true; log('clicked', event.cancelBubble); };
        log(dispatchEvent(event), event.cancelBubble);
        event.stopPropagation();
        log(dispatchEvent(event));
        for (const test of [
            () => document.body.addEventListener('x', 5),
            () => addEventListener('x', () => {}, { signal: null }),
            () => new Event('x', 1),
            () => event.initEvent(),
        ]) {
            try { test(); log('fine'); } catch (error) { log(error.name); }
        }
        </script>");
    let expected = [
        "InvalidStateError",
        "click true true 1 2 5 true true 1",
        "clicked true",
        "true false",
        "true",
        "TypeError",
        "TypeError",
        "TypeError",
        "TypeError",
    ];
    assert_eq!(messages, expected);
}
