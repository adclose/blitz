//! Widths of auto-layout tables, compared with the sizes browsers give them.

use blitz_test_harness::Harness;

fn widths<const N: usize>(html: &str, ids: [&str; N]) -> [f32; N] {
    let harness = Harness::from_html(&format!(
        r#"<!DOCTYPE html><body style="margin:0;font:16px sans-serif">{html}</body>"#
    ));
    ids.map(|id| harness.layout_rect(id).width)
}

const IMG: &str = "data:image/gif;base64,R0lGODlhAQABAAAAACw=";

#[test]
fn spanning_cell_width_is_spread_over_its_columns() {
    let html = r#"<table id="table" cellpadding="0" cellspacing="0">
        <tr><td id="span" colspan="2" width="200">Register now</td></tr>
        <tr><td id="a" width="100">a</td><td id="b" width="100">b</td></tr>
    </table>"#;
    assert_eq!(
        widths(html, ["#table", "#span", "#a", "#b"]),
        [200.0, 200.0, 100.0, 100.0]
    );
}

#[test]
fn table_grows_to_fit_content_wider_than_its_width() {
    let html = format!(
        r#"<table id="outer" width="300" cellpadding="0" cellspacing="0">
            <tr><td id="cell"><img id="img" width="500" height="20" style="display:block" src="{IMG}"></td></tr>
        </table>"#
    );
    assert_eq!(widths(&html, ["#outer", "#cell", "#img"]), [500.0; 3]);
}

#[test]
fn column_that_no_cell_starts_in_takes_no_width() {
    let html = r#"<table id="table" style="width:600px" cellpadding="0" cellspacing="0">
        <tr><td colspan="2">Heading text</td></tr>
        <tr><td><div id="red" style="height:40px"></div></td></tr>
        <tr><td colspan="2">More text</td></tr>
    </table>"#;
    assert_eq!(widths(html, ["#table", "#red"]), [600.0, 600.0]);
}

#[test]
fn declared_cell_widths_shrink_to_fit_the_container() {
    let html = r#"<div style="width:300px"><table id="table" cellpadding="0" cellspacing="0">
        <tr><td id="a" width="400">a</td><td id="b" width="400">b</td></tr>
    </table></div>"#;
    assert_eq!(widths(html, ["#table", "#a", "#b"]), [300.0, 150.0, 150.0]);
}

#[test]
fn spanning_cell_widens_columns_without_a_width_first() {
    let html = r#"<table id="table" cellpadding="0" cellspacing="0">
        <tr><td colspan="2" width="300">wide</td></tr>
        <tr><td id="a" width="100">a</td><td id="b">b</td></tr>
    </table>"#;
    assert_eq!(widths(html, ["#table", "#a", "#b"]), [300.0, 100.0, 200.0]);
    let html = html.replace("<td id=\"b\">", "<td id=\"b\" width=\"50\">");
    assert_eq!(widths(&html, ["#table", "#a", "#b"]), [300.0, 200.0, 100.0]);
}

#[test]
fn merged_columns_keep_later_cells_in_place() {
    // No cell starts in the second and the fourth column.
    let html = r#"<table id="table" style="width:400px" cellpadding="0" cellspacing="0">
        <tr><td id="a" colspan="2" width="100">a</td><td id="b" colspan="3" rowspan="2">b</td></tr>
        <tr><td id="c" colspan="2">c</td></tr>
        <tr><td colspan="2">d</td><td colspan="2" id="e">e</td><td id="f" width="50">f</td></tr>
    </table>"#;
    assert_eq!(
        widths(html, ["#table", "#a", "#b", "#c", "#e", "#f"]),
        [400.0, 100.0, 300.0, 100.0, 250.0, 50.0]
    );
}

#[test]
fn huge_spans_are_capped() {
    let cells = r#"<td colspan="65535">a</td>"#.repeat(70);
    let html = format!(
        r#"<table id="table" style="width:600px"><tr>{cells}</tr><tr><td colspan="0" rowspan="65535">b</td></tr></table>"#
    );
    let [width] = widths(&html, ["#table"]);
    assert!((600.0..2000.0).contains(&width), "{width}");
}
