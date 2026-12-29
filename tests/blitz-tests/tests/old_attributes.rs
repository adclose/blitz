//! Attributes from before there were styles, and what else old pages need.

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn page(html: &str) -> HtmlDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(400, 300, 1.0, ColorScheme::Light)),
        ..DocumentConfig::default()
    };
    let html =
        format!("<!doctype html><style>body {{ margin: 0; line-height: 20px }}</style>{html}");
    let mut doc = HtmlDocument::from_html(&html, config);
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
fn images_and_tables_have_a_side() {
    let image = "width=50 height=50";
    let doc = page(&format!(
        "<div id=box><img id=left align=LEFT {image}><img id=right align=right {image}><p id=text
            style='margin: 0'>text</p></div><br clear=all>
        <table id=table align=Center width=100><tr><td>x</table>"
    ));
    assert_eq!(rect(&doc, "#left"), [0.0, 0.0, 50.0, 50.0]);
    assert_eq!(rect(&doc, "#right"), [350.0, 0.0, 50.0, 50.0]);
    assert_eq!(rect(&doc, "#text"), [0.0, 0.0, 400.0, 20.0]);
    assert_eq!(rect(&doc, "#table")[0], 150.0);
}

#[test]
fn line_breaks_can_clear_floats() {
    let float = |side: &str, height: u32| {
        format!("<span style='float: {side}; width: 10px; height: {height}px'></span>")
    };
    let floats = float("left", 50) + &float("right", 90);
    let doc = page(&format!(
        "<div id=box>{floats}a<br>b<br clear=left><i id=left>c</i><br clear=all></div>
        <p id=after style='margin: 0'>d</p>"
    ));
    assert_eq!(rect(&doc, "#left")[1], 50.0);
    assert_eq!(rect(&doc, "#box"), [0.0, 0.0, 400.0, 90.0]);
    assert_eq!(rect(&doc, "#after")[1], 90.0);
}

#[test]
fn hidden_elements_do_not_divide_text() {
    let doc = page(
        "<div>block</div>a <script></script><b id=b>b</b> <template></template><!-- -->
        <i id=c>c</i><style></style><div>block</div>",
    );
    assert_eq!((rect(&doc, "#b")[1], rect(&doc, "#c")[1]), (20.0, 20.0));
}

#[test]
fn list_items_have_their_numbers() {
    let doc = page(
        "<ol><li>1<li value=7>7<ol type=A><li>A</ol><li>8</ol><ol reversed type=i><li>ii<li>i</ol>
        <ol reversed start=10><li>10<li value=5>5<li>4</ol>",
    );
    let items = doc.query_selector_all("li").unwrap();
    for id in items {
        let node = doc.get_node(id).unwrap();
        let text = node.text_content();
        let text = text.split(char::is_whitespace).next().unwrap();
        let text = text
            .strip_suffix('A')
            .filter(|it| !it.is_empty())
            .unwrap_or(text);
        let marker = &node
            .element_data()
            .unwrap()
            .list_item_data
            .as_ref()
            .unwrap()
            .marker;
        let blitz_dom::node::Marker::String(marker) = marker else {
            panic!("no number for {text}");
        };
        assert_eq!(marker.trim_end_matches(". "), text);
    }
}
