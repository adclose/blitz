//! Dragging the corner of a box with `resize` changes its size.

use blitz_dom::{DocumentConfig, EventDriver, NoopEventHandler};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, Point, PointerCoords,
    PointerDetails, UiEvent, UiEventData,
};
use blitz_traits::shell::{ColorScheme, Viewport};

use std::sync::Arc;

fn pointer_event(x: f32, y: f32, buttons: MouseEventButtons) -> BlitzPointerEvent {
    BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button: MouseEventButton::Main,
        buttons,
        mods: Default::default(),
        details: PointerDetails::default(),
        element: Point::default(),
        active_pointers: Default::default(),
    }
}

fn drag(doc: &mut HtmlDocument, from: (f32, f32), to: (f32, f32)) {
    let mut driver = EventDriver::new(doc, NoopEventHandler);
    driver.handle_ui_event(UiEvent::untimed(UiEventData::PointerDown(pointer_event(
        from.0,
        from.1,
        MouseEventButtons::Primary,
    ))));
    driver.handle_ui_event(UiEvent::untimed(UiEventData::PointerMove(pointer_event(
        to.0,
        to.1,
        MouseEventButtons::Primary,
    ))));
    driver.handle_ui_event(UiEvent::untimed(UiEventData::PointerUp(pointer_event(
        to.0,
        to.1,
        MouseEventButtons::None,
    ))));
}

fn size_after_drag(style: &str, by: (f32, f32)) -> (f32, f32) {
    let html = format!(
        "<body style='margin: 0'><textarea id=box style='width: 100px; height: 60px; {style}'>"
    );
    let mut doc = HtmlDocument::from_html(
        &html,
        DocumentConfig {
            viewport: Some(Viewport::new(400, 400, 1.0, ColorScheme::Light)),
            html_parser_provider: Some(Arc::new(HtmlProvider) as _),
            ..Default::default()
        },
    );
    doc.resolve_at_time_origin();
    let id = doc.query_selector("#box").unwrap().unwrap();
    let size = doc.get_node(id).unwrap().final_layout().size;
    let from = (size.width - 5.0, size.height - 5.0);
    drag(&mut doc, from, (from.0 + by.0, from.1 + by.1));
    doc.resolve_at_time_origin();
    let new = doc.get_node(id).unwrap().final_layout().size;
    (new.width - size.width, new.height - size.height)
}

#[test]
fn corners_change_the_size() {
    assert_eq!(size_after_drag("", (40.0, 25.0)), (40.0, 25.0));
    assert_eq!(size_after_drag("", (-20.0, -10.0)), (-20.0, -10.0));
    let border_box = "box-sizing: border-box; padding: 7px";
    assert_eq!(size_after_drag(border_box, (40.0, 25.0)), (40.0, 25.0));
}

#[test]
fn only_the_given_axes_are_resizable() {
    assert_eq!(size_after_drag("resize: none", (40.0, 25.0)), (0.0, 0.0));
    let horizontal = "resize: horizontal";
    assert_eq!(size_after_drag(horizontal, (40.0, 25.0)), (40.0, 0.0));
    let vertical = "resize: vertical; max-height: 70px";
    assert_eq!(size_after_drag(vertical, (40.0, 25.0)), (0.0, 10.0));
}
