use super::{STATE, code, moved, tables};
use crate::engine::owner::HostStamp;
use crate::quit_settings::{LeftRunning, OnQuit, QuitSettings};
use crate::sdk_emit::{Append, TxLog};
use crate::settings_log::{initialize, save_quit_in};
use crate::state_log::fence::{host_started, host_stopped, seed};
use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use std::path::Path;
use std::time::Duration;

/// The quit save as the request path runs it: through the request's shared log at the
/// revision after `revision`. Inputs: the transaction, the revision and the settings.
/// Output: the save's outcome or refusal.
fn save_quit_at(
    tx: &rusqlite::Transaction<'_>,
    revision: u64,
    settings: &QuitSettings,
) -> Result<crate::protocol::Outcome, crate::engine::EngineError> {
    let log = TxLog::new(tx, Append::Request { next: revision + 1 });
    save_quit_in(&log, settings)
}

/// The quit choice every row saves. Output: the settings.
fn settings() -> QuitSettings {
    QuitSettings {
        on_quit: OnQuit::Stop,
        left_running: LeftRunning::Never,
        hours: 12,
    }
}

/// A file store in WAL mode at `path`, seeded like the in-memory settings store: the `state`
/// row at revision 0, the owner tables holding the test host active and started, and every
/// settings table. Input: the database path. Output: the connection.
fn wal_store(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    db.execute_batch(STATE).unwrap();
    seed(&db);
    initialize(&db).unwrap();
    crate::app_plugins::initialize(&db).unwrap();
    db
}

/// A second connection to the same file that never waits on a lock, as another process
/// would see the store. Input: the database path. Output: the connection.
fn other(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.busy_timeout(Duration::ZERO).unwrap();
    db
}

/// Whether a SQLite call failed only because another connection holds the write lock.
/// Input: the result. Output: the answer.
fn busy<T>(result: rusqlite::Result<T>) -> bool {
    matches!(
        result,
        Err(rusqlite::Error::SqliteFailure(failure, _)) if failure.code == ErrorCode::DatabaseBusy
    )
}

#[test]
fn an_owner_meta_change_cannot_land_inside_a_save_and_a_save_after_it_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = wal_store(&path);
    let changer = other(&path);
    let stale = ["f".repeat(64)];

    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        busy(changer.execute("UPDATE owner_meta SET engine_epoch=?1", stale.clone())),
        "the save's transaction holds the write lock from its start"
    );
    assert!(busy(
        changer.execute("UPDATE owner_meta SET runtime_state='offline'", [])
    ));
    assert_eq!(
        save_quit_at(&tx, 0, &settings()).unwrap(),
        crate::protocol::Outcome::Applied
    );
    tx.commit().unwrap();
    assert_eq!(moved(&db), (1, 1, 0));

    changer
        .execute("UPDATE owner_meta SET engine_epoch=?1", stale)
        .unwrap();
    let before = (moved(&db), tables(&db));
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        code(save_quit_at(&tx, 1, &settings())),
        Some("state_log_fence_out_of_process".into())
    );
    drop(tx);
    assert_eq!(
        (moved(&db), tables(&db)),
        before,
        "a refused save writes nothing"
    );

    changer
        .execute(
            "UPDATE owner_meta SET engine_epoch=?1, runtime_state='offline'",
            ["b".repeat(64)],
        )
        .unwrap();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        code(save_quit_at(&tx, 1, &settings())),
        Some("owner_runtime_stale".into())
    );
    drop(tx);
    assert_eq!(
        (moved(&db), tables(&db)),
        before,
        "an offline save writes nothing"
    );
}

#[test]
fn a_host_stopped_in_this_process_between_the_move_and_the_apply_is_refused_at_the_apply() {
    let mut db = super::store();
    let host = HostStamp {
        db_instance: "c".repeat(64),
        engine_epoch: "d".repeat(64),
    };
    db.execute(
        "UPDATE owner_meta SET db_instance=?1, engine_epoch=?2",
        [&host.db_instance, &host.engine_epoch],
    )
    .unwrap();
    host_started(&host);
    let tx = db.transaction().unwrap();
    let fence = crate::worktrees::log::read_store_fence(&tx).unwrap();
    let appender = crate::state_log::owner_moving(&tx, 1, fence).unwrap();
    host_stopped(&host);
    let mut ran = false;
    let applied = appender.project(|_| {
        ran = true;
        Ok::<(), crate::engine::EngineError>(())
    });
    assert_eq!(code(applied), Some("state_log_fence_out_of_process".into()));
    assert!(!ran, "the apply does not run once the host stopped");
}
