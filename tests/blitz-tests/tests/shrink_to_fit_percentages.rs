//! Percentages in boxes whose width depends on their content

use blitz_test_harness::Harness;

fn harness(outer: &str, inner: &str) -> Harness {
    Harness::from_html(&format!(
        r#"<!DOCTYPE html><style>
            body {{ margin: 0; width: 400px }}
            #outer {{ display: inline-block; {outer} }}
            #inner {{ {inner} }}
            i {{ display: inline-block; width: 50px; height: 10px }}
        </style><div><div id="outer"><div id="inner"><i></i></div></div></div>"#
    ))
}

fn widths(harness: &Harness) -> (f32, f32) {
    let width = |selector| harness.layout_rect(selector).width;
    (width("#outer"), width("#inner"))
}

#[test]
fn full_width_does_not_widen_the_container() {
    for display in ["inline-block", "inline-flex", "inline-grid", "block"] {
        let harness = harness("", &format!("display: {display}; width: 100%"));
        assert_eq!(widths(&harness), (50.0, 50.0), "{display}");
    }
}

#[test]
fn percentages_are_of_the_shrunk_width() {
    let harness = harness("", "display: inline-block; width: 50%");
    assert_eq!(widths(&harness), (50.0, 25.0));
}

#[test]
fn definite_widths_still_count() {
    let harness = harness("width: 200px", "display: inline-block; width: 50%");
    assert_eq!(widths(&harness), (200.0, 100.0));
}

#[test]
fn buttons_include_their_padding() {
    let harness = Harness::from_html(
        r#"<!DOCTYPE html><style>body { margin: 0 }</style>
        <div style="width: 200px"><button id="b" style="width: 100%; padding: 5px">x</button></div>"#,
    );
    assert_eq!(harness.layout_rect("#b").width, 200.0);
}
