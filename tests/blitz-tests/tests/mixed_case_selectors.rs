//! Names in selectors are case-sensitive for SVG elements, which have names in mixed case.

use blitz_test_harness::Harness;

#[test]
fn selectors_match_mixed_case_names_of_svg_elements() {
    let harness = Harness::from_html(
        r#"<svg viewBox="0 0 1 1"><linearGradient id="g"></linearGradient></svg><DIV Title="a" id="d"></DIV>"#,
    );
    let doc = harness.base();
    let count = |selector| doc.query_selector_all(selector).unwrap().len();
    assert_eq!(count("svg[viewBox]"), 1);
    assert_eq!(count("svg[viewbox]"), 0);
    assert_eq!(count("linearGradient"), 1);
    // Case doesn't matter for HTML elements.
    assert_eq!(count("DIV[TITLE]"), 1);
}
