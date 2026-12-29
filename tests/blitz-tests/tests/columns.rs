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

#[test]
fn columns_start_where_it_is_not_avoided() {
    let line = "margin: 0; height: 20px";
    let doc = page(&format!(
        "<div style='{TWO_COLUMNS}; column-fill: auto; height: 60px'>
            <p style='{line}'></p><p style='{line}'></p>
            <h3 id=heading style='{line}; break-after: avoid'></h3><p id=text style='{line}'></p>
        </div>"
    ));
    assert_eq!(rects(&doc, "#heading"), [[200.0, 0.0, 200.0, 20.0]]);
    assert_eq!(rects(&doc, "#text"), [[200.0, 20.0, 200.0, 20.0]]);

    // It is no use if nothing else is left, or for a box that is too high.
    let doc = page(&format!(
        "<div style='{TWO_COLUMNS}; column-fill: auto; height: 40px'>
            <p id=first style='{line}'></p>
            <div id=box style='break-inside: avoid'>a<br>b<br>c</div>
        </div>"
    ));
    assert_eq!(rects(&doc, "#first"), [[0.0, 0.0, 200.0, 20.0]]);
    let pieces = [[200.0, 0.0, 200.0, 40.0], [400.0, 0.0, 200.0, 20.0]];
    assert_eq!(rects(&doc, "#box"), pieces);
}

#[test]
fn tables_are_divided_between_rows() {
    let row = |id: &str| format!("<tr id={id}><td id={id}1>a<td id={id}2>b");
    let doc = page(&format!(
        "<style>td {{ padding: 0 }}</style><div style='{TWO_COLUMNS}'>
            <table id=table style='border-spacing: 0; width: 100%'>
                {}{}{}{}</table></div>",
        row("a"),
        row("b"),
        row("c"),
        row("d"),
    ));
    let pieces = [[0.0, 0.0, 200.0, 40.0], [200.0, 0.0, 200.0, 40.0]];
    assert_eq!(rects(&doc, "#table"), pieces);
    assert_eq!(rects(&doc, "#b1")[0][..2], [0.0, 20.0]);
    assert_eq!(rects(&doc, "#c1")[0][..2], [200.0, 0.0]);
    assert_eq!(rects(&doc, "#d2")[0][1], 20.0);
}

#[test]
fn flex_boxes_and_grids_are_divided() {
    let item = "height: 20px";
    for display in [
        "flex; flex-wrap: wrap",
        "grid; grid-template-columns: 1fr 1fr",
    ] {
        let doc = page(&format!(
            "<style>i {{ width: 50%; box-sizing: border-box }} i {{ {item} }}
            [style*=grid] i {{ width: auto }}</style><div style='{TWO_COLUMNS}'>
            <div id=box style='display: {display}'>
            <i>a</i><i>a</i><i>a</i><i id=b>b</i><i id=c>c</i><i id=d>d</i></div></div>"
        ));
        let pieces = [[0.0, 0.0, 200.0, 40.0], [200.0, 0.0, 200.0, 20.0]];
        assert_eq!(rects(&doc, "#box"), pieces, "{display}");
        assert_eq!(rects(&doc, "#b"), [[100.0, 20.0, 100.0, 20.0]]);
        assert_eq!(rects(&doc, "#c"), [[200.0, 0.0, 100.0, 20.0]]);
        assert_eq!(rects(&doc, "#d"), [[300.0, 0.0, 100.0, 20.0]]);
    }
}

#[test]
fn positioned_boxes_move_with_the_columns() {
    let doc = page(&format!(
        "<div style='{TWO_COLUMNS}; column-fill: auto; height: 60px'>
            <div style='position: relative; height: 100px'>
                <b id=in-second style='position: absolute; top: 70px; height: 10px; width: 9px'></b>
                <b id=long style='position: absolute; top: 40px; height: 100px; width: 9px'></b>
            </div></div>"
    ));
    assert_eq!(rects(&doc, "#in-second"), [[200.0, 10.0, 9.0, 10.0]]);
    let pieces = [
        [0.0, 40.0, 9.0, 20.0],
        [200.0, 0.0, 9.0, 60.0],
        [400.0, 0.0, 9.0, 20.0],
    ];
    assert_eq!(rects(&doc, "#long"), pieces);
}

#[test]
fn text_can_end_with_the_column_and_its_box_in_the_next() {
    let doc = page(&format!(
        "<div style='{TWO_COLUMNS}; column-fill: auto; height: 40px'>
            <div id=box style='height: 60px'>a<br>b</div></div>"
    ));
    let pieces = [[0.0, 0.0, 200.0, 40.0], [200.0, 0.0, 200.0, 20.0]];
    assert_eq!(rects(&doc, "#box"), pieces);
}
