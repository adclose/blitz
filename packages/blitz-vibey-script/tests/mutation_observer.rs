//! `MutationObserver`

use blitz_dom::{Document as _, DocumentConfig, QualName, local_name, ns};
use blitz_vibey_script::ScriptDocument;

fn run(script: &str) -> ScriptDocument {
    let html = format!(
        r#"<html><body><div id="root" class="a"><p id="p">text</p><i id="i"></i></div><script>
            const log = __blitz_send_message;
            const [root, p, i] = ["root", "p", "i"].map((id) => document.getElementById(id));
            const name = (node) => node && (node.id || node.nodeName);
            const describe = (record) => [
                record.type, name(record.target), record.attributeName ?? "", record.oldValue ?? "",
                "+" + [...record.addedNodes].map(name), "-" + [...record.removedNodes].map(name),
                name(record.previousSibling) ?? "", name(record.nextSibling) ?? "",
            ].join("|");
            const observer = new MutationObserver((records) => log(records.map(describe).join(" ")));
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

#[test]
fn child_lists() {
    let mut doc = run(r#"
        observer.observe(root, { childList: true });
        const b = document.createElement("b");
        root.insertBefore(b, i);
        root.appendChild(p);
        p.textContent = "not observed";
        log("sync");
        Promise.resolve().then(() => {
            root.replaceChild(document.createElement("u"), b);
            root.innerHTML = "<s><b></b></s><q></q>";
            root.innerHTML = "";
            root.innerHTML = "";
        });
    "#);
    assert_eq!(
        doc.take_messages(),
        [
            "sync",
            concat!(
                "childList|root|||+B|-|p|i ",
                "childList|root|||+|-p||B childList|root|||+p|-|i|",
            ),
            concat!(
                "childList|root|||+U|-B||i ",
                "childList|root|||+S,Q|-U,i,p|| ",
                "childList|root|||+|-S,Q||",
            )
        ]
    );
}

#[test]
fn attributes_and_text() {
    let mut doc = run(r#"
        observer.observe(root, {
            subtree: true, attributeOldValue: true, characterDataOldValue: true,
        });
        root.className = "b";
        root.setAttribute("class", "b");
        root.removeAttribute("class");
        root.removeAttribute("class");
        p.style.color = "red";
        p.style.color = "red";
        p.firstChild.data = "new";

        const filtered = new MutationObserver((records) => log(records.map(describe).join(" ")));
        filtered.observe(p, { attributeFilter: ["id"] });
        p.title = "x";
        p.id = "q";
    "#);
    assert_eq!(
        doc.take_messages(),
        [
            concat!(
                "attributes|root|class|a|+|-|| ",
                "attributes|root|class|b|+|-|| ",
                "attributes|root|class|b|+|-|| ",
                "attributes|p|style||+|-|| ",
                "characterData|#text||text|+|-|| ",
                "attributes|q|title||+|-|| ",
                "attributes|q|id|p|+|-||",
            )
            .replace("attributes|p|style", "attributes|q|style"),
            "attributes|q|id||+|-||".to_string(),
        ]
    );
}

#[test]
fn observers_can_stop_and_go_on() {
    let mut doc = run(r#"
        observer.observe(root, { childList: true });
        p.remove();
        log(observer.takeRecords().map(describe).join());
        i.remove();
        observer.disconnect();
        root.append("not observed");

        // A callback that makes changes is called again.
        let count = 0;
        new MutationObserver((records, observer) => {
            log("again " + records.length);
            if (++count < 3) root.append("x");
            else observer.disconnect();
        }).observe(root, { childList: true });
        root.append("y");

        for (const [target, options] of [[{}, { childList: true }], [root, {}], [root, { subtree: true }],
            [root, { childList: true, attributes: false, attributeOldValue: true }]]) {
            try { observer.observe(target, options); } catch (e) { log(e.name); }
        }
    "#);
    assert_eq!(
        doc.take_messages(),
        [
            "childList|root|||+|-p||i",
            "TypeError",
            "TypeError",
            "TypeError",
            "TypeError",
            "again 1",
            "again 1",
            "again 1"
        ]
    );
}

/// Changes within a removed subtree still count until the observer has been notified.
#[test]
fn removed_subtrees() {
    let mut doc = run(r#"
        observer.observe(root, { subtree: true, attributes: true });
        p.remove();
        p.title = "1";
        setTimeout(() => {
            p.title = "2";
            // This is the case without a record too.
            i.remove();
            setTimeout(() => {
                i.title = "3";
                log(observer.takeRecords().length);
            });
        });
    "#);
    for _ in 0..3 {
        doc.poll(None);
    }
    assert_eq!(doc.take_messages(), ["attributes|p|title||+|-||", "0"]);
}

/// Changes that the engine makes on its own
#[test]
fn changes_without_a_script() {
    let mut doc = run("observer.observe(root, { attributes: true });");
    let root = doc.inner().get_element_by_id("root").unwrap();
    let name = QualName::new(None, ns!(), local_name!("title"));
    doc.inner_mut().mutate().set_attribute(root, name, "x");
    doc.poll(None);
    assert_eq!(doc.take_messages(), ["attributes|root|title||+|-||"]);
}

/// The callback runs before promise jobs that are queued after the change.
#[test]
fn order_of_microtasks() {
    let mut doc = run(r#"
        new MutationObserver(() => log("observer")).observe(root, { attributes: true });
        Promise.resolve().then(() => log("before"));
        root.title = "x";
        Promise.resolve().then(() => {
            log("after");
            root.title = "y";
            Promise.resolve().then(() => log("end"));
        });
    "#);
    let expected = ["before", "observer", "after", "observer", "end"];
    assert_eq!(doc.take_messages(), expected);
}

/// Changes that change nothing aren't reported.
#[test]
fn class_list_and_replaced_children() {
    let mut doc = run(r#"
        observer.observe(root, { attributes: true, childList: true });
        root.classList.toggle("a", true);
        root.classList.toggle("b", false);
        for (const names of [["x", ""], ["x", "y z"]]) {
            try { root.classList.add(...names); } catch (e) { log(e.name); }
        }
        i.classList.remove("nothing");
        log(i.hasAttribute("class"));
        root.replaceChildren(i);
        log(root.innerHTML);
    "#);
    assert_eq!(
        doc.take_messages(),
        [
            "SyntaxError",
            "InvalidCharacterError",
            "false",
            r#"<i id="i"></i>"#,
            "childList|root|||+i|-p,i||"
        ]
    );
}
