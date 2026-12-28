//! Animations by scripts, resize observers, and the time that scripts see

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// Runs `script` and then frames (in virtual time) until it calls `done`.
fn run(script: &str) -> String {
    let html = format!(
        r#"<html><head><style>
            body {{ margin: 0 }}
            #box {{ width: 100px; height: 10px; opacity: 1; color: rgb(1, 1, 1) }}
        </style></head><body><div id="box"><b id="child">x</b></div>
        <script>
            const box = document.getElementById("box");
            const child = document.getElementById("child");
            const done = (value) => __blitz_send_message(String(value));
            const frame = () => new Promise(requestAnimationFrame);
            const wait = (time) => new Promise((resolve) => setTimeout(resolve, time));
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
fn animate_plays_and_becomes_ready() {
    let out = run(r#"
        const animation = box.animate({ opacity: [0, 1] }, 1000);
        const before = [animation.playState, animation.pending, animation.startTime];
        await animation.ready;
        done([...before, animation.playState, animation.pending,
              animation.startTime === document.timeline.currentTime]);
    "#);
    assert_eq!(out, "running,true,,running,false,true");
}

#[test]
fn seeking_changes_computed_style() {
    let out = run(r#"
        const animation = box.animate({ width: ["100px", "200px"] }, 1000);
        animation.pause();
        animation.currentTime = 500;
        const half = [getComputedStyle(box).width, box.offsetWidth];
        animation.currentTime = 250;
        const quarter = getComputedStyle(box).width;
        animation.cancel();
        done([...half, quarter, getComputedStyle(box).width]);
    "#);
    assert_eq!(out, "150px,150,125px,100px");
}

#[test]
fn values_change_as_time_passes() {
    let out = run(r#"
        box.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 1000 });
        await frame();
        await wait(500);
        await frame();
        const opacity = Number(getComputedStyle(box).opacity);
        await wait(1000);
        done([opacity > 0.4 && opacity < 0.6, getComputedStyle(box).opacity]);
    "#);
    assert_eq!(out, "true,1");
}

#[test]
fn finishes_with_event_and_promise() {
    let out = run(r#"
        const animation = box.animate({ opacity: [0, 1] }, 100);
        const events = [];
        let target;
        animation.onfinish = (event) => events.push(event.type + ":" + event.currentTime);
        animation.addEventListener("finish", (event) => target = event.target);
        await animation.finished;
        await frame();
        done([animation.playState, animation.currentTime, target === animation, ...events]);
    "#);
    assert_eq!(out, "finished,100,true,finish:100");
}

#[test]
fn get_animations_and_composite_add() {
    let out = run(r#"
        const a = box.animate({ width: ["200px", "200px"] }, { duration: 1000, fill: "both" });
        const b = box.animate({ width: ["50px", "50px"] }, { duration: 1000, composite: "add" });
        const list = box.getAnimations();
        const width = getComputedStyle(box).width;
        b.cancel();
        done([list.length, list[0] === a, list[1] === b, width,
              document.getAnimations().length, getComputedStyle(box).width]);
    "#);
    assert_eq!(out, "2,true,true,250px,1,200px");
}

#[test]
fn inherited_values_reach_descendants() {
    let out = run(r#"
        const color = () => getComputedStyle(child).color;
        const animation = box.animate({ color: ["rgb(100, 0, 0)", "rgb(200, 0, 0)"] }, 1000);
        animation.pause();
        const colors = [color()];
        animation.currentTime = 500;
        colors.push(color());
        animation.cancel();
        colors.push(color());
        done(colors.join(";"));
    "#);
    assert_eq!(out, "rgb(100, 0, 0);rgb(150, 0, 0);rgb(1, 1, 1)");
}

#[test]
fn keyframes_follow_the_style_of_the_element() {
    let out = run(r#"
        // The missing first keyframe is what the element has without the animation.
        const animation = box.animate({ width: "10em" }, 1000);
        animation.pause();
        animation.currentTime = 500;
        box.style.fontSize = "10px";
        const widths = [getComputedStyle(box).width];
        box.style.width = "200px";
        widths.push(getComputedStyle(box).width);
        box.style.fontSize = "20px";
        widths.push(getComputedStyle(box).width);
        done(widths);
    "#);
    assert_eq!(out, "100px,150px,200px");
}

#[test]
fn animations_do_not_start_transitions() {
    let out = run(r#"
        let transitions = 0;
        box.addEventListener("transitionrun", () => transitions++);
        box.style.transition = "opacity 1s";
        await frame();
        const animation = box.animate({ opacity: [0, 0.5] }, { duration: 100, fill: "forwards" });
        await animation.finished;
        const end = getComputedStyle(box).opacity;
        animation.cancel();
        const after = getComputedStyle(box).opacity;
        await frame();
        done([transitions, end, after]);
    "#);
    assert_eq!(out, "0,0.5,1");
}

#[test]
fn css_animations_run_alongside() {
    let out = run(r#"
        const style = document.createElement("style");
        style.textContent = "@keyframes a { from, to { opacity: 0.25; width: 50px } }";
        document.head.append(style);
        const animation = box.animate({ width: ["70px", "70px"] }, { duration: 1000, fill: "both" });
        await frame();
        box.style.animation = "a 100s";
        const both = [getComputedStyle(box).opacity, getComputedStyle(box).width];
        await frame();
        both.push(getComputedStyle(box).opacity, getComputedStyle(box).width);
        animation.cancel();
        done([...both, getComputedStyle(box).width]);
    "#);
    assert_eq!(out, "0.25,70px,0.25,70px,50px");
}

#[test]
fn removed_elements_are_not_animated() {
    let out = run(r#"
        const animation = box.animate({ width: ["50px", "50px"] }, 1000);
        await frame();
        box.remove();
        await frame();
        const count = document.getAnimations().length;
        document.body.append(box);
        done([count, document.getAnimations().length, getComputedStyle(box).width]);
    "#);
    assert_eq!(out, "0,1,50px");
}

#[test]
fn replaced_animations_are_removed() {
    let out = run(r#"
        const a = box.animate({ opacity: 0.2 }, { duration: 1, fill: 'forwards' });
        const b = box.animate({ opacity: 0.3 }, { duration: 1, fill: 'forwards' });
        const log = [];
        a.onremove = () => log.push('remove');
        await a.finished;
        await frame();
        await frame();
        log.push(a.replaceState, b.replaceState, box.getAnimations().length);
        a.persist();
        log.push(a.replaceState, box.getAnimations().length);
        done(log);
    "#);
    assert_eq!(out, "remove,removed,active,1,persisted,2");
}

#[test]
fn commit_styles() {
    let out = run(r#"
        box.style.opacity = '0.1';
        const a = box.animate({ opacity: 0.2 }, { duration: 1, fill: 'forwards' });
        a.finish();
        a.commitStyles();
        a.cancel();
        done([box.style.opacity, getComputedStyle(box).opacity]);
    "#);
    assert_eq!(out, "0.2,0.2");
}

#[test]
fn frames_know_the_time() {
    let out = run(r#"
        const start = performance.now();
        const first = await frame();
        const second = await frame();
        done([first > start, second - first >= 10, second <= performance.now()]);
    "#);
    assert_eq!(out, "true,true,true");
}

#[test]
fn resize_observers_report_sizes() {
    let out = run(r#"
        box.style.padding = "1px 2px";
        const log = [];
        const observer = new ResizeObserver((entries, self) => {
            for (const { target, contentRect: r, borderBoxSize: [border] } of entries) {
                log.push([target.id, self === observer, r.x, r.y, r.width, r.height, border.inlineSize].join(" "));
            }
        });
        observer.observe(box);
        await wait(50);
        box.style.width = "50px";
        await wait(50);
        // Only the border box changes.
        box.style.border = "1px solid";
        await wait(50);
        observer.observe(box, { box: "border-box" });
        await wait(50);
        box.style.borderWidth = "2px";
        await wait(50);
        observer.disconnect();
        box.style.width = "70px";
        await wait(50);
        done(log.join(";"));
    "#);
    let expected = [
        "box true 2 1 100 10 104",
        "box true 2 1 50 10 54",
        "box true 2 1 50 10 56",
        "box true 2 1 50 10 58",
    ];
    assert_eq!(out, expected.join(";"));
}

#[test]
fn resize_observers_can_change_what_they_observe() {
    let out = run(r#"
        const widths = [];
        const observer = new ResizeObserver(([{ contentRect }]) => {
            widths.push(contentRect.width);
            if (contentRect.width > 97) box.style.width = contentRect.width - 1 + "px";
        });
        observer.observe(box);
        const other = new ResizeObserver(([entry]) => widths.push(entry.target.id));
        for (let i = 0; i < 9; i++) await frame();
        other.observe(box);
        await wait(50);
        done(widths);
    "#);
    assert_eq!(out, "100,99,98,97,box");
}

#[test]
fn hidden_and_removed_elements_have_no_size() {
    let out = run(r#"
        const widths = [];
        new ResizeObserver(([entry]) => widths.push(entry.contentRect.width)).observe(box);
        await wait(50);
        box.style.display = "none";
        await wait(50);
        box.style.display = "";
        await wait(50);
        box.remove();
        await wait(50);
        done(widths);
    "#);
    assert_eq!(out, "100,0,100,0");
}
