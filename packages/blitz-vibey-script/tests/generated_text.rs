//! Counters, quotation marks, tabs, and what a closed `<details>` hides

use blitz_dom::DocumentConfig;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>body {{ margin: 0; font: 20px monospace }}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const one = document.getElementById('one').getBoundingClientRect().width / 10;
        // How many characters an element has room for
        const length = (id) =>
            Math.round(document.getElementById(id).getBoundingClientRect().width / one);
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

const ONE: &str = "<span id=one>0123456789</span>";

#[test]
fn counters_are_counted() {
    let messages = run(
        &format!(
            "<style>
            ol {{ counter-reset: item; list-style: none; margin: 0; padding: 0 }}
            li {{ counter-increment: item }}
            li span::before {{ content: counters(item, '.') '-' }}
            body {{ counter-reset: roman }}
            b {{ counter-increment: many 400 }}
            i::before {{ counter-increment: roman; content: counter(roman, lower-roman) }}
            u::after {{ content: counter(many) }}
            </style>{ONE}
            <ol><li><span></span><ol><li><span></span><li><span id=nested></span></ol><li><span id=last></span></ol>
            <i></i><i id=roman2></i><i id=roman3></i><b></b><b></b><b id=b></b><u id=many></u>"
        ),
        "log(length('nested'), length('last'), length('roman2'), length('roman3'), length('many'));
        b.remove();
        log(length('many'));",
    );
    // 1.2-, 2-, ii, iii, 1200, 800
    assert_eq!(messages, ["4 2 2 3 4", "3"]);
}

#[test]
fn quotations_have_marks() {
    let messages = run(
        &format!("{ONE}<q id=q>a<q id=inner>b</q></q>"),
        "log(length('q'), length('inner'));",
    );
    assert_eq!(messages, ["6 3"]);
}

#[test]
fn tabs_go_to_the_next_stop() {
    let messages = run(
        &format!(
            "{ONE}<pre style='margin: 0'><span id=a>ab&#9;c</span>
<span id=b>&#9;&#9;c</span></pre><pre style='tab-size: 4'>x<span id=c>&#9;</span></pre><span id=d>a &#9; b</span>"
        ),
        "log(length('a'), length('b'), length('c'), length('d'), document.getElementById('a').textContent.length);",
    );
    assert_eq!(messages, ["9 17 3 3 4"]);
}

#[test]
fn closed_details_hide_text() {
    let messages = run(
        &format!(
            "{ONE}<details id=details><summary id=summary>S</summary>Text<p>More</p></details>"
        ),
        "const closed = details.offsetHeight === summary.offsetHeight;
        details.open = true;
        log(closed, details.offsetHeight > 2 * summary.offsetHeight);",
    );
    assert_eq!(messages, ["true true"]);
}
