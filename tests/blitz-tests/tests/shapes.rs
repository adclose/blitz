//! Lines beside floats with `shape-outside` start where the shape ends at their height.

use blitz_dom::{DocumentConfig, Node};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn boxes(shape: &str) -> Vec<(i32, i32)> {
    let html = format!(
        "<!DOCTYPE html><style>
        body {{ margin: 0 }}
        #lines {{ width: 200px; line-height: 0 }}
        #shape {{ float: left; {shape} }}
        .box {{ display: inline-block; width: 100px; height: 25px }}
        </style><div id=lines><div id=shape></div>
        <span class=box></span><span class=box></span><span class=box></span></div>"
    );
    let config = DocumentConfig {
        viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
        ..Default::default()
    };
    let mut doc = HtmlDocument::from_html(&html, config);
    doc.resolve_at_time_origin();
    let ids = doc.query_selector_all(".box").unwrap();
    let position = |node: &Node| node.absolute_position(0.0, 0.0);
    ids.into_iter()
        .map(|id| position(doc.get_node(id).unwrap()))
        .map(|point| (point.x.round() as i32, point.y.round() as i32))
        .collect()
}

#[test]
fn lines_follow_polygons() {
    let triangle = "width: 100px; height: 100px; shape-outside: ";
    assert_eq!(
        boxes(&format!("{triangle} polygon(0 0, 100px 100px, 0 100px)")),
        [(25, 0), (50, 25), (75, 50)]
    );
    // The margin is around the corners, too.
    assert_eq!(
        boxes(&format!(
            "{triangle} inset(0 60px 50px 0); shape-margin: 10px"
        )),
        [(50, 0), (50, 25), (50, 50)]
    );
}

#[test]
fn lines_follow_round_corners() {
    let circle = "width: 100px; height: 100px; border-radius: 50%; shape-outside: border-box";
    assert_eq!(boxes(circle), [(93, 0), (100, 25), (100, 50)]);
}

/// It has to end if there never is enough space beside a very high float.
#[test]
fn lines_go_below_huge_floats() {
    let wide = "width: 150px; height: 30000000px; shape-outside: inset(0)";
    assert_eq!(boxes(wide)[0], (0, 30000000));
}
