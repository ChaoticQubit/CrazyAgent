use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::manifest::FILES_MAX;
use crate::problem::Problem;
use crate::sources::{
    self, Bounds, CODE_BYTES_MAX, CODE_FILE_BYTES_MAX, CODE_FOLDER, approve_within, bundle_sha,
    load_within,
};
use crate::store::initialize;
use crate::store_log::{Event, capture};

/// The manifest of the sample code plugin, listing its module and one data file.
const MANIFEST: &str = "plugin = \"counter\"\ntier = \"t2\"\nkind = \"wasm\"\nversion = 1\npermissions = [\"projects.read\"]\nmodule = \"m.wasm\"\nfiles = [\"m.wasm\", \"lib/data.bin\"]\n";

/// A fresh folder of its own under the system temp folder. Input: a name unique per row.
/// Output: the folder.
fn fresh(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plugin-sources-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder is made");
    dir
}

/// An engine root, a plugin source folder holding the sample plugin and an open store.
/// Input: a name unique per row. Output: the root, the source and the store.
fn setup(name: &str) -> (PathBuf, PathBuf, Connection) {
    let base = fresh(name);
    let root = base.join("root");
    let source = base.join("source");
    std::fs::create_dir_all(&root).expect("the root is made");
    std::fs::create_dir_all(source.join("lib")).expect("the source is made");
    std::fs::write(source.join("plugin.toml"), MANIFEST).expect("the manifest is written");
    std::fs::write(source.join("m.wasm"), b"\0asm-one").expect("the module is written");
    std::fs::write(source.join("lib/data.bin"), b"data").expect("the data is written");
    let db = Connection::open_in_memory().expect("the store opens");
    initialize(&db).expect("the store tables exist");
    (root, source, db)
}

/// Runs store work inside a capture opened in a transaction, as the engine does, and
/// commits. Inputs: the store and the work. Output: the work's result and the logged
/// events.
fn captured<T>(db: &Connection, work: impl FnOnce() -> T) -> (T, Vec<Event>) {
    db.execute_batch("BEGIN").expect("a transaction opens");
    let (result, captured) = capture(db, work);
    db.execute_batch("COMMIT").expect("the transaction commits");
    (result, captured.events)
}

/// Approves a source as the engine does. Inputs: the store, the root and the source.
/// Output: the approval and the logged events.
fn approve(
    db: &Connection,
    root: &Path,
    source: &Path,
) -> (Result<sources::Approved, Problem>, Vec<Event>) {
    captured(db, || sources::approve(db, root, source, 5))
}

/// The refusal code of a result. Input: the result. Output: the code, none for Ok.
fn code<T>(result: Result<T, Problem>) -> Option<String> {
    result.err().map(|problem| problem.code)
}

/// The names in the code store folder, sorted. Input: the root. Output: the names.
fn store_names(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join(CODE_FOLDER)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| {
            entry
                .expect("an entry reads")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn approve_copies_listed_files_and_logs_code_approved() {
    let (root, source, db) = setup("copies");
    let (approved, events) = approve(&db, &root, &source);
    let approved = approved.expect("the plugin is approved");
    assert_eq!(approved.plugin, "counter");
    assert_eq!(
        events,
        vec![Event::CodeApproved {
            plugin: "counter".into(),
            sha256: approved.sha256.clone(),
            approved_ms: 5,
        }]
    );
    let copy = root.join(CODE_FOLDER).join("counter");
    assert_eq!(std::fs::read(copy.join("m.wasm")).unwrap(), b"\0asm-one");
    assert_eq!(std::fs::read(copy.join("lib/data.bin")).unwrap(), b"data");
    assert_eq!(
        std::fs::read(copy.join("plugin.toml")).unwrap(),
        MANIFEST.as_bytes()
    );
    assert_eq!(store_names(&root), vec!["counter".to_owned()]);
    let loaded = sources::load(&db, &root, "counter").expect("the copy loads");
    assert_eq!(loaded.sha256, approved.sha256);
    assert_eq!(loaded.module, b"\0asm-one");
    assert_eq!(loaded.manifest.plugin, "counter");
}

#[test]
fn approve_ignores_unlisted_files() {
    let (root, source, db) = setup("unlisted");
    std::fs::write(source.join("notes.txt"), b"not listed").unwrap();
    std::fs::create_dir_all(source.join("extra")).unwrap();
    approve(&db, &root, &source)
        .0
        .expect("the plugin is approved");
    let copy = root.join(CODE_FOLDER).join("counter");
    assert!(!copy.join("notes.txt").exists());
    assert!(!copy.join("extra").exists());
}

#[test]
fn approve_refuses_a_manifest_with_no_code() {
    let (root, source, db) = setup("not-code");
    std::fs::write(
        source.join("plugin.toml"),
        "plugin = \"counter\"\ntier = \"t2\"\nkind = \"setting\"\nversion = 1\npermissions = []\n",
    )
    .unwrap();
    assert_eq!(
        code(approve(&db, &root, &source).0),
        Some("plugin_manifest_invalid".into())
    );
    assert!(store_names(&root).is_empty());
}

#[cfg(unix)]
#[test]
fn approve_refuses_link_in_any_path_component() {
    let outside = fresh("link-outside");
    std::fs::write(outside.join("data.bin"), b"secret").unwrap();
    std::fs::write(outside.join("m.wasm"), b"\0asm-out").unwrap();

    let (root, source, db) = setup("link-folder");
    std::fs::remove_dir_all(source.join("lib")).unwrap();
    std::os::unix::fs::symlink(&outside, source.join("lib")).unwrap();
    let (result, events) = approve(&db, &root, &source);
    assert_eq!(code(result), Some("plugin_code_file_unsafe".into()));
    assert!(events.is_empty());
    assert!(!root.join(CODE_FOLDER).join("counter").exists());

    let (root, source, db) = setup("link-file");
    std::fs::remove_file(source.join("m.wasm")).unwrap();
    std::os::unix::fs::symlink(outside.join("m.wasm"), source.join("m.wasm")).unwrap();
    assert_eq!(
        code(approve(&db, &root, &source).0),
        Some("plugin_code_file_unsafe".into())
    );
    assert!(!root.join(CODE_FOLDER).join("counter").exists());
}

#[cfg(unix)]
#[test]
fn approve_refuses_linked_source_folder() {
    let (root, source, db) = setup("link-source");
    let linked = source.with_file_name("linked");
    std::os::unix::fs::symlink(&source, &linked).unwrap();
    assert_eq!(
        code(approve(&db, &root, &linked).0),
        Some("plugin_code_file_unsafe".into())
    );
}

#[cfg(unix)]
#[test]
fn approve_refuses_fifo_or_non_plain_file() {
    let (root, source, db) = setup("fifo");
    std::fs::remove_file(source.join("lib/data.bin")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(source.join("lib/data.bin"))
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    assert_eq!(
        code(approve(&db, &root, &source).0),
        Some("plugin_code_file_unsafe".into())
    );

    let (root, source, db) = setup("folder-file");
    std::fs::remove_file(source.join("lib/data.bin")).unwrap();
    std::fs::create_dir(source.join("lib/data.bin")).unwrap();
    assert_eq!(
        code(approve(&db, &root, &source).0),
        Some("plugin_code_file_unsafe".into())
    );
}

#[test]
fn approve_refuses_file_over_bound_and_total_over_bound() {
    assert_eq!(CODE_FILE_BYTES_MAX, 16 * 1024 * 1024);
    assert_eq!(CODE_BYTES_MAX, 64 * 1024 * 1024);
    let (root, source, db) = setup("bounds");
    let manifest_len = MANIFEST.len() as u64;
    let within = |file: u64, total: u64| {
        captured(&db, || {
            approve_within(&db, &root, &source, 5, Bounds { file, total })
        })
        .0
    };
    assert_eq!(
        code(within(7, 1 << 20)),
        Some("plugin_code_too_large".into())
    );
    assert_eq!(
        code(within(1 << 20, manifest_len + 8 + 3)),
        Some("plugin_code_too_large".into())
    );
    assert!(within(1 << 20, manifest_len + 8 + 4).is_ok());
    assert!(within(manifest_len, 1 << 20).is_ok());
}

#[test]
fn approve_hash_is_stable_and_order_bound() {
    let (root, source, db) = setup("hash");
    let first = approve(&db, &root, &source).0.unwrap().sha256;
    let again = approve(&db, &root, &source).0.unwrap().sha256;
    assert_eq!(first, again);
    let manifest_sha = kernel_common::hash(MANIFEST.as_bytes());
    let text = format!(
        "{manifest_sha} {} plugin.toml\n{} 8 m.wasm\n{} 4 lib/data.bin\n",
        MANIFEST.len(),
        kernel_common::hash(b"\0asm-one"),
        kernel_common::hash(b"data"),
    );
    assert_eq!(first, kernel_common::hash(text.as_bytes()));
    assert_eq!(
        bundle_sha(&[
            ("plugin.toml", MANIFEST.as_bytes()),
            ("m.wasm", b"\0asm-one"),
            ("lib/data.bin", b"data"),
        ]),
        first
    );

    let swapped = MANIFEST.replace(
        "files = [\"m.wasm\", \"lib/data.bin\"]",
        "files = [\"lib/data.bin\", \"m.wasm\"]",
    );
    std::fs::write(source.join("plugin.toml"), swapped).unwrap();
    let reordered = approve(&db, &root, &source).0.unwrap().sha256;
    assert_ne!(first, reordered);
}

#[test]
#[should_panic(expected = "a hashed path holds no space or line break")]
fn bundle_sha_asserts_paths_hold_no_separator() {
    let _ = bundle_sha(&[("a b", b"x")]);
}

#[test]
fn load_reads_only_the_copy_after_source_changes() {
    let (root, source, db) = setup("source-changes");
    let approved = approve(&db, &root, &source).0.unwrap();
    std::fs::write(source.join("m.wasm"), b"\0asm-two").unwrap();
    std::fs::remove_file(source.join("lib/data.bin")).unwrap();
    let loaded = sources::load(&db, &root, "counter").expect("the copy loads");
    assert_eq!(loaded.module, b"\0asm-one");
    assert_eq!(loaded.sha256, approved.sha256);
}

#[test]
fn load_refuses_changed_copy_as_plugin_code_changed() {
    let (root, source, db) = setup("copy-changes");
    approve(&db, &root, &source).0.unwrap();
    let copy = root.join(CODE_FOLDER).join("counter");
    std::fs::write(copy.join("lib/data.bin"), b"DATA").unwrap();
    assert_eq!(
        code(sources::load(&db, &root, "counter")),
        Some("plugin_code_changed".into())
    );
    std::fs::write(copy.join("lib/data.bin"), b"data").unwrap();
    std::fs::write(copy.join("plugin.toml"), MANIFEST.replace("t2", "t3")).unwrap();
    assert_eq!(
        code(sources::load(&db, &root, "counter")),
        Some("plugin_code_changed".into())
    );
}

#[test]
fn load_refuses_missing_or_linked_copy_file() {
    let (root, source, db) = setup("copy-missing");
    assert_eq!(
        code(sources::load(&db, &root, "counter")),
        Some("plugin_code_needs_approval".into())
    );
    approve(&db, &root, &source).0.unwrap();
    let copy = root.join(CODE_FOLDER).join("counter");
    std::fs::remove_file(copy.join("lib/data.bin")).unwrap();
    assert_eq!(
        code(sources::load(&db, &root, "counter")),
        Some("plugin_code_changed".into())
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source.join("lib/data.bin"), copy.join("lib/data.bin")).unwrap();
        assert_eq!(
            code(sources::load(&db, &root, "counter")),
            Some("plugin_code_changed".into())
        );
    }
}

#[test]
fn reapprove_replaces_copy_atomically() {
    let (root, source, db) = setup("reapprove");
    let first = approve(&db, &root, &source).0.unwrap();
    std::fs::write(source.join("m.wasm"), b"\0asm-two").unwrap();
    let store = root.join(CODE_FOLDER);
    std::fs::create_dir_all(store.join(".staging-counter/lib")).unwrap();
    std::fs::write(store.join(".staging-counter/m.wasm"), b"\0asm-half").unwrap();
    std::fs::create_dir_all(store.join(".retired-counter")).unwrap();
    assert_eq!(
        sources::load(&db, &root, "counter").unwrap().module,
        b"\0asm-one",
        "a leftover staging or retired copy is never loaded"
    );
    assert_eq!(store_names(&root), vec!["counter".to_owned()]);

    std::fs::create_dir_all(store.join(".staging-counter")).unwrap();
    std::fs::create_dir_all(store.join(".retired-counter/lib")).unwrap();
    let second = approve(&db, &root, &source).0.unwrap();
    assert_ne!(first.sha256, second.sha256);
    assert_eq!(store_names(&root), vec!["counter".to_owned()]);
    let loaded = sources::load(&db, &root, "counter").unwrap();
    assert_eq!(loaded.module, b"\0asm-two");
    assert_eq!(loaded.sha256, second.sha256);
}

#[test]
fn approve_outside_a_capture_is_refused_and_stages_nothing() {
    let (root, source, db) = setup("no-capture");
    assert_eq!(
        code(sources::approve(&db, &root, &source, 5)),
        Some("plugin_code_store_unavailable".into())
    );
    assert_eq!(
        code(capture(&db, || sources::approve(&db, &root, &source, 5)).0),
        Some("plugin_code_store_unavailable".into()),
        "a capture outside a transaction holds no file work"
    );
    assert!(store_names(&root).is_empty());
}

#[test]
fn a_retired_copy_with_none_in_place_is_put_back() {
    let (root, source, db) = setup("crash-between");
    let first = approve(&db, &root, &source).0.unwrap();
    let store = root.join(CODE_FOLDER);
    std::fs::rename(store.join("counter"), store.join(".retired-counter")).unwrap();
    std::fs::create_dir_all(store.join(".staging-counter")).unwrap();
    std::fs::write(store.join(".staging-counter/m.wasm"), b"\0asm-half").unwrap();
    let loaded = sources::load(&db, &root, "counter").expect("the approved copy is back");
    assert_eq!(loaded.module, b"\0asm-one");
    assert_eq!(loaded.sha256, first.sha256);
    assert_eq!(store_names(&root), vec!["counter".to_owned()]);
}

#[test]
fn reapprove_of_a_plugin_listing_every_file_it_may() {
    let (root, source, db) = setup("flat-max");
    let files: Vec<String> = (0..FILES_MAX).map(|at| format!("f{at}.wasm")).collect();
    for file in &files {
        std::fs::write(source.join(file), file.as_bytes()).unwrap();
    }
    let listed: Vec<String> = files.iter().map(|file| format!("\"{file}\"")).collect();
    let manifest = MANIFEST
        .replace("module = \"m.wasm\"", "module = \"f0.wasm\"")
        .replace(
            "files = [\"m.wasm\", \"lib/data.bin\"]",
            &format!("files = [{}]", listed.join(", ")),
        );
    std::fs::write(source.join("plugin.toml"), manifest).unwrap();
    approve(&db, &root, &source)
        .0
        .expect("the first approval copies");
    std::fs::write(source.join("f1.wasm"), b"changed").unwrap();
    let second = approve(&db, &root, &source)
        .0
        .expect("the copy is replaced");
    assert_eq!(store_names(&root), vec!["counter".to_owned()]);
    assert_eq!(
        sources::load(&db, &root, "counter").unwrap().sha256,
        second.sha256
    );
}

#[test]
fn load_refuses_copy_over_total_bound() {
    let (root, source, db) = setup("load-total");
    approve(&db, &root, &source)
        .0
        .expect("the plugin is approved");
    let manifest_len = MANIFEST.len() as u64;
    let within = |total: u64| {
        load_within(
            &db,
            &root,
            "counter",
            Bounds {
                file: 1 << 20,
                total,
            },
        )
    };
    assert_eq!(
        code(within(manifest_len + 8 + 3)),
        Some("plugin_code_changed".into())
    );
    assert_eq!(
        code(within(manifest_len - 1)),
        Some("plugin_code_changed".into())
    );
    assert!(within(manifest_len + 8 + 4).is_ok());
}

#[test]
fn approve_refuses_hard_linked_file() {
    let outside = fresh("hard-outside");
    std::fs::write(outside.join("secret.bin"), b"secret").unwrap();
    let (root, source, db) = setup("hard-file");
    std::fs::remove_file(source.join("lib/data.bin")).unwrap();
    std::fs::hard_link(outside.join("secret.bin"), source.join("lib/data.bin")).unwrap();
    let (result, events) = approve(&db, &root, &source);
    assert_eq!(code(result), Some("plugin_code_file_unsafe".into()));
    assert!(events.is_empty());
    assert!(!root.join(CODE_FOLDER).join("counter").exists());

    let (root, source, db) = setup("hard-manifest");
    std::fs::hard_link(source.join("plugin.toml"), outside.join("plugin.toml")).unwrap();
    assert_eq!(
        code(approve(&db, &root, &source).0),
        Some("plugin_code_file_unsafe".into())
    );
}

#[test]
fn a_forgotten_plugin_needs_approval_again() {
    let (root, source, db) = setup("forgotten");
    let first = approve(&db, &root, &source).0.unwrap();
    assert_eq!(
        sources::load(&db, &root, "counter").unwrap().sha256,
        first.sha256
    );
    crate::store_log::apply(
        &db,
        &Event::CodeSwitched {
            plugin: "counter".into(),
            enabled: true,
        },
    )
    .unwrap();
    let ((), _) = captured(&db, || {
        crate::store_log::record(
            &db,
            Event::Forgotten {
                plugin: "counter".into(),
            },
        )
        .unwrap();
    });
    assert_eq!(
        code(sources::load(&db, &root, "counter")),
        Some("plugin_code_needs_approval".into()),
        "the same bytes added again ask again"
    );
    for table in ["app_plugin_trust", "app_plugin_state"] {
        let left: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE name='code:counter'"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "{table} keeps no code:counter row");
    }
}
