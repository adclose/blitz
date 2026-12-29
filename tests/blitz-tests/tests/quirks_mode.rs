//! Quirks mode, for pages without a doctype.

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn page(html: &str, has_quirks_mode: bool) -> HtmlDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(400, 300, 1.0, ColorScheme::Light)),
        has_quirks_mode,
        ..DocumentConfig::default()
    };
    let mut doc = HtmlDocument::from_html(html, config);
    doc.as_mut().resolve_at_frame_time();
    doc
}

/// The top and the height of an element
fn rect(doc: &BaseDocument, selector: &str) -> (f64, f64) {
    let id = doc.query_selector(selector).unwrap().unwrap();
    let rect = doc.get_client_bounding_rect(id).unwrap();
    (rect.y, rect.height)
}

#[test]
fn pages_without_a_doctype_fill_the_window() {
    let html = "<body><p id=p>x</p><div><div id=half style='height: 50%'></div></div>";
    let doc = page(html, true);
    assert_eq!(rect(&doc, "html"), (0.0, 300.0));
    assert_eq!(rect(&doc, "body"), (8.0, 284.0));
    assert_eq!(rect(&doc, "#p").0, 8.0);
    assert_eq!(rect(&doc, "#half").1, 142.0);
    let table = "<table id=table height=100%><tr><td>x</table>";
    assert_eq!(rect(&page(table, true), "#table"), (8.0, 284.0));
    assert_eq!(rect(&page(table, true), "html").1, 300.0);

    // Applications don't get this, and neither do pages with a doctype.
    let html_with_doctype = format!("<!DOCTYPE html>{html}");
    for doc in [page(html, false), page(&html_with_doctype, true)] {
        assert!(rect(&doc, "body").1 < 200.0);
        assert_eq!(rect(&doc, "#p").0, 16.0);
        assert_eq!(rect(&doc, "#half").1, 0.0);
    }
}

#[test]
fn styles_are_read_loosely() {
    let html = "<style>.BOX { width: 50; color: ff0000 } table { color: red }</style>
        <body style='font-size: 30px'><div id=box class=box style='height: 20'></div>
        <table><tr><td id=cell>x</td></tr></table>";
    let doc = page(html, true);
    let id = doc.query_selector("#box").unwrap().unwrap();
    let size = doc.get_client_bounding_rect(id).unwrap();
    assert_eq!((size.width, size.height), (50.0, 20.0));
    // Tables don't inherit the size of the font.
    assert!(rect(&doc, "#cell").1 < 30.0);
    assert!(rect(&page(html, false), "#cell").1 > 30.0);
}

#[test]
fn images_have_no_gap_below_them() {
    let image = "<div id=box><img width=10 height=10 src='data:,'></div>";
    let transitional = "<!DOCTYPE html PUBLIC '-//W3C//DTD XHTML 1.0 Transitional//EN' ''>";
    let height = |html: &str| rect(&page(html, true), "#box").1;
    assert_eq!(height(image), 10.0);
    assert_eq!(height(&format!("{transitional}{image}")), 10.0);
    assert!(height(&format!("<!DOCTYPE html>{image}")) > 10.0);
}

#[test]
fn only_text_gives_a_line_its_height() {
    let height = |html: &str| {
        let html = format!("<div id=box style='line-height: 20px'>{html}</div>");
        rect(&page(&html, true), "#box").1
    };
    let dot = "<img width=1 height=1 src=''>";
    assert_eq!(height(dot), 1.0);
    assert_eq!(height(&format!("{dot}<br>{dot}")), 2.0);
    assert_eq!(height(&format!("{dot}<br><br>x")), 41.0);
    assert_eq!(height("<font style='line-height: 10px'>x</font>"), 10.0);
    assert_eq!(
        height("<pre style='margin: 0; line-height: 17px'>\n\n</pre>"),
        17.0
    );
}

#[test]
fn cells_have_room_for_their_images() {
    let html = "<style>table { width: 1px; border-spacing: 0 } td { padding: 0 }</style>
        <table><tr><td id=cell><img width=5 height=5 src=''><img width=5 height=5 src=''></table>
        <table><tr><td id=nowrap nowrap width=30></table>
        <div style='color: red'><table><tr><td id=color>x</table></div>";
    let quirky = page(html, true);
    let standard = page(html, false);
    let width = |doc: &BaseDocument, selector: &str| {
        let id = doc.query_selector(selector).unwrap().unwrap();
        doc.get_client_bounding_rect(id).unwrap().width
    };
    assert_eq!(
        (width(&quirky, "#cell"), width(&standard, "#cell")),
        (10.0, 5.0)
    );
    assert_eq!(
        (width(&quirky, "#nowrap"), width(&standard, "#nowrap")),
        (30.0, 1.0)
    );

    let is_red = |doc: &BaseDocument| {
        let id = doc.query_selector("#color").unwrap().unwrap();
        let style = doc.get_node(id).unwrap().primary_styles().unwrap();
        style.get_inherited_text().color.components.0 == 1.0
    };
    assert_eq!((is_red(&quirky), is_red(&standard)), (false, true));
}
