//! A `max-width` percentage resolves against zero for the min-content
//! contribution, so with `box-sizing: border-box` the content-box limit is
//! smaller than the borders and must be floored at zero.

use blitz_test_harness::Harness;

const GIF: &str = "data:image/gif;base64,R0lGODlhAQABAAAAACw=";

#[test]
fn border_box_max_size_smaller_than_the_border_does_not_go_negative() {
    for style in [
        "max-width:100%;border:3px solid red",
        "max-width:100%;padding:3px;aspect-ratio:1",
        "width:50px;max-width:100%;border:3px solid red",
        "width:4px;height:4px;border:3px solid red",
        "max-height:2px;border:3px solid red",
    ] {
        let harness = Harness::from_html(&format!(
            r#"<table><tr><td><img style="box-sizing:border-box;{style}" src="{GIF}"></td></tr></table>"#
        ));
        let rect = harness.layout_rect("img");
        assert!(
            rect.width >= 6.0 && rect.height >= 6.0,
            "{style}: {rect:?} is smaller than its borders and padding"
        );
    }
}
