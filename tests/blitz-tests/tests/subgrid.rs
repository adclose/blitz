//! Grids with the tracks of the grid around them.

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn page(html: &str) -> HtmlDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(400, 300, 1.0, ColorScheme::Light)),
        ..DocumentConfig::default()
    };
    let style = "<style>body { margin: 0; line-height: 20px } div { display: grid }</style>";
    let mut doc = HtmlDocument::from_html(&format!("<!doctype html>{style}{html}"), config);
    doc.as_mut().resolve_at_frame_time();
    doc
}

/// `x, y, width, height`
fn rect(doc: &BaseDocument, selector: &str) -> [f64; 4] {
    let id = doc.query_selector(selector).unwrap().unwrap();
    let it = doc.get_client_bounding_rect(id).unwrap();
    [it.x, it.y, it.width, it.height]
}

#[test]
fn cards_share_their_rows() {
    let card = "grid-row: span 2; grid-template-rows: subgrid; padding: 5px";
    let mut doc = page(&format!(
        "<div style='grid-template-columns: 200px 200px; row-gap: 10px'>
            <div style='{card}'><b id=a>a</b><i id=b>b</i></div>
            <div id=card style='{card}'><b id=c>c<br>c</b><i id=d>d</i></div>
        </div>"
    ));
    assert_eq!(rect(&doc, "#a"), [5.0, 5.0, 190.0, 40.0]);
    assert_eq!(rect(&doc, "#b"), [5.0, 55.0, 190.0, 20.0]);
    assert_eq!(rect(&doc, "#card"), [200.0, 0.0, 200.0, 80.0]);

    // All cards change with one of them.
    let id = doc.query_selector("#d").unwrap().unwrap();
    doc.mutate().set_style_property(id, "line-height", "70px");
    doc.as_mut().resolve_at_frame_time();
    assert_eq!(rect(&doc, "#b"), [5.0, 55.0, 190.0, 70.0]);
}

#[test]
fn rows_share_their_columns() {
    let row = "grid-column: 1 / -1; grid-template-columns: subgrid";
    let doc = page(&format!(
        "<div style='grid-template-columns: [start] auto 1fr [last] auto; column-gap: 10px'>
            <div style='{row}'><b style='width: 50px'></b><i id=a>a</i></div>
            <div style='{row}; column-gap: 20px; padding-right: 7px'><b style='width: 90px'></b>
                <i id=b>b</i><u id=last style='grid-column: last; width: 30px'>c</u></div>
        </div>"
    ));
    // The wider gap is taken from the tracks.
    assert_eq!(rect(&doc, "#a"), [105.0, 0.0, 243.0, 20.0]);
    assert_eq!(rect(&doc, "#b"), [110.0, 20.0, 233.0, 20.0]);
    assert_eq!(rect(&doc, "#last")[0], 363.0);
}

#[test]
fn subgrids_can_be_nested() {
    let subgrid = "grid-column: 1 / -1; grid-template-columns: subgrid";
    let doc = page(&format!(
        "<div style='grid-template-columns: auto auto auto; justify-content: start'>
            <div style='{subgrid}; padding-left: 3px'><div style='{subgrid}; margin-left: 4px'>
                <b id=a style='width: 20px'></b><b id=b style='width: 30px'></b></div></div>
            <i style='width: 10px'></i><i id=c>c</i>
        </div>"
    ));
    assert_eq!((rect(&doc, "#a")[0], rect(&doc, "#b")[0]), (7.0, 27.0));
    assert_eq!(rect(&doc, "#c")[0], 27.0);
}
