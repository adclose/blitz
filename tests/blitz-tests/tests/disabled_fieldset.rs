//! Form controls that are disabled by an ancestor.

use blitz_dom::{NodeId, QualName};
use blitz_test_harness::Harness;
use markup5ever::{LocalName, ns};

const HTML: &str = r#"<fieldset id="outer" disabled>
    <legend id="legend">
        <input id="exempt">
        <fieldset id="nested"><input id="exempt-nested"></fieldset>
    </legend>
    <legend><input id="second-legend"></legend>
    <div><input id="field"><button id="button">b</button><select id="select">
        <optgroup id="group" disabled><option id="option">o</option></optgroup>
    </select></div>
    <fieldset id="inner"><legend><input id="inner-legend"></legend></fieldset>
</fieldset>
<input id="outside">"#;

fn attr(name: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(name))
}

/// The ids of the elements that match `selector`, in document order.
fn ids(harness: &Harness<impl blitz_dom::Document>, selector: &str) -> String {
    let ids: Vec<String> = harness
        .query_all(selector)
        .into_iter()
        .filter_map(|id| {
            let doc = harness.base();
            let element = doc.get_node(id)?.element_data()?;
            Some(element.attr(LocalName::from("id"))?.to_string())
        })
        .collect();
    ids.join(" ")
}

#[test]
fn controls_in_a_disabled_fieldset_are_disabled() {
    let harness = Harness::from_html(HTML);
    assert_eq!(
        ids(&harness, ":disabled"),
        "outer second-legend field button select group option inner inner-legend"
    );
    assert_eq!(
        ids(&harness, ":enabled"),
        "exempt nested exempt-nested outside"
    );
}

#[test]
fn disabled_state_follows_changes() {
    let mut harness = Harness::from_html(HTML);
    let node = |harness: &Harness<_>, id: &str| -> NodeId { harness.node(id) };
    let outer = node(&harness, "#outer");

    harness
        .base_mut()
        .mutate()
        .clear_attribute(outer, attr("disabled"));
    assert_eq!(ids(&harness, ":disabled"), "group option");
    harness
        .base_mut()
        .mutate()
        .set_attribute(outer, attr("disabled"), "");
    assert_eq!(
        ids(&harness, "#field:disabled, #exempt:enabled"),
        "exempt field"
    );

    // Moving a control in and out
    let outside = node(&harness, "#outside");
    let inner = node(&harness, "#inner");
    harness
        .base_mut()
        .mutate()
        .append_children(inner, &[outside]);
    assert_eq!(ids(&harness, "#outside:disabled"), "outside");
    let body = node(&harness, "body");
    harness
        .base_mut()
        .mutate()
        .append_children(body, &[outside]);
    assert_eq!(ids(&harness, "#outside:enabled"), "outside");

    // The second legend becomes the first one.
    let legend = node(&harness, "#legend");
    harness.base_mut().mutate().remove_and_drop_node(legend);
    assert_eq!(ids(&harness, "#second-legend:enabled"), "second-legend");
}

#[test]
fn disabled_state_restyles() {
    let mut harness = Harness::from_html(&format!(
        "<style>input {{ display: block; width: 100px; padding: 0; border: 0 }} input:disabled {{ width: 50px }}</style>{HTML}"
    ));
    let outer = harness.node("#outer");
    assert_eq!(harness.layout_rect("#field").width, 50.0);
    harness
        .base_mut()
        .mutate()
        .clear_attribute(outer, attr("disabled"));
    harness.pump();
    assert_eq!(harness.layout_rect("#field").width, 100.0);
}

#[test]
fn controls_in_a_disabled_fieldset_do_not_react_to_clicks() {
    let mut harness = Harness::from_html(
        r#"<fieldset disabled><legend><input type="checkbox" id="exempt"></legend>
            <input type="checkbox" id="field"><input id="text"></fieldset>"#,
    );
    for id in ["#exempt", "#field", "#text"] {
        harness.click(id);
    }
    assert_eq!(ids(&harness, ":checked"), "exempt");
    assert_eq!(harness.focused(), Some(harness.node("#exempt")));
}
