//! `indexedDB`, and other small parts that pages expect

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn run(script: &str) -> Vec<String> {
    let html = format!(
        "<body><script>
        const log = (...values) => __blitz_send_message(values.map((it) => typeof it === 'string' ? it : JSON.stringify(it)).join(' '));
        const done = (request) => new Promise((resolve, reject) => {{
            request.onsuccess = () => resolve(request.result);
            request.onerror = () => reject(request.error);
        }});
        (async () => {{ {script} log('end'); }})().catch((error) => log('failed', error?.message, error?.stack));
        </script>"
    );
    let config = DocumentConfig {
        base_url: Some("http://example.test/".into()),
        ..Default::default()
    };
    let doc = ScriptDocument::from_html(&html, config);
    let mut doc = doc.with_virtual_time().without_timer_thread();
    doc.execute_scripts();
    let mut messages = Vec::new();
    for _ in 0..500 {
        doc.poll(None);
        messages.extend(doc.take_messages());
        if messages
            .last()
            .is_some_and(|it| it == "end" || it.starts_with("failed"))
        {
            break;
        }
        if let Some(deadline) = doc.next_timer_deadline() {
            doc.advance_clock_to(deadline);
        }
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    messages
}

#[test]
fn databases() {
    let messages = run(r#"
        const request = indexedDB.open("shop", 1);
        request.onupgradeneeded = ({ oldVersion, newVersion }) => {
            log("upgrade", oldVersion, newVersion);
            const store = request.result.createObjectStore("items", { keyPath: "id", autoIncrement: true });
            store.createIndex("price", "price");
            store.createIndex("tags", "tags", { multiEntry: true });
            store.add({ price: 5, tags: ["a", "b"] });
            store.add({ price: 3, tags: ["b"], date: new Date(0) });
        };
        const db = await done(request);
        let transaction = db.transaction("items", "readwrite");
        const store = transaction.objectStore("items");
        const second = await done(store.get(2));
        log(second.price, second.date instanceof Date, await done(store.count()), await done(store.index("tags").getAllKeys("b")));
        log(await done(store.put({ id: 9, price: 4 })), await done(store.add({ price: 1 })));
        const prices = [];
        const cursor = store.index("price").openCursor(IDBKeyRange.lowerBound(3), "prev");
        await new Promise((resolve) => {
            cursor.onsuccess = () => {
                if (!cursor.result) return resolve();
                prices.push(cursor.result.key);
                cursor.result.continue();
            };
        });
        log(prices);
        await new Promise((resolve) => { transaction.oncomplete = resolve; });

        // Everything that a transaction did is undone if it is aborted.
        transaction = db.transaction("items", "readwrite");
        transaction.objectStore("items").clear();
        const failing = transaction.objectStore("items").add({ id: 1 });
        await done(failing);
        await done(transaction.objectStore("items").add({ id: 1 })).catch((error) => log(error.name));
        await new Promise((resolve) => { transaction.onabort = resolve; });
        log(transaction.error.name, await done(db.transaction("items").objectStore("items").count()));

        let failure;
        try { db.transaction("nothing"); } catch (error) { failure = error.name; }
        log(failure, indexedDB.cmp([1, "a"], [1, "b"]), await indexedDB.databases());
        db.close();
        await done(indexedDB.deleteDatabase("shop"));
        log(await indexedDB.databases());
    "#);
    assert_eq!(
        messages,
        [
            "upgrade 0 1",
            "3 true 2 [1,2]",
            "9 10",
            "[5,4,3]",
            "ConstraintError",
            "ConstraintError 4",
            r#"NotFoundError -1 [{"name":"shop","version":1}]"#,
            "[]",
            "end",
        ]
    );
}

#[test]
fn media_and_styles() {
    let messages = run(r#"
        const video = document.createElement("video");
        log(await video.play().catch((error) => error.name), video.paused, video.canPlayType("video/mp4") === "", video.volume);
        video.volume = 0.5;
        video.pause();
        log(video.volume, video.duration !== video.duration, video.buffered.length, new Audio("a.mp3").currentSrc);
        const { style } = document.body;
        style.cssText = "color: red; margin: 1px";
        log(style.length, style.item(0), style[1], [...style].length, "ontransitionend" in document.body);
        const event = new MouseEvent("click", { button: 2, movementX: 3 });
        log(event.which, event.movementX);
    "#);
    assert_eq!(
        messages,
        [
            "NotSupportedError true true 1",
            "0.5 true 0 http://example.test/a.mp3",
            "5 color margin-top 5 true",
            "3 3",
            "end",
        ]
    );
}
