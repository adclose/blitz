//! `:has()`, whose result can change with descendants and later siblings

use blitz_dom::DocumentConfig;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(style: &str, body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>{style}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        // The width tells which rules apply.
        const widths = (selector = '[id]') => [...document.querySelectorAll(selector)]
            .filter((it) => getComputedStyle(it).width !== '1px').map((it) => it.id).join('') || '-';
        const add = (parent, name, html = '') => {{
            const element = document.createElement(name);
            element.innerHTML = html;
            return parent.appendChild(element);
        }};
        {script}
        </script>"
    );
    let config = DocumentConfig {
        viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(&html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

const BASE: &str = "div, p, i { display: block; width: 1px }";

#[test]
fn selectors_look_at_descendants_and_siblings() {
    let messages = run(
        &format!(
            "{BASE} div:has(> .x) {{ width: 2px }} p:has(+ i) {{ width: 2px }} div:not(:has(*)) {{ width: 2px }}"
        ),
        "<div id=a><b class=x></b></div><div id=b><b><b class=x></b></b></div><div id=c></div>
        <p id=d></p><i></i><p id=e></p><b></b><i></i>",
        "log(widths());
        log([...document.querySelectorAll('div:has(b b)')].map((it) => it.id), a.matches(':has(.x)'), c.matches(':has(.x)'));
        log(CSS.supports('selector(:has(a))'), document.querySelector('.x').closest(':has(> .x)').id);",
    );
    assert_eq!(messages, ["acd", "b true false", "true a"]);
}

#[test]
fn changes_below_restyle_what_is_above() {
    let messages = run(
        &format!(
            "{BASE} div:has(.x) {{ width: 2px }} div:has([open]) {{ width: 3px }} div:has(#id) {{ width: 4px }}
            div:has(:checked) {{ width: 5px }} div:has(:empty.last) {{ width: 6px }}"
        ),
        "<div id=a><p><b></b></p></div>",
        "const b = document.querySelector('b');
        const log_width = () => log(getComputedStyle(a).width);
        const change = (then, back) => { then(); log_width(); back(); log_width(); };
        log_width();
        change(() => b.classList.add('x'), () => b.classList.remove('x'));
        change(() => b.setAttribute('open', ''), () => b.removeAttribute('open'));
        change(() => { b.id = 'id'; }, () => { b.id = ''; });
        let added;
        change(() => { added = add(b, 'u', '<s class=x></s>'); }, () => added.remove());
        change(() => { b.innerHTML = '<input type=checkbox>'; b.firstChild.checked = true; }, () => { b.firstChild.checked = false; });
        change(() => { b.innerHTML = ''; b.className = 'last'; }, () => b.append('text'));
        // The class is only added once it is there, and is gone before the removal.
        change(() => { added = add(b, 'u'); added.className = 'x'; }, () => { added.className = ''; added.remove(); });
        change(() => { b.innerHTML = '<u class=x></u>'; }, () => { b.innerHTML = ''; b.className = ''; });",
    );
    let widths = "1 2 1 3 1 4 1 2 1 5 1 6 1 2 1 2 1";
    let widths: Vec<String> = widths
        .split(' ')
        .map(|width| format!("{width}px"))
        .collect();
    assert_eq!(messages, widths);
}

/// The anchor isn't always the element with the style.
#[test]
fn siblings_and_other_elements_are_restyled() {
    let messages = run(
        &format!(
            "{BASE} p:has(+ i) {{ width: 2px }} body:has(.dark) div {{ width: 2px }} p:has(~ .later) + div {{ width: 3px }}"
        ),
        "<p id=a></p><b></b><i></i><div id=d></div>",
        "const between = document.querySelector('b'), i = document.querySelector('i');
        log(widths());
        between.remove();
        log(widths());
        i.before(between);
        log(widths());
        const dark = add(add(document.body, 'u'), 'u');
        dark.className = 'dark';
        log(widths());
        dark.parentNode.remove();
        log(widths());
        i.className = 'later';
        a.after(d);
        log(widths());
        i.className = '';
        log(widths());",
    );
    assert_eq!(messages, ["-", "a", "-", "d", "-", "d", "-"]);
}
