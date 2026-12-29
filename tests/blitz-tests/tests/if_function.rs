//! `if()` in style sheets.

use blitz_dom::{BaseDocument, DocumentConfig};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

fn width(doc: &BaseDocument) -> f64 {
    let id = doc.query_selector("#box").unwrap().unwrap();
    doc.get_client_bounding_rect(id).unwrap().width
}

fn page(style: &str) -> HtmlDocument {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(400, 300, 1.0, ColorScheme::Light)),
        ..DocumentConfig::default()
    };
    let html = format!(
        "<!doctype html><style>
            @property --n {{ syntax: '<number>'; inherits: true; initial-value: 1 }}
            body {{ --outer: a }} #box {{ width: 5px; {style} }}
        </style><div id=box data-n=3></div>"
    );
    let mut doc = HtmlDocument::from_html(&html, config);
    doc.as_mut().resolve_at_frame_time();
    doc
}

#[track_caller]
fn check(style: &str, expected: f64) {
    assert_eq!(width(&page(style)), expected, "{style}");
}

#[test]
fn conditions_about_the_style() {
    check("--x: 3; width: if(style(--x: 3): 10px; else: 20px)", 10.0);
    check("--x: 4; width: if(style(--x: 3): 10px; else: 20px)", 20.0);
    check(
        "width: if(style(--outer: a) and (not style(--x)): 10px)",
        10.0,
    );
    check("--n: calc(1 + 2); width: if(style(--n: 3): 10px)", 10.0);
    check(
        "--n: 7; width: if(style(2 < --n <= 7): 10px; else: 20px)",
        10.0,
    );
    check(
        "--y: var(--x); --x: 1; width: if(style(--y: 1): var(--w); else: 20px); --w: 11px",
        11.0,
    );
    check(
        "width: calc(1px + if(style(--x): 1px; style(--n: 1): 2px; else: 3px))",
        3.0,
    );
}

#[test]
fn conditions_about_the_browser() {
    check("width: if(supports(display: grid): 10px; else: 20px)", 10.0);
    check(
        "width: if(supports(selector(a >> b)): 10px; else: 20px)",
        20.0,
    );

    let mut doc = page("width: if(media(width > 300px): 10px; else: 20px)");
    assert_eq!(width(&doc), 10.0);
    doc.set_viewport(Viewport::new(200, 300, 1.0, ColorScheme::Light));
    doc.as_mut().resolve_at_frame_time();
    assert_eq!(width(&doc), 20.0);
}

#[test]
fn without_a_value() {
    // Not one of the conditions is true, so the declaration is invalid when it is used.
    check("width: if(style(--x): 10px)", 384.0);
    // It depends on itself.
    check(
        "--x: if(style(--x): 1; else: 2); width: if(style(--x: 2): 10px; else: 20px)",
        20.0,
    );
    // These are never valid.
    check("width: if(style(--x) 10px)", 5.0);
    check("width: if()", 5.0);
}
