//! Which box is on top, for out-of-flow boxes inside of stacking contexts

use blitz_dom::DocumentConfig;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>body {{ margin: 0 }} .fixed {{ position: fixed }}</style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const top = (x, y) => document.elementFromPoint(x, y)?.id;
        {script}
        </script>"
    );
    let config = DocumentConfig {
        viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(&html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

/// The backdrop is below the dialog, but above the page.
#[test]
fn a_backdrop_is_part_of_its_dialog() {
    let messages = run(
        "<div id=button style='position: relative; width: 50px; height: 50px'></div>
        <div id=dialog class=fixed style='inset: 0; z-index: 9'>
          <div id=backdrop class=fixed style='inset: 0; z-index: -1'></div>
          <div id=content style='position: relative; margin: 100px; width: 50px; height: 50px'></div>
        </div>",
        "dialog.style.pointerEvents = 'none';
        backdrop.style.pointerEvents = content.style.pointerEvents = 'auto';
        log(top(10, 10), top(120, 120));
        dialog.style.position = 'static';
        log(top(10, 10));
        dialog.style.position = 'fixed';
        log(top(10, 10));
        backdrop.remove();
        log(top(10, 10));",
    );
    assert_eq!(
        messages,
        ["backdrop content", "button", "backdrop", "button"]
    );
}

/// A box that is fixed to the window isn't clipped or scrolled by the one that paints it.
#[test]
fn fixed_boxes_escape_scrolled_ones() {
    let messages = run(
        "<div id=list style='position: absolute; z-index: 1; width: 100px; height: 100px; overflow: auto'>
          <div style='height: 500px'></div>
          <div id=menu class=fixed style='left: 200px; top: 200px; width: 50px; height: 50px; z-index: 2'></div>
          <div id=tip class=fixed style='left: 300px; top: 200px; width: 50px; height: 50px'></div>
        </div>
        <div id=page style='position: relative; height: 600px'></div>",
        "list.scrollTop = 70;
        log(top(210, 210), top(240, 240), top(260, 210), top(310, 210), top(310, 130));",
    );
    assert_eq!(messages, ["menu menu page tip page"]);
}
