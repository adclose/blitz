//! Tests for the JavaScript DOM APIs exposed by blitz-vibey-script

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::events::{
    BlitzKeyEvent, DomEvent, DomEventData, EventDispatchSource, KeyState, UiEvent, UiEventData,
};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::{CookieProvider, ScriptDocument};
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};

fn doc_from_html(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

fn doc_with_viewport(width: u32, html: &str) -> ScriptDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(width, 600, 1.0, ColorScheme::Light)),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(html, config);
    doc.execute_scripts();
    doc
}

fn text_of_selector(doc: &ScriptDocument, selector: &str) -> String {
    let inner = doc.inner();
    let node_id = inner
        .query_selector(selector)
        .unwrap()
        .unwrap_or_else(|| panic!("no node matching {selector}"));
    inner.get_node(node_id).unwrap().text_content()
}

#[test]
fn executes_inline_scripts() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="root"></div>
            <script>
                const el = document.createElement("h1");
                el.textContent = "Hello from JS";
                document.getElementById("root").appendChild(el);
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#root > h1"), "Hello from JS");
}

#[test]
fn computed_widget_dimensions_use_unrounded_layout() {
    let mut doc = doc_from_html(
        r#"<style>
        textarea, select { display:block; box-sizing:border-box; width:123.4px; height:45.6px }
        </style><textarea id="t"></textarea><select id="s"><option>Label</option></select>
        <div id="out"></div><script>
            document.getElementById('out').textContent = ['t', 's'].map(id => {
                const computed = getComputedStyle(document.getElementById(id));
                return computed.width + '|' + computed.height;
            }).join('|');
        </script>"#,
    );
    doc.inner_mut().resolve_at_frame_time();
    let expected = ["#t", "#s"].map(|selector| {
        let inner = doc.inner();
        let id = inner.query_selector(selector).unwrap().unwrap();
        let node = inner.get_node(id).unwrap();
        let size = node.unrounded_layout().size;
        assert_ne!(node.final_layout().size.width, size.width);
        format!("{}px|{}px", size.width, size.height)
    });
    assert_eq!(text_of_selector(&doc, "#out"), expected.join("|"));
}

#[test]
fn scripts_run_in_document_order_and_share_globals() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="root"></div>
            <script>globalThis.counter = 1;</script>
            <script>globalThis.counter += 1;</script>
            <script>
                document.getElementById("root").textContent = `counter = ${counter}`;
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#root"), "counter = 2");
}

#[test]
fn dom_tree_manipulation() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <ul id="list"><li id="a">a</li><li id="c">c</li></ul>
            <script>
                const list = document.getElementById("list");
                const b = document.createElement("li");
                b.textContent = "b";
                list.insertBefore(b, document.getElementById("c"));

                // Move "a" to the end, then remove it
                const a = document.getElementById("a");
                list.appendChild(a);
                list.removeChild(a);

                const summary = document.createElement("div");
                summary.id = "summary";
                summary.textContent = [...list.childNodes].map((li) => li.textContent).join(",");
                document.body.appendChild(summary);
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#summary"), "b,c");
    assert_eq!(text_of_selector(&doc, "#list"), "bc");
}

#[test]
fn attributes_and_properties() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="box" class="before" data-x="1"></div>
            <script>
                const box = document.getElementById("box");
                const results = [];
                results.push(box.getAttribute("class"));
                box.className = "after";
                results.push(box.getAttribute("class"));
                results.push(box.hasAttribute("data-x"));
                box.removeAttribute("data-x");
                results.push(box.hasAttribute("data-x"));
                box.setAttribute("title", "hello");
                results.push(box.getAttribute("title"));

                const out = document.createElement("div");
                out.id = "out";
                out.textContent = results.join("|");
                document.body.appendChild(out);
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "before|after|true|false|hello"
    );
}

#[test]
fn query_selectors() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div class="item">one</div>
            <div class="item special">two</div>
            <section><div class="item">three</div></section>
            <script>
                const out = document.createElement("div");
                out.id = "out";
                const all = document.querySelectorAll(".item").length;
                const special = document.querySelector(".item.special").textContent;
                const scoped = document.querySelector("section").querySelectorAll(".item").length;
                out.textContent = `${all}|${special}|${scoped}`;
                document.body.appendChild(out);
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "3|two|1");
}

#[test]
fn inner_html() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="root"><span>old</span></div>
            <script>
                const root = document.getElementById("root");
                root.innerHTML = "<p class='msg'>new <b>content</b></p>";
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#root .msg"), "new content");
    let inner = doc.inner();
    assert!(inner.query_selector("#root span").unwrap().is_none());
}

#[test]
fn click_event_listeners() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <button id="btn">Click me</button>
            <div id="out">unclicked</div>
            <script>
                let clicks = 0;
                const btn = document.getElementById("btn");
                btn.addEventListener("click", (event) => {
                    clicks += 1;
                    const out = document.getElementById("out");
                    out.textContent = `clicked ${clicks} times; target=${event.target.tagName}; ct=${event.currentTarget.id}`;
                });
            </script>
        </body></html>
        "#,
    );

    let now = doc.clock_now();

    let click_event = {
        let inner = doc.inner();
        let btn_id = inner.query_selector("#btn").unwrap().unwrap();
        DomEvent::new(
            btn_id,
            inner
                .get_node(btn_id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(click_event.clone());
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "clicked 1 times; target=BUTTON; ct=btn"
    );
    doc.dispatch_dom_event(click_event);
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "clicked 2 times; target=BUTTON; ct=btn"
    );
}

#[test]
fn click_timestamp_is_relative_to_the_document_origin() {
    let time_origin = Timestamp::from_duration(Duration::from_secs(5));
    let mut doc = ScriptDocument::from_html(
        r#"
        <button id="btn">Click me</button>
        <output id="out"></output>
        <script>
            document.getElementById("btn").onclick = event => {
                document.getElementById("out").textContent = String(event.timeStamp);
            };
        </script>
        "#,
        DocumentConfig {
            time_origin,
            ..Default::default()
        },
    )
    .with_virtual_time();
    doc.execute_scripts();
    doc.inner_mut()
        .resolve_frame(time_origin + Duration::from_millis(250));

    let event = {
        let base = doc.inner();
        let target = base.query_selector("#btn").unwrap().unwrap();
        let click = base
            .get_node(target)
            .unwrap()
            .synthetic_click_event(Modifiers::empty());
        DomEvent::new(
            target,
            click,
            EventDispatchSource::UserAgent,
            time_origin + Duration::from_millis(125),
        )
    };
    doc.dispatch_dom_event(event);
    assert_eq!(text_of_selector(&doc, "#out"), "125");
}

#[test]
fn synthesized_events_inherit_ui_event_timestamp_and_programmatic_uses_frame_time() {
    use blitz_traits::events::{
        BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, PointerCoords,
        PointerDetails, UiEvent, UiEventData,
    };
    let time_origin = Timestamp::from_duration(Duration::from_secs(5));
    let mut doc = ScriptDocument::from_html(
        r#"
        <input id="box" type="checkbox" style="width: 40px; height: 40px; margin: 0;">
        <output id="out"></output>
        <script>
            const log = [];
            for (const type of ["click", "focus", "input", "change"]) {
                document.getElementById("box").addEventListener(type, event => {
                    log.push(type + ":" + event.timeStamp);
                    document.getElementById("out").textContent = log.join(",");
                });
            }
        </script>
        "#,
        DocumentConfig {
            time_origin,
            ..Default::default()
        },
    )
    .with_virtual_time();
    doc.execute_scripts();
    doc.inner_mut()
        .resolve_frame(time_origin + Duration::from_millis(250));

    let pointer = BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: 20.0,
            page_y: 20.0,
            screen_x: 20.0,
            screen_y: 20.0,
            client_x: 20.0,
            client_y: 20.0,
        },
        button: MouseEventButton::Main,
        buttons: MouseEventButtons::Primary,
        mods: Modifiers::empty(),
        details: PointerDetails::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    let down_time = time_origin + Duration::from_millis(300);
    let up_time = time_origin + Duration::from_millis(340);
    doc.handle_ui_event(UiEvent::new(
        UiEventData::PointerDown(pointer.clone()),
        down_time,
    ));
    doc.handle_ui_event(UiEvent::new(UiEventData::PointerUp(pointer), up_time));
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "focus:300,click:340,input:340,change:340"
    );

    // Programmatic focus with no input behind it uses frame_time()
    doc.inner_mut().clear_focus();
    doc.inner_mut()
        .resolve_frame(time_origin + Duration::from_millis(500));
    let target = doc.inner().query_selector("#box").unwrap().unwrap();
    doc.inner_mut().set_focus_to(target);
    doc.poll(None);
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "focus:300,click:340,input:340,change:340,focus:500"
    );
}

#[test]
fn click_events_bubble_and_stop_propagation() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <div id="outer"><div id="middle"><button id="inner">hi</button></div></div>
            <div id="out"></div>
            <script>
                const log = [];
                const record = (name) => () => {
                    log.push(name);
                    document.getElementById("out").textContent = log.join(",");
                };
                document.getElementById("outer").addEventListener("click", record("outer"));
                document.getElementById("middle").addEventListener("click", (event) => {
                    record("middle")();
                    event.stopPropagation();
                });
                document.getElementById("inner").addEventListener("click", record("inner"));
            </script>
        </body></html>
        "#,
    );

    let now = doc.clock_now();

    let click_event = {
        let inner = doc.inner();
        let btn_id = inner.query_selector("#inner").unwrap().unwrap();
        DomEvent::new(
            btn_id,
            inner
                .get_node(btn_id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(click_event);

    // "outer" should not be reached because "middle" stops propagation
    assert_eq!(text_of_selector(&doc, "#out"), "inner,middle");
}

#[test]
fn microtasks_run_after_script_execution() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="out">pending</div>
            <script>
                Promise.resolve()
                    .then(() => "microtask")
                    .then((value) => {
                        document.getElementById("out").textContent = value;
                    });
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "microtask");
}

#[test]
fn timers_run_on_poll() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <div id="out">pending</div>
            <script>
                setTimeout((suffix) => {
                    document.getElementById("out").textContent = "timer ran " + suffix;
                }, 5, "with args");
            </script>
        </body></html>
        "#,
    );

    assert_eq!(text_of_selector(&doc, "#out"), "pending");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let ran = doc.poll(None);
    assert!(ran);
    assert_eq!(text_of_selector(&doc, "#out"), "timer ran with args");
}

#[test]
fn request_animation_frame_runs_on_poll() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <div id="out">pending</div>
            <script>
                requestAnimationFrame(() => {
                    document.getElementById("out").textContent = "frame";
                });
            </script>
        </body></html>
        "#,
    );

    std::thread::sleep(std::time::Duration::from_millis(30));
    doc.poll(None);
    assert_eq!(text_of_selector(&doc, "#out"), "frame");
}

#[test]
fn select_value_property_uses_selected_option() {
    let doc = doc_from_html(
        r#"<body>
        <select id="field" value="ignored">
            <option value="a">Alpha</option>
            <option value="b" selected>Beta</option>
            <option value="b">Duplicate</option>
            <option>Gamma</option>
        </select>
        <select id="empty"></select><div id="out"></div>
        <script>
            const field = document.getElementById('field');
            const log = [field.value, document.getElementById('empty').value];
            let events = 0;
            field.addEventListener('input', () => events++);
            field.addEventListener('change', () => events++);
            field.value = 'a';
            log.push(field.value, field.getAttribute('value'));
            field.value = 'missing';
            log.push(field.value);
            field.value = 'b';
            log.push(field.value);
            field.value = 'Gamma';
            log.push(field.value, events);
            try {
                field.value = { toString() { throw new Error('conversion failed'); } };
            } catch (_) {
                log.push(field.value);
            }
            document.getElementById('out').textContent = log.join('|');
        </script>
    </body>"#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "b||a|ignored||b|Gamma|0|Gamma"
    );
    let inner = doc.inner();
    let select = inner.query_selector("#field").unwrap().unwrap();
    let selected = inner.selected_option(select).unwrap();
    assert_eq!(inner.option_label(selected), "Gamma");
    assert!(inner.query_selector("#field > span").unwrap().is_none());
}

#[test]
fn select_label_does_not_change_dom_queries_or_text() {
    let doc = doc_from_html(
        r#"<select id="field"><option value="a">Alpha</option><option value="b">Beta</option></select><div id="out"></div><script>
        const field = document.getElementById('field');
        const before = [field.children.length, field.childNodes.length, field.textContent, field.innerHTML].join('|');
        field.value = 'b';
        const after = [field.children.length, field.childNodes.length, field.textContent, field.innerHTML].join('|');
        const missingSpan = document.querySelector('#field > span') === null;
        field.value = 'missing';
        document.getElementById('out').textContent = [before === after, missingSpan, field.value, field.children.length].join('|');
    </script>"#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "true|true||2");
}

#[test]
fn select_value_setter_selects_first_match() {
    let doc = doc_from_html(
        r#"<body><select id="field">
        <option value="a">Alpha</option><option value="b">Beta</option><option value="b" selected>Duplicate</option>
        </select><script>document.getElementById('field').value = 'b';</script></body>"#,
    );
    {
        let inner = doc.inner();
        let select = inner.query_selector("#field").unwrap().unwrap();
        assert_eq!(
            inner.selected_option(select),
            Some(inner.select_options(select)[1])
        );
        assert_eq!(
            inner.option_label(inner.selected_option(select).unwrap()),
            "Beta"
        );
        assert!(inner.query_selector("#field > span").unwrap().is_none());
    }
}

#[test]
fn select_keyboard_events_expose_live_value_without_duplicate_change() {
    let mut doc = doc_from_html(
        r#"<body><select id="field"><option value="a">Alpha</option><option value="b">Beta</option></select><div id="out"></div>
        <script>
            const field = document.getElementById('field');
            const log = [];
            document.body.addEventListener('input', () => log.push('input:' + field.value));
            document.body.addEventListener('change', () => {
                log.push('change:' + field.value);
                document.getElementById('out').textContent = log.join(',');
            });
        </script></body>"#,
    );
    doc.inner_mut().resolve_at_frame_time();
    let select = doc.inner().query_selector("#field").unwrap().unwrap();
    doc.inner_mut().set_focus_to(select);
    doc.dispatch_dom_event(DomEvent::new(
        select,
        DomEventData::KeyDown(BlitzKeyEvent {
            key: Key::Named(NamedKey::ArrowDown),
            code: Code::ArrowDown,
            modifiers: Modifiers::empty(),
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: None,
        }),
        EventDispatchSource::UserAgent,
        Timestamp::ZERO,
    ));
    assert_eq!(text_of_selector(&doc, "#out"), "input:b,change:b");
}

#[test]
fn input_value_property() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <input id="field" value="initial">
            <div id="out"></div>
            <script>
                const field = document.getElementById("field");
                const before = field.value;
                field.value = "updated";
                document.getElementById("out").textContent = `${before}|${field.value}`;
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "initial|updated");
}

#[test]
fn checkbox_click_fires_input_and_change_events() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <input type="checkbox" id="check">
            <div id="out"></div>
            <script>
                const check = document.getElementById("check");
                const log = [];
                check.addEventListener("input", () => log.push(`input:${check.checked}`));
                check.addEventListener("change", () => {
                    log.push(`change:${check.checked}`);
                    document.getElementById("out").textContent = log.join(",");
                });
            </script>
        </body></html>
        "#,
    );

    // Resolve style/layout: this constructs the checkbox's internal state
    // (as would happen before rendering in a windowed application)
    doc.inner_mut().resolve_at_time_origin();

    let now = doc.clock_now();

    let click_event = {
        let inner = doc.inner();
        let check_id = inner.query_selector("#check").unwrap().unwrap();
        DomEvent::new(
            check_id,
            inner
                .get_node(check_id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(click_event);
    assert_eq!(text_of_selector(&doc, "#out"), "input:true,change:true");
}

#[test]
fn text_control_select_fires_onselect_and_bubbles_to_event_listener() {
    let mut doc = doc_from_html(
        r#"
        <div id="parent"><textarea id="field">a💜b</textarea></div>
        <script>
            const field = document.getElementById("field");
            __blitz_send_message(String(field.onselect === null));
            field.onselect = event => {
                event.preventDefault();
                __blitz_send_message(String(event.type === "select" && !event.defaultPrevented));
            };
            document.getElementById("parent").addEventListener("select", event => {
                __blitz_send_message(`${event.target.id}:${event.bubbles}:${event.cancelable}:${event.isTrusted}`);
            });
        </script>
        "#,
    );
    {
        let mut base = doc.inner_mut();
        base.resolve_at_time_origin();
        let field = base.query_selector("#field").unwrap().unwrap();
        base.set_focus_to(field);
    }
    doc.handle_ui_event(UiEvent::new(
        UiEventData::AppleStandardKeybinding("selectAll:".into()),
        doc.clock_now(),
    ));
    assert!(doc.take_js_errors().is_empty());
    assert_eq!(
        doc.take_messages(),
        ["true", "true", "field:true:false:true"]
    );
}

#[test]
fn dom_content_loaded_and_window_load_fire() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                const log = [];
                document.addEventListener("DOMContentLoaded", () => log.push("dcl"));
                window.addEventListener("load", () => {
                    log.push("load");
                    document.getElementById("out").textContent = log.join(",");
                });
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "dcl,load");
}

#[test]
fn document_listener_receives_window_resize() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                document.addEventListener("windowresize", (event) => {
                    document.getElementById("out").textContent = event.type;
                });
            </script>
        </body></html>
        "#,
    );
    doc.inner_mut()
        .set_viewport(Viewport::new(800, 600, 1.0, ColorScheme::Light));
    doc.inner_mut().resolve_at_time_origin();
    doc.poll(None);
    assert_eq!(text_of_selector(&doc, "#out"), "");

    doc.inner_mut().viewport_mut().window_size = (900, 700);
    doc.inner_mut().resolve_at_time_origin();
    doc.poll(None);
    assert_eq!(text_of_selector(&doc, "#out"), "windowresize");
    assert!(doc.take_js_errors().is_empty());
}

#[test]
fn on_event_idl_properties_are_dispatched() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <button id="btn">go</button>
            <div id="out"></div>
            <script>
                document.getElementById("btn").onclick = (event) => {
                    document.getElementById("out").textContent = `onclick:${event.type}`;
                };
            </script>
        </body></html>
        "#,
    );

    let now = doc.clock_now();

    let click_event = {
        let inner = doc.inner();
        let btn_id = inner.query_selector("#btn").unwrap().unwrap();
        DomEvent::new(
            btn_id,
            inner
                .get_node(btn_id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(click_event);
    assert_eq!(text_of_selector(&doc, "#out"), "onclick:click");
}

#[test]
fn node_wrappers_have_stable_identity() {
    let doc = doc_from_html(
        r##"
        <html><body>
            <div id="root"><span id="child">x</span></div>
            <div id="out"></div>
            <script>
                const root1 = document.getElementById("root");
                const root2 = document.querySelector("#root");
                root1.expando = "kept";
                const sameObject = root1 === root2;
                const viaParent = document.getElementById("child").parentNode;
                document.getElementById("out").textContent =
                    `${sameObject}|${viaParent === root1}|${viaParent.expando}`;
            </script>
        </body></html>
        "##,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "true|true|kept");
}

#[test]
fn style_bindings() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="box" style="color: red;"></div>
            <div id="out"></div>
            <script>
                const box = document.getElementById("box");
                const before = box.style.cssText;
                box.style.setProperty("background-color", "blue");
                const bg = box.style.getPropertyValue("background-color");
                document.getElementById("out").textContent = `${before}|${bg}`;
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "color: red;|blue");
}

#[test]
fn style_property_accessors() {
    let doc = doc_from_html(
        r#"
        <html><body><div id="box"></div><div id="out"></div><script>
            const style = document.getElementById("box").style;
            const parts = [];
            for (const declaration of [style, getComputedStyle(document.body)]) {
                const proto = Object.getPrototypeOf(declaration);
                for (const name of ["margin-block-start", "marginBlockStart", "margin",
                                    "-webkit-transform", "webkitTransform", "WebkitTransform", "cssFloat"]) {
                    const descriptor = Reflect.getOwnPropertyDescriptor(proto, name);
                    parts.push(!!descriptor && typeof descriptor.get === "function" &&
                        typeof descriptor.set === "function" && descriptor.enumerable &&
                        descriptor.configurable && Reflect.ownKeys(proto).includes(name));
                }
                parts.push(!Object.hasOwn(proto, "not-a-css-property"));
            }
            parts.push(style.marginBlockStart === "");
            style.marginBlockStart = "12px";
            parts.push(style["margin-block-start"] === "12px");
            style.marginBlockStart = "invalid";
            parts.push(style.marginBlockStart === "12px");
            style.marginBlockStart = null;
            parts.push(style.marginBlockStart === "");
            const computed = getComputedStyle(document.body);
            parts.push(Array.from(computed).includes("margin-block-start"));
            document.getElementById("out").textContent = parts.every(Boolean);
        </script></body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "true");
}

// Dispatched events expose `getModifierState`, callable from listeners
// (React's synthetic events call it on the native event).
#[test]
fn event_get_modifier_state() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <button id="btn">go</button>
            <div id="out">unset</div>
            <script>
                document.getElementById("btn").addEventListener("click", (e) => {
                    const t = typeof e.getModifierState;
                    const shift = e.getModifierState("Shift");
                    const caps = e.getModifierState("CapsLock");
                    document.getElementById("out").textContent = `${t}:${shift}:${caps}`;
                });
            </script>
        </body></html>
        "#,
    );
    let now = doc.clock_now();
    let click_event = {
        let inner = doc.inner();
        let btn_id = inner.query_selector("#btn").unwrap().unwrap();
        DomEvent::new(
            btn_id,
            inner
                .get_node(btn_id)
                .unwrap()
                .synthetic_click_event(Modifiers::SHIFT),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(click_event);
    assert_eq!(text_of_selector(&doc, "#out"), "function:true:false");
}

// `hidden` reflects the boolean attribute (and the UA stylesheet hides it).
#[test]
fn element_hidden_reflection() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="box"></div>
            <div id="out"></div>
            <script>
                const box = document.getElementById("box");
                const before = box.hidden;
                box.hidden = true;
                const attr = box.hasAttribute("hidden");
                box.hidden = false;
                const after = box.hasAttribute("hidden");
                document.getElementById("out").textContent = `${before}|${attr}|${after}`;
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "false|true|false");
}

// `selectionStart`/`selectionEnd` read and write the text input's real editor
// selection (in UTF-16 code units); `setSelectionRange` sets both. Non-input
// elements report null. React snapshots/restores the caret around controlled
// input re-renders using these.
//
// Note: needs a real viewport, since cursor placement requires a non-degenerate
// text layout.
#[test]
fn input_selection_offsets() {
    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <input id="field" value="héllo">
            <div id="out"></div>
            <script>
                const f = document.getElementById("field");
                const inInput = ("selectionStart" in f);
                f.setSelectionRange(1, 3);
                const a = `${f.selectionStart}-${f.selectionEnd}`;
                f.selectionEnd = 5;
                f.selectionStart = 2;
                const b = `${f.selectionStart}-${f.selectionEnd}`;
                const divSel = document.getElementById("out").selectionStart;
                document.getElementById("out").textContent = `${inInput}|${a}|${b}|${divSel}`;
            </script>
        </body></html>
        "#,
        DocumentConfig {
            viewport: Some(blitz_traits::shell::Viewport::new(
                800,
                600,
                1.0,
                blitz_traits::shell::ColorScheme::Light,
            )),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    assert_eq!(text_of_selector(&doc, "#out"), "true|1-3|2-5|undefined");
}

// Interface constructors referenced by `instanceof` probes exist as globals.
#[test]
fn interface_constructor_globals() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="box"></div>
            <div id="out"></div>
            <script>
                const box = document.getElementById("box");
                const kinds = [HTMLInputElement, EventTarget, KeyboardEvent, MouseEvent]
                    .map((iface) => typeof iface)
                    .join(",");
                const probe = box instanceof HTMLInputElement;
                const isElement = box instanceof Element;
                document.getElementById("out").textContent = `${kinds}|${probe}|${isElement}`;
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "function,function,function,function|false|true"
    );
}

// `document.styleSheets` / `element.sheet` expose stylesheets with a live,
// mutable `cssRules` list.
#[test]
fn cssom_stylesheet_rules() {
    let doc = doc_from_html(
        r##"
        <html><head>
            <style id="first">.a { color: red; } @media (min-width: 10px) { .b { margin: 1px } }</style>
        </head><body>
            <style id="second"></style>
            <div id="out"></div>
            <script>
                const sheets = document.styleSheets;
                const first = document.getElementById("first").sheet;
                const second = document.getElementById("second").sheet;
                const parts = [];
                parts.push(sheets.length, sheets[0] === first, sheets.item(1) === second);
                parts.push(first.ownerNode.id, first instanceof CSSStyleSheet, second.cssRules.length);

                const rule = first.cssRules[0];
                parts.push(rule.constructor.name, rule.type, rule.selectorText, rule.cssText);
                parts.push(rule.style.color, rule.style.getPropertyValue("color"), rule.parentStyleSheet === first);

                const media = first.cssRules[1];
                parts.push(media.constructor.name, media.conditionText, media.cssRules.length);
                parts.push(media.cssRules[0].parentRule === media, media.cssRules[0].style.margin);

                second.insertRule("p { padding: 2px }", 0);
                second.insertRule("h1 { padding: 3px }", 1);
                parts.push(second.cssRules.length, second.cssRules[1].selectorText);
                second.deleteRule(0);
                parts.push(second.cssRules.length, second.cssRules[0].selectorText);

                let err = "none";
                try { second.insertRule("not a rule", 0); } catch (e) { err = e.name; }
                parts.push(err);
                try { second.deleteRule(5); } catch (e) { err = e.name; }
                parts.push(err);

                document.getElementById("out").textContent = parts.join("|");
            </script>
        </body></html>
        "##,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "2|true|true|first|true|0\
         |CSSStyleRule|1|.a|.a { color: red; }|red|red|true\
         |CSSMediaRule|(min-width: 10px)|1|true|1px\
         |2|h1|1|h1\
         |SyntaxError|IndexSizeError"
    );
}

// Rules inserted or modified through the CSSOM take effect on computed styles.
#[test]
fn cssom_mutations_restyle() {
    let doc = doc_from_html(
        r##"
        <html><head><style id="sheet">.box { width: 10px }</style></head><body>
            <div id="box" class="box"></div>
            <div id="out"></div>
            <script>
                const box = document.getElementById("box");
                const sheet = document.getElementById("sheet").sheet;
                const parts = [getComputedStyle(box).width];
                sheet.insertRule("#box { width: 20px }", 1);
                parts.push(getComputedStyle(box).width);
                sheet.cssRules[1].style.setProperty("width", "30px");
                parts.push(getComputedStyle(box).width, sheet.cssRules[1].cssText);
                sheet.cssRules[1].style.cssText = "width: 40px; height: 5px";
                parts.push(getComputedStyle(box).width, sheet.cssRules[1].style.length);
                sheet.cssRules[1].style.removeProperty("width");
                parts.push(getComputedStyle(box).width);
                sheet.deleteRule(0);
                parts.push(getComputedStyle(box).width);
                document.getElementById("out").textContent = parts.join("|");
            </script>
        </body></html>
        "##,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "10px|20px|30px|#box { width: 30px; }|40px|2|10px|0px"
    );
}

// `@font-face` and `@keyframes` rules expose their descriptors / keyframes.
#[test]
fn cssom_font_face_and_keyframes() {
    let doc = doc_from_html(
        r##"
        <html><head>
            <style id="sheet">
                @font-face { font-family: "Foo"; src: url(foo.ttf) }
                @keyframes spin { from { opacity: 0 } to { opacity: 1 } }
            </style>
        </head><body>
            <div id="out"></div>
            <script>
                const sheet = document.getElementById("sheet").sheet;
                const parts = [];
                const face = sheet.cssRules[0];
                parts.push(face.constructor.name, face.type, face.style.getPropertyValue("font-family"));
                parts.push(face.style.getPropertyValue("src") !== "", face.style.fontFamily);
                const frames = sheet.cssRules[1];
                parts.push(frames.constructor.name, frames.name, frames.cssRules.length);
                parts.push(frames.cssRules[0].keyText, frames.cssRules[1].style.opacity);
                frames.appendRule("50% { opacity: 0.5 }");
                parts.push(frames.cssRules.length, frames.findRule("50%").cssText);
                frames.deleteRule("from");
                parts.push(frames.cssRules.length, frames.cssRules[0].keyText);
                document.getElementById("out").textContent = parts.join("|");
            </script>
        </body></html>
        "##,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "CSSFontFaceRule|5|Foo|true|Foo\
         |CSSKeyframesRule|spin|2|0%|1\
         |3|50% { opacity: 0.5; }|2|100%"
    );
}

#[test]
fn fetch_via_script_fetcher() {
    use blitz_vibey_script::{FetchError, ScriptFetcher};
    use url::Url;

    struct MapFetcher;
    impl ScriptFetcher for MapFetcher {
        fn fetch(&self, url: &Url) -> Result<String, FetchError> {
            match url.path() {
                "/data.json" => Ok(r#"{"answer": 42}"#.to_string()),
                _ => Err(FetchError::Io(std::io::Error::from(
                    std::io::ErrorKind::NotFound,
                ))),
            }
        }
    }

    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <div id="missing"></div>
            <script>
                fetch("/data.json")
                    .then((r) => { if (!r.ok) throw new Error("not ok"); return r.json(); })
                    .then((json) => {
                        document.getElementById("out").textContent = String(json.answer);
                    });
                fetch("missing.txt").then((r) => {
                    document.getElementById("missing").textContent =
                        r.status + " " + r.ok + " " + r.url;
                });
            </script>
        </body></html>
        "#,
        DocumentConfig {
            base_url: Some("http://example.test/dir/page.html".to_string()),
            ..Default::default()
        },
    )
    .with_fetcher(MapFetcher);
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(text_of_selector(&doc, "#out"), "42");
    assert_eq!(
        text_of_selector(&doc, "#missing"),
        "404 false http://example.test/dir/missing.txt"
    );
}

type ScriptRequests = Vec<(
    blitz_traits::net::ScriptRequest,
    blitz_traits::net::ScriptCallback,
)>;

/// Requests to a server that tests answer themselves
#[derive(Default)]
struct TestServer(std::sync::Mutex<ScriptRequests>);

impl blitz_traits::net::NetProvider for TestServer {
    fn fetch(
        &self,
        _doc_id: usize,
        _request: blitz_traits::net::Request,
        _handler: Box<dyn blitz_traits::net::NetHandler>,
    ) {
    }

    fn fetch_for_script(
        &self,
        _doc_id: usize,
        request: blitz_traits::net::ScriptRequest,
        callback: blitz_traits::net::ScriptCallback,
    ) {
        self.0.lock().unwrap().push((request, callback));
    }
}

#[test]
fn fetch_over_the_network() {
    use blitz_traits::net::{Body, CredentialsMode, RequestMode, ResponseKind, ScriptResponse};

    let server = std::sync::Arc::new(TestServer::default());
    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                const log = (text) => { document.getElementById("out").textContent += text + ";"; };
                const get = (url, init) => fetch(url, init)
                    .then(async (r) => log([
                        r.type, r.status, r.ok, r.redirected, r.url, r.headers.get("X-A"),
                        new Uint8Array(await r.arrayBuffer()).join("."),
                    ].join()))
                    .catch((e) => log(e.name));
                get("binary");
                get("http://other.test/", {
                    method: "post", body: new URLSearchParams({ a: "1 2" }), credentials: "include",
                    headers: { "X-A": "b", Cookie: "c", Host: "d", "Sec-Fetch-Site": "e" },
                });
                get("offline", { mode: "no-cors", headers: { "X-A": "b" } });
                const controller = new AbortController();
                get("aborted", { signal: controller.signal });
                controller.abort();
                get("binary", { body: "x" });
                get("binary", { method: "TRACE" });
                get("binary", { headers: { "a b": "x" } });
                get("binary", { headers: { a: "x\r\ny" } });
                get("http://user:password@example.test/");
                get("file:///etc/passwd");
            </script>
        </body></html>
        "#,
        DocumentConfig {
            base_url: Some("http://example.test/dir/page.html".to_string()),
            net_provider: Some(server.clone()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    let errors = text_of_selector(&doc, "#out");
    assert_eq!(errors.matches("TypeError;").count(), 6, "{errors}");
    assert_eq!(errors.matches("AbortError;").count(), 1, "{errors}");

    let mut requests = std::mem::take(&mut *server.0.lock().unwrap()).into_iter();
    let names = |request: &blitz_traits::net::ScriptRequest| {
        let headers = &request.request.headers;
        let mut names: Vec<_> = headers.keys().map(|name| name.to_string()).collect();
        names.sort();
        names.join(",")
    };
    let (request, complete) = requests.next().unwrap();
    assert_eq!(
        request.request.url.as_str(),
        "http://example.test/dir/binary"
    );
    assert_eq!(request.origin.ascii_serialization(), "http://example.test");
    assert_eq!(request.mode, RequestMode::Cors);
    assert_eq!(request.credentials, CredentialsMode::SameOrigin);
    let mut headers = blitz_traits::net::HeaderMap::new();
    headers.insert("x-a", "1".parse().unwrap());
    complete(Ok(ScriptResponse {
        kind: ResponseKind::Cors,
        url: "http://other.test/moved".to_string(),
        redirected: true,
        status: 404,
        status_text: "Gone".to_string(),
        headers,
        body: vec![0, 255, 128].into(),
    }));

    let (request, complete) = requests.next().unwrap();
    assert_eq!(request.request.method, "POST");
    assert_eq!(names(&request), "accept,content-type,x-a");
    assert_eq!(request.credentials, CredentialsMode::Include);
    assert!(matches!(request.request.body, Body::Bytes(body) if body == "a=1+2"));
    complete(Err("it is not allowed".to_string()));

    let (request, complete) = requests.next().unwrap();
    assert_eq!(request.mode, RequestMode::NoCors);
    assert_eq!(names(&request), "accept");
    complete(Ok(ScriptResponse {
        kind: ResponseKind::Opaque,
        url: String::new(),
        redirected: false,
        status: 0,
        status_text: String::new(),
        headers: Default::default(),
        body: Default::default(),
    }));

    // Too late
    let (_, complete) = requests.next().unwrap();
    complete(Err("offline".to_string()));
    assert!(requests.next().is_none());

    assert!(doc.poll(None));
    let out = text_of_selector(&doc, "#out");
    let mut out: Vec<&str> = out[errors.len()..].split_terminator(';').collect();
    out.sort();
    let expected = [
        "TypeError",
        "cors,404,false,true,http://other.test/moved,1,0.255.128",
        "opaque,0,false,false,,,",
    ];
    assert_eq!(out, expected);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

#[test]
fn xml_http_request() {
    use blitz_traits::net::{Body, HeaderMap, ResponseKind, ScriptResponse};

    let server = std::sync::Arc::new(TestServer::default());
    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                const log = (text) => { document.getElementById("out").textContent += text + ";"; };
                const request = (method, body, prepare) => {
                    const xhr = new XMLHttpRequest();
                    xhr.onreadystatechange = () => log(xhr.readyState);
                    for (const name of ["load", "error", "abort", "loadend"]) {
                        xhr.addEventListener(name, () => log(name));
                    }
                    xhr.open(method, "data");
                    prepare?.(xhr);
                    xhr.send(body);
                    return xhr;
                };
                const first = request("post", "é", (xhr) => {
                    xhr.setRequestHeader("X-A", "1");
                    xhr.setRequestHeader("X-A", "2");
                    xhr.onload = () => log([
                        xhr.status, xhr.statusText, xhr.responseText, xhr.getResponseHeader("X-B"),
                    ].join());
                });
                const second = request("GET", null, (xhr) => {
                    xhr.responseType = "json";
                    xhr.withCredentials = true;
                    xhr.onload = () => log(xhr.response.a);
                });
                const third = request("GET");
                const fourth = request("GET");
                fourth.abort();
                log(fourth.readyState);
                try { new XMLHttpRequest().send(); } catch (e) { log(e.name); }
                log(location.host + location.port);
            </script>
        </body></html>
        "#,
        DocumentConfig {
            base_url: Some("http://example.test:81/page.html".to_string()),
            net_provider: Some(server.clone()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    let before = "1;1;1;1;4;abort;loadend;0;InvalidStateError;example.test:8181;";
    assert_eq!(text_of_selector(&doc, "#out"), before);

    let mut requests = std::mem::take(&mut *server.0.lock().unwrap()).into_iter();
    let respond = |content_type: &str, body: &[u8]| {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", content_type.parse().unwrap());
        headers.insert("x-b", "b".parse().unwrap());
        Ok(ScriptResponse {
            kind: ResponseKind::Basic,
            url: "http://example.test:81/data".to_string(),
            redirected: false,
            status: 201,
            status_text: "Made".to_string(),
            headers,
            body: body.to_vec().into(),
        })
    };
    let (request, complete) = requests.next().unwrap();
    assert_eq!(request.request.method, "POST");
    assert_eq!(request.request.headers["x-a"], "1, 2");
    assert!(!request.needs_preflight);
    assert!(matches!(request.request.body, Body::Bytes(body) if body == "é"));
    complete(respond("text/plain;charset=windows-1252", b"\xe9"));
    assert!(doc.poll(None));
    let (_, complete) = requests.next().unwrap();
    complete(respond("application/json", br#"{"a":5}"#));
    assert!(doc.poll(None));
    let (_, complete) = requests.next().unwrap();
    complete(Err("offline".to_string()));
    assert!(doc.poll(None));

    let out = text_of_selector(&doc, "#out");
    assert_eq!(
        &out[before.len()..],
        "2;3;4;load;201,Made,é,b;loadend;2;3;4;load;5;loadend;4;error;loadend;"
    );
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

#[test]
fn form_data() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <form id="form">
                <input name="text" value="1"><input value="unnamed"><input name="off" disabled>
                <input type="checkbox" name="yes" checked><input type="checkbox" name="no">
                <input type="submit" name="submit" value="x"><textarea name="area">2</textarea>
                <select name="one"><option>a  b</option><option value="c" selected>d</option></select>
                <select name="two"><option disabled>x</option><option> a  b </option></select>
            </form>
            <div id="out"></div>
            <script>
                const data = new FormData(document.getElementById("form"));
                data.append("text", "3");
                data.append('quo"te', "a\nb");
                const list = [...data].map((entry) => entry.join("=")).join();
                data.set("text", 4);
                for (const name of ["area", "one", "two"]) data.delete(name);
                const request = new Request("http://a.test/", { method: "POST", body: data });
                const type = request.headers.get("content-type");
                const boundary = type.split("boundary=")[1];
                request.text().then((text) => {
                    document.getElementById("out").textContent = [
                        list, data.getAll("text"), data.get("area"), type.split(";")[0],
                        JSON.stringify(text.replaceAll(boundary, "B")),
                    ].join(" | ");
                });
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        concat!(
            "text=1,yes=on,area=2,one=c,two=a b,text=3,quo\"te=a\nb | 4 |  | multipart/form-data | \"",
            r#"--B\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\n4\r\n"#,
            r#"--B\r\nContent-Disposition: form-data; name=\"yes\"\r\n\r\non\r\n"#,
            r#"--B\r\nContent-Disposition: form-data; name=\"quo%22te\"\r\n\r\na\r\nb\r\n--B--\r\n"#,
            "\"",
        )
    );
}

#[test]
fn web_assembly() {
    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                // (module (import "env" "log" (func $log (param i32)))
                //   (func (export "add") (param i32 i32) (result i32)
                //     local.get 0 local.get 1 i32.add
                //     i32.const 7 call $log))
                const url = "data:application/wasm;base64,"
                    + "AGFzbQEAAAABCwJgAX8AYAJ/fwF/AgsBA2VudgNsb2cAAAMCAQEHBwEDYWRkAAEKDQELACAAIAFqQQcQAAs=";
                const out = document.getElementById("out");
                const env = { log: (value) => { out.textContent += "log " + value + ";"; } };
                WebAssembly.instantiateStreaming(fetch(url), { env }).then(({ instance }) => {
                    const sum = instance.exports.add(2, 3);
                    out.textContent += sum;
                });
            </script>
        </body></html>
        "#,
        DocumentConfig::default(),
    );
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(text_of_selector(&doc, "#out"), "log 7;5");
}

#[test]
fn uncaught_errors_fire_window_error_event() {
    let mut doc = doc_from_html(
        r#"
        <html><body>
            <div id="out"></div>
            <script>
                window.addEventListener("error", (e) => {
                    document.getElementById("out").textContent +=
                        "[" + e.type + ":" + e.message + ":" + (e.error instanceof TypeError) + "]";
                });
                window.onerror = (message) => {
                    document.getElementById("out").textContent += "[onerror:" + message + "]";
                    throw new Error("from handler");
                };
            </script>
            <script>null.foo;</script>
            <script>document.getElementById("out").textContent += "[after]";</script>
        </body></html>
        "#,
    );
    doc.execute_scripts();
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("TypeError"), "{errors:?}");
    assert!(errors[1].contains("from handler"), "{errors:?}");
    let out = text_of_selector(&doc, "#out");
    assert!(
        out.starts_with("[error:") && out.contains(":true][onerror:") && out.ends_with("[after]"),
        "{out}"
    );
}

// The generated node can be replaced while the JS declaration is still live.
#[test]
fn computed_style_follows_recreated_pseudo() {
    let doc = doc_from_html(
        r#"
        <style>
            #box { width: 100px }
            #box::before { content: ""; display: block; width: 50% }
            #box.off::before { content: none }
            #box::after { content: ""; display: block; width: 12px }
        </style>
        <div id="box"></div><div id="out"></div>
        <script>
            const box = document.getElementById("box");
            const before = getComputedStyle(box, "::before");
            const widths = [before.width, getComputedStyle(box, ":after").width];
            box.className = "off";
            getComputedStyle(box).width; // Flush layout with no generated ::before.
            box.style.width = "160px";
            box.className = "";
            widths.push(before.getPropertyValue("width"));
            document.getElementById("out").textContent = widths.join("|");
        </script>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "50px|12px|80px");
}

// Layout-dependent properties resolve to used values, including through their
// logical longhands and shorthands. Expected values are Chrome's.
#[test]
fn computed_style_used_values() {
    let doc = doc_from_html(
        r#"
        <html><body style="margin: 0">
            <div style="width: 200px; height: 100px; position: relative;">
                <div id="box" style="padding: 10% 5%; margin: 5% auto; width: 50%; height: 50%;
                    border: 2px solid; position: relative; top: 10%; left: 5%;
                    perspective-origin: 25% 75%;"></div>
                <div id="none" style="display: none; padding: 10%;"></div>
                <span id="inline-block" style="display: inline-block; margin: 11px 12px;">x</span>
            </div>
            <div id="out"></div>
            <script>
                const style = getComputedStyle(document.getElementById("box"));
                const names = [
                    "padding-top", "padding-left", "padding-inline-start", "padding-block-end",
                    "padding", "padding-block", "margin", "margin-inline-start", "inline-size",
                    "block-size", "inset-block-start", "inset-inline-end", "inset",
                    "transform-origin", "perspective-origin",
                ];
                const values = names.map((name) => style.getPropertyValue(name));
                values.push(getComputedStyle(document.getElementById("none")).paddingTop);
                values.push(getComputedStyle(document.getElementById("inline-block")).margin);
                document.getElementById("out").textContent = values.join("|");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "20px|10px|10px|20px|20px 10px|20px|10px 38px|38px|100px|50px|10px|-10px|\
         10px -10px -10px 10px|62px 47px|31px 70.5px|10%|11px 12px"
    );
}

/// Write `files` into a fresh temporary directory, returning its path
fn temp_dir_with_files(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("blitz-vibey-script-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, contents) in files {
        std::fs::write(dir.join(file), contents).unwrap();
    }
    dir
}

const FILE_LOAD_TEST_HTML: &str = r#"
    <html><body>
        <div id="classic"></div>
        <div id="module"></div>
        <div id="fetch"></div>
        <script src="FILE_DIR/classic.js"></script>
        <script type="module">
            import { value } from "FILE_DIR/module.js";
            document.getElementById("module").textContent = value;
        </script>
        <script>
            fetch("FILE_DIR/data.txt").then(
                (r) => r.text().then((text) => {
                    document.getElementById("fetch").textContent = text;
                }),
                (e) => {
                    document.getElementById("fetch").textContent =
                        "rejected " + (e instanceof TypeError);
                },
            );
        </script>
    </body></html>
"#;

const FILE_LOAD_TEST_FILES: &[(&str, &str)] = &[
    (
        "classic.js",
        r#"document.getElementById("classic").textContent = "classic";"#,
    ),
    ("module.js", r#"export const value = "module";"#),
    ("data.txt", "secret"),
];

#[test]
fn remote_document_cannot_load_file_urls() {
    let dir = temp_dir_with_files("remote", FILE_LOAD_TEST_FILES);
    let dir_url = url::Url::from_directory_path(&dir).unwrap();
    let html = FILE_LOAD_TEST_HTML.replace("FILE_DIR/", dir_url.as_str());

    let mut doc = ScriptDocument::from_html(
        &html,
        DocumentConfig {
            base_url: Some("https://example.test/page.html".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(doc.external_script_urls(), Vec::<url::Url>::new());
    doc.execute_scripts();
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("classic.js"), "{errors:?}");
    assert!(errors[1].contains("module.js"), "{errors:?}");
    assert_eq!(text_of_selector(&doc, "#classic"), "");
    assert_eq!(text_of_selector(&doc, "#module"), "");
    assert_eq!(text_of_selector(&doc, "#fetch"), "rejected true");

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn file_document_can_load_sibling_file_urls() {
    let dir = temp_dir_with_files("local", FILE_LOAD_TEST_FILES);
    let dir_url = url::Url::from_directory_path(&dir).unwrap();
    let html = FILE_LOAD_TEST_HTML.replace("FILE_DIR/", "");

    let mut doc = ScriptDocument::from_html(
        &html,
        DocumentConfig {
            base_url: Some(dir_url.join("page.html").unwrap().to_string()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(text_of_selector(&doc, "#classic"), "classic");
    assert_eq!(text_of_selector(&doc, "#module"), "module");
    assert_eq!(text_of_selector(&doc, "#fetch"), "secret");

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn class_list_replace() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="el" class="a b c"></div>
            <div id="out"></div>
            <script>
                const el = document.getElementById("el");
                const r1 = el.classList.replace("b", "x");
                const c1 = el.className;
                const r2 = el.classList.replace("missing", "y");
                const c2 = el.className;
                // Replacing when newToken is already present collapses at the earlier position.
                const r3 = el.classList.replace("c", "a");
                const c3 = el.className;
                el.className = "a b c";
                const r4 = el.classList.replace("a", "c");
                const c4 = el.className;
                document.getElementById("out").textContent = [
                    r1, c1, r2, c2, r3, c3, r4, c4,
                ].join("|");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "true|a x c|false|a x c|true|a x|true|c b"
    );
}

#[test]
fn submit_event_cancelable_in_js() {
    use blitz_traits::events::{
        BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, Point,
        PointerCoords, PointerDetails, UiEvent, UiEventData,
    };
    use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
    use blitz_traits::shell::{ColorScheme, Viewport};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct RecordingNav(Mutex<Vec<String>>);
    impl NavigationProvider for RecordingNav {
        fn navigate_to(&self, options: NavigationOptions) {
            self.0.lock().unwrap().push(options.url.to_string());
        }
    }

    let nav = Arc::new(RecordingNav::default());
    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body style="margin:0">
            <form id="f" action="/go">
                <input name="q" value="ok">
                <button id="btn" type="submit" style="position:fixed;left:0;top:0;width:80px;height:40px">Go</button>
            </form>
            <div id="out"></div>
            <script>
                const form = document.getElementById("f");
                const btn = document.getElementById("btn");
                form.addEventListener("submit", (e) => {
                    e.preventDefault();
                    document.getElementById("out").textContent = [
                        e.type,
                        e.bubbles,
                        e.cancelable,
                        e.defaultPrevented,
                        e instanceof SubmitEvent,
                        e.submitter === btn,
                    ].join("|");
                });
            </script>
        </body></html>
        "#,
        DocumentConfig {
            base_url: Some("https://example.com/".into()),
            viewport: Some(Viewport::new(400, 200, 1.0, ColorScheme::Light)),
            navigation_provider: Some(nav.clone()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    doc.inner_mut().resolve_at_time_origin();

    let ev = BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: 20.0,
            page_y: 20.0,
            screen_x: 20.0,
            screen_y: 20.0,
            client_x: 20.0,
            client_y: 20.0,
        },
        button: MouseEventButton::Main,
        buttons: MouseEventButtons::from(MouseEventButton::Main),
        mods: Default::default(),
        details: PointerDetails::default(),
        element: Point::default(),
        active_pointers: Default::default(),
    };
    doc.handle_ui_event(UiEvent::untimed(UiEventData::PointerDown(ev.clone())));
    doc.handle_ui_event(UiEvent::untimed(UiEventData::PointerUp(ev)));

    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "submit|true|true|true|true|true"
    );
    assert!(nav.0.lock().unwrap().is_empty());
}

#[test]
fn beforeinput_event_is_exposed_as_input_event_and_cancelable() {
    use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent, UiEventData};
    use keyboard_types::{Code, Key, Location, Modifiers};

    let mut doc = ScriptDocument::from_html(
        r#"
        <html><body>
            <input id="inp" autofocus value="a">
            <div id="log"></div>
            <script>
                const inp = document.getElementById("inp");
                const log = document.getElementById("log");
                const entries = [];
                inp.focus();
                inp.addEventListener("beforeinput", (e) => {
                    entries.push([
                        e instanceof InputEvent,
                        e.type,
                        e.inputType,
                        e.data,
                        e.isComposing,
                        e.cancelable,
                        e.dataTransfer === null,
                        Array.isArray(e.getTargetRanges()),
                    ].join(","));
                    if (e.data === "x") {
                        e.preventDefault();
                    }
                    log.textContent = entries.join("|");
                });
                inp.addEventListener("input", () => {
                    entries.push("input:" + inp.value);
                    log.textContent = entries.join("|");
                });
            </script>
        </body></html>
        "#,
        DocumentConfig::default(),
    );
    doc.execute_scripts();
    doc.inner_mut().resolve_frame(Default::default());
    let inp_id = doc.inner().query_selector("#inp").unwrap().unwrap();
    doc.inner_mut().set_focus_to(inp_id);

    let key_down = |ch: &str| {
        UiEvent::untimed(UiEventData::KeyDown(BlitzKeyEvent {
            key: Key::Character(ch.into()),
            code: Code::Unidentified,
            modifiers: Modifiers::empty(),
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: Some(ch.into()),
        }))
    };

    doc.handle_ui_event(key_down("x"));
    doc.handle_ui_event(key_down("b"));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        text_of_selector(&doc, "#log"),
        "true,beforeinput,insertText,x,false,true,true,true|true,beforeinput,insertText,b,false,true,true,true|input:ba"
    );
}

#[test]
fn ime_commit_dispatches_composition_events_and_non_cancelable_beforeinput() {
    use blitz_traits::events::BlitzImeEvent;

    let mut doc = doc_from_html(
        r#"
        <html><body>
            <input id="inp">
            <div id="log"></div>
            <script>
                const inp = document.getElementById("inp");
                const log = document.getElementById("log");
                const entries = [];
                for (const type of ["compositionstart", "compositionupdate", "compositionend"]) {
                    document.body.addEventListener(type, (e) => {
                        entries.push([e.type, e instanceof CompositionEvent, e.data, e.cancelable].join(":"));
                        log.textContent = entries.join("|");
                    });
                }
                inp.addEventListener("beforeinput", (e) => {
                    e.preventDefault();
                    entries.push([e.type, e.inputType, e.data, e.isComposing, e.defaultPrevented].join(":"));
                });
                inp.addEventListener("input", () => entries.push("input:" + inp.value));
            </script>
        </body></html>
        "#,
    );
    doc.inner_mut().resolve_frame(Default::default());
    let inp_id = doc.inner().query_selector("#inp").unwrap().unwrap();
    doc.inner_mut().set_focus_to(inp_id);
    for event in [
        BlitzImeEvent::Preedit("ㅎ".into(), Some((3, 3))),
        BlitzImeEvent::Preedit(String::new(), None),
        BlitzImeEvent::Commit("한".into()),
    ] {
        doc.handle_ui_event(UiEvent::untimed(UiEventData::Ime(event)));
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        text_of_selector(&doc, "#log"),
        concat!(
            "compositionstart:true::true|compositionupdate:true:ㅎ:false|",
            "compositionupdate:true:한:false|beforeinput:insertCompositionText:한:true:false|",
            "input:한|compositionend:true:한:false",
        )
    );
}

#[test]
fn clipboard_events_expose_shared_data_and_bubble_to_ancestor() {
    use blitz_traits::events::{BlitzKeyEvent, KeyState};
    use keyboard_types::{Code, Key, Location};

    let mut doc = doc_from_html(
        r#"<html><body>
            <button id="target">Button</button>
            <div id="log"></div>
            <script>
                const button = document.getElementById("target");
                for (const [name, text] of [["copy", "copied"], ["cut", "cut"]]) {
                    button.addEventListener(name, (event) => {
                        event.clipboardData.setData("text/plain", text);
                    });
                }
                for (const name of ["copy", "cut", "paste"]) {
                    document.body.addEventListener(name, (event) => {
                        const data = event.clipboardData;
                        if (name === "paste") data.setData("text/plain", "ignored");
                        event.preventDefault();
                        document.getElementById("log").textContent += [
                            event instanceof ClipboardEvent,
                            data instanceof DataTransfer,
                            event.target === button,
                            event.bubbles,
                            event.cancelable,
                            event.composed === true,
                            event.defaultPrevented,
                            data.getData("text/plain"),
                            data.getData("text/html") === "",
                            data.types.join(","),
                        ].join("|") + ";";
                    });
                }
            </script>
        </body></html>"#,
    );
    doc.inner_mut().resolve_frame(Default::default());
    let target = doc.inner().query_selector("#target").unwrap().unwrap();
    assert!(doc.inner_mut().set_focus_to(target));
    let modifiers = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CONTROL
    };
    for (key, code) in [("c", Code::KeyC), ("x", Code::KeyX)] {
        doc.handle_ui_event(UiEvent::untimed(UiEventData::KeyDown(BlitzKeyEvent {
            key: Key::Character(key.into()),
            code,
            modifiers,
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text: None,
        })));
    }
    doc.handle_ui_event(UiEvent::untimed(UiEventData::Paste("pasted".into())));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        text_of_selector(&doc, "#log"),
        concat!(
            "true|true|true|true|true|true|true|copied|true|text/plain;",
            "true|true|true|true|true|true|true|cut|true|text/plain;",
            "true|true|true|true|true|true|true|pasted|true|text/plain;",
        )
    );
}

// The `value` of a range input is always a number that its limits allow.
#[test]
fn range_input_value() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <input id="range" type="range" min="0" max="10">
            <div id="out"></div>
            <script>
                const range = document.getElementById("range");
                const values = [range.value];
                for (const value of [7, "3.6", "99", "x"]) {
                    range.value = value;
                    values.push(range.value);
                }
                document.getElementById("out").textContent = values.join("|");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(text_of_selector(&doc, "#out"), "5|7|4|10|5");
}

#[test]
fn constraint_validation() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <form id="form"><input id="field" required></form>
            <div id="out"></div>
            <script>
                const form = document.getElementById("form");
                const field = document.getElementById("field");
                let events = 0;
                field.addEventListener("invalid", () => events++);
                const out = [field.validity.valueMissing, form.checkValidity(), field.matches(":invalid")];
                field.value = "a";
                out.push(form.checkValidity(), field.matches(":invalid"));
                field.setCustomValidity("No.");
                out.push(field.checkValidity(), field.validationMessage, events);
                document.getElementById("out").textContent = out.join("|");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "true|false|true|true|false|false|No.|2"
    );
}

#[test]
fn scripts_dispatch_events() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="outer"><b id="inner"></b></div><input id="check" type="checkbox">
            <div id="out"></div>
            <script>
                const [outer, inner, check] = ["outer", "inner", "check"]
                    .map((id) => document.getElementById(id));
                const out = [];
                const log = (name) => (event) => out.push(name + event.eventPhase);
                window.addEventListener("x", log("window-capture"), true);
                window.addEventListener("x", log("window"));
                outer.addEventListener("x", log("capture"), { capture: true });
                outer.addEventListener("x", log("bubble"));
                inner.addEventListener("x", { handleEvent: log("target") });
                inner.addEventListener("x", (event) => event.preventDefault(), { once: true });
                const init = { bubbles: true, cancelable: true, detail: 5 };
                const event = new CustomEvent("x", init);
                out.push(inner.dispatchEvent(event), event.detail, event.defaultPrevented);
                out.push(inner.dispatchEvent(new Event("x")));

                // Clicks toggle the checkbox
                check.click();
                out.push(check.checked);
                check.addEventListener("click", (event) => event.preventDefault());
                check.click();
                out.push(check.checked);

                const controller = new AbortController();
                const target = new EventTarget();
                target.addEventListener("y", () => out.push("y"), { signal: controller.signal });
                target.dispatchEvent(new Event("y"));
                controller.abort();
                target.dispatchEvent(new Event("y"));

                class Mine extends Event {
                    constructor() { super("mine"); this.extra = 1; }
                    get double() { return this.extra * 2; }
                }
                const mine = new Mine();
                out.push(mine.double, mine instanceof Mine, mine instanceof Event);
                out.push(new MouseEvent("click", { clientX: 3 }).clientX);
                out.push(outer instanceof EventTarget);
                document.getElementById("out").textContent = out.join(" ");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "window-capture1 capture1 target2 bubble3 window3 false 5 true \
         window-capture1 capture1 target2 true true true y 2 true true 3 true"
    );
}

#[test]
fn popovers_and_dialogs() {
    let doc = doc_from_html(
        r#"
        <html><body>
            <div id="p" popover>p</div><dialog id="d">d</dialog><div id="out"></div>
            <script>
                const [p, d] = ["p", "d"].map((id) => document.getElementById(id));
                const out = [p.popover, d.popover];
                p.addEventListener("beforetoggle", (e) => out.push(e.oldState + ">" + e.newState));
                p.showPopover();
                out.push(p.matches(":popover-open"), p.togglePopover());
                p.addEventListener("beforetoggle", (e) => e.preventDefault(), { once: true });
                out.push(p.togglePopover());
                d.showModal();
                out.push(d.open, d.matches(":modal"));
                d.addEventListener("cancel", (e) => e.preventDefault(), { once: true });
                d.requestClose();
                out.push(d.open);
                d.close("done");
                out.push(d.open, d.matches(":modal"), d.returnValue);
                document.getElementById("out").textContent = out.join(" ");
            </script>
        </body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "auto  closed>open open>closed true false closed>open false true true true false false done"
    );
}

fn cookies_after(base_url: Option<&str>, script: &str) -> String {
    let config = DocumentConfig {
        base_url: base_url.map(str::to_string),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html("<body></body>", config);
    doc.eval(script);
    doc.eval("__blitz_send_message(document.cookie)");
    assert!(doc.take_js_errors().is_empty());
    doc.take_messages().remove(0)
}

#[test]
fn document_cookie_stores_replaces_and_expires() {
    let url = Some("https://www.example.com/shop/cart");
    assert_eq!(cookies_after(url, ""), "");
    assert_eq!(
        cookies_after(
            url,
            r#"
            document.cookie = "b=1; Path=/; SameSite=Lax";
            document.cookie = "a=x=y; Domain=example.com; Path=/";
            document.cookie = "deep=1";
            document.cookie = "b=2; Path=/";
            document.cookie = "gone=1; Path=/";
            document.cookie = "gone=; Path=/; Max-Age=0";
            "#
        ),
        "deep=1; a=x=y; b=2"
    );
}

#[test]
fn document_cookie_ignores_what_a_script_may_not_set() {
    let writes = r#"
        document.cookie = "http=1; HttpOnly";
        document.cookie = "foreign=1; Domain=example.org";
        document.cookie = "path=1; Path=/other";
        document.cookie = "secure=1; Secure";
        document.cookie = "";
    "#;
    assert_eq!(cookies_after(Some("http://example.com/"), writes), "");
    // Documents that were not loaded over HTTP(S) have no cookies
    let write = r#"document.cookie = "a=1";"#;
    assert_eq!(cookies_after(None, write), "");
    assert_eq!(cookies_after(Some("file:///page.html"), write), "");
}

#[test]
fn document_cookie_uses_the_embedders_provider() {
    struct Recorder(Vec<String>);
    impl CookieProvider for Recorder {
        fn cookies(&self, url: &url::Url) -> String {
            format!("{url} {}", self.0.join(","))
        }
        fn set_cookie(&mut self, _: &url::Url, cookie: &str) {
            self.0.push(cookie.to_string());
        }
    }
    let config = DocumentConfig {
        base_url: Some("https://example.com/".to_string()),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html("<body></body>", config)
        .with_cookie_provider(Recorder(vec!["first".to_string()]));
    doc.eval("document.cookie = 'a=1'; __blitz_send_message(document.cookie)");
    assert_eq!(doc.take_messages(), ["https://example.com/ first,a=1"]);
}

#[test]
fn match_media_evaluates_and_serializes() {
    let mut doc = doc_from_html(
        r#"
        <html><body><div id="out"></div><script>
            const list = matchMedia("(max-width: 1px), ALL and (min-width:1px)");
            document.getElementById("out").textContent = [
                list.media,
                list.matches,
                matchMedia("").matches,
                matchMedia("::").media,
                matchMedia("::").matches,
                list instanceof MediaQueryList,
            ].join("|");
        </script></body></html>
        "#,
    );
    assert_eq!(
        text_of_selector(&doc, "#out"),
        "(max-width: 1px), (min-width: 1px)|true|true|not all|false|true"
    );
    assert!(doc.take_js_errors().is_empty());
}

#[test]
fn media_query_list_fires_change_events() {
    let mut doc = doc_with_viewport(
        800,
        r#"
        <html><body><script>
            const log = (text) => __blitz_send_message(text);
            const wide = matchMedia("(min-width: 700px)");
            const alsoWide = matchMedia("(min-width: 700px)");
            const dark = matchMedia("(prefers-color-scheme: dark)");
            const removed = () => log("removed");
            // Added in reverse: events fire in the order the lists were created
            alsoWide.addEventListener("change", { handleEvent(e) { log(`object ${e.matches}`); } });
            wide.addListener((e) => log(`wide ${e.matches} ${wide.matches === alsoWide.matches} ${e.media}`));
            wide.addEventListener("change", () => log("once"), { once: true });
            wide.addEventListener("change", removed);
            wide.removeListener(removed);
            dark.onchange = (e) => log(`dark ${e.matches} ${e instanceof MediaQueryListEvent}`);
        </script></body></html>
        "#,
    );
    doc.inner_mut().viewport_mut().window_size = (750, 600);
    doc.poll(None);
    assert!(doc.take_messages().is_empty());

    doc.inner_mut().viewport_mut().window_size = (600, 600);
    doc.poll(None);
    assert_eq!(
        doc.take_messages(),
        ["wide false true (min-width: 700px)", "once", "object false"]
    );

    doc.inner_mut().viewport_mut().window_size = (800, 600);
    doc.poll(None);
    assert_eq!(
        doc.take_messages(),
        ["wide true true (min-width: 700px)", "object true"]
    );

    doc.inner_mut().viewport_mut().color_scheme = ColorScheme::Dark;
    doc.poll(None);
    doc.poll(None);
    assert_eq!(doc.take_messages(), ["dark true true"]);

    doc.eval("dark.onchange = null");
    doc.inner_mut().viewport_mut().color_scheme = ColorScheme::Light;
    doc.poll(None);
    assert!(doc.take_messages().is_empty());
    assert!(doc.take_js_errors().is_empty());
}

#[test]
fn media_query_list_reports_listener_exceptions() {
    let mut doc = doc_with_viewport(
        800,
        r#"
        <html><body><script>
            const wide = matchMedia("(min-width: 700px)");
            wide.addListener(() => { throw new Error("first"); });
            wide.addListener(() => __blitz_send_message("second"));
        </script></body></html>
        "#,
    );
    doc.inner_mut().viewport_mut().window_size = (600, 600);
    doc.poll(None);
    assert_eq!(doc.take_messages(), ["second"]);
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("first"), "{errors:?}");
}

#[test]
fn media_query_list_is_an_event_target() {
    let mut doc = doc_with_viewport(800, "<html><body></body></html>");
    doc.eval(
        r#"
        const log = (...values) => __blitz_send_message(values.join(" "));
        const wide = matchMedia("(min-width: 700px)");
        const controller = new AbortController();
        const listener = (e) => log("listener", e.type, e.matches, e.target === wide);
        wide.addEventListener("change", listener, { signal: controller.signal });
        wide.addEventListener("change", (e) => e.stopImmediatePropagation());
        wide.addEventListener("change", () => log("never"));
        const event = new MediaQueryListEvent("change", { matches: true, media: "x", cancelable: true });
        event.preventDefault();
        log(event instanceof Event, event.media, event.defaultPrevented, wide instanceof EventTarget);
        log(wide.dispatchEvent(event), wide.dispatchEvent(new Event("other")));
        controller.abort();
        wide.addEventListener("change", listener, { signal: controller.signal });
        "#,
    );
    doc.inner_mut().viewport_mut().window_size = (600, 600);
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        doc.take_messages(),
        [
            "true x true true",
            "listener change true true",
            "false true"
        ]
    );
}
