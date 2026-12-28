//! Selections, and typing into elements with `contenteditable`

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::SmolStr;
use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent, UiEventData};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};

fn load(body: &str, script: &str) -> ScriptDocument {
    let html = format!(
        "<!DOCTYPE html><body>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const $ = (selector) => document.querySelector(selector);
        const s = getSelection();
        const where = () => `${{s.anchorNode?.data ?? s.anchorNode?.localName}}:${{s.anchorOffset}} ${{s.focusNode?.data ?? s.focusNode?.localName}}:${{s.focusOffset}}`;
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
    doc.poll(None);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc
}

fn press(doc: &mut ScriptDocument, key: Key, modifiers: Modifiers) {
    let text = match &key {
        Key::Character(text) => Some(SmolStr::from(text.as_str())),
        _ => None,
    };
    for state in [KeyState::Pressed, KeyState::Released] {
        let event = BlitzKeyEvent {
            key: key.clone(),
            code: Code::Unidentified,
            modifiers,
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state,
            text: text.clone(),
        };
        let data = match state {
            KeyState::Pressed => UiEventData::KeyDown(event),
            KeyState::Released => UiEventData::KeyUp(event),
        };
        let timestamp = doc.clock_now();
        doc.handle_ui_event(UiEvent { data, timestamp });
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

fn type_text(doc: &mut ScriptDocument, text: &str) {
    for character in text.chars() {
        press(
            doc,
            Key::Character(character.to_string()),
            Modifiers::empty(),
        );
    }
}

fn eval(doc: &mut ScriptDocument, expression: &str) -> String {
    doc.take_messages();
    doc.eval(&format!("__blitz_send_message(String({expression}))"));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages().remove(0)
}

#[test]
fn selections_follow_the_specification() {
    let mut doc = load(
        "<p>Hello <b>big</b> world</p><p id=q>Second</p>",
        "log(s.rangeCount, s.type, s.isCollapsed, s.anchorNode);
        const [text, , last] = $('p').childNodes;
        s.setBaseAndExtent(last, 3, text, 2);
        log(where(), s.direction, s.type, s.rangeCount);
        const range = s.getRangeAt(0);
        log(range.startContainer === text, range.startOffset, range.endOffset, String(range), String(s));
        text.insertData(0, '>>');
        log(where());
        s.collapseToStart();
        log(where(), s.isCollapsed);
        s.extend($('#q').firstChild, 2);
        log(where(), s.containsNode($('b')), s.containsNode($('#q')), s.containsNode($('#q'), true));
        s.selectAllChildren($('#q'));
        log(where());
        s.modify('move', 'forward', 'character');
        s.modify('move', 'backward', 'character');
        log(where());
        s.modify('extend', 'backward', 'word');
        log(where(), String(s));
        s.removeAllRanges();
        log(s.rangeCount, s.type, s instanceof Selection, s === document.getSelection());
        try { s.getRangeAt(0); } catch (error) { log(error.name); }",
    );
    assert_eq!(
        doc.take_messages(),
        [
            "0 None true ",
            " world:3 Hello :2 backward Range 1",
            "true 2 3 llo big wo llo big wo",
            " world:3 >>Hello :4",
            ">>Hello :4 >>Hello :4 true",
            ">>Hello :4 Second:2 true false true",
            "p:0 p:1",
            "Second:5 Second:5",
            "Second:5 Second:0 Secon",
            "0 None true true",
            "IndexSizeError",
        ]
    );
}

#[test]
fn typing_edits_the_content() {
    let mut doc = load(
        "<div id=e contenteditable><p>Hello</p></div>",
        "const e = $('#e'); e.focus(); s.collapse($('p').firstChild, 5);
        const events = [];
        for (const type of ['beforeinput', 'input']) e.addEventListener(type, (event) => events.push(`${type}/${event.inputType}/${event.data}`));",
    );
    type_text(&mut doc, " w");
    assert_eq!(
        eval(&mut doc, "events.splice(0)"),
        "beforeinput/insertText/ ,input/insertText/ ,beforeinput/insertText/w,input/insertText/w"
    );
    type_text(&mut doc, "orld");
    assert_eq!(eval(&mut doc, "e.innerHTML"), "<p>Hello world</p>");
    press(&mut doc, Key::Named(NamedKey::Enter), Modifiers::empty());
    assert_eq!(
        eval(&mut doc, "e.innerHTML"),
        "<p>Hello world</p><p><br></p>"
    );
    type_text(&mut doc, "Next");
    assert_eq!(
        eval(&mut doc, "e.innerHTML"),
        "<p>Hello world</p><p>Next</p>"
    );
    for _ in 0..2 {
        press(
            &mut doc,
            Key::Named(NamedKey::ArrowLeft),
            Modifiers::empty(),
        );
    }
    press(
        &mut doc,
        Key::Named(NamedKey::Backspace),
        Modifiers::empty(),
    );
    assert_eq!(
        eval(&mut doc, "e.innerHTML"),
        "<p>Hello world</p><p>Nxt</p>"
    );
    press(
        &mut doc,
        Key::Named(NamedKey::Backspace),
        Modifiers::empty(),
    );
    press(
        &mut doc,
        Key::Named(NamedKey::Backspace),
        Modifiers::empty(),
    );
    assert_eq!(eval(&mut doc, "e.innerHTML"), "<p>Hello worldxt</p>");
    press(
        &mut doc,
        Key::Named(NamedKey::Backspace),
        Modifiers::CONTROL,
    );
    assert_eq!(eval(&mut doc, "e.innerHTML"), "<p>Hello xt</p>");
    press(&mut doc, Key::Named(NamedKey::Enter), Modifiers::SHIFT);
    assert_eq!(eval(&mut doc, "e.innerHTML"), "<p>Hello <br>xt</p>");
    press(&mut doc, Key::Character("a".into()), Modifiers::CONTROL);
    press(&mut doc, Key::Named(NamedKey::Delete), Modifiers::empty());
    type_text(&mut doc, "x");
    assert_eq!(eval(&mut doc, "e.textContent"), "x");
}

#[test]
fn scripts_can_take_over() {
    let mut doc = load(
        "<div id=e contenteditable>ab</div>",
        "const e = $('#e'); e.focus(); s.collapse(e.firstChild, 1);
        let ranges;
        e.addEventListener('beforeinput', (event) => {
            const [range] = event.getTargetRanges();
            ranges = `${event.inputType} ${range.startOffset} ${range.endOffset}`;
            event.preventDefault();
        });",
    );
    type_text(&mut doc, "x");
    assert_eq!(eval(&mut doc, "[ranges, e.innerHTML]"), "insertText 1 1,ab");
    press(
        &mut doc,
        Key::Named(NamedKey::Backspace),
        Modifiers::empty(),
    );
    assert_eq!(
        eval(&mut doc, "[ranges, e.innerHTML]"),
        "deleteContentBackward 0 1,ab"
    );
}

#[test]
fn commands() {
    let mut doc = load(
        "<div id=e contenteditable>One two three</div><div id=f>fixed</div>",
        "const e = $('#e'); e.focus(); const text = e.firstChild;
        s.setBaseAndExtent(text, 4, text, 7);
        log(document.execCommand('bold'), e.innerHTML, document.queryCommandState('bold'), String(s));
        log(document.execCommand('bold'), e.innerHTML, document.queryCommandState('bold'));
        s.collapse(e.lastChild, 6);
        document.execCommand('insertText', false, '!');
        log(e.textContent);
        document.execCommand('insertHTML', false, '<i>x</i>');
        log(e.innerHTML.endsWith('three!<i>x</i>'));
        document.execCommand('selectAll');
        document.execCommand('delete');
        log(e.innerHTML);
        e.blur(); s.collapse($('#f').firstChild, 1);
        log(document.execCommand('insertText', false, 'no'), $('#f').textContent);",
    );
    assert_eq!(
        doc.take_messages(),
        [
            "true One <b>two</b> three true two",
            "true One two three false",
            "One two three!",
            "true",
            "<br>",
            "false fixed",
        ]
    );
}
