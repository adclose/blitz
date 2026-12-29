//! Multi-column layout.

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

/// `x, y, width, height` of each part of an element
fn rects(doc: &BaseDocument, selector: &str) -> Vec<[f64; 4]> {
    let id = doc.query_selector(selector).unwrap().unwrap();
    let rects = doc.node_client_rects(id).into_iter();
    rects.map(|it| [it.x, it.y, it.width, it.height]).collect()
}

#[test]
fn text_without_blocks_is_divided() {
    let text = "<span id=a>a</span><br>b<br>c<br><span id=d>d</span><br>e<br>";
    let doc = page(&format!(
        "<div id=box style='columns: 2; column-gap: 0'>{text}</div>"
    ));
    assert_eq!(rects(&doc, "#box"), [[0.0, 0.0, 400.0, 60.0]]);
    let at = |selector| (rects(&doc, selector)[0][0], rects(&doc, selector)[0][1]);
    assert_eq!((at("#a"), at("#d")), ((0.0, 0.0), (200.0, 0.0)));
}

const TWO_COLUMNS: &str = "columns: 2; column-gap: 0; orphans: 1; widows: 1";

#[test]
fn boxes_go_on_in_the_next_column() {
    let html = format!(
        "<div id=box style='{TWO_COLUMNS}'>
            <div id=long style='padding: 5px'>a<br>b<br>c<p id=p style='margin: 0'>d</p></div>
            <div id=kept style='break-inside: avoid'>e<br>f</div>
        </div>"
    );
    let mut doc = page(&html);
    let expected = |doc: &BaseDocument| {
        assert_eq!(rects(doc, "#box"), [[0.0, 0.0, 400.0, 65.0]]);
        let pieces = [[0.0, 0.0, 200.0, 65.0], [200.0, 0.0, 200.0, 25.0]];
        assert_eq!(rects(doc, "#long"), pieces);
        assert_eq!(rects(doc, "#p"), [[205.0, 0.0, 190.0, 20.0]]);
        assert_eq!(rects(doc, "#kept"), [[200.0, 25.0, 200.0, 40.0]]);
    };
    expected(&doc);

    // The same again after a layout of all, and of a part.
    for selector in ["#box", "#p", "#kept"] {
        for (size, height) in [("30px", "90px"), ("16px", "20px")] {
            let id = doc.query_selector(selector).unwrap().unwrap();
            doc.mutate().set_style_property(id, "font-size", size);
            doc.mutate().set_style_property(id, "line-height", height);
            doc.as_mut().resolve_at_frame_time();
        }
        expected(&doc);
    }
}

#[test]
fn elements_that_span_all_columns_divide_them() {
    let html = format!(
        "<div id=box style='{TWO_COLUMNS}'>
            a<br>b
            <section id=section>c<br>d<h2 id=title style='column-span: all; margin: 10px 0;
                font: inherit'>title</h2><p id=after style='margin: 0'>e</p>f</section>
        </div>"
    );
    let doc = page(&html);
    assert_eq!(rects(&doc, "#title"), [[0.0, 50.0, 400.0, 20.0]]);
    assert_eq!(rects(&doc, "#after"), [[0.0, 80.0, 200.0, 20.0]]);
    let pieces = [
        [200.0, 0.0, 200.0, 40.0],
        [0.0, 80.0, 200.0, 20.0],
        [200.0, 80.0, 200.0, 20.0],
    ];
    assert_eq!(rects(&doc, "#section"), pieces);
    assert_eq!(rects(&doc, "#box"), [[0.0, 0.0, 400.0, 100.0]]);
}

#[test]
fn columns_are_filled_one_after_the_other() {
    let html = |fill: &str| {
        format!(
            "<div style='{TWO_COLUMNS}; height: 100px; column-fill: {fill}'>
                <div id=tall style='height: 80px'></div><div id=last>a</div></div>"
        )
    };
    let auto = page(&html("auto"));
    assert_eq!(rects(&auto, "#tall"), [[0.0, 0.0, 200.0, 80.0]]);
    assert_eq!(rects(&auto, "#last"), [[0.0, 80.0, 200.0, 20.0]]);
    let balanced = page(&html("balance"));
    assert_eq!(rects(&balanced, "#tall")[1], [200.0, 0.0, 200.0, 30.0]);
}

#[test]
fn text_in_any_column_can_be_hit() {
    let text = "<span id=a>aaaa</span><br><span id=b>bbbb</span>";
    let doc = page(&format!("<div style='{TWO_COLUMNS}'>{text}</div>"));
    let element_at = |x: f32, y: f32| {
        let hit = doc.hit(x, y).unwrap();
        let mut node = doc.get_node(hit.node_id).unwrap();
        while node.element_data().and_then(|it| it.id.as_ref()).is_none() {
            node = doc.get_node(node.parent?).unwrap();
        }
        node.element_data()
            .and_then(|it| it.id.as_ref())
            .map(|id| id.to_string())
    };
    assert_eq!(element_at(5.0, 10.0).as_deref(), Some("a"));
    assert_eq!(element_at(205.0, 10.0).as_deref(), Some("b"));
}

#[test]
fn floats_go_on_in_the_next_column_beside_text() {
    let doc = page(&format!(
        "<div style='{TWO_COLUMNS}; column-fill: auto; height: 50px'>
            <div id=float style='float: left; width: 10px; height: 80px'></div>
            a<br>b<br><b id=c>c</b></div>"
    ));
    let pieces = [[0.0, 0.0, 10.0, 40.0], [200.0, 0.0, 10.0, 40.0]];
    assert_eq!(rects(&doc, "#float").len(), 2);
    assert_eq!(rects(&doc, "#float")[1], pieces[1]);
    assert_eq!(
        (rects(&doc, "#c")[0][0], rects(&doc, "#c")[0][1]),
        (210.0, 0.0)
    );
}
