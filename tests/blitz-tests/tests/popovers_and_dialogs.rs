//! Opening and closing of popovers and dialogs by the user.

use blitz_dom::Document;
use blitz_test_harness::Harness;
use keyboard_types::{Key, NamedKey};

fn is_open(harness: &Harness<impl Document>, id: &str) -> bool {
    harness.base().is_popover_open(harness.node(id))
}

#[test]
fn popovers_close_by_a_click_elsewhere() {
    let mut harness = Harness::from_html(
        "<button id=a popovertarget=p>a</button><button id=b popovertarget=m>b</button>
        <p id=text style='margin-top:300px'>text</p>
        <div id=p popover style='width:100px;height:100px'><button id=in popovertarget=q>in</button></div>
        <div id=q popover style='inset:200px auto auto 300px'>q</div>
        <div id=m popover=manual style='inset:200px auto auto 0'>m</div>",
    );
    harness.click("#a");
    harness.click("#in");
    // `q` was opened from within `p`, which stays open.
    assert!(is_open(&harness, "#p") && is_open(&harness, "#q"));
    harness.click("#q");
    assert!(is_open(&harness, "#p") && is_open(&harness, "#q"));
    harness.click("#p");
    assert!(is_open(&harness, "#p") && !is_open(&harness, "#q"));

    // Its own button closes it, rather than closing and opening it again.
    harness.click("#a");
    assert!(!is_open(&harness, "#p"));

    harness.click("#a");
    harness.click("#b");
    assert!(!is_open(&harness, "#p") && is_open(&harness, "#m"));
    harness.click("#text");
    assert!(is_open(&harness, "#m"));

    harness.click("#a");
    harness.press(Key::Named(NamedKey::Escape));
    assert!(!is_open(&harness, "#p") && is_open(&harness, "#m"));
}

#[test]
fn modal_dialogs_block_the_rest_of_the_page() {
    let mut harness = Harness::from_html(
        "<input id=outside><button id=open commandfor=d command=show-modal>open</button>
        <dialog id=d><form method=dialog><input id=x><button id=ok value=yes>ok</button></form></dialog>",
    );
    harness.click("#open");
    harness.pump();
    let dialog = harness.node("#d");
    assert!(harness.base().is_modal(dialog));
    assert_eq!(harness.focused(), Some(harness.node("#x")));
    // In the middle of the window, above a backdrop
    let (x, y) = harness.center_of("#d");
    assert!(
        (x - 400.0).abs() < 1.0 && (y - 300.0).abs() < 1.0,
        "{x} {y}"
    );
    assert!(harness.base().backdrop_color(dialog).is_some());

    harness.click("#outside");
    assert_ne!(harness.focused(), Some(harness.node("#outside")));
    for _ in 0..3 {
        harness.press(Key::Named(NamedKey::Tab));
        assert_ne!(harness.focused(), Some(harness.node("#outside")));
    }

    harness.click("#ok");
    assert!(!harness.base().is_modal(dialog));
    assert_eq!(harness.base().dialog_return_value(dialog), "yes");
    assert_eq!(harness.query("dialog[open]"), None);

    harness.click("#open");
    harness.press(Key::Named(NamedKey::Escape));
    assert_eq!(harness.query("dialog[open]"), None);
    harness.click("#outside");
    assert_eq!(harness.focused(), Some(harness.node("#outside")));
}
