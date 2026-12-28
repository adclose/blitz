//! Pseudo-classes that depend on the values of form controls.

use blitz_dom::QualName;
use blitz_test_harness::Harness;
use markup5ever::{LocalName, ns};

/// The ids of the elements that match `selector`, in document order.
fn ids(harness: &Harness<impl blitz_dom::Document>, selector: &str) -> String {
    let ids: Vec<String> = harness
        .query_all(selector)
        .into_iter()
        .filter_map(|id| {
            let doc = harness.base();
            let element = doc.get_node(id)?.element_data()?;
            Some(element.attr(LocalName::from("id"))?.to_string())
        })
        .collect();
    ids.join(" ")
}

#[test]
fn validity_follows_the_attributes() {
    for (control, is_valid) in [
        ("<input id=x>", true),
        ("<input id=x required>", false),
        ("<input id=x required value=a>", true),
        ("<input id=x required type=checkbox>", false),
        ("<input id=x required type=checkbox checked>", true),
        ("<input id=x type=email value=a@b.example>", true),
        ("<input id=x type=email value=a@-b>", false),
        ("<input id=x type=email multiple value='a@b, c@d'>", true),
        ("<input id=x type=url value=example.org>", false),
        ("<input id=x type=url value=https://example.org>", true),
        ("<input id=x pattern='[a-z]|[0-9]+' value=12>", true),
        ("<input id=x pattern='[a-z]|[0-9]+' value=12a>", false),
        ("<input id=x pattern='a)(b' value=12a>", true),
        // This value is dropped, so the input is empty.
        ("<input id=x type=number value=a>", true),
        ("<input id=x type=number min=2 value=1>", false),
        ("<input id=x type=number min=0 step=0.1 value=0.3>", true),
        ("<input id=x type=number min=0 step=0.1 value=0.35>", false),
        (
            "<input id=x type=date max=2026-01-01 value=2026-01-02>",
            false,
        ),
        ("<input id=x maxlength=1 value=long>", true),
        (
            "<select id=x required><option value=''>Pick</select>",
            false,
        ),
        (
            "<select id=x required><option value=''>Pick<option selected>a</select>",
            true,
        ),
    ] {
        let harness = Harness::from_html(control);
        let expected = if is_valid { ["x", ""] } else { ["", "x"] };
        let actual = [ids(&harness, ":valid"), ids(&harness, ":invalid")];
        assert_eq!(actual, expected, "{control}");
    }
    for control in [
        "<input id=x required disabled>",
        "<input id=x required readonly>",
        "<input id=x required type=hidden>",
    ] {
        let harness = Harness::from_html(control);
        assert_eq!(ids(&harness, ":valid, :invalid"), "", "{control}");
    }
}

#[test]
fn typing_updates_the_control_and_its_groups() {
    let mut harness = Harness::from_html(
        "<style>:invalid { width: 50px } :user-invalid { height: 70px }</style>
        <form id=form><fieldset id=set>
            <input id=name placeholder=Name required minlength=3>
        </fieldset><input id=other></form>",
    );
    assert_eq!(ids(&harness, ":invalid"), "form set name");
    assert_eq!(ids(&harness, ":placeholder-shown"), "name");
    assert_eq!(ids(&harness, ":user-invalid"), "");
    assert_eq!(harness.layout_rect("#name").width, 58.0);

    harness.click("#name");
    harness.type_text("ab");
    harness.pump();
    assert_eq!(ids(&harness, ":placeholder-shown"), "");
    assert_eq!(ids(&harness, ":invalid"), "form set name");

    // Only once the user has moved on
    harness.click("#other");
    harness.pump();
    assert_eq!(ids(&harness, ":user-invalid"), "name");

    harness.click("#name");
    harness.type_text("c");
    harness.pump();
    assert_eq!(ids(&harness, ":invalid"), "");
    assert_eq!(ids(&harness, ":user-valid"), "name");
    assert_ne!(harness.layout_rect("#name").width, 58.0);

    let form = harness.node("#form");
    harness.base_mut().reset_form(form);
    harness.pump();
    assert_eq!(ids(&harness, ":invalid"), "form set name");
    assert_eq!(ids(&harness, ":user-invalid, :user-valid"), "");

    let name = harness.node("#name");
    harness.base_mut().mutate().remove_and_drop_node(name);
    assert_eq!(ids(&harness, ":invalid"), "");
}

#[test]
fn radio_buttons_are_validated_as_a_group() {
    let mut harness = Harness::from_html(
        "<input type=radio name=g id=a required><input type=radio name=g id=b>
        <input type=radio name=h id=c>",
    );
    assert_eq!(ids(&harness, ":invalid"), "a b");
    harness.click("#b");
    harness.pump();
    assert_eq!(ids(&harness, ":invalid"), "");
}

#[test]
fn ranges_languages_and_targets() {
    let mut harness = Harness::from_html(
        "<body lang=en-GB><input id=in type=number min=1 max=3 value=2>
        <input id=out type=number max=3 value=4><input id=none type=number value=4>
        <p id=fr lang=fr></p><x-y id=custom></x-y>",
    );
    assert_eq!(ids(&harness, ":in-range"), "in");
    assert_eq!(ids(&harness, ":out-of-range"), "out");
    assert_eq!(ids(&harness, "input:lang(en)"), "in out none");
    assert_eq!(ids(&harness, ":lang(fr)"), "fr");
    assert_eq!(ids(&harness, ":not(:defined)"), "custom");

    harness.base_mut().scroll_to_fragment("fr");
    assert_eq!(ids(&harness, ":target"), "fr");
    harness.base_mut().scroll_to_fragment("");
    assert_eq!(ids(&harness, ":target"), "");

    let max = QualName::new(None, ns!(), LocalName::from("max"));
    let input = harness.node("#out");
    harness.base_mut().mutate().set_attribute(input, max, "5");
    assert_eq!(ids(&harness, ":in-range"), "in out");
}
