//! `document.evaluate()`

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

const PAGE: &str = r#"<html><body><h1 id="title">Books</h1><ul class="list big"><li hx-on:click="a">One <b>1</b></li><li>Two</li><li lang="de">Drei</li></ul><p>x</p><p title="t">y</p><!--c--><svg><g></g></svg></body></html>"#;

/// What each of the expressions gives
fn evaluate(expressions: &[(&str, &str)]) {
    let list = expressions
        .iter()
        .map(|(expression, _)| format!("String.raw`{expression}`,"))
        .collect::<String>();
    let script = format!(
        "const show = (node) => node.nodeType === 2 ? `@${{node.name}}=${{node.value}}` : node.nodeType === 1 ? node.localName : node.nodeName;
        document.querySelector('script').remove();
        for (const expression of [{list}]) {{
            let text;
            try {{
                const result = document.evaluate(expression, document, null, XPathResult.ANY_TYPE, null);
                if (result.resultType === 1) text = result.numberValue;
                else if (result.resultType === 2) text = `'${{result.stringValue}}'`;
                else if (result.resultType === 3) text = result.booleanValue;
                else {{
                    text = [];
                    for (let node; (node = result.iterateNext());) text.push(show(node));
                }}
            }} catch (error) {{ text = error.name; }}
            __blitz_send_message(String(text));
        }}"
    );
    let html = PAGE.replace("</body>", &format!("<script>{script}</script></body>"));
    let doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let results = doc.take_messages();
    let show = |(expression, result): (&str, &str)| format!("{expression} is {result}");
    let expected: Vec<_> = expressions.iter().copied().map(show).collect();
    let results: Vec<_> = expressions
        .iter()
        .zip(&results)
        .map(|((expression, _), result)| show((expression, result)))
        .collect();
    assert_eq!(results, expected);
}

#[test]
fn expressions() {
    evaluate(&[
        ("//li", "li,li,li"),
        ("//LI", "li,li,li"),
        ("/html/body/*", "h1,ul,p,p,svg"),
        ("//li[2]/text()", "#text"),
        ("string(//li[2])", "'Two'"),
        ("//li[last()]/@lang", "@lang=de"),
        ("//*[@id='title']", "h1"),
        (
            "//ul[contains(@class, 'big') and not(@id)]/li[position() < 3]",
            "li,li",
        ),
        ("count(//p) + 2 * 3 - 1", "7"),
        ("//li[normalize-space()='One 1']", "li"),
        ("//p[1] | //h1", "h1,p"),
        ("//li[1]/following-sibling::li", "li,li"),
        ("//li[3]/preceding-sibling::*[1]/text()", "#text"),
        ("//b/ancestor::*", "html,body,ul,li"),
        ("//@*[name() = 'title']", "@title=t"),
        (
            ".//*[@*[ starts-with(name(), 'hx-on:') or starts-with(name(), 'data-hx-on:') ]]",
            "li",
        ),
        ("concat('a', 1 div 2, true())", "'a0.5true'"),
        ("substring('12345', 2, 3)", "'234'"),
        ("translate('bar', 'abc', 'AB')", "'BAr'"),
        ("//p = 'y'", "true"),
        ("5 mod 2 = 1 and -1 < 0", "true"),
        ("id('title')/following::p[2]", "p"),
        ("//comment()", "#comment"),
        ("//svg", ""),
        ("(//li)[2]", "li"),
        ("sum(//b)", "1"),
        ("//li[", "SyntaxError"),
        ("//x:li", "NamespaceError"),
        ("foo()", "SyntaxError"),
    ]);
}
