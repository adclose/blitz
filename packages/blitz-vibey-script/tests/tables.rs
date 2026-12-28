//! Borders of tables that collapse, and the sizes of form controls

use blitz_dom::DocumentConfig;
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_vibey_script::ScriptDocument;

fn run(body: &str, script: &str) -> Vec<String> {
    let html = format!(
        "<!DOCTYPE html><style>
        body {{ margin: 0 }}
        table {{ border-collapse: collapse }}
        td {{ padding: 0; width: 20px; height: 10px }}
        </style>{body}<script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        const box = (id) => {{
            const {{ x, y, width, height }} = document.getElementById(id).getBoundingClientRect();
            return [x, y, width, height].join(' ');
        }};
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

/// Everyone has one half of a border.
#[test]
fn cells_share_their_borders() {
    let messages = run(
        "<style>td { border: 4px solid }</style>
        <table id=table><tr><td id=a><td id=b><tr><td id=c><td id=d></table>",
        "log(box('table')); log(box('a')); log(box('d'));
        b.style.borderLeft = '10px solid red';
        log(box('table')); log(box('a')); log(box('b'));
        a.style.borderRight = 'hidden';
        log(box('table'));",
    );
    assert_eq!(
        messages,
        [
            "0 0 52 32",
            "2 2 24 14",
            "26 16 24 14",
            // The first row is wider, and the whole column with it.
            "0 0 58 32",
            "2 2 27 14",
            "29 2 27 14",
            "0 0 52 32",
        ]
    );
}

/// The borders of rows, groups, columns and the table count as well.
#[test]
fn all_parts_of_a_table_have_borders() {
    let messages = run(
        "<table id=table><colgroup><col id=column><col></colgroup>
        <thead id=head><tr><td id=a><td></thead><tbody><tr id=row><td id=b><td></tbody></table>",
        "log(box('table'));
        row.style.borderBottom = '6px solid';
        log(box('table'), '|', box('b'));
        head.style.borderBottom = '2px solid';
        log(box('table'), '|', box('b'));
        column.style.borderLeft = '8px solid';
        log(box('table'), '|', box('b'));
        table.style.border = '10px solid';
        log(box('table'), '|', box('b'));",
    );
    assert_eq!(
        messages,
        [
            "0 0 40 20",
            "0 0 40 26 | 0 10 20 13",
            "0 0 40 28 | 0 11 20 14",
            "0 0 48 28 | 4 11 24 14",
            "0 0 60 42 | 5 21 25 16",
        ]
    );
}

#[test]
fn cells_do_not_span_other_groups() {
    let messages = run(
        "<table id=table><tbody><tr><td id=a rowspan=9><td><tr><td><tbody><tr><td id=b><td></table>
        <table><tr><td id=c rowspan=0><td><tr><td><tr><td></table>",
        "log(box('table')); log(box('a')); log(box('b')); log(c.offsetHeight);",
    );
    assert_eq!(messages, ["0 0 40 30", "0 0 20 20", "0 20 20 10", "30"]);
}

/// A field without a width isn't narrower in a narrow place, unless it has one in percent.
#[test]
fn text_fields_keep_their_width() {
    let messages = run(
        "<div style='width: 10px'><input id=a></div>
        <div style='width: min-content'><input id=b></div>
        <div style='width: min-content'><input id=c style='width: 100%'></div>
        <input id=d size=1><textarea id=e></textarea>",
        "log(a.offsetWidth > 100, a.offsetWidth === b.offsetWidth, c.offsetWidth < 20,
            d.offsetWidth < a.offsetWidth / 2, e.offsetWidth > 100);
        const style = getComputedStyle(a);
        log(style.fontSize, style.borderTopStyle, style.paddingLeft);",
    );
    assert_eq!(
        messages,
        ["true true true true true", "13.3333px inset 2px"]
    );
}

/// What isn't in a cell gets an anonymous one.
#[test]
fn content_of_a_table_does_not_need_cells() {
    let messages = run(
        "<style>.table { display: table } .cell { display: table-cell; width: 20px; height: 10px }
        .block { width: 30px; height: 15px } .row { display: table-row }</style>
        <div class=table id=a><div class=block id=b></div><div class=block></div></div>
        <div class=table id=c><div class=block id=d></div><div class=cell id=e></div> <!-- -->
          <div class=cell id=f></div></div>
        <div class=table id=g><div class=row><div class=cell></div><div class=block id=h></div></div></div>
        <div class=table id=i>Words</div>",
        "for (const id of ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h']) log(id, box(id));
        log(i.offsetWidth > 20 && i.offsetWidth < 100, i.offsetHeight > 10);
        d.remove();
        log(box('c'));
        b.style.display = 'none';
        log(box('a'));",
    );
    assert_eq!(
        messages,
        [
            "a 0 0 30 30",
            "b 0 0 30 15",
            "c 0 30 70 15",
            "d 0 30 30 15",
            "e 30 30 20 15",
            "f 50 30 20 15",
            "g 0 45 50 15",
            "h 20 45 30 15",
            "true true",
            "0 30 40 10",
            "0 0 30 15",
        ]
    );
}

/// Neighboring cells without a table share an anonymous one.
#[test]
fn cells_do_not_need_a_table() {
    let messages = run(
        "<style>.cell { display: table-cell; width: 20px; height: 10px }</style>
        <div id=a><div class=cell id=b></div> <div class=cell id=c></div><p style='margin: 0; height: 5px'></p>
          <span class=cell id=d></span></div>
        <div id=e>text<div style='display: table-row'><div class=cell id=f></div></div></div>",
        "for (const id of ['a', 'b', 'c', 'd']) log(id, box(id));
        log(f.getBoundingClientRect().y > e.getBoundingClientRect().y);
        c.style.height = '30px';
        log(box('b'));",
    );
    assert_eq!(
        messages,
        [
            "a 0 0 800 25",
            "b 0 0 20 10",
            "c 20 0 20 10",
            "d 0 15 20 10",
            "true",
            "0 0 20 30",
        ]
    );
}
