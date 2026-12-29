//! Sizes that depend on the content or the space for a box.

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn page(html: &str) -> HtmlDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(400, 300, 1.0, ColorScheme::Light)),
        ..DocumentConfig::default()
    };
    // The content is between 30 and 60 pixels wide, and 20 high.
    let style = "<style>body { margin: 0; line-height: 0 }
        i { display: inline-block; width: 30px; height: 20px }</style>";
    let mut doc = HtmlDocument::from_html(&format!("<!doctype html>{style}{html}"), config);
    doc.as_mut().resolve_at_frame_time();
    doc
}

fn size(doc: &BaseDocument, selector: &str) -> (f64, f64) {
    let id = doc.query_selector(selector).unwrap().unwrap();
    let it = doc.get_client_bounding_rect(id).unwrap();
    (it.width, it.height)
}

/// The size of a box with this style and `<i></i><i></i>` in one that is 200 x 100 pixels
fn size_with(style: &str) -> (f64, f64) {
    let doc = page(&format!(
        "<div style='width: 200px; height: 100px'><div id=box style='{style}'><i></i><i></i></div></div>"
    ));
    size(&doc, "#box")
}

#[test]
fn limits_can_depend_on_the_content() {
    assert_eq!(
        size_with("width: 10px; min-width: max-content"),
        (60.0, 20.0)
    );
    assert_eq!(
        size_with("width: 10px; min-width: min-content"),
        (30.0, 40.0)
    );
    assert_eq!(size_with("max-width: fit-content"), (60.0, 20.0));
    assert_eq!(size_with("height: 5px; min-height: fit-content").1, 20.0);
    assert_eq!(size_with("height: 90px; max-height: max-content").1, 20.0);
    let edges = "padding: 0 5px; border: solid; border-width: 0 1px";
    assert_eq!(
        size_with(&format!("{edges}; max-width: max-content")).0,
        72.0
    );
    assert_eq!(
        size_with(&format!(
            "{edges}; box-sizing: border-box; max-width: max-content"
        ))
        .0,
        72.0
    );
}

#[test]
fn limits_can_depend_on_the_space() {
    assert_eq!(
        size_with("margin: 0 10px; width: 0; min-width: stretch").0,
        180.0
    );
    assert_eq!(
        size_with("margin: 10px 0; width: 999px; max-height: stretch; height: 999px").1,
        80.0
    );
    assert_eq!(size_with("margin: 0 10px; width: stretch(100px)").0, 80.0);
}

#[test]
fn calc_size() {
    assert_eq!(size_with("height: calc-size(auto, size * 2 + 5px)").1, 45.0);
    assert_eq!(size_with("height: calc-size(any, 10% + 5px)").1, 15.0);
    assert_eq!(
        size_with("width: calc-size(max-content, min(size, 40px))").0,
        40.0
    );
    assert_eq!(size_with("width: calc-size(auto, size / 2)").0, 100.0);
    assert_eq!(
        size_with("width: calc-size(calc-size(min-content, size + 1px), size * 2)").0,
        62.0
    );
    // Not without a basis
    assert_eq!(size_with("width: calc-size(any, size)").0, 200.0);
}

#[test]
fn content_can_be_skipped() {
    let doc = page(
        "<div id=box style='content-visibility: hidden; contain-intrinsic-size: 50px 30px'>
            <i id=in></i></div>
        <div id=found hidden=until-found><i></i></div><div id=contained
            style='contain: size; contain-intrinsic-height: 12px'><i></i></div>",
    );
    assert_eq!(size(&doc, "#box"), (400.0, 30.0));
    assert_eq!(size(&doc, "#found"), (400.0, 0.0));
    assert_eq!(size(&doc, "#contained"), (400.0, 12.0));
    let hit = doc.hit(5.0, 5.0).unwrap();
    let id = doc.query_selector("#box").unwrap().unwrap();
    assert_eq!(hit.node_id, id);
}
