//! What scripts can do with forms and their controls, and lists that follow the document.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// Run a page whose script calls `log`, and return what it logged.
fn run(html: &str) -> Vec<String> {
    let html = html.replace(
        "<script>",
        "<script>const log = (...values) => __blitz_send_message(values.map((value) => \
         Array.isArray(value) ? value.join(',') : String(value)).join('|'));",
    );
    let mut doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    doc.execute_scripts();
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(2));
        doc.poll(None);
    }
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "{errors:?}");
    doc.take_messages()
}

#[test]
fn select_has_options() {
    let messages = run(r#"
        <form id="f"><select id="s" name="s">
            <option value="a">Alpha</option>
            <optgroup label="More"><option value="b" selected>Beta  two</option></optgroup>
        </select></form>
        <script>
            const s = document.getElementById("s");
            const { options } = s;
            log(s.length, s.selectedIndex, s.value, s.type, options[1].text, s.selectedOptions[0].value);
            s.add(new Option("Gamma", "c"));
            log(options.length, options[2].index, options[2].label, options.namedItem("x"), s.options === options);
            s.selectedIndex = 2;
            log(s.value, options[1].selected, options[1].defaultSelected, s.selectedOptions.length);
            s.value = "a";
            log(s.selectedIndex);
            s.value = "nope";
            log(s.selectedIndex, s.value === "");
            s.options[1].selected = true;
            s.remove(0);
            log(s.length, s.selectedIndex, s.value, s[0].value);
            document.getElementById("f").reset();
            log(s.value);
            options.length = 0;
            log(s.length, s.selectedIndex);
        </script>"#);
    assert_eq!(
        messages,
        [
            "2|1|b|select-one|Beta two|b",
            "3|2|Gamma|null|true",
            "c|false|true|1",
            "0",
            "-1|true",
            "2|0|b|b",
            "b",
            "0|-1"
        ]
    );
}

#[test]
fn select_with_several_options() {
    let messages = run(r#"
        <form id="f"><select id="s" name="s" multiple>
            <option selected>a</option><option>b</option><option selected>c</option>
        </select></form>
        <script>
            const s = document.getElementById("s");
            const values = () => [...s.selectedOptions].map((option) => option.value);
            log(s.type, values(), s.selectedIndex, s.size);
            s.options[1].selected = true;
            s.options[0].selected = false;
            log(values(), new FormData(document.getElementById("f")).getAll("s"));
            log([...document.querySelectorAll("option:checked")].map((option) => option.text));
            s.multiple = false;
            log(values());
        </script>"#);
    assert_eq!(messages, ["select-multiple|a,c|0|0", "b,c|b,c", "b,c", "c"]);
}

#[test]
fn select_outside_of_the_document() {
    let messages = run(r#"
        <script>
            const s = document.createElement("select");
            for (const value of ["x", "y", "z"]) s.append(new Option(value, value));
            log(s.value);
            s.value = "y";
            log(s.value, s.selectedIndex);
            document.body.append(s);
            log(s.value, document.querySelector("option:checked").value);
        </script>"#);
    assert_eq!(messages, ["x", "y|1", "y|y"]);
}

#[test]
fn form_lists_its_controls() {
    let messages = run(r#"
        <form id="f" action="/go?x=1" method="POST">
            <input name="user" id="u"><input type="radio" name="r" value="1"><input type="radio" name="r" value="2" checked>
            <button>Go</button>
        </form>
        <textarea name="note" form="f"></textarea>
        <script>
            const f = document.forms[0];
            log(f.length, f.elements.length, f.user === u, f.elements.user === u, f[0] === u);
            log(f.elements.r.length, f.elements.r.value, f.elements.namedItem("note").tagName);
            f.elements.r.value = "1";
            log(f.elements.r[0].checked, f.elements.r[1].checked);
            log(f.method, f.enctype, f.noValidate, f.missing, document.forms.f === f);
            const extra = document.createElement("input");
            const { elements } = f;
            f.append(extra);
            log(elements.length, elements instanceof HTMLFormControlsCollection);
        </script>"#.replace("=== u", "=== document.getElementById('u')").as_str());
    assert_eq!(
        messages,
        [
            "5|5|true|true|true",
            "2|2|TEXTAREA",
            "true|false",
            "post|application/x-www-form-urlencoded|false||true"
                .replace("||", "|undefined|")
                .as_str(),
            "6|true"
        ]
    );
}

#[test]
fn forms_are_submitted_and_reset_by_scripts() {
    let messages = run(r#"
        <form id="f"><input id="i" name="i" value="first" required><button id="b" name="b">Go</button></form>
        <script>
            const f = document.getElementById("f");
            const i = document.getElementById("i");
            f.addEventListener("submit", (event) => {
                event.preventDefault();
                log("submit", event.submitter?.id, event instanceof SubmitEvent);
            });
            f.addEventListener("reset", () => log("reset", i.value));
            i.addEventListener("invalid", () => log("invalid"));
            f.requestSubmit();
            f.requestSubmit(document.getElementById("b"));
            i.value = "";
            f.requestSubmit();
            i.value = "second";
            f.reset();
            log(i.value);
        </script>"#);
    assert_eq!(
        messages,
        [
            "submit|undefined|true",
            "submit|b|true",
            "invalid",
            "reset|second",
            "first"
        ]
    );
}

#[test]
fn values_are_not_attributes() {
    let messages = run(r#"
        <input id="i" value="default"><input id="c" type="checkbox"><textarea id="t">text</textarea>
        <script>
            const [i, c, t] = ["i", "c", "t"].map((id) => document.getElementById(id));
            i.value = "typed";
            log(i.value, i.getAttribute("value"), i.defaultValue);
            i.setAttribute("value", "other");
            log(i.value, i.defaultValue);
            c.checked = true;
            log(c.checked, c.hasAttribute("checked"), c.matches(":checked"));
            c.removeAttribute("checked");
            log(c.checked);
            t.value = "new\r\nline";
            log(JSON.stringify(t.value), t.defaultValue, t.textLength);
            log(i.cloneNode().value, c.cloneNode().checked);
            const n = document.createElement("input");
            n.setAttribute("checked", "");
            n.type = "checkbox";
            log(n.checked);
            n.type = "number";
            n.value = "abc";
            log(n.value === "");
        </script>"#);
    assert_eq!(
        messages,
        [
            "typed|default|default",
            "typed|other",
            "true|false|true",
            "true",
            r#""new\nline"|text|8"#,
            "typed|true",
            "true",
            "true"
        ]
    );
}

#[test]
fn values_are_kept_when_the_page_is_laid_out() {
    let html = r#"<input id="i" value="a"><textarea id="t">b</textarea><script>
        document.getElementById("i").value = "script";
        document.getElementById("t").value = "script too";</script>"#;
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    let mut inner = doc.inner_mut();
    inner.resolve_at_frame_time();
    for (selector, value) in [("#i", "script"), ("#t", "script too")] {
        let id = inner.query_selector(selector).unwrap().unwrap();
        let element = inner.get_node(id).unwrap().element_data().unwrap();
        let input = element.text_input_data().unwrap();
        assert_eq!(input.editor.raw_text(), value);
    }
}

#[test]
fn inputs_hold_numbers_and_dates() {
    let messages = run(r#"
        <script>
            const input = (type, value, attributes = {}) => {
                const input = document.createElement("input");
                input.type = type;
                for (const [name, value] of Object.entries(attributes)) input.setAttribute(name, value);
                input.value = value;
                return input;
            };
            const n = input("number", "3", { min: 0, max: 10, step: 2.5 });
            log(n.valueAsNumber);
            n.stepUp();
            log(n.value);
            n.stepUp(5);
            log(n.value);
            n.stepDown(2);
            log(n.value);
            n.valueAsNumber = 1.5;
            log(n.value);
            const d = input("date", "2026-12-27");
            log(d.valueAsDate.toISOString(), d.valueAsNumber);
            d.stepUp(5);
            log(d.value);
            log(input("week", "2026-W53").valueAsDate.toISOString().slice(0, 10));
            log(input("month", "2026-12").valueAsNumber, input("time", "10:30").valueAsNumber);
            const m = input("month", "2026-12"); m.stepUp(2); log(m.value);
            const t = input("time", "23:59"); t.stepDown(); log(t.value);
            log(input("text", "5").valueAsNumber);
        </script>"#);
    assert_eq!(
        messages,
        [
            "3",
            "5",
            "10",
            "5",
            "1.5",
            "2026-12-27T00:00:00.000Z|1798329600000",
            "2027-01-01",
            "2026-12-28",
            "683|37800000",
            "2027-02",
            "23:58",
            "NaN"
        ]
    );
}

#[test]
fn labels_and_gauges() {
    let messages = run(r#"
        <label id="l1" for="i">One</label><label id="l2">Two <input id="i"></label>
        <progress id="p" value="3" max="4"></progress><progress id="q"></progress>
        <meter id="m" min="0" max="10" low="3" high="7" optimum="9" value="20"></meter>
        <script>
            const $ = (id) => document.getElementById(id);
            log([...$("i").labels].map((label) => label.id), $("l1").control.id, $("l2").control.id);
            log($("p").value, $("p").max, $("p").position, $("q").position, $("q").value);
            log($("m").value, $("m").low, $("m").optimum);
            $("p").value = 1;
            log($("p").position);
        </script>"#);
    assert_eq!(messages, ["l1,l2|i|i", "3|4|0.75|-1|0", "10|3|9", "0.25"]);
}

#[test]
fn text_is_replaced_in_a_range() {
    let messages = run(r#"
        <input id="i" value="hello world">
        <script>
            const i = document.getElementById("i");
            i.setSelectionRange(6, 11);
            i.setRangeText("there");
            log(i.value, i.selectionStart, i.selectionEnd);
            i.setRangeText("Well, ", 0, 0, "end");
            log(i.value, i.selectionStart);
            i.select();
            log(i.selectionStart, i.selectionEnd, i.selectionDirection);
        </script>"#);
    assert_eq!(
        messages,
        ["hello there|6|11", "Well, hello there|6", "0|17|none"]
    );
}

#[test]
fn lists_follow_the_document() {
    let messages = run(r#"
        <ul id="u"><li class="x">1</li><li>2</li></ul>
        <script>
            const u = document.getElementById("u");
            const { children, childNodes } = u;
            const items = document.getElementsByTagName("li");
            const x = u.getElementsByClassName("x");
            const fixed = document.querySelectorAll("li");
            u.append(document.createElement("li"));
            u.lastChild.className = "x";
            log(children.length, childNodes.length, items.length, x.length, fixed.length);
            log(children === u.children, childNodes instanceof NodeList, children instanceof HTMLCollection);
            log(fixed instanceof NodeList, typeof fixed.map, fixed.item(9), 5 in children, 0 in children);
            while (childNodes.length) childNodes[0].remove();
            log(children.length, items.length, [...fixed].length);
            let seen = 0;
            fixed.forEach(() => seen++);
            log(seen, Object.keys(document.getElementsByTagName("ul")), children[0]);
        </script>"#);
    assert_eq!(
        messages,
        [
            "3|3|3|2|2",
            "true|true|true",
            "true|undefined|null|false|true",
            "0|0|2",
            "2|0|undefined"
        ]
    );
}

#[test]
fn tables_have_rows() {
    let messages = run(r#"
        <table id="t"><tbody><tr><td>a</td><td colspan="2">b</td></tr></tbody></table>
        <script>
            const t = document.getElementById("t");
            const row = t.insertRow();
            row.insertCell().textContent = "c";
            row.insertCell(0).textContent = "d";
            const head = t.createTHead().insertRow();
            log(t.rows.length, t.rows[0] === head, row.rowIndex, row.sectionRowIndex, t.tBodies.length);
            log([...row.cells].map((cell) => cell.textContent), row.cells[1].cellIndex, t.rows[1].cells[1].colSpan);
            t.deleteRow(-1);
            t.createCaption().textContent = "caption";
            log(t.rows.length, t.firstChild === t.caption, t.children[1] === t.tHead);
            try { t.deleteRow(9); } catch (error) { log(error.name); }
        </script>"#);
    assert_eq!(
        messages,
        ["3|true|2|1|1", "d,c|1|2", "2|true|true", "IndexSizeError"]
    );
}

#[test]
fn values_have_the_format_of_the_type() {
    let messages = run(r##"
        <script>
            const value = (type, value) => {
                const input = document.createElement("input");
                input.type = type;
                input.value = value;
                return input.value;
            };
            log(value("date", "2026-02-29"), value("date", "2028-02-29"), value("time", "24:00"));
            log(value("datetime-local", "2026-12-27 10:30"), value("month", "2026-13"), value("week", "2026-W07"));
            log(value("color", "#FFaa00"), value("color", "red"), value("url", " https://a.b "));
            log(value("text", "a\nb"), value("email", " a@b.c "), value("nonsense", "x"));
        </script>"##);
    assert_eq!(
        messages,
        [
            "|2028-02-29|",
            "2026-12-27T10:30||2026-W07",
            "#ffaa00|#000000|https://a.b",
            "ab|a@b.c|x"
        ]
    );
}

#[test]
fn clicking_a_submit_button_checks_the_controls() {
    let messages = run(r#"
        <form id="f"><input id="i" required><input id="j" pattern="a+" value="b">
            <button id="b">Go</button><button id="n" formnovalidate>Save</button></form>
        <script>
            const $ = (id) => document.getElementById(id);
            for (const id of ["i", "j"]) $(id).addEventListener("invalid", (event) => log(event.type, id));
            $("f").addEventListener("submit", (event) => { event.preventDefault(); log("submit", event.submitter.id); });
            $("b").click();
            setTimeout(() => {
                log($("i").validationMessage, document.activeElement.id, $("i").matches(":user-invalid"));
                $("n").click();
                $("i").value = "x";
                $("j").value = "aaa";
                $("b").click();
            }, 1);
        </script>"#);
    assert_eq!(
        messages,
        [
            "invalid|i",
            "invalid|j",
            "Please fill out this field.|i|true",
            "submit|n",
            "submit|b"
        ]
    );
}

#[test]
fn legends_are_on_the_border() {
    let html = "<!DOCTYPE html><style>body { margin: 0 } fieldset { margin: 0; border: 2px solid; padding: 10px; width: 200px }
        legend { height: 20px; padding: 0 } p { margin: 0; height: 10px }</style>
        <fieldset id=a><legend>Name</legend><p></p></fieldset>
        <fieldset id=b><legend style='float: left'>Name</legend><p></p></fieldset>
        <script>
        const box = (selector) => {
            const { x, y, width } = document.querySelector(selector).getBoundingClientRect();
            return [x, y, width < 100];
        };
        __blitz_send_message(String([box('#a legend'), box('#a p')]));
        const top = document.querySelector('#b').getBoundingClientRect().y;
        __blitz_send_message(String(box('#b legend')[1] - top));
        </script>";
    let config = DocumentConfig {
        viewport: Some(blitz_traits::shell::Viewport::new(
            800,
            600,
            1.0,
            blitz_traits::shell::ColorScheme::Light,
        )),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let messages = doc.take_messages();
    // At the top edge, with the content below it
    assert_eq!(messages, ["12,0,true,12,32,false", "12"]);
}

/// Old pages have forms right in tables, where the parser can't put the rows into them.
#[test]
fn forms_in_tables_have_their_controls() {
    let html = "<table><form id=form><tr><td><input name=a value=1></td></tr>
        <tr><td><select name=b><option value=2></select></td></tr></form></table>
        <input name=c value=3>
        <script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const [input] = form.elements;
        log(form.children.length, form.elements.length, input.form === form);
        log(new URLSearchParams(new FormData(form)));
        input.remove();
        log(input.form, form.elements.length);
        </script>";
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), ["0 2 true", "a=1&b=2", " 1"]);
}
