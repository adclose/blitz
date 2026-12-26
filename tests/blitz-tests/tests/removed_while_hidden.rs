//! Removing a node below a `display: none` ancestor must not leave its id in
//! the layout lists the ancestor kept from when it was last visible.

use blitz_dom::QualName;
use blitz_test_harness::Harness;
use markup5ever::{LocalName, ns};

fn attr(name: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(name))
}

const STYLE: &str = r#"<style>
    body { margin: 0 }
    #panel { position: absolute; left: 50px; top: 80px; width: 240px; height: 150px }
    #panel[hidden] { display: none }
    .outline::before { content: ''; position: absolute; inset: -8px; border: 3px solid gold }
    .outline::after { content: ''; position: absolute; left: 40px; top: -20px; width: 20px;
        height: 20px; transform: rotate(45deg) }
    #child { width: 30px; height: 30px }
    .abs { position: absolute; left: 10px; top: 10px }
</style>"#;

#[test]
fn child_removed_while_its_ancestor_is_hidden() {
    for body in [
        r#"<div id="panel" class="outline"><div id="child" class="abs"></div></div>"#,
        r#"<div id="panel" class="outline"><div id="child"></div></div>"#,
        r#"<div id="panel"><p>a</p>text <span id="child">b</span></div>"#,
        r#"<div id="panel"><section><div id="child"></div></section></div>"#,
        r#"<div id="panel"><section>text<div id="child"></div>text</section></div>"#,
    ] {
        let mut harness = Harness::from_html(&format!("{STYLE}{body}"));
        let panel = harness.node("#panel");
        let child = harness.node("#child");

        harness
            .base_mut()
            .mutate()
            .set_attribute(panel, attr("hidden"), "");
        harness.pump();

        harness.base_mut().mutate().remove_and_drop_node(child);
        harness
            .base_mut()
            .mutate()
            .set_attribute(panel, attr("class"), "");
        // The layout consistency check run by debug builds covers hidden subtrees too.
        harness.pump();

        harness
            .base_mut()
            .mutate()
            .set_attribute(panel, attr("class"), "outline");
        harness
            .base_mut()
            .mutate()
            .clear_attribute(panel, attr("hidden"));
        harness.pump();

        assert_eq!(harness.layout_rect("#panel").width, 240.0, "{body}");
        assert!(harness.hit(100.0, 200.0).is_some(), "{body}");
    }
}

#[test]
fn boxes_are_rebuilt_when_a_hidden_subtree_is_shown_again() {
    let mut harness = Harness::from_html(&format!(
        r#"{STYLE}<div id="panel"><section>text<div id="child"></div>text
            <span style="display:contents"><p id="p">a <b>b</b></p></span></section></div>"#
    ));
    let panel = harness.node("#panel");
    let rects = |harness: &Harness<_>| {
        ["#panel", "section", "#child", "#p"].map(|s| harness.layout_rect(s))
    };
    let before = rects(&harness);
    for _ in 0..2 {
        let mut toggle = |hide: bool| {
            let mut doc = harness.base_mut();
            let mut mutator = doc.mutate();
            if hide {
                mutator.set_attribute(panel, attr("hidden"), "");
            } else {
                mutator.clear_attribute(panel, attr("hidden"));
            }
            drop(mutator);
            drop(doc);
            harness.pump();
        };
        toggle(true);
        toggle(false);
        assert_eq!(rects(&harness), before);
    }
}
