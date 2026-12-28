//! What clicks on checkboxes, radio buttons and labels do, and when

use blitz_dom::{Document as _, DocumentConfig};
use blitz_traits::events::{DomEvent, EventDispatchSource};
use blitz_vibey_script::ScriptDocument;
use keyboard_types::Modifiers;

fn load(body: &str, script: &str) -> ScriptDocument {
    let html = format!(
        r#"<html><body>{body}<script>
            const log = __blitz_send_message;
            const el = (id) => document.getElementById(id);
            const checked = () => [...document.querySelectorAll("input")].map((input) => +input.checked).join("");
            {script}
        </script></body></html>"#
    );
    let config = DocumentConfig {
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc
}

fn click(doc: &mut ScriptDocument, selector: &str) -> Vec<String> {
    let event = {
        let inner = doc.inner();
        let id = inner.query_selector(selector).unwrap().unwrap();
        let data = inner
            .get_node(id)
            .unwrap()
            .synthetic_click_event(Modifiers::empty());
        DomEvent::new(id, data, EventDispatchSource::UserAgent, doc.clock_now())
    };
    doc.dispatch_dom_event(event);
    doc.take_messages()
}

const LOG_EVENTS: &str = r#"
    for (const type of ["click", "input", "change"]) {
        document.body.addEventListener(type, (e) => log(`${type} ${e.target.id} ${checked()}`));
    }
"#;

#[test]
fn boxes_are_checked_before_their_handlers_run() {
    let mut doc = load("<input type=checkbox id=a>", LOG_EVENTS);
    assert_eq!(
        click(&mut doc, "#a"),
        ["click a 1", "input a 1", "change a 1"]
    );
    assert_eq!(
        click(&mut doc, "#a"),
        ["click a 0", "input a 0", "change a 0"]
    );
}

#[test]
fn prevented_clicks_change_nothing() {
    let script = r#"
        el("a").indeterminate = true;
        for (const input of document.querySelectorAll("input")) {
            input.addEventListener("click", (e) => { log(checked()); e.preventDefault(); });
        }
        document.body.addEventListener("change", () => log("change"));
    "#;
    let body = "<input type=checkbox id=a><input type=radio name=r id=b checked>\
        <input type=radio name=r id=c>";
    let mut doc = load(body, script);
    assert_eq!(click(&mut doc, "#a"), ["110"]);
    assert_eq!(click(&mut doc, "#c"), ["001"]);
    doc.eval("log([checked(), el('a').indeterminate].join())");
    assert_eq!(doc.take_messages(), ["010,true"]);
}

#[test]
fn radio_buttons_report_changes_only() {
    let body = "<input type=radio name=r id=b checked><input type=radio name=r id=c>";
    let mut doc = load(body, LOG_EVENTS);
    assert_eq!(
        click(&mut doc, "#c"),
        ["click c 01", "input c 01", "change c 01"]
    );
    assert_eq!(click(&mut doc, "#c"), ["click c 01"]);
}

#[test]
fn labels_click_their_controls() {
    let body = "<label id=l>Text <input type=checkbox id=a></label>\
        <label for=b id=m>Text</label><button id=b>x</button>";
    let mut doc = load(body, LOG_EVENTS);
    let expected = ["click l 0", "click a 1", "input a 1", "change a 1"];
    assert_eq!(click(&mut doc, "#l"), expected);
    assert_eq!(click(&mut doc, "#m"), ["click m 1", "click b 1"]);
    // One on the control itself isn't doubled.
    assert_eq!(
        click(&mut doc, "#a"),
        ["click a 0", "input a 0", "change a 0"]
    );
}

#[test]
fn scripts_see_the_effects_of_their_clicks() {
    let script = r#"
        el("l").click();
        log(checked());
        el("a").addEventListener("click", (e) => { log(checked()); e.preventDefault(); });
        el("a").click();
        log(checked());
    "#;
    let mut doc = load(
        "<label id=l>Text <input type=checkbox id=a></label>",
        script,
    );
    assert_eq!(doc.take_messages(), ["1", "0", "1"]);
}
