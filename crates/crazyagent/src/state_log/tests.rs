use super::*;
use kernel_storage::state_log::replay;
use kernel_storage::state_log::{
    BODY_BYTES_MAX, Chunk, Draft, KIND_BYTES_MAX, SNAPSHOT_CHUNK, SNAPSHOT_DONE,
    TRANSACTION_EVENTS_MAX, verify_snapshot,
};
use rusqlite::{Connection, params};
use serde_json::json;
use sha2::{Digest, Sha256};
use walk::{draft_kinds, has_word, hides_draft, log_scoped, sources};

mod walk;

/// An in-memory engine store holding only the `state` row, as storage.rs creates it.
/// Output: the connection, at revision 0.
fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    fence::seed(&db);
    db
}

/// A worktrees event with the given body. Input: the body. Output: the draft.
fn draft(body: &[u8]) -> Draft<'_> {
    Draft {
        aggregate: Aggregate::Worktrees.into(),
        kind: "WorktreeAllocated",
        schema: 1,
        at_ms: 7,
        body,
    }
}

/// The refusal code of a result, none when it succeeded. Input: the result. Output: the code.
fn code<T, E: Into<EngineError>>(result: Result<T, E>) -> Option<String> {
    result.err().map(|error| error.into().0)
}

/// Every logged event's seq, revision, aggregate and kind, in seq order. Input: the
/// connection. Output: the rows.
fn logged(db: &Connection) -> Vec<(i64, i64, String, String)> {
    let mut statement = db
        .prepare("SELECT seq, revision, aggregate, kind FROM state_log ORDER BY seq")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The store's `state` revision. Input: the connection. Output: the revision.
fn revision(db: &Connection) -> i64 {
    db.query_row("SELECT revision FROM state WHERE id=1", [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// Three one-row chunks of the worktrees table. Output: the chunks.
fn chunks() -> Vec<Chunk> {
    (0..3)
        .map(|index| Chunk {
            table: "worktrees".into(),
            rows: vec![json!({ "id": index })],
        })
        .collect()
}

/// The writer accepts only the names replay reads, the closed
/// [`Aggregate`] set, so a well-formed name such as `custom` is refused by an append and by a
/// snapshot before any row is written, and replay of the log still reads every row.
#[test]
fn a_name_replay_cannot_read_is_refused_by_an_append_and_a_snapshot() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let custom = AggregateName::new("custom");

    let appended = log.append(&Draft {
        aggregate: custom,
        ..draft(b"{}")
    });
    let snapshot = log.snapshot(custom, 7, chunks());

    assert_eq!(code(appended), Some("state_log_aggregate_unknown".into()));
    assert_eq!(code(snapshot), Some("state_log_aggregate_unknown".into()));
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 1);
    tx.commit().unwrap();
    assert_eq!(logged(&db).len(), 1);
}

#[test]
fn each_own_transaction_moves_the_revision_once_and_numbers_its_events_after_the_last() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 1);
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 2);
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    assert_eq!(log.revision(), 2);
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 3);
    tx.commit().unwrap();
    assert_eq!(revision(&db), 2);
    let kind = || "WorktreeAllocated".to_string();
    let worktrees = || "worktrees".to_string();
    assert_eq!(
        logged(&db),
        vec![
            (1, 1, worktrees(), kind()),
            (2, 1, worktrees(), kind()),
            (3, 2, worktrees(), kind()),
        ]
    );
}

#[test]
fn an_owner_append_takes_the_revision_its_request_moved_and_refuses_a_stale_or_lower_one() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    assert_eq!(
        code(crate::state_log::owner(&tx, 0, fence::engine())),
        Some("state_log_revision_not_newer".into())
    );
    drop(tx);
    db.execute("UPDATE state SET revision=5 WHERE id=1", [])
        .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        code(crate::state_log::owner(&tx, 4, fence::engine())),
        Some("state_log_revision_stale".into())
    );
    let mut log = crate::state_log::owner(&tx, 5, fence::engine()).unwrap();
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 1);
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        code(crate::state_log::owner(&tx, 5, fence::engine())),
        Some("state_log_revision_not_newer".into()),
        "a second appending transaction must move the revision again"
    );
    tx.execute("UPDATE state SET revision=3 WHERE id=1", [])
        .unwrap();
    assert_eq!(
        code(crate::state_log::owner(&tx, 3, fence::engine())),
        Some("state_log_revision_not_newer".into()),
        "a revision lower than the last logged one is refused"
    );
    drop(tx);
    assert_eq!(revision(&db), 5);
    assert_eq!(logged(&db).len(), 1);
}

#[test]
fn an_own_writer_is_refused_once_the_revision_is_exhausted() {
    let mut db = db();
    db.execute("UPDATE state SET revision=?1 WHERE id=1", [i64::MAX])
        .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        code(crate::state_log::own(&tx, fence::engine())),
        Some("state_log_revision_exhausted".into())
    );
}

#[test]
fn a_body_at_the_cap_is_kept_and_one_byte_over_is_refused() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let full = vec![b'x'; BODY_BYTES_MAX];
    assert_eq!(log.append(&draft(&full)).unwrap(), 1);
    let over = vec![b'x'; BODY_BYTES_MAX + 1];
    assert_eq!(
        code(log.append(&draft(&over))),
        Some("state_log_body_bounds".into())
    );
    assert_eq!(logged(&tx).len(), 1);
}

#[test]
fn a_kind_schema_or_time_out_of_bounds_is_refused_and_snapshot_kinds_are_reserved() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let longest = "k".repeat(KIND_BYTES_MAX);
    let too_long = "k".repeat(KIND_BYTES_MAX + 1);
    let base = draft(b"{}");
    assert_eq!(
        log.append(&Draft {
            kind: &longest,
            ..base
        })
        .unwrap(),
        1
    );
    for kind in ["", too_long.as_str(), "Two words", "Kind\n"] {
        assert_eq!(
            code(log.append(&Draft { kind, ..base })),
            Some("state_log_kind".into()),
            "{kind:?}"
        );
    }
    for kind in [SNAPSHOT_CHUNK, SNAPSHOT_DONE] {
        assert_eq!(
            code(log.append(&Draft { kind, ..base })),
            Some("state_log_kind_reserved".into())
        );
    }
    assert_eq!(
        code(log.append(&Draft { schema: 0, ..base })),
        Some("state_log_schema".into())
    );
    assert_eq!(
        code(log.append(&Draft {
            at_ms: i64::MAX as u64 + 1,
            ..base
        })),
        Some("state_log_at_ms".into())
    );
    assert_eq!(logged(&tx).len(), 1);
}

#[test]
fn an_append_past_the_last_possible_seq_is_refused() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    tx.execute(
        "INSERT INTO state_log VALUES (?1,1,'worktrees','Planted',1,0,x'')",
        [i64::MAX],
    )
    .unwrap();
    assert_eq!(
        code(log.append(&draft(b"{}"))),
        Some("state_log_seq_exhausted".into())
    );
}

#[test]
fn one_transaction_holds_at_most_its_bound_of_events() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let last = TRANSACTION_EVENTS_MAX as u64;
    for seq in 1..last {
        assert_eq!(log.append(&draft(b"")).unwrap(), seq);
    }
    let one: Vec<Chunk> = chunks().into_iter().take(1).collect();
    assert_eq!(
        code(log.snapshot(Aggregate::Worktrees, 9, one)),
        Some("state_log_transaction_full".into()),
        "a one-chunk run needs two places and one is left"
    );
    assert_eq!(logged(&tx).len(), TRANSACTION_EVENTS_MAX - 1);
    assert_eq!(log.snapshot(Aggregate::Ide, 9, Vec::new()).unwrap(), last);
    assert_eq!(
        code(log.append(&draft(b""))),
        Some("state_log_transaction_full".into())
    );
    assert_eq!(logged(&tx).len(), TRANSACTION_EVENTS_MAX);
}

#[test]
fn the_log_and_the_revision_roll_back_with_their_transaction() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 1);
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    assert_eq!(log.append(&draft(b"{}")).unwrap(), 2);
    drop(tx);
    assert_eq!(revision(&db), 1);
    assert_eq!(logged(&db).len(), 1);
}

#[test]
fn a_snapshot_run_verifies_and_a_missing_or_changed_chunk_fails_its_hash() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let done = log.snapshot(Aggregate::Worktrees, 9, chunks()).unwrap();
    let empty = log.snapshot(Aggregate::Ide, 9, Vec::new()).unwrap();
    tx.commit().unwrap();
    assert_eq!((done, empty), (4, 5));
    let kinds: Vec<String> = logged(&db).into_iter().map(|row| row.3).collect();
    assert_eq!(
        kinds,
        [
            SNAPSHOT_CHUNK,
            SNAPSHOT_CHUNK,
            SNAPSHOT_CHUNK,
            SNAPSHOT_DONE,
            SNAPSHOT_DONE
        ]
    );
    assert_eq!(verify_snapshot(&db, done), Ok(()));
    assert_eq!(verify_snapshot(&db, empty), Ok(()));
    assert_eq!(
        code(verify_snapshot(&db, 2)),
        Some("state_log_snapshot_missing".into())
    );
    assert_eq!(
        code(verify_snapshot(&db, 99)),
        Some("state_log_snapshot_missing".into())
    );
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM state_log WHERE seq=2", []).unwrap();
    assert_eq!(
        code(verify_snapshot(&tx, done)),
        Some("state_log_snapshot_hash".into())
    );
    drop(tx);
    let tx = db.transaction().unwrap();
    tx.execute(
        "UPDATE state_log SET body=CAST(replace(CAST(body AS TEXT), '\"id\":1', '\"id\":7') AS BLOB) WHERE seq=2",
        [],
    )
    .unwrap();
    assert_eq!(
        code(verify_snapshot(&tx, done)),
        Some("state_log_snapshot_hash".into())
    );
    drop(tx);
    assert_eq!(verify_snapshot(&db, done), Ok(()));
}

#[test]
fn a_closing_event_whose_hash_covers_rows_that_are_not_its_chunks_is_refused() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    log.append(&draft(b"a")).unwrap();
    log.append(&draft(b"b")).unwrap();
    let sha256 = format!("{:x}", Sha256::digest(b"ab"));
    let body =
        serde_json::to_vec(&json!({ "aggregate": "worktrees", "chunks": 2, "sha256": sha256 }))
            .unwrap();
    tx.execute(
        "INSERT INTO state_log VALUES (3,1,'worktrees',?1,1,0,?2)",
        params![SNAPSHOT_DONE, body],
    )
    .unwrap();
    assert_eq!(
        code(verify_snapshot(&tx, 3)),
        Some("state_log_snapshot_chunks".into())
    );
}

#[test]
fn a_snapshot_chunk_over_the_cap_is_refused_before_any_chunk_is_appended() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let mut run = chunks();
    run.push(Chunk {
        table: "worktrees".into(),
        rows: vec![json!("x".repeat(BODY_BYTES_MAX))],
    });
    assert_eq!(
        code(log.snapshot(Aggregate::Worktrees, 9, run)),
        Some("state_log_chunk_bounds".into())
    );
    assert_eq!(logged(&tx).len(), 0);
}

/// Every kind a writer appends to the log. [`no_event_body_can_carry_a_secret`] holds a body
/// rule for each and fails for a kind listed here without one.
const KINDS: [&str; 64] = [
    SNAPSHOT_CHUNK,
    SNAPSHOT_DONE,
    replay::PROCESS_EXITED,
    crate::project_setup::removed::event::KIND,
    crate::master_session::SESSION_DELETED,
    crate::sessions_log::KIND_SESSION,
    crate::sessions_log::KIND_ENTRY,
    crate::sessions_log::KIND_ENTRIES_DROPPED,
    crate::sessions_log::KIND_TEXT,
    crate::sessions_log::KIND_TEXTS_DROPPED,
    crate::sessions_log::KIND_TURN,
    crate::sessions_log::KIND_PREPARATION,
    crate::sessions_log::KIND_RESOLVE,
    crate::sessions_log::KIND_RESOLVES_DROPPED,
    crate::sessions_log::KIND_PROFILE,
    crate::sessions_log::KIND_PROFILES_DROPPED,
    crate::worktrees::log::KIND_ADMITTED,
    crate::worktrees::log::KIND_RESERVED,
    crate::worktrees::log::KIND_SAVED,
    crate::ide::log::IDE_ASKED,
    crate::ide::log::RUN_MODE_SET,
    crate::ide::log::FILE_UNLOCKED,
    crate::ide::log::WORKSPACE_WRITTEN,
    crate::ide::log::WORKSPACE_FORGOTTEN,
    crate::landing_log::AGENT_BRANCH_SET,
    crate::landing_log::AGENT_BRANCH_FORGOTTEN,
    crate::landing_log::BASE_SET,
    crate::landing_log::BASE_FORGOTTEN,
    crate::landing_log::OWNER_EDIT_KEPT,
    crate::landing_log::OWNER_EDITS_SETTLED,
    crate::landing_log::OWNER_EDITS_DROPPED,
    crate::landing_log::OWNER_EDITS_FORGOTTEN,
    crate::landing_log::WORKTREE_OWNER_EDITS_FORGOTTEN,
    crate::landing_log::CHANGE_SET_NUMBERED,
    crate::landing_log::BASELINE_APPROVED,
    crate::landing_log::PUBLISH_PROMPT_SNOOZED,
    crate::landing_log::PUBLISH_PROMPT_NEVER,
    crate::landing_log::CHANGE_SET_SAVED,
    crate::landing_log::RULE_REQUEST_SAVED,
    crate::landing_log::VERIFICATION_SAVED,
    crate::landing_log::VERIFICATION_FORGOTTEN,
    crate::memory::log::KIND,
    crate::settings_log::KIND_SANDBOX,
    crate::settings_log::KIND_CLEANUP,
    crate::settings_log::KIND_QUIT,
    crate::settings_log::KIND_RETRY,
    crate::settings_log::KIND_HARNESS_UPDATE,
    crate::settings_log::KIND_INSTRUCTION_APP,
    crate::settings_log::KIND_INSTRUCTION,
    crate::settings_log::KIND_ROADMAP,
    crate::settings_log::KIND_STEPS,
    crate::settings_log::KIND_TIME,
    crate::settings_log::KIND_FRAMES,
    crate::settings_log::KIND_COMPACTION,
    crate::settings_log::KIND_PLUGIN_EVENTS_KEEP,
    crate::settings_log::KIND_PROFILE,
    crate::sdk_slice::KIND_CALL_REFUSED,
    kernel_plugin_host::store_log::KINDS[0],
    kernel_plugin_host::store_log::KINDS[1],
    kernel_plugin_host::store_log::KINDS[2],
    kernel_plugin_host::store_log::KINDS[3],
    kernel_plugin_host::store_log::KINDS[4],
    kernel_plugin_host::store_log::KINDS[5],
    kernel_plugin_host::store_log::KINDS[6],
    kernel_plugin_host::store_log::KINDS[7],
];

/// The one body key per kind that may hold free text, each by name (leader 07:16, A): a file
/// path inside a worktree, which decodes only through `landing::owner_edit::check_path`, so
/// it is never empty, absolute, NUL-bearing, `.` or `..` in a part, or over its byte bound.
const FREE_FORM: [(&str, &str); 2] = [
    (crate::ide::log::FILE_UNLOCKED, "path"),
    (crate::landing_log::OWNER_EDIT_KEPT, "path"),
];

/// The source files outside tests that name the log's appender or build one of its drafts,
/// as paths under `src` in sorted order, each with the kinds its drafts may name: the code
/// after `kind:` with its spaces removed, the constants of its own kinds. ide/log.rs and
/// landing_log.rs write `change.kind()`, which maps each `Change` variant to one of theirs;
/// app_plugins/log.rs writes `event.kind()`, one of the plugin store's kinds.
const WRITERS: [(&str, &[&str]); 13] = [
    ("app_plugins/log.rs", &["event.kind()"]),
    ("ide/log.rs", &["change.kind()"]),
    ("landing_log.rs", &["change.kind()"]),
    ("memory/log.rs", &["KIND"]),
    ("project_setup/removed/event.rs", &["KIND"]),
    ("sdk_emit.rs", &["plugin_kind"]),
    ("sdk_slice.rs", &["KIND_CALL_REFUSED"]),
    ("sdk_storage.rs", &["RecordPut", "RecordDeleted"]),
    (
        "sessions_log.rs",
        &[
            "KIND_SESSION",
            "KIND_ENTRY",
            "KIND_ENTRIES_DROPPED",
            "KIND_TEXT",
            "KIND_TEXTS_DROPPED",
            "KIND_TURN",
            "KIND_PREPARATION",
            "KIND_RESOLVE",
            "KIND_RESOLVES_DROPPED",
            "KIND_PROFILE",
            "KIND_PROFILES_DROPPED",
        ],
    ),
    (
        "settings_log.rs",
        &[
            "KIND_SANDBOX",
            "KIND_CLEANUP",
            "KIND_QUIT",
            "KIND_RETRY",
            "KIND_HARNESS_UPDATE",
            "KIND_INSTRUCTION_APP",
            "KIND_INSTRUCTION",
            "KIND_ROADMAP",
            "KIND_STEPS",
            "KIND_TIME",
            "KIND_FRAMES",
            "KIND_COMPACTION",
            "KIND_PLUGIN_EVENTS_KEEP",
            "KIND_PROFILE",
        ],
    ),
    ("state_log.rs", &["SNAPSHOT_CHUNK", "SNAPSHOT_DONE"]),
    ("storage/master_session/delete.rs", &["SESSION_DELETED"]),
    (
        "worktrees/log.rs",
        &["KIND_ADMITTED", "KIND_RESERVED", "KIND_SAVED"],
    ),
];

/// The writers outside this module that take a snapshot, each with the only tables its runs
/// may carry. A run copies those tables' stored columns as they stand, rows the typed events
/// wrote; the run does not check them again.
const SNAPSHOTS: [(&str, &[&str]); 5] = [
    (
        "worktrees/log.rs",
        &["repository_admissions", "worktree_leases"],
    ),
    (
        "landing_log.rs",
        &[
            "landing_change_sets",
            "github_rule_requests",
            "verification_baselines",
            "verification_candidates",
            "verification_attempts",
            "landing_agent_branches",
            "landing_bases",
            "landing_owner_edits",
            "landing_change_set_numbers",
            "verification_current",
            "github_publish_prompt",
        ],
    ),
    (
        "settings_log.rs",
        &[
            "sandbox_settings",
            "agent_cleanup_settings",
            "agent_quit_settings",
            "provider_retry_settings",
            "harness_update_settings",
            "agent_instruction_app_settings",
            "agent_instruction_settings",
            "roadmap_status_settings",
            "configured_master_steps",
            "configured_master_time",
            "configured_master_frames",
            "log_compaction_settings",
            "plugin_events_keep_settings",
            "user_profile",
        ],
    ),
    (
        "memory/log.rs",
        &[
            "knowledge_principals",
            "knowledge_sources",
            "knowledge_activity",
            "knowledge_nominations",
            "knowledge_entries",
            "knowledge_heads",
            "knowledge_globals",
            "knowledge_jobs",
            "knowledge_watermarks",
            "memory_library",
            "memory_settings",
            "memory_agent_scope",
            "asset_sources",
            "asset_snapshots",
        ],
    ),
    (
        "sessions_log.rs",
        &[
            "master_sessions",
            "conversation_entries",
            "agent_texts",
            "master_turns",
            "master_preparations",
            "master_waiting_resolves",
            "configured_master_profiles",
        ],
    ),
];

/// A lease record as the worktrees events carry it, of task t1 in /repo under the engine's
/// branch. Output: the record as JSON.
fn lease_sample() -> serde_json::Value {
    let identity = json!({"device": 1, "inode": 2});
    json!({
        "lease": {
            "project_id": "app",
            "task_id": "t1",
            "repository": "/repo",
            "path": format!("/repo/.wt/{}", "a".repeat(64)),
            "branch": format!("crazyagent/{}", "a".repeat(64)),
            "owner_session": "s1",
            "native_descendant": null,
            "state": "Reserved"
        },
        "admission": {"repository": "/repo", "root": identity, "metadata": identity},
        "head": "0".repeat(40),
        "directory": null,
        "metadata": null
    })
}

/// Checks that a worktrees snapshot run carries only the tables [`SNAPSHOTS`] names for
/// worktrees/log.rs, on a store holding both worktree tables. Output: none.
fn worktrees_runs_carry_only_their_named_tables() {
    let (writer, named) = SNAPSHOTS[0];
    assert_eq!(writer, "worktrees/log.rs");
    let mut db = db();
    crate::worktrees::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    crate::worktrees::log::snapshot(&mut log, 9).unwrap();
    drop(log);
    let tables = chunk_tables(&tx);
    assert_eq!(tables.len(), named.len(), "one chunk per empty table");
    assert!(
        tables.iter().all(|table| named.contains(&table.as_str())),
        "{tables:?}"
    );
}

/// Checks that a memory snapshot run carries only the tables [`SNAPSHOTS`] names for
/// memory/log.rs, on a store holding the 14 memory tables, one chunk for each empty table.
/// Output: none.
#[cfg(unix)]
fn memory_runs_carry_only_their_named_tables() {
    let (writer, named) = SNAPSHOTS[3];
    assert_eq!(writer, "memory/log.rs");
    let mut db = db();
    crate::memory::initialize(&db).unwrap();
    crate::assets::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    crate::memory::log::snapshot(&mut log, 9).unwrap();
    drop(log);
    let mut statement = tx
        .prepare("SELECT body FROM state_log WHERE kind=?1")
        .unwrap();
    let tables: Vec<String> = statement
        .query_map([SNAPSHOT_CHUNK], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| {
            let chunk: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
            chunk["table"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(tables.len(), named.len(), "one chunk per empty table");
    assert!(
        tables.iter().all(|table| named.contains(&table.as_str())),
        "{tables:?}"
    );
}

/// Text no event body may hold: prose with a key in it, longer than any identity.
/// Output: the text.
fn free_text() -> String {
    format!(
        "the owner's secret prompt with sk-ant-api03-{}",
        "x".repeat(128)
    )
}

/// Checks a typed body: the sample decodes, its keys are exactly `keys`, and the decoder
/// refuses it with free text in any one key but the kind's [`FREE_FORM`] key, which must
/// refuse every path `check_path` refuses, or with one key more. Inputs: the kind, whether
/// its decoder takes a body, the sample and its keys.
fn closed_body(
    kind: &str,
    decodes: impl Fn(&[u8]) -> bool,
    sample: serde_json::Value,
    keys: &[&str],
) {
    let free: Vec<&str> = FREE_FORM
        .iter()
        .filter(|(named, _)| *named == kind)
        .map(|(_, key)| *key)
        .collect();
    assert!(
        free.iter().all(|key| keys.contains(key)),
        "{kind}: {free:?}"
    );
    let mut found: Vec<&str> = sample
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    found.sort_unstable();
    let mut wanted = keys.to_vec();
    wanted.sort_unstable();
    assert_eq!(found, wanted);
    assert!(decodes(&serde_json::to_vec(&sample).unwrap()), "{sample}");
    for key in &free {
        let too_long = "a".repeat(crate::landing::owner_edit::PATH_BYTES_MAX + 1);
        for path in [
            "",
            "/etc/hosts",
            "a//b",
            "./a",
            "a/../b",
            "a\0b",
            too_long.as_str(),
        ] {
            let mut changed = sample.clone();
            changed[*key] = json!(path);
            assert!(
                !decodes(&serde_json::to_vec(&changed).unwrap()),
                "{kind}: {key} took {path:?}"
            );
        }
        let mut number = sample.clone();
        number[*key] = json!(7);
        assert!(!decodes(&serde_json::to_vec(&number).unwrap()), "{kind}");
    }
    for key in keys.iter().filter(|key| !free.contains(key)) {
        let mut changed = sample.clone();
        changed[*key] = json!(free_text());
        assert!(
            !decodes(&serde_json::to_vec(&changed).unwrap()),
            "{key} took free text"
        );
    }
    let mut widened = sample.clone();
    widened["key"] = json!("sk-ant-api03-key");
    assert!(
        !decodes(&serde_json::to_vec(&widened).unwrap()),
        "a body took one key more"
    );
}

/// Whether a source appends to the log: it names the kernel `Appender` or opens one through
/// the engine's fence adapter, `state_log::owner`, `own` or `opening`. Input: the code.
/// Output: true when it does.
fn appends(code: &str) -> bool {
    has_word(code, "Appender")
        || [
            "state_log::owner(",
            "state_log::own(",
            "state_log::opening(",
        ]
        .iter()
        .any(|call| code.contains(call))
}

/// Checks the snapshot rule of [`no_event_body_can_carry_a_secret`]: only state_log.rs and
/// the writers [`SNAPSHOTS`] names take a snapshot, and a worktrees run carries only its
/// named tables. Input: every source path and its code. Output: none.
fn only_named_writers_take_a_snapshot(sources: &[(String, String)]) {
    assert!(!sources.is_empty(), "the walk reads sources");
    for (name, code) in sources {
        let named = SNAPSHOTS.iter().any(|(path, _)| *path == name.as_str());
        assert!(
            name.as_str() == "state_log.rs"
                || named
                || !appends(code)
                || !code.contains(".snapshot("),
            "{name} takes a snapshot"
        );
    }
    worktrees_runs_carry_only_their_named_tables();
    landing_runs_carry_only_their_named_tables();
    settings_runs_carry_only_their_named_tables();
    #[cfg(unix)]
    memory_runs_carry_only_their_named_tables();
    sessions_runs_carry_only_their_named_tables();
}

/// Checks that a sessions snapshot run carries only the tables [`SNAPSHOTS`] names for
/// sessions_log.rs, one chunk each in order, on a store where none of them exists yet.
/// Output: none.
fn sessions_runs_carry_only_their_named_tables() {
    let (writer, named) = SNAPSHOTS[4];
    assert_eq!(writer, "sessions_log.rs");
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    crate::sessions_log::snapshot(&mut log, 9).unwrap();
    drop(log);
    let mut statement = tx
        .prepare("SELECT body FROM state_log WHERE kind=?1 ORDER BY seq")
        .unwrap();
    let tables: Vec<String> = statement
        .query_map([SNAPSHOT_CHUNK], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| {
            let chunk: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
            chunk["table"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(tables, named, "one chunk per empty table, in order");
}

/// A stored master session of project app, session s1, as a SessionSaved body carries it.
/// Output: the session as JSON.
fn session_view_sample() -> serde_json::Value {
    let hex = "a".repeat(64);
    let resources = json!({"slots": 1, "cpu_millis": 1000, "memory_mib": 512, "processes": 4,
        "output_bytes": 1048576, "wall_time_ms": 60000, "spend_microunits": 0});
    json!({
        "project_id": "app",
        "session_id": "s1",
        "bootstrap_task_id": "t1",
        "selection": {
            "backend": "rcli",
            "pool_ref": "pool",
            "target_profile_ref": "profile",
            "route": {"preferred_target": null, "required_target": null,
                "required_capabilities": [], "account_ref": "account", "budget_ref": "budget",
                "resources": resources}
        },
        "config_id": "c1",
        "source_hash": hex,
        "phase": "configured",
        "version": "3",
        "current_turn": null,
        "owner": {"origin": "native_owner", "owner_id": hex, "operation_id": "r1",
            "request_hash": hex, "engine_epoch": hex, "admitted_epoch": 1, "resulting_epoch": 1,
            "revision_before": "2", "revision_after": "3", "event_cursor": "3"}
    })
}

/// Checks the closed body of one sessions kind (v2.5 L13): ids, words, numbers, id lists and
/// kept-text digests, refusing free text in any key and any key more; a session's stored
/// view refuses one key more too, and the texts stay in owner_texts. Input: the kind.
/// Output: none.
fn sessions_body_is_closed(kind: &str) {
    use crate::sessions_log as sessions;
    assert!(KINDS.contains(&kind), "{kind} is a listed kind");
    let decodes = |body: &[u8]| {
        sessions::decode(&replay::Logged {
            seq: 1,
            revision: 1,
            aggregate: Aggregate::Sessions.into(),
            kind: kind.into(),
            schema: 1,
            at_ms: 1,
            body: body.to_vec(),
        })
        .is_ok()
    };
    let digest = "0".repeat(64);
    let (sample, keys): (serde_json::Value, &[&str]) = match kind {
        sessions::KIND_SESSION => (
            json!({"project": "app", "session": "s1", "created": 3,
                "view": session_view_sample()}),
            &["project", "session", "created", "view"],
        ),
        sessions::KIND_ENTRY => (
            json!({"project": "app", "cursor": 3, "kind": "message", "version": 0,
                "text": digest}),
            &["project", "cursor", "kind", "version", "text"],
        ),
        sessions::KIND_ENTRIES_DROPPED => (
            json!({"project": "app", "cursors": [3, 4]}),
            &["project", "cursors"],
        ),
        sessions::KIND_TEXT => (
            json!({"project": "app", "agent": 7, "text": digest}),
            &["project", "agent", "text"],
        ),
        sessions::KIND_TEXTS_DROPPED => (
            json!({"project": "app", "agents": [7]}),
            &["project", "agents"],
        ),
        sessions::KIND_TURN => (
            json!({"project": "app", "session": "s1", "ordinal": 1, "id": "turn-1",
                "input": 5, "phase": "queued", "body": digest}),
            &[
                "project", "session", "ordinal", "id", "input", "phase", "body",
            ],
        ),
        sessions::KIND_PREPARATION => (
            json!({"project": "app", "session": "s1", "turn": "turn-1", "input": 5,
                "body": digest}),
            &["project", "session", "turn", "input", "body"],
        ),
        sessions::KIND_RESOLVE => (
            json!({"project": "app", "session": "s1", "operation": "resolve-1",
                "input": 6, "body": digest}),
            &["project", "session", "operation", "input", "body"],
        ),
        sessions::KIND_RESOLVES_DROPPED => (
            json!({"project": "app", "sessions": ["s1"]}),
            &["project", "sessions"],
        ),
        sessions::KIND_PROFILE => (
            json!({"project": "app", "session": "s1", "id": "reg-1", "profile": "cred-1",
                "body": digest}),
            &["project", "session", "id", "profile", "body"],
        ),
        sessions::KIND_PROFILES_DROPPED => (
            json!({"project": "app", "ids": ["reg-1"]}),
            &["project", "ids"],
        ),
        other => panic!("{other} is not a sessions kind"),
    };
    if kind == sessions::KIND_SESSION {
        let mut nested = sample.clone();
        nested["view"]["key"] = json!("sk-ant-api03-key");
        assert!(
            !decodes(&serde_json::to_vec(&nested).unwrap()),
            "{kind}: the view took one key more"
        );
    }
    closed_body(kind, decodes, sample, keys);
}

/// Checks that a landing run carries only the tables [`SNAPSHOTS`] names for its writer, in
/// that order, one empty chunk each in a store without them. Output: none.
fn landing_runs_carry_only_their_named_tables() {
    let (writer, named) = SNAPSHOTS[1];
    assert_eq!(writer, "landing_log.rs");
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    crate::landing_log::snapshot(&mut log, 9).unwrap();
    drop(log);
    assert_eq!(chunk_tables(&tx), named, "one chunk per empty table");
}

/// The table of each snapshot chunk in a transaction's log, in seq order. Input: the
/// transaction. Output: the tables.
fn chunk_tables(tx: &rusqlite::Transaction<'_>) -> Vec<String> {
    let mut statement = tx
        .prepare("SELECT body FROM state_log WHERE kind=?1 ORDER BY seq")
        .unwrap();
    statement
        .query_map([SNAPSHOT_CHUNK], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| {
            let chunk: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
            chunk["table"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// Checks that a settings snapshot run carries only the tables [`SNAPSHOTS`] names for
/// settings_log.rs, one chunk each on a store holding every settings table. Output: none.
fn settings_runs_carry_only_their_named_tables() {
    let (writer, named) = SNAPSHOTS[2];
    assert_eq!(writer, "settings_log.rs");
    let mut db = db();
    crate::settings_log::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    crate::settings_log::snapshot(&mut log, 9).unwrap();
    drop(log);
    assert_eq!(chunk_tables(&tx), named, "one chunk per table, in order");
}

/// Checks the closed body of one settings kind (v2.5 L10): the setting and, for a project
/// setting, the project id, or the profile's kept-text digest, refusing free text in any and
/// any key more. The settings are enums, bounded numbers and switches, and the profile text
/// stays in owner_texts (Q5), never in a body. Input: the kind. Output: none.
fn settings_body_is_closed(kind: &str) {
    use crate::settings_log as settings;
    assert!(KINDS.contains(&kind), "{kind} is a listed kind");
    let decodes = |body: &[u8]| {
        settings::decode(&replay::Logged {
            seq: 1,
            revision: 1,
            aggregate: Aggregate::Settings.into(),
            kind: kind.into(),
            schema: 1,
            at_ms: 1,
            body: body.to_vec(),
        })
        .is_ok()
    };
    let value = |settings: serde_json::Value| json!({"settings": settings});
    let (sample, keys): (serde_json::Value, &[&str]) = match kind {
        settings::KIND_SANDBOX => (
            value(json!(kernel_sandbox::settings::SandboxSettings::default())),
            &["settings"],
        ),
        settings::KIND_CLEANUP => (
            value(json!(crate::cleanup_settings::CleanupSettings::default())),
            &["settings"],
        ),
        settings::KIND_QUIT => (
            value(json!(crate::quit_settings::QuitSettings::default())),
            &["settings"],
        ),
        settings::KIND_RETRY => (
            value(json!(crate::provider_retry::ProviderRetry::default())),
            &["settings"],
        ),
        settings::KIND_HARNESS_UPDATE => (
            value(json!(crate::harnesses::update::UpdateSettings::default())),
            &["settings"],
        ),
        settings::KIND_INSTRUCTION_APP => (
            value(json!(crate::instruction_files::AppSettings::default())),
            &["settings"],
        ),
        settings::KIND_INSTRUCTION => (
            json!({
                "project": "app",
                "settings": crate::instruction_files::Settings::default()
            }),
            &["project", "settings"],
        ),
        settings::KIND_ROADMAP => (
            json!({
                "project": "app",
                "settings": crate::roadmap_status::Refresh::default()
            }),
            &["project", "settings"],
        ),
        settings::KIND_STEPS => (
            value(json!(
                crate::master_step_limit::MasterStepSettings::default()
            )),
            &["settings"],
        ),
        settings::KIND_TIME => (
            value(json!(
                crate::master_time_limit::MasterTimeSettings::default()
            )),
            &["settings"],
        ),
        settings::KIND_FRAMES => (
            value(json!(
                crate::master_frame_limit::MasterFrameSettings::default()
            )),
            &["settings"],
        ),
        settings::KIND_COMPACTION => (
            value(json!(crate::log_compaction::LogCompaction::default())),
            &["settings"],
        ),
        settings::KIND_PLUGIN_EVENTS_KEEP => (value(json!(30)), &["settings"]),
        settings::KIND_PROFILE => (json!({"body": "0".repeat(64)}), &["body"]),
        other => panic!("{other} is not a settings kind"),
    };
    let mut nested = sample.clone();
    if let Some(fields) = nested["settings"].as_object_mut() {
        fields.insert("key".into(), json!("sk-ant-api03-key"));
        assert!(
            !decodes(&serde_json::to_vec(&nested).unwrap()),
            "{kind}: a setting took one key more"
        );
    }
    closed_body(kind, decodes, sample, keys);
}

/// Checks that a snapshot's closing body holds only its aggregate, its chunk count and its
/// hash, 64 lowercase hex digits, so no free text rides in it. Output: none.
fn a_closing_body_is_its_hash() {
    let mut db = db();
    let tx = db.transaction().unwrap();
    let mut log = crate::state_log::own(&tx, fence::engine()).unwrap();
    let done = log.snapshot(Aggregate::Worktrees, 9, chunks()).unwrap();
    let seq = i64::try_from(done).expect("a log seq fits in i64");
    let body: Vec<u8> = tx
        .query_row("SELECT body FROM state_log WHERE seq=?1", [seq], |row| {
            row.get(0)
        })
        .unwrap();
    let closing: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let mut keys: Vec<&str> = closing
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["aggregate", "chunks", "sha256"]);
    let sha256 = closing["sha256"].as_str().unwrap();
    assert_eq!(sha256.len(), 64);
    assert!(
        sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
}

/// Checks the closed body of one worktrees kind: project or task and the typed record,
/// refusing free text in either and any key more. Input: the kind. Output: none.
fn worktrees_body_is_closed(kind: &str) {
    assert!(KINDS.contains(&kind), "{kind} is a listed kind");
    match kind {
        crate::worktrees::log::KIND_ADMITTED => closed_body(
            kind,
            |body| serde_json::from_slice::<crate::worktrees::log::Admitted>(body).is_ok(),
            json!({"project": "app", "body": lease_sample()["admission"].clone()}),
            &["project", "body"],
        ),
        crate::worktrees::log::KIND_RESERVED => closed_body(
            kind,
            |body| serde_json::from_slice::<crate::worktrees::log::Reserved>(body).is_ok(),
            json!({"task": "t1", "body": lease_sample()}),
            &["task", "body"],
        ),
        crate::worktrees::log::KIND_SAVED => closed_body(
            kind,
            |body| serde_json::from_slice::<crate::worktrees::log::Saved>(body).is_ok(),
            json!({"task": "t1", "body": lease_sample()}),
            &["task", "body"],
        ),
        other => panic!("{other} is not a worktrees kind"),
    }
}

/// Checks the closed body of one ide kind: the project, ids, typed values and the one
/// [`FREE_FORM`] path, refusing free text elsewhere and any key more. Input: the kind.
/// Output: none.
fn ide_body_is_closed(kind: &str) {
    use crate::ide::log::WorkspaceWritten;
    use crate::ide::log::{FileUnlocked, IdeAsked, RunModeSet, WorkspaceForgotten};
    assert!(KINDS.contains(&kind), "{kind} is a listed kind");
    match kind {
        crate::ide::log::IDE_ASKED => closed_body(
            kind,
            |body| serde_json::from_slice::<IdeAsked>(body).is_ok(),
            json!({"project": "app", "entry": "m1", "version": 3, "decision": "approve",
                   "asked_ms": 5}),
            &["project", "entry", "version", "decision", "asked_ms"],
        ),
        crate::ide::log::RUN_MODE_SET => closed_body(
            kind,
            |body| serde_json::from_slice::<RunModeSet>(body).is_ok(),
            json!({"project": "app", "mode": "type_only"}),
            &["project", "mode"],
        ),
        crate::ide::log::FILE_UNLOCKED => closed_body(
            kind,
            |body| serde_json::from_slice::<FileUnlocked>(body).is_ok(),
            json!({"project": "app", "agent": 7, "path": "src/main file.rs", "turns": 2}),
            &["project", "agent", "path", "turns"],
        ),
        crate::ide::log::WORKSPACE_WRITTEN => closed_body(
            kind,
            |body| serde_json::from_slice::<WorkspaceWritten>(body).is_ok(),
            json!({"project": "app", "show_all": true}),
            &["project", "show_all"],
        ),
        crate::ide::log::WORKSPACE_FORGOTTEN => closed_body(
            kind,
            |body| serde_json::from_slice::<WorkspaceForgotten>(body).is_ok(),
            json!({"project": "app"}),
            &["project"],
        ),
        other => panic!("{other} is not an ide kind"),
    }
}

/// Checks the closed body of one landing kind through `landing_log::Change::parse`, which
/// refuses ids, absolute paths, a branch or object ids that are not closed and any key more;
/// an owner edit's path is its [`FREE_FORM`] key. Input: the kind. Output: none.
fn landing_body_is_closed(kind: &str) {
    assert!(KINDS.contains(&kind), "{kind} is a listed kind");
    assert!(
        crate::landing_log::KINDS.contains(&kind),
        "{kind} is a landing kind"
    );
    let sample = landing_sample(kind);
    let named: Vec<String> = sample.as_object().unwrap().keys().cloned().collect();
    let keys: Vec<&str> = named.iter().map(String::as_str).collect();
    let decodes = |body: &[u8]| {
        let logged = replay::Logged {
            seq: 1,
            revision: 1,
            aggregate: Aggregate::Landing.into(),
            kind: kind.to_owned(),
            schema: crate::landing_log::SCHEMA,
            at_ms: 0,
            body: body.to_vec(),
        };
        crate::landing_log::Change::parse(&logged).is_ok()
    };
    closed_body(kind, decodes, sample, &keys);
}

/// A closed sample body of one landing kind. Input: the kind. Output: the body.
fn landing_sample(kind: &str) -> serde_json::Value {
    use crate::landing_log as landing;
    let (worktree, change_set) = ("/repo/.wt/one", "c".repeat(32));
    match kind {
        landing::AGENT_BRANCH_SET => {
            json!({"worktree": worktree, "repository": "/repo", "branch": "crazyagent/task-one"})
        }
        landing::BASE_SET => json!({"worktree": worktree, "base": "a".repeat(40)}),
        landing::OWNER_EDIT_KEPT => {
            json!({"worktree": worktree, "path": "src/main file.rs", "at_ms": 5})
        }
        landing::OWNER_EDITS_SETTLED => json!({"worktree": worktree, "change_set": change_set}),
        landing::AGENT_BRANCH_FORGOTTEN
        | landing::BASE_FORGOTTEN
        | landing::OWNER_EDITS_DROPPED
        | landing::WORKTREE_OWNER_EDITS_FORGOTTEN => json!({"worktree": worktree}),
        landing::OWNER_EDITS_FORGOTTEN => json!({"change_set": change_set}),
        landing::CHANGE_SET_NUMBERED => {
            json!({"change_set": change_set, "project": "app", "number": 1})
        }
        landing::BASELINE_APPROVED => json!({"project": "app", "baseline": "b".repeat(64)}),
        landing::PUBLISH_PROMPT_SNOOZED => json!({"project": "app", "until_ms": 5}),
        landing::PUBLISH_PROMPT_NEVER => json!({"project": "app"}),
        landing::CHANGE_SET_SAVED => json!({
            "change_set": change_set, "project": "app", "row": ["d".repeat(64)], "number": 1
        }),
        landing::RULE_REQUEST_SAVED => {
            json!({"request": 3, "project": "app", "row": ["d".repeat(64)]})
        }
        landing::VERIFICATION_SAVED => json!({
            "table": "verification_baselines", "id": "b".repeat(64), "project": "app",
            "row": ["d".repeat(64)]
        }),
        landing::VERIFICATION_FORGOTTEN => {
            json!({"table": "verification_attempts", "id": "attempt"})
        }
        other => panic!("{other} is not a landing kind"),
    }
}

/// L1-N1: no event body can carry a secret, a key, a token or prompt text. Each kind's body
/// has closed keys whose decoder refuses free text and any key more (ids: 1 to 128 safe ASCII
/// bytes), but for one [`FREE_FORM`] path that refuses what `check_path` refuses. A closing
/// hash is 64 hex digits; chunk rows are any JSON, so a writer outside this module snapshots
/// only its [`SNAPSHOTS`] tables. [`WRITERS`] lists the writers outside tests and their kinds.
#[test]
fn no_event_body_can_carry_a_secret() {
    for kind in crate::ide::log::KINDS {
        assert!(
            KINDS.contains(&kind),
            "the ide kind {kind} needs a body rule"
        );
    }
    for kind in crate::landing_log::KINDS {
        assert!(
            KINDS.contains(&kind),
            "the landing kind {kind} needs a body rule"
        );
    }
    for kind in kernel_plugin_host::store_log::KINDS {
        assert!(
            KINDS.contains(&kind),
            "the plugin store kind {kind} needs a body rule"
        );
    }
    let sources = sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    let mut writers: Vec<(&str, Vec<Option<String>>)> = Vec::new();
    for (name, code) in &sources {
        let scoped = log_scoped(&sources, name);
        let drafts = if scoped {
            draft_kinds(code)
        } else {
            Vec::new()
        };
        assert!(
            !scoped || name == "state_log.rs" || !hides_draft(code),
            "{name} renames or re-exports the log's Draft"
        );
        if appends(code) || !drafts.is_empty() {
            writers.push((name, drafts));
        }
    }
    writers.sort_unstable_by_key(|(name, _)| *name);
    let names: Vec<&str> = writers.iter().map(|(name, _)| *name).collect();
    let listed: Vec<&str> = WRITERS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, listed, "a new log writer needs its kinds in KINDS");
    for ((name, drafts), (_, own)) in writers.iter().zip(WRITERS) {
        for kind in drafts {
            assert!(
                kind.as_deref().is_some_and(|kind| own.contains(&kind)),
                "{name}: a draft of kind {kind:?}"
            );
        }
    }
    for kind in KINDS {
        match kind {
            SNAPSHOT_CHUNK => only_named_writers_take_a_snapshot(&sources),
            SNAPSHOT_DONE => a_closing_body_is_its_hash(),
            replay::PROCESS_EXITED => closed_body(
                kind,
                |body| serde_json::from_slice::<replay::ProcessExited>(body).is_ok(),
                json!({"pid": 7, "code": 0, "signal": null}),
                &["pid", "code", "signal"],
            ),
            crate::project_setup::removed::event::KIND => closed_body(
                kind,
                |body| {
                    serde_json::from_slice::<crate::project_setup::removed::event::ProjectRemoved>(
                        body,
                    )
                    .is_ok()
                },
                json!({"project": "app", "kept": true}),
                &["project", "kept"],
            ),
            crate::master_session::SESSION_DELETED => closed_body(
                kind,
                |body| {
                    serde_json::from_slice::<crate::master_session::SessionDeleted>(body).is_ok()
                },
                json!({"project": "app", "session": "s1"}),
                &["project", "session"],
            ),
            crate::worktrees::log::KIND_ADMITTED
            | crate::worktrees::log::KIND_RESERVED
            | crate::worktrees::log::KIND_SAVED => worktrees_body_is_closed(kind),
            crate::ide::log::IDE_ASKED
            | crate::ide::log::RUN_MODE_SET
            | crate::ide::log::FILE_UNLOCKED
            | crate::ide::log::WORKSPACE_WRITTEN
            | crate::ide::log::WORKSPACE_FORGOTTEN => ide_body_is_closed(kind),
            kind if crate::landing_log::KINDS.contains(&kind) => landing_body_is_closed(kind),
            crate::memory::log::KIND => closed_body(
                kind,
                crate::memory::log::closed,
                json!({
                    "action": "knowledge",
                    "deleted": [{"table": "knowledge_jobs", "key": [{"id": "j1"}]}],
                    "put": [{"table": "memory_settings", "cells": [{"int": 1}, {"id": "ask"}]}]
                }),
                &["action", "deleted", "put"],
            ),
            settings if crate::settings_log::KINDS.contains(&settings) => {
                settings_body_is_closed(settings)
            }
            sessions if crate::sessions_log::KINDS.contains(&sessions) => {
                sessions_body_is_closed(sessions)
            }
            crate::sdk_slice::KIND_CALL_REFUSED => closed_body(
                kind,
                crate::sdk_slice::call_refused_closed,
                json!({
                    "plugin": "agent-quit",
                    "capability": "settings.save_quit",
                    "needs": "settings.write"
                }),
                &["plugin", "capability", "needs"],
            ),
            store if kernel_plugin_host::store_log::KINDS.contains(&store) => {
                plugin_store_body_is_closed(store)
            }
            other => panic!("the kind {other} has no body rule"),
        }
    }
}

/// Checks one plugin store kind's body: plugin names, a declared secret name, hashes, hosts,
/// a switch, a time and a key reference, closed to their keys with no free text. A
/// reference is the store's own `plugin-key-` name or an account id, never key bytes, so a
/// key-shaped reference for an entered key is refused. Input: the kind. Output: none.
fn plugin_store_body_is_closed(kind: &str) {
    use kernel_plugin_host::store_log::{Event, KINDS as STORE, SCHEMA};
    let code_plugin = kernel_plugin_host::generated::permissions::BUNDLED_GRANTS[0].plugin;
    let sha = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let reference = format!("plugin-key-{}c1", "0".repeat(62));
    let at = STORE.iter().position(|store| *store == kind);
    let (sample, keys): (serde_json::Value, &[&str]) = match at {
        Some(0) => (
            json!({"plugin": "acme", "enabled": true}),
            &["plugin", "enabled"],
        ),
        Some(1) => (
            json!({"plugin": code_plugin, "enabled": false}),
            &["plugin", "enabled"],
        ),
        Some(2) => (
            json!({"plugin": "acme", "sha256": sha, "hosts": ["api.acme.example"], "trusted_ms": 7}),
            &["plugin", "sha256", "hosts", "trusted_ms"],
        ),
        Some(3) => (
            json!({"plugin": "acme", "secret": "api_key", "source": "key", "reference": reference}),
            &["plugin", "secret", "source", "reference"],
        ),
        Some(4) => (
            json!({"plugin": "acme", "secret": "api_key"}),
            &["plugin", "secret"],
        ),
        Some(5) => (json!({"plugin": "acme"}), &["plugin"]),
        Some(6) => (
            json!({"plugin": "counter", "sha256": sha, "approved_ms": 9}),
            &["plugin", "sha256", "approved_ms"],
        ),
        Some(7) => (json!({"on": true, "set_ms": 9}), &["on", "set_ms"]),
        _ => panic!("{kind} is no plugin store kind"),
    };
    let decodes = |body: &[u8]| Event::decode(kind, SCHEMA, body).is_ok();
    if at == Some(3) {
        let mut keyed = sample.clone();
        keyed["reference"] = json!("sk-ant-api03-key");
        assert!(!decodes(&serde_json::to_vec(&keyed).unwrap()), "{kind}");
    }
    closed_body(kind, decodes, sample, keys);
}

/// Every aggregate with the string its 2.4 and 2.5 logs store for it, written out by hand so
/// the rows below never compare a name with itself. Input: none. Output: the 12 pairs.
fn stored_names() -> [(Aggregate, &'static str); 12] {
    let all = [
        Aggregate::Worktrees,
        Aggregate::Ide,
        Aggregate::Memory,
        Aggregate::Projects,
        Aggregate::Landing,
        Aggregate::Settings,
        Aggregate::Plugins,
        Aggregate::Sessions,
        Aggregate::Intake,
        Aggregate::Engine,
        Aggregate::Accounts,
        Aggregate::Team,
    ];
    all.map(|aggregate| {
        let stored = match aggregate {
            Aggregate::Worktrees => "worktrees",
            Aggregate::Ide => "ide",
            Aggregate::Memory => "memory",
            Aggregate::Projects => "projects",
            Aggregate::Landing => "landing",
            Aggregate::Settings => "settings",
            Aggregate::Plugins => "plugins",
            Aggregate::Sessions => "sessions",
            Aggregate::Intake => "intake",
            Aggregate::Engine => "engine",
            Aggregate::Accounts => "accounts",
            Aggregate::Team => "team",
        };
        (aggregate, stored)
    })
}

#[test]
fn every_aggregate_maps_to_the_name_its_snapshot_bodies_hold() {
    for (aggregate, stored) in stored_names() {
        assert_eq!(
            serde_json::to_string(&aggregate).unwrap(),
            format!("\"{stored}\"")
        );
        let name = kernel_storage::state_log::AggregateName::from(aggregate);
        assert_eq!(name.name(), stored);
        let (bodies, done) = kernel_storage::state_log::snapshot_bodies(
            aggregate.into(),
            vec![Chunk {
                table: "t".into(),
                rows: vec![json!(1)],
            }],
        )
        .unwrap();
        assert_eq!(
            bodies,
            [
                format!(r#"{{"aggregate":"{stored}","table":"t","seq":0,"rows":[1]}}"#)
                    .into_bytes()
            ]
        );
        let sha256 = format!("{:x}", Sha256::digest(&bodies[0]));
        assert_eq!(
            done,
            format!(r#"{{"aggregate":"{stored}","chunks":1,"sha256":"{sha256}"}}"#).into_bytes()
        );
    }
}

#[test]
fn no_two_aggregates_share_a_name() {
    let names = stored_names()
        .map(|(aggregate, _)| kernel_storage::state_log::AggregateName::from(aggregate).name());
    let distinct = names.iter().collect::<std::collections::HashSet<_>>();
    assert_eq!(distinct.len(), names.len());
}

#[test]
fn every_aggregate_is_read_back_under_its_stored_name() {
    for aggregate in [
        Aggregate::Worktrees,
        Aggregate::Ide,
        Aggregate::Memory,
        Aggregate::Projects,
        Aggregate::Landing,
        Aggregate::Settings,
        Aggregate::Plugins,
        Aggregate::Sessions,
        Aggregate::Intake,
        Aggregate::Engine,
        Aggregate::Accounts,
        Aggregate::Team,
    ] {
        assert_eq!(parse(aggregate.name()), Some(aggregate), "{aggregate:?}");
    }
    assert_eq!(parse("Worktrees"), None);
    assert_eq!(parse(""), None);
}
