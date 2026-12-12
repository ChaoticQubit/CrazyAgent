use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn release_does_not_depend_on_a_stale_file_description_alias() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let lock = lock_database(&path).unwrap();
    let stale_alias = lock.file.try_clone().unwrap();
    assert!(lock_database(&path).is_err());

    release_database_lock(lock).unwrap();
    let new_owner = lock_database(&path).unwrap();
    drop(stale_alias);
    assert!(lock_database(&path).is_err());

    release_database_lock(new_owner).unwrap();
    let final_owner = lock_database(&path).unwrap();
    release_database_lock(final_owner).unwrap();
}

#[test]
fn dropping_the_lock_frees_it_while_a_forked_alias_still_shares_its_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("db");
    let lock = lock_database(&path).unwrap();
    let forked_alias = lock.file.try_clone().unwrap();

    drop(lock);
    let next_owner = lock_database(&path).unwrap();
    drop(forked_alias);
    assert!(lock_database(&path).is_err());

    drop(next_owner);
    release_database_lock(lock_database(&path).unwrap()).unwrap();
}

fn journal_mode(connection: &Connection) -> String {
    connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap()
}

/// SQLITE-WAL-UNCHECKED: a store that answers the WAL request by keeping a rollback journal,
/// here an anonymous temporary database, fails the engine schema with one plain code instead
/// of opening in rollback mode, where a read-only reader beside the writer gets IOERR_LOCK.
#[test]
fn the_engine_schema_refuses_a_store_that_keeps_a_rollback_journal() {
    let temporary = Connection::open("").unwrap();
    let refused = initialize_schema(&temporary);
    assert_eq!(
        refused.map_err(|error| error.0),
        Err("database_wal_refused: delete".to_owned())
    );
    assert_eq!(journal_mode(&temporary), "delete");
}

/// A store with a file name runs in write-ahead logging, and an anonymous in-memory store,
/// which no other connection can open, keeps its memory journal (DEC-147 addendum).
#[test]
fn a_file_store_runs_in_wal_and_an_anonymous_memory_store_keeps_its_memory_journal() {
    let root = tempfile::tempdir().unwrap();
    let file = Connection::open(root.path().join("engine.db")).unwrap();
    initialize_schema(&file).unwrap();
    assert_eq!(journal_mode(&file), "wal");
    let memory = Connection::open_in_memory().unwrap();
    initialize_schema(&memory).unwrap();
    assert_eq!(journal_mode(&memory), "memory");
}

/// An agent memory of a project no store row records, which the memory sweep at a start
/// forgets and logs.
const ORPHAN_MEMORY: &str = "INSERT INTO memory_library(id,project,origin,text) VALUES ('agent-gone','gone','{\"kind\":\"agent\",\"agent\":\"Ada\"}','Gone agent note');";

/// The account the publication a stop interrupted adds.
const PENDING_ACCOUNT: &str = "pending-account";

/// A real store on real settings files with a live owner grant. Fields: the root, the
/// database and its lock, the settings sources, the config and the owner's admission.
struct Journaled {
    root: tempfile::TempDir,
    db: Connection,
    _lock: EngineLock,
    sources: settings::SettingsSources,
    config: EffectiveConfig,
    admission: Admission,
}

impl Journaled {
    /// Opens the store the way the engine does and starts its owner. Input: none.
    /// Output: the store.
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("ca-journal-")
            .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
            .unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let global = root.path().join("global.toml");
        std::fs::write(
            &global,
            "version = 1\ntimeout_ms = 5000\n[model_access]\naccounts = [\"account\"]\n",
        )
        .unwrap();
        std::fs::set_permissions(&global, std::fs::Permissions::from_mode(0o600)).unwrap();
        let sources =
            settings::SettingsSources::open(&global, &root.path().join("project.toml")).unwrap();
        let config = sources.config().unwrap();
        let OpenedDatabase {
            mut connection,
            lock,
            ..
        } = open_actor_database(&root.path().join("engine.db"), false, None).unwrap();
        let started = owner_start(&mut connection).unwrap();
        let admission = started.owners[0].admission.clone();
        Self {
            root,
            db: connection,
            _lock: lock,
            sources,
            config,
            admission,
        }
    }

    /// Leaves a publication pending and closes the store as a stop does. Input: none.
    /// Output: the root.
    fn stopped_mid_publication(mut self) -> tempfile::TempDir {
        leave_pending(
            &mut self.db,
            &mut self.config,
            &self.sources,
            &self.admission,
        );
        self.closed()
    }

    /// Closes the database, its lock and the settings sources' writer lease, so a start can
    /// take them. Input: none. Output: the root.
    fn closed(self) -> tempfile::TempDir {
        self.root
    }
}

/// Leaves a settings publication pending as a stop in the middle of one does: a real owner
/// edit adding [`PENDING_ACCOUNT`] journals it, then aborts before it is finished.
/// Inputs: the database, its config and settings sources, and the owner's admission.
/// Output: none; the journal row is left behind.
pub(super) fn leave_pending(
    db: &mut Connection,
    config: &mut EffectiveConfig,
    sources: &settings::SettingsSources,
    admission: &Admission,
) {
    let revision: i64 = db
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let request = OwnerRequest {
        protocol_version: PROTOCOL_VERSION,
        request_id: RequestId::new("pending-publication").unwrap(),
        expected_revision: Cursor::new(u64::try_from(revision).unwrap()),
        operation: OwnerOperation::Apply {
            mutation: OwnerMutation::ModelAccess {
                expected_config_id: config.id.clone(),
                expected_source_hash: settings::verified_source_hash(config, Some(sources))
                    .unwrap(),
                edit: crate::config::ModelAccessEdit::AddAccount {
                    account_ref: CredentialRef::new(PENDING_ACCOUNT).unwrap(),
                },
            },
        },
    };
    db.execute_batch("CREATE TRIGGER publication_abort BEFORE UPDATE ON settings_publication BEGIN SELECT RAISE(ABORT, 'journal_abort'); END;")
        .unwrap();
    assert!(settings::apply(db, config, Some(sources), admission, &request).is_err());
    db.execute_batch("DROP TRIGGER publication_abort").unwrap();
    assert!(settings::pending(db).unwrap());
}

/// Starts real engine storage on a root as the engine does. Input: the root.
/// Output: the storage and the settings it recovered, or the start's refusal.
pub(super) async fn started(root: &Path) -> Result<(Storage, EffectiveConfig), EngineError> {
    Storage::open_with_settings_sources(
        &root.join("engine.db"),
        &root.join("global.toml"),
        &root.join("project.toml"),
    )
    .await
}

/// Stops started storage through its close job. Input: the storage. Output: none.
pub(super) async fn stopped(storage: Storage) {
    let (send, receive) = oneshot::channel();
    storage
        .sender
        .try_send(Job::Close(send))
        .unwrap_or_else(|_| panic!("storage close queue unavailable"));
    receive.await.unwrap().unwrap();
}

/// Checks a finished publication: the account is in the recovered settings and no journal
/// is left. Inputs: the recovered settings and the store root. Output: none.
pub(super) fn finished(config: &EffectiveConfig, root: &Path) {
    let access = config.settings.model_access.as_ref().unwrap();
    assert!(
        access
            .accounts
            .contains(&CredentialRef::new(PENDING_ACCOUNT).unwrap()),
        "{:?}",
        access.accounts
    );
    let db = Connection::open(root.join("engine.db")).unwrap();
    assert!(!settings::pending(&db).unwrap());
}

/// A stop leaves a settings publication pending and an agent memory of a project no
/// longer recorded: the next start forgets the memory and still finishes the publication.
#[tokio::test]
async fn a_start_whose_memory_sweep_forgets_a_row_still_finishes_a_pending_publication() {
    let case = Journaled::new();
    case.db.execute_batch(ORPHAN_MEMORY).unwrap();
    let root = case.stopped_mid_publication();
    let (storage, config) = started(root.path()).await.unwrap();
    stopped(storage).await;
    finished(&config, root.path());
    let db = Connection::open(root.path().join("engine.db")).unwrap();
    let kept: i64 = db
        .query_row(
            "SELECT count(*) FROM memory_library WHERE id='agent-gone'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 0, "the sweep forgot the orphan memory");
}

/// After a start that met a pending publication and a memory the sweep forgets, the next
/// start opens as well, with the publication finished: no start after a stop in the middle
/// of a publication is refused.
#[tokio::test]
async fn every_start_after_a_stop_mid_publication_opens() {
    let case = Journaled::new();
    case.db.execute_batch(ORPHAN_MEMORY).unwrap();
    let root = case.stopped_mid_publication();
    let first = started(root.path()).await;
    let first_refused = first.as_ref().err().map(|refused| refused.0.clone());
    if let Ok((storage, _)) = first {
        stopped(storage).await;
    }
    let (storage, config) = started(root.path()).await.unwrap();
    stopped(storage).await;
    finished(&config, root.path());
    assert_eq!(first_refused, None, "the first start opened too");
}

/// A publication journal a 2.4 engine left, each key written as the 2.4 types name it, is
/// finished at the next start: the account reaches the settings and the journal is gone.
#[tokio::test]
async fn a_journal_in_the_2_4_layout_is_finished_at_the_next_start() {
    let mut case = Journaled::new();
    leave_pending(
        &mut case.db,
        &mut case.config,
        &case.sources,
        &case.admission,
    );
    let body: Vec<u8> = case
        .db
        .query_row(
            "SELECT body FROM settings_publication WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let live: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let request = &live["request"];
    let mutation = &request["operation"]["mutation"];
    let admission = &live["admission"];
    let file = |name: &str| {
        serde_json::json!({
            "identity": live["old"][name]["identity"],
            "bytes": live["old"][name]["bytes"],
        })
    };
    let written = serde_json::json!({
        "request": {
            "protocol_version": request["protocol_version"],
            "request_id": request["request_id"],
            "expected_revision": request["expected_revision"],
            "operation": {
                "kind": "Apply",
                "mutation": {
                    "kind": "ModelAccess",
                    "expected_config_id": mutation["expected_config_id"],
                    "expected_source_hash": mutation["expected_source_hash"],
                    "edit": { "kind": "add_account", "account_ref": PENDING_ACCOUNT },
                },
            },
        },
        "admission": {
            "db_instance": admission["db_instance"],
            "engine_epoch": admission["engine_epoch"],
            "owner_id": admission["owner_id"],
            "owner_epoch": admission["owner_epoch"],
        },
        "revision": live["revision"],
        "old": {
            "source_id": live["old"]["source_id"],
            "global": file("global"),
            "project": file("project"),
        },
        "new_global": live["new_global"],
        "temporary": live["temporary"],
        "new_identity": null,
    });
    case.db
        .execute(
            "UPDATE settings_publication SET body=?1 WHERE singleton=1",
            [serde_json::to_vec(&written).unwrap()],
        )
        .unwrap();
    let root = case.closed();
    let (storage, config) = started(root.path()).await.unwrap();
    stopped(storage).await;
    finished(&config, root.path());
}

/// The open's log writers never start while a settings publication is pending, since a
/// write they append would move the revision the publication waits on.
#[test]
#[should_panic(expected = "no settings publication is pending when an open-time log writer starts")]
fn the_open_log_writers_refuse_to_start_under_a_pending_publication() {
    let mut case = Journaled::new();
    leave_pending(
        &mut case.db,
        &mut case.config,
        &case.sources,
        &case.admission,
    );
    opening::open_log_writers(&case.db).unwrap();
}
