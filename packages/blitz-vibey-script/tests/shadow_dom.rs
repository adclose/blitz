//! Shadow roots, slots, their styles and the events in them

use blitz_dom::{Document as _, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn load(body: &str, script: &str) -> ScriptDocument {
    let html = format!(
        r#"<html><head><style>
            body {{ margin: 0; font-size: 10px; line-height: 10px }}
            p {{ color: rgb(255, 0, 0); margin: 0 }}
        </style></head><body>{body}<script>
            const log = __blitz_send_message;
            const el = (id) => document.getElementById(id);
            const color = (node) => getComputedStyle(node).color;
            const name = (node) => node === window ? "window" : node && (node.id || node.nodeName);
            const attempt = (f) => {{ try {{ f(); log("no error"); }} catch (e) {{ log(e.name); }} }};
            {script}
        </script></body></html>"#
    );
    let config = DocumentConfig {
        html_parser_provider: Some(std::sync::Arc::new(blitz_html::HtmlProvider)),
        viewport: Some(blitz_traits::shell::Viewport::new(
            400,
            300,
            1.0,
            blitz_traits::shell::ColorScheme::Light,
        )),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config);
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc
}

fn run(body: &str, script: &str) -> Vec<String> {
    load(body, script).take_messages()
}

#[test]
fn trees_are_separate() {
    let messages = run(
        "<div id=host><b id=light></b></div>",
        r#"
            const host = el("host");
            log(host.shadowRoot);
            const root = host.attachShadow({ mode: "open" });
            root.innerHTML = "<p id=in>x</p>";
            const p = root.getElementById("in");
            log([root instanceof ShadowRoot, root instanceof DocumentFragment, root.nodeType, root.mode,
                root.host === host, host.shadowRoot === root, String(root)].join());
            log([el("in"), document.querySelector("p"), host.children.length, host.innerHTML].join());
            log([p.isConnected, p.parentNode === root, p.parentElement, p.getRootNode() === root,
                p.getRootNode({ composed: true }) === document, p.ownerDocument === document].join());
            log([host.contains(p), root.contains(p), root.parentNode, document.contains(p)].join());
            log([root.innerHTML, root.querySelectorAll("p").length, p.closest("div")].join());
            host.remove();
            log(p.isConnected);
            const closed = document.createElement("section").attachShadow({ mode: "closed" });
            log([closed.host.shadowRoot, closed.mode].join());
            attempt(() => host.attachShadow({ mode: "open" }));
            attempt(() => document.createElement("img").attachShadow({ mode: "open" }));
            attempt(() => document.createElement("p").attachShadow({}));
            attempt(() => document.body.append(root));
            attempt(() => host.firstChild.append(host));
            attempt(() => root.cloneNode());
        "#,
    );
    assert_eq!(
        messages,
        [
            "null",
            "true,true,11,open,true,true,[object ShadowRoot]",
            ",,1,<b id=\"light\"></b>",
            "true,true,,true,true,true",
            "false,true,,false",
            "<p id=\"in\">x</p>,1,",
            "false",
            ",closed",
            "NotSupportedError",
            "NotSupportedError",
            "TypeError",
            "HierarchyRequestError",
            "HierarchyRequestError",
            "NotSupportedError",
        ]
    );
}

#[test]
fn styles_are_scoped() {
    let messages = run(
        r#"<style>#in { color: rgb(1, 1, 1) } x-a::part(label) { color: rgb(0, 0, 9) }</style>
        <x-a id=host class=wide style="color: rgb(0, 128, 0)"><span id=s>slotted</span></x-a><p id=out></p>"#,
        r##"
            const root = el("host").attachShadow({ mode: "open" });
            root.innerHTML = `<style>
                :host { display: block; width: 50px }
                :host(.wide) { width: 100px }
                i { color: rgb(0, 0, 255) }
                p { height: 7px }
                ::slotted(span) { background-color: rgb(5, 5, 5) }
            </style><p id=in>x</p><i>y</i><b>z</b><em part="label big">w</em><slot></slot>`;
            const [p, i, b, em] = root.querySelectorAll("p, i, b, em");
            // The page's rules for `p` and `#in` don't apply, but inheritance goes on.
            log([color(p), color(i), color(b), color(em)].join(" "));
            log([el("host").offsetWidth, p.offsetHeight, el("out").offsetHeight].join());
            log([color(el("out")), getComputedStyle(el("s")).backgroundColor].join(" "));
            el("host").className = "";
            log(el("host").offsetWidth);
            root.styleSheets[0].insertRule("b { color: rgb(9, 9, 9) }", 0);
            log([color(b), document.styleSheets.length, root.styleSheets.length].join(" "));
            root.querySelector("style").remove();
            log([color(i), el("host").offsetWidth === 50, getComputedStyle(el("s")).backgroundColor].join(" "));
        "##,
    );
    assert_eq!(
        messages,
        [
            "rgb(0, 128, 0) rgb(0, 0, 255) rgb(0, 128, 0) rgb(0, 0, 9)",
            "100,7,0",
            "rgb(255, 0, 0) rgb(5, 5, 5)",
            "50",
            "rgb(9, 9, 9) 2 1",
            "rgb(0, 128, 0) false rgba(0, 0, 0, 0)",
        ]
    );
}

#[test]
fn slots() {
    let mut doc = load(
        "<div id=host><u id=a slot=x>a</u>text<u id=b>b</u><u id=c slot=none>c</u></div>",
        r#"
            const host = el("host");
            const root = host.attachShadow({ mode: "open" });
            root.addEventListener("slotchange", (e) => log(`slotchange ${name(e.target)} ${e.composed}`));
            root.innerHTML = `<div style="padding-top: 20px"><slot id=main><i>none</i></slot></div>
                <div style="padding-top: 30px"><slot id=x name=x>fallback</slot></div>`;
            const [main, x] = root.querySelectorAll("slot");
            const names = (nodes) => nodes.map(name).join("+");
            log([names(main.assignedNodes()), names(x.assignedNodes()), names(main.assignedElements())].join());
            log([name(el("a").assignedSlot), name(el("c").assignedSlot)].join());
            const top = (id) => el(id).getBoundingClientRect().top;
            // The order is that of the slots.
            log([top("b"), top("a"), el("c").getClientRects().length].join());
            el("c").slot = "x";
            el("a").remove();
            log([names(x.assignedNodes()), el("c").getClientRects().length].join());
            el("c").remove();
            log([x.assignedNodes().length, names(x.assignedNodes({ flatten: true })), root.textContent.includes("light")].join());
            log(document.body.innerText.replace(/\s+/g, " ").trim());
        "#,
    );
    assert_eq!(
        doc.take_messages(),
        [
            "#text+b,a,b",
            "x,",
            "20,60,0",
            "c,1",
            "0,#text,false",
            "textb fallback",
            "slotchange main false",
            "slotchange x false",
        ]
    );
    doc.eval(r#"el("b").slot = "x"; el("host").append("more")"#);
    assert_eq!(
        doc.take_messages(),
        ["slotchange main false", "slotchange x false"]
    );
}

#[test]
fn nested_and_manual_slots() {
    let messages = run(
        "<div id=outer><b id=light>x</b></div><div id=manual><i id=i></i><u id=u></u></div>",
        r#"
            const outer = el("outer").attachShadow({ mode: "open" });
            outer.innerHTML = "<div id=inner><slot id=s1></slot></div>";
            const inner = outer.getElementById("inner").attachShadow({ mode: "open" });
            inner.innerHTML = `<style>::slotted(b) { width: 1px }</style>
                <section style="display: flex; padding-left: 30px"><slot id=s2></slot></section>`;
            const s2 = inner.querySelector("slot");
            log([name(s2.assignedNodes()[0]), name(s2.assignedNodes({ flatten: true })[0])].join());
            log(el("light").getBoundingClientRect().left);

            const manual = el("manual").attachShadow({ mode: "open", slotAssignment: "manual" });
            manual.innerHTML = "<slot></slot>";
            const slot = manual.firstChild;
            log(slot.assignedNodes().length);
            slot.assign(el("u"), el("light"));
            log(slot.assignedNodes().map(name).join());
        "#,
    );
    assert_eq!(messages, ["s1,light", "30", "0", "u"]);
}

#[test]
fn events_are_retargeted() {
    let messages = run(
        "<div id=host><b id=light></b></div>",
        r#"
            const host = el("host");
            const root = host.attachShadow({ mode: "closed" });
            root.innerHTML = "<p id=p><slot id=slot></slot><i id=i></i></p>";
            const targets = [window, document, host, root, root.querySelector("p"), root.querySelector("slot")];
            for (const target of targets) {
                target.addEventListener("x", (e) => log(
                    `${name(target)}: ${name(e.target)} ${e.eventPhase} ${e.composedPath().map(name).join("+")}`));
            }
            const fire = (node, init) => {
                const event = new CustomEvent("x", { bubbles: true, ...init });
                node.dispatchEvent(event);
                log(`after: ${name(event.target)} ${event.composedPath().length}`);
            };
            const i = root.querySelector("i");
            fire(i);
            fire(i, { composed: true });
            fire(i, { composed: true, bubbles: false });
            fire(el("light"));
        "#,
    );
    let inside = "i+p+#document-fragment+host+BODY+HTML+#document+window";
    let outside = "host+BODY+HTML+#document+window";
    let slotted = "light+slot+p+#document-fragment+host+BODY+HTML+#document+window";
    let light = "light+host+BODY+HTML+#document+window";
    assert_eq!(
        messages,
        [
            "p: i 3 i+p+#document-fragment".to_string(),
            "#document-fragment: i 3 i+p+#document-fragment".to_string(),
            "after: null 0".to_string(),
            format!("p: i 3 {inside}"),
            format!("#document-fragment: i 3 {inside}"),
            format!("host: host 2 {outside}"),
            format!("#document: host 3 {outside}"),
            format!("window: host 3 {outside}"),
            "after: host 0".to_string(),
            format!("host: host 2 {outside}"),
            "after: host 0".to_string(),
            format!("slot: light 3 {slotted}"),
            format!("p: light 3 {slotted}"),
            format!("#document-fragment: light 3 {slotted}"),
            format!("host: light 3 {light}"),
            format!("#document: light 3 {light}"),
            format!("window: light 3 {light}"),
            "after: light 0".to_string(),
        ]
    );
}

#[test]
fn adopted_stylesheets() {
    let messages = run(
        "<div id=a></div><div id=b></div><p id=p></p>",
        r#"
            const sheet = new CSSStyleSheet();
            sheet.replaceSync("p { color: rgb(0, 0, 1) }");
            const roots = ["a", "b"].map((id) => {
                const root = el(id).attachShadow({ mode: "open" });
                root.innerHTML = "<style>p { color: rgb(7, 7, 7) }</style><p></p>";
                root.adoptedStyleSheets = [sheet];
                return root;
            });
            const colors = () => log([...roots.map((r) => color(r.querySelector("p"))), color(el("p"))].join(" "));
            colors();
            sheet.replaceSync("p { color: rgb(0, 0, 2) }");
            colors();
            sheet.cssRules[0].style.color = "rgb(0, 0, 3)";
            colors();
            document.adoptedStyleSheets.push(sheet);
            roots[1].adoptedStyleSheets = [];
            colors();
            sheet.disabled = true;
            colors();
            log([sheet.ownerNode, sheet.cssRules.length, document.styleSheets.length].join());
            attempt(() => { document.adoptedStyleSheets = [document.styleSheets[0]]; });
        "#,
    );
    assert_eq!(
        messages,
        [
            "rgb(0, 0, 1) rgb(0, 0, 1) rgb(255, 0, 0)",
            "rgb(0, 0, 2) rgb(0, 0, 2) rgb(255, 0, 0)",
            "rgb(0, 0, 3) rgb(0, 0, 3) rgb(255, 0, 0)",
            "rgb(0, 0, 3) rgb(7, 7, 7) rgb(0, 0, 3)",
            "rgb(7, 7, 7) rgb(7, 7, 7) rgb(255, 0, 0)",
            ",1,1",
            "NotAllowedError",
        ]
    );
}

#[test]
fn custom_elements_in_shadow_trees() {
    let messages = run(
        "<x-outer></x-outer>",
        r#"
            customElements.define("x-inner", class extends HTMLElement {
                connectedCallback() { log(`inner connected ${this.isConnected}`); }
                disconnectedCallback() { log("inner disconnected"); }
            });
            customElements.define("x-outer", class extends HTMLElement {
                constructor() {
                    super();
                    this.attachShadow({ mode: "open" }).innerHTML = "<x-inner></x-inner>";
                    log("outer constructed");
                }
            });
            const outer = document.querySelector("x-outer");
            outer.remove();
            const made = document.createElement("x-outer");
            document.body.append(made);
        "#,
    );
    assert_eq!(
        messages,
        [
            // The outer one is in the document already.
            "inner connected true",
            "outer constructed",
            "inner disconnected",
            "outer constructed",
            "inner connected true",
        ]
    );
}

#[test]
fn declarative_shadow_roots() {
    let messages = run(
        r#"<section id=host><template shadowrootmode=open><style>p { color: rgb(0, 0, 4) }</style>
            <p>in</p><slot></slot></template><b id=b>light</b></section>"#,
        r#"
            const root = el("host").shadowRoot;
            const p = root.querySelector("p");
            log([p.textContent, color(p), name(el("b").assignedSlot), el("host").children.length].join(" "));
            log(el("host").querySelector("template"));
            log([el("host").attachShadow({ mode: "open" }) === root, root.childNodes.length].join());
            attempt(() => el("host").attachShadow({ mode: "open" }));
        "#,
    );
    assert_eq!(
        messages,
        [
            "in rgb(0, 0, 4) SLOT 1",
            "null",
            "true,0",
            "NotSupportedError",
        ]
    );
}

#[test]
fn focus_and_hit_testing() {
    let messages = run(
        "<div id=host style='width: 100px; height: 50px'></div>",
        r#"
            const host = el("host");
            const root = host.attachShadow({ mode: "open", delegatesFocus: true });
            root.innerHTML = "<input id=input style='width: 100px; height: 20px; border: 0; padding: 0'>";
            const input = root.querySelector("input");
            host.focus();
            log([name(document.activeElement), name(root.activeElement)].join());
            log([name(document.elementFromPoint(10, 10)), name(root.elementFromPoint(10, 10))].join());
            log(document.elementsFromPoint(10, 10).map(name).join());
            log([input.matches(":focus"), host.matches(":focus-within")].join());
        "#,
    );
    assert_eq!(
        messages,
        ["host,input", "host,input", "host,BODY,HTML", "true,true"]
    );
}

/// The rules of the page and of the element change after the first layout.
#[test]
fn changes_restyle_shadow_trees() {
    let mut doc = load(
        "<style>@media (max-width: 300px) { p { width: 1px } }</style><x-a id=host></x-a>",
        r#"
            const root = el("host").attachShadow({ mode: "open" });
            root.innerHTML = `<style>
                p { width: 90px }
                :host([small]) p { width: 20px }
                @media (max-width: 300px) { p { width: 60px } }
                .on { width: 33px !important }
            </style><p>x</p>`;
            const p = root.querySelector("p");
            log(p.offsetWidth);
        "#,
    );
    doc.eval("el('host').setAttribute('small', ''); log(p.offsetWidth)");
    doc.eval("el('host').removeAttribute('small'); log(p.offsetWidth)");
    doc.eval("p.className = 'on'; log(p.offsetWidth); p.className = ''; log(p.offsetWidth)");
    doc.eval("root.append(document.createElement('p')); log(root.lastChild.offsetWidth)");
    doc.inner_mut()
        .set_viewport(blitz_traits::shell::Viewport::new(
            200,
            300,
            1.0,
            blitz_traits::shell::ColorScheme::Light,
        ));
    doc.eval("log(p.offsetWidth)");
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        doc.take_messages(),
        ["90", "20", "90", "33", "90", "90", "60"]
    );
}

#[test]
fn host_changes_restyle_slotted_nodes() {
    let messages = run(
        "<div id=host><p id=light>x</p></div>",
        r#"
            const root = el("host").attachShadow({ mode: "open" });
            root.innerHTML = `<style>
                ::slotted(p) { color: rgb(0, 0, 1); }
                :host([on]) ::slotted(p) { color: rgb(0, 0, 2); }
                .open ::slotted(p) { color: rgb(0, 0, 3); }
            </style><div id=box><slot></slot></div>`;
            // Its styles would win.
            document.querySelector("style").remove();
            log(color(el("light")));
            el("host").toggleAttribute("on");
            log(color(el("light")));
            el("host").toggleAttribute("on");
            root.getElementById("box").classList.add("open");
            log(color(el("light")));
        "#,
    );
    assert_eq!(messages, ["rgb(0, 0, 1)", "rgb(0, 0, 2)", "rgb(0, 0, 3)"]);
}

#[test]
fn focus_of_hosts() {
    let messages = run(
        "<input id=out><div id=host></div><div id=plain></div>",
        r#"
            const root = el("host").attachShadow({ mode: "open", delegatesFocus: true });
            root.innerHTML = "<p>x</p><input id=a><input id=b>";
            const state = () => log([name(document.activeElement), name(root.activeElement),
                el("host").matches(":focus"), el("host").matches(":focus-within")].join());
            el("host").focus();
            state();
            // It already has the focus.
            root.getElementById("b").focus();
            el("host").focus();
            state();
            // Not everything can have the focus, and `blur` is about one element.
            el("plain").focus();
            el("out").blur();
            state();
            el("host").blur();
            state();
            root.getElementById("a").focus();
            el("out").focus();
            state();
            root.getElementById("a").focus();
            root.getElementById("a").remove();
            state();
        "#,
    );
    let expected = [
        "host,a,true,true",
        "host,b,true,true",
        "host,b,true,true",
        "BODY,,false,false",
        "out,,false,false",
        "BODY,,false,false",
    ];
    assert_eq!(messages, expected);
}

#[test]
fn slots_can_be_filled_before_they_are_in_a_tree() {
    let messages = run(
        "<div id=host><b id=one></b>text</div>",
        r#"
            const root = el("host").attachShadow({ mode: "open", slotAssignment: "manual" });
            const [first, second] = [1, 2].map(() => document.createElement("slot"));
            first.assign(el("one"));
            log(first.assignedNodes().length);
            root.append(first, second);
            log(first.assignedNodes().map(name).join());
            second.assign(el("one"), el("host").lastChild);
            log([first.assignedNodes().length, second.assignedNodes().map(name)].join());
            log(el("host").lastChild.assignedSlot === second);
        "#,
    );
    assert_eq!(messages, ["0", "one", "0,one,#text", "true"]);
}

#[test]
fn part_lists_and_text_interfaces() {
    let messages = run(
        "<b id=b class='x y'></b>",
        r#"
            const b = el("b");
            b.part.add("one", "two", "one");
            log([b.getAttribute("part"), b.part.length, b.part[1], b.part[2], b.part === b.part].join());
            b.part = "three";
            log([...b.part, b.part.contains("three"), b.part instanceof DOMTokenList].join());
            log([b.classList, b.classList[0], b.classList.toggle("x"), b.className].join());
            const text = new Text("hi");
            log([text instanceof Text, text instanceof CharacterData, text instanceof Comment, text.data,
                Object.getPrototypeOf(Text.prototype) === CharacterData.prototype, String(text),
                new Comment("c").data, "assignedSlot" in new Comment()].join());
            attempt(() => new CharacterData());
        "#,
    );
    let expected = [
        "one two,2,two,,true",
        "three,true,true",
        "y,x,false,y",
        "true,true,false,hi,true,[object Text],c,false",
        "TypeError",
    ];
    assert_eq!(messages, expected);
}

#[test]
fn labels_find_controls_in_their_own_tree() {
    let messages = run(
        "<input type=checkbox id=a><div id=host></div>",
        r#"
            const root = el("host").attachShadow({ mode: "open" });
            root.innerHTML = "<label for=a>x</label><input type=checkbox id=a>";
            root.querySelector("label").click();
            log([el("a").checked, root.getElementById("a").checked].join());
        "#,
    );
    assert_eq!(messages, ["false,true"]);
}
