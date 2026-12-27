//! `<input type="range">` follows the pointer and the keyboard.

use blitz_dom::{Document, EventDriver, EventHandler, NodeId};
use blitz_test_harness::{Harness, key_event, mouse_pointer_event};
use blitz_traits::events::{DomEvent, DomEventData, EventState, KeyState, UiEvent, UiEventData};
use keyboard_types::{Key, Modifiers, NamedKey};
use std::cell::RefCell;
use std::rc::Rc;

/// The thumb has a radius of 8px, so its center moves along 100px from x = 8.
const STYLE: &str = "<style>body { margin: 0 } input { width: 116px; margin: 0 }</style>";

fn range(attrs: &str) -> Harness {
    Harness::from_html(&format!(
        "{STYLE}<form><input id='range' type='range' {attrs}></form>"
    ))
}

fn value(harness: &Harness) -> f64 {
    let node = harness.node("#range");
    let doc = harness.base();
    let element = doc.get_node(node).unwrap().element_data().unwrap();
    element.range_input_value().unwrap()
}

/// Dispatches the events and returns the resulting clicks and form events.
fn dispatch(harness: &mut Harness, events: &[UiEventData]) -> Vec<String> {
    #[derive(Clone, Default)]
    struct Recorder(Rc<RefCell<Vec<String>>>);

    impl EventHandler for Recorder {
        fn handle_event(
            &mut self,
            _chain: &[NodeId],
            event: &mut DomEvent,
            _doc: &mut dyn Document,
            _event_state: &mut EventState,
        ) {
            let entry = match &event.data {
                DomEventData::Input(data) => format!("input {}", data.value),
                DomEventData::Change(data) => format!("change {}", data.value),
                DomEventData::Click(_) => "click".to_string(),
                _ => return,
            };
            self.0.borrow_mut().push(entry);
        }
    }

    let recorder = Recorder::default();
    {
        let mut doc = harness.base_mut();
        let mut driver = EventDriver::new(&mut *doc, recorder.clone());
        for event in events {
            driver.handle_ui_event(UiEvent::untimed(event.clone()));
        }
    }
    harness.pump();
    recorder.0.take()
}

fn down(x: f32) -> UiEventData {
    UiEventData::PointerDown(mouse_pointer_event(x, 8.0))
}

fn move_to(x: f32, y: f32) -> UiEventData {
    UiEventData::PointerMove(mouse_pointer_event(x, y))
}

fn up(x: f32, y: f32) -> UiEventData {
    UiEventData::PointerUp(mouse_pointer_event(x, y))
}

fn key(key: NamedKey) -> UiEventData {
    UiEventData::KeyDown(key_event(
        Key::Named(key),
        KeyState::Pressed,
        Modifiers::empty(),
    ))
}

#[test]
fn dragging_moves_the_thumb() {
    let mut harness = range("");
    assert_eq!(value(&harness), 50.0);

    // The thumb jumps to the pointer as soon as the button is pressed.
    assert_eq!(dispatch(&mut harness, &[down(28.0)]), ["input 20"]);
    assert_eq!(harness.focused(), Some(harness.node("#range")));

    // It keeps following the pointer outside of the element, up to its limits.
    assert_eq!(
        dispatch(
            &mut harness,
            &[
                move_to(38.0, 8.0),
                move_to(38.2, 300.0),
                move_to(700.0, 8.0)
            ]
        ),
        ["input 30", "input 100"]
    );
    assert_eq!(
        dispatch(&mut harness, &[up(48.0, 8.0)]),
        ["change 100", "click"]
    );
    assert_eq!(dispatch(&mut harness, &[move_to(60.0, 8.0)]), [""; 0]);
    assert_eq!(value(&harness), 100.0);
}

#[test]
fn change_is_only_fired_for_a_different_value() {
    let mut harness = range("");
    assert_eq!(
        dispatch(
            &mut harness,
            &[down(28.0), move_to(58.0, 8.0), up(58.0, 8.0)]
        ),
        ["input 20", "input 50", "click"]
    );
}

#[test]
fn steps_and_direction() {
    let mut harness = range("min=0 max=1 step=0.1");
    assert_eq!(dispatch(&mut harness, &[down(41.0)]), ["input 0.3"]);

    let mut harness = range("dir=rtl");
    assert_eq!(dispatch(&mut harness, &[down(28.0)]), ["input 80"]);
    assert_eq!(
        dispatch(&mut harness, &[up(28.0, 8.0), key(NamedKey::ArrowRight)]),
        ["change 80", "click", "input 79", "change 79"]
    );
}

#[test]
fn keys_change_the_value() {
    let mut harness = range("min=0 max=50 value=20 step=2 autofocus");
    let presses = [
        (NamedKey::ArrowRight, "22"),
        (NamedKey::ArrowUp, "24"),
        (NamedKey::ArrowLeft, "22"),
        (NamedKey::ArrowDown, "20"),
        (NamedKey::PageUp, "26"),
        (NamedKey::PageDown, "22"),
        (NamedKey::End, "50"),
        (NamedKey::Home, "0"),
    ];
    for (named, expected) in presses {
        assert_eq!(
            dispatch(&mut harness, &[key(named)]),
            [format!("input {expected}"), format!("change {expected}")],
            "{named:?}"
        );
    }
    // Already at the minimum
    assert_eq!(dispatch(&mut harness, &[key(NamedKey::ArrowLeft)]), [""; 0]);
}

#[test]
fn disabled_and_reset() {
    let mut harness = range("disabled");
    assert_eq!(dispatch(&mut harness, &[down(28.0)]), [""; 0]);
    assert_eq!(value(&harness), 50.0);

    let mut harness = range("value=10");
    dispatch(&mut harness, &[down(28.0), up(28.0, 8.0)]);
    assert_eq!(value(&harness), 20.0);
    let form = harness.node("form");
    harness.base_mut().reset_form(form);
    assert_eq!(value(&harness), 10.0);
}
