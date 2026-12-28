//! Pages whose elements are nested so deeply that recursive code could overflow the stack

use blitz_dom::MAX_RENDERED_DEPTH;
use blitz_test_harness::Harness;

/// Builds without optimizations need much more of the stack.
fn with_large_stack(test: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().stack_size(256 << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

fn nested(style: &str, count: usize) -> String {
    let (start, end) = ("<div>".repeat(count), "</div>".repeat(count));
    format!(
        "<!DOCTYPE html><style>body {{ margin: 0 }} div {{ {style} }}</style>{start}<b id=b>x</b>{end}"
    )
}

#[test]
fn the_parser_stops_nesting() {
    with_large_stack(|| {
        let harness = Harness::from_html(&nested("", 5000));
        let doc = harness.base();
        let mut depth = 0;
        let text = doc.query_selector("#b").unwrap().unwrap();
        let mut id = text;
        while let Some(parent) = doc.get_node(id).unwrap().parent {
            depth += 1;
            id = parent;
        }
        assert!((500..MAX_RENDERED_DEPTH).contains(&depth), "{depth}");
        assert_eq!(doc.query_selector_all("div").unwrap().len(), 5000);
        // The text is still shown.
        assert!(doc.get_client_bounding_rect(text).unwrap().width > 0.0);
    });
}

#[test]
fn every_kind_of_layout_copes() {
    for style in [
        "display: flex",
        "display: grid",
        "display: inline-block",
        "display: inline-block; width: 100%",
        "float: left",
        "position: absolute",
        "display: contents",
        "opacity: 0.9; position: relative",
    ] {
        with_large_stack(move || {
            let mut harness = Harness::from_html(&nested(style, 700));
            harness.base_mut().resolve_at_time_origin();
        });
    }
}

#[test]
fn elements_that_are_too_deep_are_hidden() {
    with_large_stack(|| {
        let html = "<!DOCTYPE html><div id=top>x</div>";
        let mut harness = Harness::from_html(html);
        let mut doc = harness.base_mut();
        let top = doc.query_selector("#top").unwrap().unwrap();
        let mut ids = vec![top];
        for _ in 0..MAX_RENDERED_DEPTH {
            let mut mutator = doc.mutate();
            let id = mutator.create_element(blitz_dom::qual_name!("div", html), vec![]);
            mutator.append_children(ids[ids.len() - 1], &[id]);
            ids.push(id);
        }
        doc.resolve_at_time_origin();
        let is_styled = |doc: &blitz_dom::BaseDocument, id| {
            let display = doc.get_node(id).unwrap().display_style();
            display.is_some_and(|display| !display.is_none())
        };
        let deepest = ids[ids.len() - 1];
        assert!(is_styled(&doc, ids[MAX_RENDERED_DEPTH - 10]));
        assert!(!is_styled(&doc, deepest));

        // It is shown when it isn't so deep any more.
        doc.mutate().append_children(top, &[ids[100]]);
        doc.resolve_at_time_origin();
        assert!(is_styled(&doc, deepest));
        // And the other way around
        doc.mutate().append_children(ids[99], &[ids[100]]);
        doc.resolve_at_time_origin();
        assert!(!is_styled(&doc, deepest));
    });
}

#[test]
fn nested_inline_blocks_take_linear_time() {
    // This took longer than the age of the universe when each level was laid out twice.
    with_large_stack(|| {
        Harness::from_html(&nested("display: inline-block", 100));
        Harness::from_html(&nested("display: inline-block; width: 90%", 100));
    });
}
