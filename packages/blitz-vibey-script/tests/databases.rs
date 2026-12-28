//! `indexedDB` between several documents, and after they are gone

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{ScriptDocument, Storage, StorageBackend};

/// A directory that is removed at the end
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("blitz-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Like the browser after a restart
    fn storage(&self) -> Storage {
        Storage::with_backend(Files(self.0.clone()))
    }

    fn file(&self) -> PathBuf {
        self.0.join("data")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Files(PathBuf);

fn open(path: &Path, create: bool) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(create).open(path)
}

/// This only knows one origin.
impl StorageBackend for Files {
    fn load(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn save(&self, _: &str, _: Option<&[u8]>) {}
    fn clear(&self) {
        self.remove_database("");
    }
    fn has_databases(&self) -> bool {
        true
    }
    fn open_database(&self, _: &str, create: bool) -> Option<File> {
        open(&self.0.join("data"), create).ok()
    }
    fn replace_database(
        &self,
        _: &str,
        write: &mut dyn FnMut(&mut File) -> io::Result<()>,
    ) -> Option<File> {
        let new = self.0.join("new");
        let mut file = open(&new, true).ok()?;
        write(&mut file).ok()?;
        std::fs::rename(new, self.0.join("data")).ok()?;
        Some(file)
    }
    fn remove_database(&self, _: &str) {
        let _ = std::fs::remove_file(self.0.join("data"));
    }
}

const PRELUDE: &str = r#"
    const log = (...values) => __blitz_send_message(values.map((it) => typeof it === "string" ? it : JSON.stringify(it)).join(" "));
    const done = (request) => new Promise((resolve, reject) => {
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    });
    const completed = (transaction) => new Promise((resolve, reject) => {
        transaction.oncomplete = () => resolve();
        transaction.onabort = () => reject(transaction.error);
    });
    const open = (version, upgrade, name = "data") => {
        const request = indexedDB.open(name, version);
        request.onupgradeneeded = (event) => upgrade?.(request.result, request.transaction, event);
        return done(request);
    };
"#;

struct Page {
    doc: ScriptDocument,
    messages: Vec<String>,
}

impl Page {
    fn new(storage: &Storage, script: &str) -> Self {
        let html = format!(
            "<body><script>{PRELUDE} (async () => {{ {script} }})().catch((error) => log('failed', error?.name, error?.message, error?.stack));</script>"
        );
        let config = DocumentConfig {
            base_url: Some("http://example.test/".into()),
            ..Default::default()
        };
        let doc =
            ScriptDocument::from_html(&html, config).with_storage(storage.clone(), Storage::new());
        let mut doc = doc.with_virtual_time().without_timer_thread();
        doc.execute_scripts();
        Self {
            doc,
            messages: Vec::new(),
        }
    }

    fn step(&mut self) {
        self.doc.poll(None);
        self.messages.extend(self.doc.take_messages());
        assert_eq!(self.doc.take_js_errors(), Vec::<String>::new());
        if let Some(deadline) = self.doc.next_timer_deadline() {
            self.doc.advance_clock_to(deadline);
        }
    }
}

/// Runs all pages for a while.
fn run<const N: usize>(mut pages: [&mut Page; N]) -> [Vec<String>; N] {
    for _ in 0..300 {
        for page in &mut pages {
            page.step();
        }
    }
    pages.map(|page| std::mem::take(&mut page.messages))
}

fn run_one(storage: &Storage, script: &str) -> Vec<String> {
    let [messages] = run([&mut Page::new(storage, script)]);
    messages
}

const CREATE: &str = r#"
    const db = await open(3, (db) => {
        const store = db.createObjectStore("items", { keyPath: "id", autoIncrement: true });
        store.createIndex("tag", "tags", { multiEntry: true });
        store.createIndex("name", "name", { unique: true });
        db.createObjectStore("other");
    });
    const transaction = db.transaction(["items", "other"], "readwrite");
    const items = transaction.objectStore("items");
    items.put({ name: "a", tags: ["x", "y"], date: new Date(7) });
    items.put({ name: "b", tags: ["y"], big: "ä".repeat(5000) });
    items.put({ name: "c", tags: [], blob: new Blob(["text"], { type: "text/plain" }) });
    transaction.objectStore("other").put(new Uint8Array([1, 2, 3]).subarray(1), ["k", 1, new Date(3), new Uint8Array([0, 255])]);
    await completed(transaction);
"#;

const READ: &str = r#"
    const db = await open();
    const transaction = db.transaction(["items", "other"]);
    const items = transaction.objectStore("items");
    const [a, b, c] = await done(items.getAll());
    log(db.version, [...db.objectStoreNames], [...items.indexNames], items.keyPath, items.index("tag").multiEntry);
    log([a.id, a.date.getTime(), b.big.length, c.blob.type], await done(items.index("tag").getAllKeys("y")));
    const [key] = await done(transaction.objectStore("other").getAllKeys());
    log(key[0], key[2].getTime(), new Uint8Array(key[3])[1], [...await done(transaction.objectStore("other").get(key))]);
    log(await c.blob.text());
"#;

const EXPECTED: [&str; 4] = [
    r#"3 ["items","other"] ["name","tag"] id true"#,
    r#"[1,7,5000,"text/plain"] [1,2]"#,
    "k 3 255 [2,3]",
    "text",
];

#[test]
fn data_outlives_the_page() {
    let dir = Dir::new("outlive");
    assert_eq!(run_one(&dir.storage(), CREATE), Vec::<String>::new());
    let storage = dir.storage();
    assert_eq!(run_one(&storage, READ), EXPECTED);
    // The next number is kept, and indexes work.
    let messages = run_one(
        &storage,
        r#"const db = await open();
        const items = db.transaction("items", "readwrite").objectStore("items");
        log(await done(items.add({ name: "d" })));
        items.delete(2);
        items.add({ name: "a" }).onerror = (event) => { event.preventDefault(); log(event.target.error.name); };
        items.add({ name: "b" });
        db.close();
        log(await indexedDB.databases());"#,
    );
    let expected = ["4", r#"[{"name":"data","version":3}]"#, "ConstraintError"];
    assert_eq!(messages, expected);
    let messages = run_one(
        &dir.storage(),
        r#"const db = await open();
        const index = db.transaction("items").objectStore("items").index("name");
        log(await done(index.getAllKeys()));"#,
    );
    assert_eq!(messages, ["[1,5,3,4]"], "the failed one has used no number");
    storage.clear();
    assert!(!dir.file().exists());
    assert_eq!(
        run_one(&dir.storage(), "log(await indexedDB.databases());"),
        ["[]"]
    );
}

/// Whatever has been written when the browser stops, a transaction is there or it isn't.
#[test]
fn incomplete_files_are_usable() {
    let dir = Dir::new("incomplete");
    run_one(&dir.storage(), CREATE);
    let data = std::fs::read(dir.file()).unwrap();
    let count = r#"const db = await open(); log(db.version, db.objectStoreNames.length
        && await done(db.transaction("items").objectStore("items").count()));"#;
    for len in (0..data.len()).step_by(701) {
        std::fs::write(dir.file(), &data[..len]).unwrap();
        let messages = run_one(&dir.storage(), count);
        assert!(
            ["1 0", "3 0"].contains(&&*messages[0]),
            "{len}: {messages:?}"
        );
        // It can be written again.
        run_one(
            &dir.storage(),
            "await open(9, (db) => db.createObjectStore('new'));",
        );
        let messages = run_one(
            &dir.storage(),
            "log((await open()).objectStoreNames.contains('new'));",
        );
        assert_eq!(messages, ["true"]);
    }
    for index in (0..data.len()).step_by(397) {
        let mut data = data.clone();
        data[index] ^= 0x55;
        std::fs::write(dir.file(), data).unwrap();
        let messages = run_one(&dir.storage(), count);
        assert!(
            ["1 0", "3 0"].contains(&&*messages[0]),
            "{index}: {messages:?}"
        );
    }
}

#[test]
fn files_do_not_keep_old_data() {
    let dir = Dir::new("compact");
    let storage = dir.storage();
    run_one(&storage, CREATE);
    run_one(
        &storage,
        r#"const db = await open();
        for (let round = 0; round < 40; round++) {
            const transaction = db.transaction("other", "readwrite");
            transaction.objectStore("other").put("x".repeat(100_000 + round), ["z"]);
            await completed(transaction);
        }"#,
    );
    let size = std::fs::metadata(dir.file()).unwrap().len();
    assert!((100_000..1_600_000).contains(&size), "{size}");
    let last = r#"const db = await open();
        log((await done(db.transaction("other").objectStore("other").get(["z"]))).length);"#;
    assert_eq!(run_one(&storage, last), ["100039"]);
    assert_eq!(run_one(&dir.storage(), last), ["100039"]);
    assert_eq!(run_one(&dir.storage(), READ), EXPECTED);
}

#[test]
fn documents_share_databases() {
    let storage = Storage::new();
    let mut first = Page::new(
        &storage,
        r#"const db = await open(1, (db) => db.createObjectStore("s"));
        db.onversionchange = ({ oldVersion, newVersion }) => {
            log("change", oldVersion, newVersion);
            setTimeout(() => { log("closing"); db.close(); }, 50);
        };
        const transaction = db.transaction("s", "readwrite");
        const store = transaction.objectStore("s");
        for (let i = 0; i < 20; i++) await done(store.put(i, "count"));
        log("written");"#,
    );
    let mut second = Page::new(
        &storage,
        r#"const db = await open(1);
        log(await done(db.transaction("s", "readwrite").objectStore("s").get("count")));
        db.close();
        const request = indexedDB.open("data", 2);
        request.onblocked = ({ oldVersion, newVersion }) => log("blocked", oldVersion, newVersion);
        request.onupgradeneeded = () => { log("upgrade"); request.result.createObjectStore("t"); };
        const { objectStoreNames } = await done(request);
        log([...objectStoreNames]);"#,
    );
    let [one, two] = run([&mut first, &mut second]);
    assert_eq!(one, ["written", "change 1 2", "closing"]);
    assert_eq!(two, ["19", "blocked 1 2", "upgrade", r#"["s","t"]"#]);
}

/// Nobody waits for a page that has been closed, and what it hasn't finished is undone.
#[test]
fn closed_pages_let_others_continue() {
    let storage = Storage::new();
    let mut first = Page::new(
        &storage,
        r#"const db = await open(1, (db) => db.createObjectStore("s").put(1, "k"));
        const store = db.transaction("s", "readwrite").objectStore("s");
        store.put(2, "k");
        log(await done(store.get("k")));
        const keep = () => { store.get("k").onsuccess = keep; };
        keep();"#,
    );
    assert_eq!(run([&mut first]), [["2"]]);
    let mut second = Page::new(
        &storage,
        r#"const db = await open();
        log("open");
        log(await done(db.transaction("s").objectStore("s").get("k")));
        db.close();
        await done(indexedDB.deleteDatabase("data"));
        log("deleted");"#,
    );
    let [_, messages] = run([&mut first, &mut second]);
    assert_eq!(messages, ["open"]);
    drop(first);
    assert_eq!(run([&mut second]), [["1", "deleted"]]);
}

#[test]
fn upgrades_can_be_undone() {
    let dir = Dir::new("undo");
    run_one(&dir.storage(), CREATE);
    let storage = dir.storage();
    let messages = run_one(
        &storage,
        r#"await open(4, (db, transaction) => {
            const items = transaction.objectStore("items");
            items.deleteIndex("tag");
            items.createIndex("date", "date");
            items.name = "renamed";
            items.clear();
            db.deleteObjectStore("other");
            db.createObjectStore("new").put(1, 1).onsuccess = () => transaction.abort();
        }).catch((error) => log(error.name));
        // Values have the same key.
        await open(4, (db, transaction) => {
            transaction.objectStore("items").add({ name: "e", kind: 1 });
            transaction.objectStore("items").add({ name: "f", kind: 1 }).onsuccess = () => {
                transaction.objectStore("items").createIndex("kind", "kind", { unique: true });
            };
            transaction.onabort = () => log(transaction.error.name);
        }).catch((error) => log(error.name));"#,
    );
    assert_eq!(messages, ["AbortError", "ConstraintError", "AbortError"]);
    assert_eq!(run_one(&storage, READ), EXPECTED);
    assert_eq!(run_one(&dir.storage(), READ), EXPECTED);
}

#[test]
fn cursors_move_in_all_directions() {
    let messages = run_one(
        &Storage::new(),
        r#"const db = await open(1, (db) => {
            const store = db.createObjectStore("s");
            store.createIndex("kind", "kind");
            [["a", 1], ["b", 2], ["c", 1], ["d", 2], ["e", 3], ["f", 1]].forEach(([key, kind]) => store.put({ kind }, key));
        });
        const store = db.transaction("s", "readwrite").objectStore("s");
        const walk = (source, range, direction, move = (cursor) => cursor.continue()) => new Promise((resolve) => {
            const found = [];
            source.openCursor(range, direction).onsuccess = ({ target: { result: cursor } }) => {
                if (!cursor) return resolve(found.join(""));
                found.push(cursor.primaryKey);
                move(cursor, found.length);
            };
        });
        const index = store.index("kind");
        for (const direction of ["next", "nextunique", "prev", "prevunique"]) {
            log(direction, await walk(index, null, direction), await walk(index, IDBKeyRange.bound(1, 3, true, true), direction),
                await walk(store, IDBKeyRange.lowerBound("d", true), direction));
        }
        log(await walk(store, null, "next", (cursor, step) => step === 1 ? cursor.advance(3) : cursor.continue()));
        log(await walk(index, null, "next", (cursor, step) => step === 1 ? cursor.continuePrimaryKey(2, "c") : cursor.continue()));
        log(await walk(index, null, "prev", (cursor, step) => step === 1 ? cursor.continue(1) : cursor.continue()));
        // What is changed on the way counts.
        log(await walk(store, null, "next", (cursor) => {
            if (cursor.key === "b") { store.delete("c"); cursor.update({ kind: 9 }); }
            if (cursor.key === "d") cursor.delete();
            cursor.continue();
        }), await done(store.getAllKeys()), (await done(index.get(9))).kind, await done(index.count(IDBKeyRange.upperBound(2))));"#,
    );
    assert_eq!(
        messages,
        [
            "next acfbde bd ef",
            "nextunique abe b ef",
            "prev edbfca db fe",
            "prevunique eba b fe",
            "adef",
            "ade",
            "efca",
            r#"abdef ["a","b","e","f"] 9 2"#,
        ]
    );
}
