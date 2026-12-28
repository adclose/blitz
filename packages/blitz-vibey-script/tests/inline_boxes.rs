//! The margins, borders and padding of inline elements, and `aspect-ratio`

use blitz_dom::DocumentConfig;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>body {{ margin: 0; font: 20px monospace }} div {{ width: 400px }}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const box = (selector) => document.querySelector(selector).getBoundingClientRect();
        const {{ width: one }} = box('#one');
        const near = (a, b) => Math.abs(a - b) < 0.6;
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

#[test]
fn sides_take_up_space() {
    let messages = run(
        "<div><span id=one>x</span></div>
        <div>x<a style='margin: 0 7px 0 20px; padding: 0 6px; border: 1px solid'>xx</a><b>x</b></div>
        <div><i style='margin-left: 5px'></i><u>x</u></div>",
        "const a = box('a');
        log(near(a.x, one + 20), near(a.width, 2 * one + 14), near(box('b').x, a.right + 7), near(box('u').x, 5));
        document.querySelector('a').style.paddingLeft = '16px';
        log(near(box('a').width, 2 * one + 24), near(box('b').x, a.right + 17));",
    );
    assert_eq!(messages, ["true true true true", "true true"]);
}

#[test]
fn white_space_collapses_around_sides() {
    let messages = run(
        "<div><span id=one>x</span></div><style>a { padding: 0 3px }</style>
        <div>x <a id=a> x</a> <b id=b>x</b></div><div> <a id=c> x </a> <b id=d>x</b></div>",
        "log(near(box('#a').x, 2 * one), near(box('#a').width, one + 6), near(box('#b').x, 4 * one + 6));
        log(near(box('#c').x, 0), near(box('#d').x, 2 * one + 6));
        const range = document.createRange();
        range.selectNodeContents(document.body);
        getSelection().addRange(range);
        log(String(getSelection()).includes('\\ufffc'));",
    );
    assert_eq!(messages, ["true true true", "true true", "false"]);
}

#[test]
fn lines_dont_break_at_sides() {
    let messages = run(
        "<div><span id=one>x</span></div><style>#p { width: 100px } a { padding: 0 4px }</style>
        <div id=p>xxxx (<a>xxxx</a>)</div>",
        "log(near(box('#p').height, 2 * box('div').height), box('a').y > box('#p').y);",
    );
    assert_eq!(messages, ["true true"]);
}

#[test]
fn containers_have_an_aspect_ratio() {
    let messages = run(
        "<div><span id=one>x</span></div><style>section { aspect-ratio: 2 }</style>
        <div><section id=a style='display: grid'>x</section><section id=b style='display: flex'>x</section>
        <section id=c style='display: grid'><p style='height: 290px; margin: 0'></p></section></div>",
        "log(box('#a').height, box('#b').height, box('#c').height);",
    );
    assert_eq!(messages, ["200 200 290"]);
}

#[test]
fn text_is_clamped_to_some_lines() {
    let messages = run(
        "<div><span id=one>x</span></div>
        <style>p { margin: 0; width: 60px; overflow: hidden }
        .old { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2 } .new { line-clamp: 3 }</style>
        <p class=old>a b c d e f g h i j k l m n</p><p class=new>a b c d e f g h i j k l m n</p><p class=new>a</p>",
        "const line = box('div').height;
        const lines = [...document.querySelectorAll('p')].map((it) => Math.round(it.getBoundingClientRect().height / line));
        log(lines);",
    );
    assert_eq!(messages, ["2,3,1"]);
}

/// The line isn't higher than the field in it, which it would be if the text was below.
#[test]
fn text_is_level_with_that_in_fields() {
    let messages = run(
        "<style>input { padding: 6px; height: 40px; box-sizing: border-box } div { line-height: 20px }</style>
        <div><span id=one>x</span><input value=abc> text</div><div><input type=checkbox style='height: 14px; padding: 0'> text</div>",
        "log([...document.querySelectorAll('div')].map((it) => it.getBoundingClientRect().height));",
    );
    assert_eq!(messages, ["40,20"]);
}

/// `position: relative` moves text, but not what is around it.
#[test]
fn relative_inlines_are_moved() {
    let messages = run(
        "<p id=p style='margin: 0; padding-bottom: 40px'>H<sub id=sub style='position: relative; vertical-align: baseline; font-size: inherit;
          bottom: -8px; left: 3px'>2<b id=b style='position: relative; top: 20px'>x<i id=i style='display: inline-block; width: 9px; height: 9px'></i></b></sub><span id=after>O</span></p><span id=one></span>",
        "const at = (id) => document.getElementById(id).getBoundingClientRect();
        document.getElementById('one').remove();
        const before = [at('p').height, at('sub').y, at('b').y, at('i').y, at('i').x, at('after').x];
        const line = at('after').y;
        log(at('sub').y - line, at('b').y - line);
        const b = at('b');
        log(document.elementFromPoint(b.x + 2, b.y + b.height - 4)?.id);
        sub.style.position = document.getElementById('b').style.position = 'static';
        log(before[0] - at('p').height, before[1] - at('sub').y, before[2] - at('b').y,
            before[3] - at('i').y, before[4] - at('i').x, before[5] - at('after').x);",
    );
    assert_eq!(messages, ["8 28", "b", "0 8 28 28 3 0"]);
}
