//! `IntersectionObserver`: which elements are visible

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// Runs `script` and then frames (in virtual time) until it calls `done`. The viewport is 400 x 300.
fn run(script: &str) -> String {
    let html = format!(
        r#"<html><head><style>
            body {{ margin: 0; height: 2000px }}
            #box {{ position: absolute; top: 500px; width: 100px; height: 100px }}
            #scroller {{ width: 200px; height: 100px; overflow: auto; border: 5px solid }}
            #inner {{ margin-top: 300px; width: 50px; height: 50px }}
            #tail {{ height: 300px }}
        </style></head><body>
        <div id="box"></div>
        <div id="scroller"><div id="inner"></div><div id="tail"></div></div>
        <script>
            const box = document.getElementById("box");
            const scroller = document.getElementById("scroller");
            const inner = document.getElementById("inner");
            const done = (value) => __blitz_send_message(String(value));
            const wait = (time = 50) => new Promise((resolve) => setTimeout(resolve, time));
            const log = [];
            const show = (r) => r && [r.x, r.y, r.width, r.height].join(" ");
            const note = (entries) => {{
                for (const it of entries) log.push(it.target.id + " " + it.isIntersecting + " " + it.intersectionRatio);
            }};
            (async () => {{ {script} }})().catch((error) => done("error: " + error));
        </script></body></html>"#
    );
    let config = DocumentConfig {
        viewport: Some(blitz_traits::shell::Viewport::new(
            400,
            300,
            1.0,
            blitz_traits::shell::ColorScheme::Light,
        )),
        ..Default::default()
    };
    let mut doc = ScriptDocument::from_html(&html, config).with_virtual_time();
    doc.execute_scripts();
    for _ in 0..2000 {
        let now = doc.clock_now();
        doc.inner_mut().resolve_frame(now);
        doc.poll(None);
        assert_eq!(doc.take_js_errors(), Vec::<String>::new());
        if let Some(message) = doc.take_messages().pop() {
            return message;
        }
        let Some(deadline) = doc.next_deadline() else {
            break;
        };
        doc.advance_clock_to(deadline);
    }
    panic!("the script did not finish");
}

#[test]
fn reports_at_first_and_when_scrolling_past_thresholds() {
    let out = run(r#"
        const observer = new IntersectionObserver(note, { threshold: [1, 0, 0.5] });
        observer.observe(box);
        await wait();
        for (const y of [100, 200, 220, 260, 270, 300, 700]) {
            scrollTo(0, y);
            await wait();
        }
        done(log.join(";"));
    "#);
    // Touching the edge counts, and 220 to 260 passes the threshold of 0.5.
    let expected = "box false 0;box true 0;box true 0.6;box true 1;box false 0";
    assert_eq!(out, expected);
}

#[test]
fn entries_describe_the_rectangles() {
    let out = run(r#"
        new IntersectionObserver(([entry], self) => {
            done([self instanceof IntersectionObserver, entry instanceof IntersectionObserverEntry,
                  entry.time >= 0, show(entry.boundingClientRect), show(entry.intersectionRect),
                  show(entry.rootBounds)].join("|"));
        }, { rootMargin: "10% 20px 250px" }).observe(box);
    "#);
    assert_eq!(
        out,
        "true|true|true|0 500 100 100|0 500 100 50|-20 -30 440 580"
    );
}

#[test]
fn scroll_containers_hide_what_is_scrolled_away() {
    let out = run(r#"
        new IntersectionObserver(note).observe(inner);
        await wait();
        scroller.scrollTop = 250;
        await wait();
        scroller.scrollTop = 0;
        await wait();
        // It is hidden by the container whatever the margin of the root is.
        new IntersectionObserver(note, { rootMargin: "1000px" }).observe(inner);
        await wait();
        scroller.scrollTop = 150;
        new IntersectionObserver(note, { scrollMargin: "250px" }).observe(inner);
        await wait();
        done(log.join(";"));
    "#);
    let expected = "inner false 0;inner true 1;inner false 0;inner false 0;inner true 1";
    assert_eq!(out, expected);
}

#[test]
fn an_element_can_be_the_root() {
    let out = run(r#"
        const observer = new IntersectionObserver((entries) => {
            note(entries);
            log.push(show(entries[0].rootBounds));
        }, { root: scroller });
        observer.observe(inner);
        observer.observe(box);
        await wait();
        scroller.scrollTop = 300;
        await wait();
        done(log.join(";"));
    "#);
    let expected = "inner false 0;box false 0;5 5 200 100;inner true 1;5 5 200 100";
    assert_eq!(out, expected);
}

#[test]
fn hidden_removed_and_empty_elements() {
    let out = run(r#"
        new IntersectionObserver(note).observe(scroller);
        await wait();
        scroller.style.display = "none";
        await wait();
        scroller.style.display = "";
        await wait();
        scroller.remove();
        await wait();
        const empty = document.createElement("p");
        empty.id = "empty";
        document.body.prepend(empty);
        new IntersectionObserver(note).observe(empty);
        await wait();
        done(log.join(";"));
    "#);
    let expected = "scroller true 1;scroller false 0;scroller true 1;scroller false 0;empty true 1";
    assert_eq!(out, expected);
}

#[test]
fn unobserve_and_disconnect_stop_the_reports() {
    let out = run(r#"
        const first = new IntersectionObserver(note);
        const second = new IntersectionObserver(note);
        first.observe(box);
        first.observe(box);
        first.unobserve(box);
        second.observe(box);
        await wait();
        second.disconnect();
        scrollTo(0, 400);
        await wait();
        // Observing again reports again.
        second.observe(box);
        await wait();
        done([log.join(";"), second.takeRecords().length].join("|"));
    "#);
    assert_eq!(out, "box false 0;box true 1|0");
}

#[test]
fn transforms_are_taken_into_account() {
    let out = run(r#"
        new IntersectionObserver(note).observe(box);
        await wait();
        box.style.transform = "translateY(-400px) scale(0.5)";
        await wait();
        done([log.join(";"), show(box.getBoundingClientRect())].join("|"));
    "#);
    assert_eq!(out, "box false 0;box true 1|25 125 50 50");
}

#[test]
fn scrolling_an_element_does_not_move_itself() {
    let out = run(r#"
        const before = show(scroller.getBoundingClientRect());
        scroller.scrollTop = 100;
        await wait();
        done([before, show(scroller.getBoundingClientRect()), show(inner.getBoundingClientRect())].join("|"));
    "#);
    assert_eq!(out, "0 0 210 110|0 0 210 110|5 205 50 50");
}

#[test]
fn options_are_checked() {
    let out = run(r#"
        const attempt = (options) => {
            try {
                const it = new IntersectionObserver(() => {}, options);
                return [it.rootMargin, it.scrollMargin, it.thresholds.join("/"), it.root].join(",");
            } catch (error) { return error.name; }
        };
        done([attempt(), attempt({ rootMargin: "1px 2%", threshold: [1, 0.5] }), attempt({ rootMargin: "1em" }),
              attempt({ rootMargin: "1px 1px 1px 1px 1px" }), attempt({ threshold: 1.1 }),
              attempt({ threshold: NaN }), attempt({ root: {} })].join("|"));
    "#);
    let expected = "0px 0px 0px 0px,0px 0px 0px 0px,0,|1px 2% 1px 2%,0px 0px 0px 0px,0.5/1,\
        |SyntaxError|SyntaxError|RangeError|TypeError|TypeError";
    assert_eq!(out, expected);
}
