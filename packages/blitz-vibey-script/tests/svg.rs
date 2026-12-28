//! Styles, geometry and events of SVG elements

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> (ScriptDocument, Vec<String>) {
    let html = format!(
        "<!DOCTYPE html><style>body {{ margin: 0 }} svg {{ display: block }}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const $ = (selector) => document.querySelector(selector);
        const round = (it) => Math.round(it * 100) / 100;
        const box = (it) => [it.x, it.y, it.width, it.height].map(round);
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
    doc.poll(None);
    let now = doc.clock_now();
    doc.inner_mut().resolve_frame(now);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let messages = doc.take_messages();
    (doc, messages)
}

#[test]
fn boxes() {
    let (_, messages) = run(
        r#"<svg width="200" height="100"><rect x="10" y="20" width="30" height="40"/>
        <g transform="translate(5 5)"><circle cx="50" cy="50" r="10" stroke="red" stroke-width="8"/>
        <path d="M0 0 C 0 40 40 40 40 0"/></g><line x1="1" y1="2" x2="10%" y2="50%"/>
        <use href="[id]"/></svg>
        <svg width="100" height="100" viewBox="0 0 10 10"><rect x="1" y="1" width="2" height="2"/></svg>"#,
        "log(box($('rect').getBBox()));
        log(box($('circle').getBBox()));
        log(box($('path').getBBox()));
        log(box($('g').getBBox()));
        log(box($('line').getBBox()));
        log(box($('circle').getBoundingClientRect()));
        const [, second] = document.querySelectorAll('svg');
        log(box(second.querySelector('rect').getBoundingClientRect()));
        const { a, d, e, f } = second.querySelector('rect').getScreenCTM();
        log(a, d, e, f);
        const point = second.createSVGPoint();
        point.x = 50, point.y = 150;
        const inside = point.matrixTransform(second.querySelector('rect').getScreenCTM().inverse());
        log(inside.x, inside.y);",
    );
    assert_eq!(
        messages,
        [
            "10,20,30,40",
            "40,40,20,20",
            "0,0,40,30",
            "0,0,60,60",
            "1,2,19,48",
            "45,45,20,20",
            "10,110,20,20",
            "10 10 0 100",
            "5 5",
        ]
    );
}

#[test]
fn text_and_paths_are_measured() {
    let (_, messages) = run(
        r#"<svg width="200" height="100"><text x="10" y="50" font-size="20">Hello</text>
        <path id="p" d="M0 0 H 30 V 40"/></svg>"#,
        "const text = $('text').getBBox();
        log(round(text.x), text.width > 30 && text.width < 70, text.y < 40, text.height > 15);
        log($('text').getComputedTextLength() === text.width, $('text').getNumberOfChars());
        log(round($('#p').getTotalLength()));
        const { x, y } = $('#p').getPointAtLength(40);
        log(round(x), round(y));",
    );
    assert_eq!(messages, ["10 true true true", "true 5", "70", "30 10"]);
}

#[test]
fn attributes_have_objects() {
    let (_, messages) = run(
        r#"<svg width="200" height="100" viewBox="0 0 400 200"><g class="a b" transform="translate(10,20) scale(2)"></g>
        <rect x="1in" width="50%"/><use href=" #x"/></svg>"#,
        "log($('g').className.baseVal, $('g').ownerSVGElement === $('svg'), $('svg').ownerSVGElement);
        const { viewBox, width } = $('svg');
        log(box(viewBox.baseVal), width.baseVal.value);
        log($('rect').x.baseVal.value, $('rect').width.baseVal.value, $('rect').width.baseVal.valueAsString);
        const list = $('g').transform.baseVal;
        log(list.numberOfItems, list.getItem(0).type, list.getItem(1).matrix.a);
        const { matrix } = list.consolidate();
        log(matrix.a, matrix.e, matrix.f, $('g').getAttribute('transform'));
        $('rect').x.baseVal.value = 48;
        log($('rect').getAttribute('x'));
        log($('g') instanceof SVGGElement, $('rect') instanceof SVGGeometryElement, $('svg') instanceof SVGElement,
            $('g') instanceof SVGGeometryElement, String($('rect')));",
    );
    assert_eq!(
        messages,
        [
            "a b true ",
            "0,0,400,200 200",
            "96 200 50%",
            "2 2 2",
            "2 10 20 matrix(2 0 0 2 10 20)",
            "0.5in",
            "true true true false [object SVGRectElement]",
        ]
    );
}

#[test]
fn elements_are_found_by_position() {
    let (_, messages) = run(
        r#"<style>.off { pointer-events: none } .bar:hover { fill: red }</style>
        <svg width="200" height="100"><rect id="back" width="200" height="50"/>
        <circle id="ring" cx="50" cy="25" r="20" fill="none" stroke="red" stroke-width="4"/>
        <g transform="translate(100 0)"><rect id="moved" width="20" height="20"/></g>
        <rect class="off" x="150" width="50" height="50"/></svg>"#,
        "const at = (x, y) => document.elementFromPoint(x, y)?.id || document.elementFromPoint(x, y)?.localName;
        log(at(5, 5), at(50, 25), at(50, 5), at(110, 10), at(110, 30), at(170, 20), at(10, 80));",
    );
    assert_eq!(messages, ["back back ring moved back back svg"]);
}

/// The source that is painted
fn source(doc: &ScriptDocument, selector: &str) -> String {
    let doc = doc.inner();
    let id = doc.query_selector(selector).unwrap().unwrap();
    doc.get_node(id).unwrap().svg_source()
}

#[test]
fn style_sheets_reach_the_picture() {
    let (doc, _) = run(
        r##"<style>.a { fill: red; stroke-width: 3px } .b { opacity: 0.5; color: blue; fill: currentColor }
        .hidden { display: none } .moved { transform: translate(10px, 20px) } g { fill: url(#gradient) }
        text { text-anchor: middle; font: bold 20px serif }</style>
        <svg width="200" height="100"><rect class="a" fill="green"/><circle class="b" r="5"/><path class="hidden"/>
        <ellipse class="moved" transform="scale(2)"/><g><line/></g><text>Hi</text></svg>"##,
        "",
    );
    let source = source(&doc, "svg");
    let element = |tag: &str| {
        let start = source.find(&format!("<{tag}")).unwrap();
        let end = source[start..].find('>').unwrap();
        source[start..start + end].to_owned()
    };
    assert!(element("rect").contains("fill:rgb(255, 0, 0);"), "{source}");
    assert!(element("rect").contains("stroke-width:3px;"));
    assert!(element("circle").contains("opacity:0.5;"));
    assert!(element("circle").contains("fill:rgb(0, 0, 255);"));
    assert!(element("path").contains("display:none;"));
    assert!(element("ellipse").contains("transform:matrix(1 0 0 1 10 20);"));
    assert!(element("g").contains("fill:url(#gradient);"), "{source}");
    // It inherits that.
    assert_eq!(element("line"), "<line /");
    assert!(element("text").contains("text-anchor:middle;"));
    assert!(element("text").contains("font-weight:700;"));
}

#[test]
fn icons_can_be_in_another_picture() {
    let (doc, _) = run(
        r##"<svg id="icon" width="20" height="20"><use href="#star"/></svg>"##,
        "const sprite = document.createElement('div');
        sprite.innerHTML = '<svg style=\"display: none\"><symbol id=\"star\" viewBox=\"0 0 5 5\"><rect width=\"5\" height=\"5\"/></symbol></svg>';
        document.body.append(sprite);
        log(box($('use').getBBox()));",
    );
    let doc = doc.inner();
    let id = doc.query_selector("#icon").unwrap().unwrap();
    let element = doc.get_node(id).unwrap().element_data().unwrap();
    assert!(element.svg_data().unwrap().root().has_children());
}
