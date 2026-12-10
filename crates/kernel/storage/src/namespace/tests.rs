use super::*;
use crate::state_log::replay::replay;
use crate::state_log::{AggregateName, FenceCheck};
use rusqlite::Connection;
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// The names these rows log. Input: the stored name. Output: its name, none for another.
fn known(name: &str) -> Option<AggregateName> {
    (name == PLUGINS.name()).then_some(PLUGINS)
}

/// A fence that passes every check. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// An in-memory store with the `state` row, the `events` table and `plugin_records`.
/// Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    crate::state_log::ensure(&db).unwrap();
    initialize(&db).unwrap();
    db
}

/// Runs one namespace write in its own own-write transaction, committed when it succeeds.
/// Inputs: the store and the write. Output: the write's result.
fn write<T>(
    db: &mut Connection,
    act: impl FnOnce(&mut Appender<'_, '_>) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let tx = db.transaction().unwrap();
    let mut log =
        Appender::own(&tx, passing(), known, |revision| Ok(format!("r{revision}"))).unwrap();
    let done = act(&mut log);
    drop(log);
    if done.is_ok() {
        tx.commit().unwrap();
    }
    done
}

/// The namespace of one plugin id. Input: the id. Output: the namespace.
fn ns(plugin: &str) -> Namespace {
    Namespace::for_plugin(plugin).unwrap()
}

/// Puts one value in its own transaction. Inputs: the store, the namespace, the key and the
/// value. Output: the put's result.
fn put_one(
    db: &mut Connection,
    ns: &Namespace,
    key: &str,
    value: &[u8],
) -> Result<(), StorageError> {
    write(db, |log| put(log, ns, key, value, 1))
}

/// Reads one value outside any write. Inputs: the store, the namespace and the key. Output:
/// the value, or none.
fn read(db: &mut Connection, ns: &Namespace, key: &str) -> Option<Vec<u8>> {
    let tx = db.transaction().unwrap();
    get(&tx, ns, key).unwrap()
}

/// Every `plugin_records` row as plugin, key, value and put_seq, sorted. Input: the store.
/// Output: the rows.
fn records(db: &Connection) -> Vec<(String, String, Vec<u8>, i64)> {
    db.prepare("SELECT plugin, key, value, put_seq FROM plugin_records ORDER BY plugin, key")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every log row as seq and body. Input: the store. Output: the rows.
fn bodies(db: &Connection) -> Vec<(i64, Vec<u8>)> {
    db.prepare("SELECT seq, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Whether any log body holds a value's bytes as a put writes them. Inputs: the store and
/// the value. Output: true when one does.
fn logged(db: &Connection, value: &[u8]) -> bool {
    let encoded = BASE64.encode(value);
    bodies(db).iter().any(|(_, body)| {
        body.windows(encoded.len())
            .any(|window| window == encoded.as_bytes())
    })
}

/// Rebuilds `plugin_records` from the log into the live store: the table is emptied, then
/// every Plugins event is applied in order. Input: the store. Output: replay's result.
fn rebuilt(db: &mut Connection) -> Result<(), StorageError> {
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM plugin_records", []).unwrap();
    replay(&tx, PLUGINS, 0, known, |event| apply(&tx, event))?;
    tx.commit().unwrap();
    Ok(())
}

#[test]
fn a_plugin_reads_only_its_own_records() {
    let mut db = store();
    let (alpha, beta) = (ns("alpha"), ns("beta-2"));
    put_one(&mut db, &alpha, "token", b"a").unwrap();
    put_one(&mut db, &beta, "token", b"b").unwrap();
    put_one(&mut db, &beta, "other", b"c").unwrap();

    assert_eq!(read(&mut db, &alpha, "token"), Some(b"a".to_vec()));
    assert_eq!(read(&mut db, &beta, "token"), Some(b"b".to_vec()));
    assert_eq!(read(&mut db, &alpha, "other"), None);
    let tx = db.transaction().unwrap();
    assert_eq!(list(&tx, &alpha, None, 10).unwrap(), ["token"]);
    assert_eq!(list(&tx, &beta, None, 10).unwrap(), ["other", "token"]);
    assert_eq!(list(&tx, &beta, Some("other"), 10).unwrap(), ["token"]);
    assert_eq!(list(&tx, &beta, None, 1).unwrap(), ["other"]);
    drop(tx);
    assert!(write(&mut db, |log| delete(log, &alpha, "other", 1)) == Ok(false));
    assert_eq!(read(&mut db, &beta, "other"), Some(b"c".to_vec()));
}

#[test]
fn a_plugin_id_out_of_shape_is_refused() {
    let refused = Some("namespace_plugin_name".to_string());
    for plugin in ["", "Alpha", "a.b", "a/b", &"a".repeat(PLUGIN_BYTES_MAX + 1)] {
        assert_eq!(
            Namespace::for_plugin(plugin).err().map(|error| error.0),
            refused,
            "{plugin:?}"
        );
    }
    assert!(Namespace::for_plugin(&"a".repeat(PLUGIN_BYTES_MAX)).is_ok());
    assert!(Namespace::for_plugin("a_b-9").is_ok());
}

#[test]
fn put_and_delete_replay_to_the_same_rows() {
    let mut db = store();
    let (alpha, beta) = (ns("alpha"), ns("beta"));
    put_one(&mut db, &alpha, "one", b"1").unwrap();
    put_one(&mut db, &alpha, "two", b"2").unwrap();
    put_one(&mut db, &beta, "one", b"b1").unwrap();
    put_one(&mut db, &alpha, "one", b"1b").unwrap();
    assert_eq!(
        write(&mut db, |log| delete(log, &alpha, "two", 1)),
        Ok(true)
    );
    let live = records(&db);
    assert_eq!(live.len(), 2);

    rebuilt(&mut db).unwrap();

    assert_eq!(records(&db), live);
}

#[test]
fn a_value_of_exactly_value_bytes_max_puts_and_replays() {
    let mut db = store();
    let alpha = ns("alpha");
    let value = vec![0xa5; VALUE_BYTES_MAX];

    put_one(&mut db, &alpha, "big", &value).unwrap();
    let live = records(&db);
    rebuilt(&mut db).unwrap();

    assert_eq!(read(&mut db, &alpha, "big"), Some(value));
    assert_eq!(records(&db), live);
}

#[test]
fn key_and_value_bounds_refuse_before_any_write() {
    let mut db = store();
    let alpha = ns("alpha");
    let before = bodies(&db);
    let key = Some("namespace_key_bounds".to_string());
    let value = Some("namespace_value_bounds".to_string());
    let long_key = "k".repeat(KEY_BYTES_MAX + 1);
    for (name, bytes, refused) in [
        ("", &b"v"[..], &key),
        (long_key.as_str(), &b"v"[..], &key),
        ("a\nb", &b"v"[..], &key),
        ("ok", &vec![0; VALUE_BYTES_MAX + 1][..], &value),
    ] {
        assert_eq!(
            put_one(&mut db, &alpha, name, bytes)
                .err()
                .map(|error| error.0),
            *refused,
            "{name:?}"
        );
    }
    assert_eq!(
        write(&mut db, |log| delete(log, &alpha, "", 1))
            .err()
            .map(|error| error.0),
        key
    );
    assert_eq!(bodies(&db), before);
    assert!(records(&db).is_empty());
    assert!(put_one(&mut db, &alpha, &"k".repeat(KEY_BYTES_MAX), b"v").is_ok());
}

#[test]
fn the_row_cap_and_the_byte_cap_refuse_the_next_put() {
    let mut db = store();
    let rows = ns("rows");
    write(&mut db, |log| {
        for index in 0..RECORDS_PER_PLUGIN_MAX {
            put(log, &rows, &format!("k{index}"), b"v", 1)?;
        }
        Ok(())
    })
    .unwrap();
    let full = Some("namespace_full".to_string());
    assert_eq!(
        put_one(&mut db, &rows, "one_more", b"v").err().map(|e| e.0),
        full
    );
    assert!(
        put_one(&mut db, &rows, "k0", b"w").is_ok(),
        "a replace stays under the row cap"
    );

    let bytes = ns("bytes");
    let value = vec![1; VALUE_BYTES_MAX];
    let fits = BYTES_PER_PLUGIN_MAX / (VALUE_BYTES_MAX as u64 + 4);
    write(&mut db, |log| {
        for index in 0..fits {
            put(log, &bytes, &format!("{index:04}"), &value, 1)?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(
        put_one(&mut db, &bytes, "next", &value).err().map(|e| e.0),
        full
    );
    assert!(
        put_one(&mut db, &bytes, "tiny", b"t").is_ok(),
        "the byte cap is a total"
    );
}

#[test]
fn a_put_without_a_fence_is_refused() {
    let mut db = store();
    let alpha = ns("alpha");
    let checks = std::rc::Rc::new(Cell::new(0));
    let counted = std::rc::Rc::clone(&checks);
    let fence: FenceCheck = Box::new(move |_| {
        counted.set(counted.get() + 1);
        if counted.get() == 1 {
            Ok(())
        } else {
            Err(StorageError("fence_refused".into()))
        }
    });
    let tx = db.transaction().unwrap();
    let mut log = Appender::own(&tx, fence, known, |revision| Ok(format!("r{revision}"))).unwrap();

    let refused = put(&mut log, &alpha, "key", b"value", 1);

    assert_eq!(refused, Err(StorageError("fence_refused".into())));
    drop(log);
    drop(tx);
    assert!(records(&db).is_empty());
    assert!(bodies(&db).is_empty());
    assert!(checks.get() >= 2);
}

#[test]
fn delete_leaves_no_earlier_value_in_the_log() {
    let mut db = store();
    let alpha = ns("alpha");
    put_one(&mut db, &alpha, "key", b"the-old-value").unwrap();
    assert!(logged(&db, b"the-old-value"));

    assert_eq!(
        write(&mut db, |log| delete(log, &alpha, "key", 1)),
        Ok(true)
    );

    assert!(!logged(&db, b"the-old-value"));
    assert_eq!(read(&mut db, &alpha, "key"), None);
}

#[test]
fn a_replacing_put_leaves_no_earlier_value_in_the_log() {
    let mut db = store();
    let alpha = ns("alpha");
    put_one(&mut db, &alpha, "key", b"the-old-value").unwrap();

    put_one(&mut db, &alpha, "key", b"the-new-value").unwrap();

    assert!(!logged(&db, b"the-old-value"));
    assert!(logged(&db, b"the-new-value"));
    assert_eq!(
        read(&mut db, &alpha, "key"),
        Some(b"the-new-value".to_vec())
    );
}

#[test]
fn a_put_redacts_only_the_seq_it_replaces() {
    let mut db = store();
    let alpha = ns("alpha");
    put_one(&mut db, &alpha, "kept", b"kept-value").unwrap();
    put_one(&mut db, &alpha, "key", b"first").unwrap();
    let before = bodies(&db);

    put_one(&mut db, &alpha, "key", b"second").unwrap();

    let after = bodies(&db);
    let replaced = records(&db)
        .iter()
        .find(|(_, key, _, _)| key == "key")
        .map(|(_, _, _, seq)| *seq)
        .unwrap();
    let changed: Vec<i64> = before
        .iter()
        .zip(&after)
        .filter(|(old, new)| old.1 != new.1)
        .map(|(old, _)| old.0)
        .collect();
    assert_eq!(changed.len(), 1, "one earlier body tombstoned");
    assert_eq!(
        after[(changed[0] - 1) as usize].1,
        crate::state_log::TOMBSTONE
    );
    assert!(replaced > changed[0]);
    assert!(logged(&db, b"kept-value"));
}

#[test]
fn replay_sets_put_seq_from_the_event() {
    let mut db = store();
    let alpha = ns("alpha");
    put_one(&mut db, &alpha, "one", b"1").unwrap();
    put_one(&mut db, &alpha, "two", b"2").unwrap();
    put_one(&mut db, &alpha, "one", b"3").unwrap();
    let puts: Vec<i64> = db
        .prepare("SELECT seq FROM state_log WHERE kind=?1 AND body<>?2 ORDER BY seq")
        .unwrap()
        .query_map(params![RECORD_PUT, crate::state_log::TOMBSTONE], |row| {
            row.get(0)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    db.execute("UPDATE plugin_records SET put_seq=999", [])
        .unwrap();

    rebuilt(&mut db).unwrap();

    let seqs: Vec<i64> = records(&db).iter().map(|(_, _, _, seq)| *seq).collect();
    assert_eq!(
        seqs,
        [puts[1], puts[0]],
        "one at its replacing put, two at its put"
    );
}

#[cfg(unix)]
#[test]
fn the_namespace_walk_panics_naming_a_folder_link() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("real")).unwrap();
    std::fs::write(root.path().join("real/a.rs"), "fn a() {}\n").unwrap();
    std::os::unix::fs::symlink(root.path().join("real"), root.path().join("linked")).unwrap();

    let cause = std::panic::catch_unwind(|| crate::tests::files(root.path(), ".rs"))
        .expect_err("the walk panics");
    let said = cause.downcast_ref::<String>().cloned().unwrap_or_default();

    assert!(
        said.contains(&format!("{:?}", root.path().join("linked"))),
        "{said}"
    );
}

#[test]
fn the_namespace_walk_skips_nested_checkouts_and_the_claude_folder() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/kept.rs"), "fn kept() {}\n").unwrap();
    std::fs::create_dir(root.path().join("nested")).unwrap();
    std::fs::write(root.path().join("nested/.git"), "gitdir: elsewhere\n").unwrap();
    std::fs::write(root.path().join("nested/planted.rs"), "fn p() {}\n").unwrap();
    std::fs::create_dir_all(root.path().join(".claude/worktrees/one")).unwrap();
    std::fs::write(
        root.path().join(".claude/worktrees/one/planted.rs"),
        "fn p() {}\n",
    )
    .unwrap();

    let found = crate::tests::files(root.path(), ".rs");

    assert_eq!(found, vec![root.path().join("src/kept.rs")]);
}

/// Whether a source file may name a plugin's namespace without the gateway's grant check.
/// Input: the path from the repo root. Output: true for the bus gateway's source, the
/// storage crate's own test-only files that make a namespace (its namespace tests and its
/// perf rows), the one engine budget row that times a plugin write through the engine's
/// own appender and the host's projects namespace test fixture; false for every other file.
fn exempt(path: &Path) -> bool {
    path.starts_with("crates/kernel/bus_gateway/src")
        || path == Path::new("crates/kernel/storage/src/namespace/tests.rs")
        || path == Path::new("crates/kernel/storage/src/perf_tests.rs")
        || path.starts_with("crates/kernel/storage/src/perf_tests")
        || path == Path::new("crates/crazyagent/src/storage/migrations/tests/pins/budget.rs")
        || path == Path::new("apps/host/src/projects_ns_tests.rs")
}

/// Whether a path names test-only source: a `tests` folder, a `tests.rs` or `*_tests.rs`
/// file, or a `perf_tests` folder or `perf_tests.rs` file, each matched as a whole name.
/// Input: the path from the repo root. Output: the answer.
fn test_only(path: &Path) -> bool {
    let named = |part: &str| {
        part == "tests"
            || part == "tests.rs"
            || part.ends_with("_tests.rs")
            || part == "perf_tests"
            || part == "perf_tests.rs"
    };
    path.iter().any(|part| part.to_str().is_some_and(named))
}

#[test]
fn a_storage_perf_row_is_exempt_and_product_code_is_not() {
    for path in [
        "crates/kernel/storage/src/perf_tests.rs",
        "crates/kernel/storage/src/perf_tests/store.rs",
        "crates/crazyagent/src/storage/migrations/tests/pins/budget.rs",
        "apps/host/src/projects_ns_tests.rs",
    ] {
        assert!(exempt(Path::new(path)), "{path}");
        assert!(test_only(Path::new(path)), "{path}");
    }
    for path in [
        "crates/kernel/storage/src/namespace.rs",
        "crates/kernel/storage/src/lib.rs",
        "crates/crazyagent/src/lib.rs",
        "crates/kernel/processes/src/perf_tests/update.rs",
        "crates/crazyagent/src/storage/migrations.rs",
        "crates/crazyagent/src/storage/migrations/tests/pins/restore.rs",
        "crates/crazyagent/src/storage/migrations/tests/pins",
        "apps/host/src/sdk_storage.rs",
    ] {
        assert!(!exempt(Path::new(path)), "{path}");
    }
    for path in [
        "crates/kernel/storage/src/namespace.rs",
        "crates/crazyagent/src/storage/migrations.rs",
        "crates/kernel/bus_gateway/src/lib.rs",
        "crates/x/src/contests.rs",
        "crates/x/src/latests.rs",
        "crates/x/src/perf_testsx.rs",
        "crates/x/src/perf_testsx/a.rs",
    ] {
        assert!(!test_only(Path::new(path)), "{path}");
    }
}

/// Every `storage.*` provider outside the gateway that mints a namespace: the engine's and
/// the host's, each only for the caller id the bus set.
const STORAGE_PROVIDERS: [&str; 2] = [
    "crates/crazyagent/src/sdk_storage.rs",
    "apps/host/src/sdk_storage.rs",
];

/// The one mint a storage provider holds: `fn own(caller)` over the bus-set caller id.
const MINT: &str = "fn own(caller: &str) -> Result<Namespace, Refusal> {\n    \
                    Namespace::for_plugin(caller).map_err(refusal)\n}";

/// Checks a storage provider mints a namespace in one place only, `fn own(caller)`, and
/// that every use of it passes the bus-set `caller`, never an input. An `Appender::own(`
/// opens the state log and is no use of the mint. Input: the provider's code. Output: none.
fn provider_mints_only_the_callers_own(code: &str) {
    assert_eq!(code.matches("Namespace::for_plugin").count(), 1, "one mint");
    assert!(code.contains(MINT), "the one mint is fn own(caller)");
    let uses: Vec<&str> = code
        .match_indices("own(")
        .filter(|(at, _)| {
            let before = code[..*at].chars().next_back();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                && !code[..*at].ends_with("fn ")
                && !code[..*at].ends_with("Appender::")
        })
        .map(|(at, _)| &code[at..(at + "own(caller)".len()).min(code.len())])
        .collect();
    assert_eq!(uses.len(), 4, "the four calls of fn own: {uses:?}");
    assert!(
        uses.iter().all(|call| *call == "own(caller)"),
        "every call passes the caller: {uses:?}"
    );
}

#[test]
fn namespace_is_made_only_by_the_bus_gateway() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let lib = std::fs::read_to_string(repo.join("crates/kernel/storage/src/lib.rs")).unwrap();
    let lines: Vec<&str> = lib.lines().map(str::trim).collect();
    let at = lines
        .iter()
        .position(|line| *line == "mod perf_tests;")
        .expect("lib.rs declares perf_tests");
    assert!(
        at > 0 && lines[at - 1] == "#[cfg(test)]",
        "perf_tests stays test code"
    );
    let walked: Vec<PathBuf> = ["crates", "apps", "plugins"]
        .iter()
        .flat_map(|top| crate::tests::files(&repo.join(top), ".rs"))
        .collect();
    assert!(walked.len() > 100, "the walk reads the workspace");
    assert!(
        walked
            .iter()
            .any(|path| path.ends_with("namespace/tests.rs"))
    );
    assert!(
        walked
            .iter()
            .any(|path| path.ends_with("storage/src/perf_tests.rs"))
    );
    assert!(
        walked
            .iter()
            .any(|path| path.ends_with("migrations/tests/pins/budget.rs"))
    );
    for path in &walked {
        let path = path.strip_prefix(&repo).unwrap();
        if exempt(path) && !path.starts_with("crates/kernel/bus_gateway/src") {
            assert!(
                test_only(path),
                "an exempt file outside the gateway is not test code: {path:?}"
            );
        }
    }

    for provider in STORAGE_PROVIDERS {
        let code = std::fs::read_to_string(repo.join(provider)).unwrap();
        provider_mints_only_the_callers_own(&code);
    }

    let callers: Vec<&PathBuf> = walked
        .iter()
        .filter(|path| !exempt(path.strip_prefix(&repo).unwrap()))
        .filter(|path| {
            !STORAGE_PROVIDERS
                .iter()
                .any(|provider| path.ends_with(provider))
        })
        .filter(|path| {
            std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("read {path:?}: {error}"))
                .contains("Namespace::for_plugin")
        })
        .collect();

    assert!(callers.is_empty(), "{callers:?}");
}

/// A provider's code for the check's rows: the mint text, then one line per call of it.
/// Inputs: the mint and the calls. Output: the code.
fn fixture(mint: &str, calls: &[&str]) -> String {
    let mut code = mint.to_owned();
    for call in calls {
        code.push_str(&format!("\nlet ns = {call}?;"));
    }
    code
}

#[test]
fn every_storage_provider_mints_only_the_callers_own() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for provider in STORAGE_PROVIDERS {
        let code = std::fs::read_to_string(repo.join(provider)).unwrap();
        provider_mints_only_the_callers_own(&code);
    }
}

#[test]
fn an_appender_open_is_not_a_call_of_own() {
    let mut code = fixture(MINT, &["own(caller)"; 4]);
    code.push_str("\nAppender::own(self.tx, check, known, writer.body)?;");
    provider_mints_only_the_callers_own(&code);
}

#[test]
#[should_panic(expected = "one mint")]
fn two_mints_trip_the_provider_check() {
    let mut code = fixture(MINT, &["own(caller)"; 4]);
    code.push_str("\nlet other = Namespace::for_plugin(key);");
    provider_mints_only_the_callers_own(&code);
}

#[test]
#[should_panic(expected = "the one mint is fn own(caller)")]
fn a_mint_outside_fn_own_caller_trips_the_provider_check() {
    let mint = "fn own(input: &str) -> Result<Namespace, Refusal> {\n    \
                Namespace::for_plugin(input).map_err(refusal)\n}";
    provider_mints_only_the_callers_own(&fixture(mint, &["own(caller)"; 4]));
}

#[test]
#[should_panic(expected = "the four calls of fn own")]
fn three_calls_of_own_trip_the_provider_check() {
    provider_mints_only_the_callers_own(&fixture(MINT, &["own(caller)"; 3]));
}

#[test]
#[should_panic(expected = "every call passes the caller")]
fn own_of_an_input_trips_the_provider_check() {
    let calls = ["own(caller)", "own(caller)", "own(caller)", "own(input)"];
    provider_mints_only_the_callers_own(&fixture(MINT, &calls));
}

#[test]
#[should_panic(expected = "every call passes the caller")]
fn a_path_qualified_own_of_an_input_trips_the_provider_check() {
    let calls = [
        "own(caller)",
        "own(caller)",
        "own(caller)",
        "self::own(input)",
    ];
    provider_mints_only_the_callers_own(&fixture(MINT, &calls));
}
