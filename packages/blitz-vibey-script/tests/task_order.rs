//! When promises run: after each task, and after each listener if no script is running

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn run(script: &str) -> Vec<String> {
    let html = format!(
        "<body><script>
        const log = (...values) => __blitz_send_message(values.join(' '));
        {script}
        </script>"
    );
    let doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    for _ in 0..50 {
        doc.poll(None);
        if let Some(deadline) = doc.next_timer_deadline() {
            doc.advance_clock_to(deadline);
        }
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

#[test]
fn promises_run_between_timers() {
    let messages = run("
        setTimeout(() => { log('first'); Promise.resolve().then(() => log('promise')); });
        setTimeout(() => log('second'));
    ");
    assert_eq!(messages, ["first", "promise", "second"]);
}

#[test]
fn timers_can_cancel_each_other() {
    let messages = run("
        setTimeout(() => { log('first'); clearTimeout(second); });
        const second = setTimeout(() => log('never'));
        let count = 0;
        const interval = setInterval(() => { log(count); if (++count === 3) clearInterval(interval); }, 5);
    ");
    assert_eq!(messages, ["first", "0", "1", "2"]);
}

#[test]
fn promises_run_between_listeners() {
    let messages = run("
        for (const name of ['one', 'two']) {
            addEventListener('load', () => { log(name); Promise.resolve().then(() => log('promise', name)); });
            addEventListener('own', () => { log('own', name); Promise.resolve().then(() => log('own promise', name)); });
        }
        dispatchEvent(new Event('own'));
    ");
    let expected = [
        "own one",
        "own two",
        "own promise one",
        "own promise two",
        "one",
        "promise one",
        "two",
        "promise two",
    ];
    assert_eq!(messages, expected);
}
