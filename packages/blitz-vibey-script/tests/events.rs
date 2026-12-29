//! Event handlers: the `on<event>` attributes and properties.

use blitz_dom::DocumentConfig;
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
