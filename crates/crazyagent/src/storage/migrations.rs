use super::error;
use super::settings::SettingsSources;
use crate::engine::EngineError;
use crate::protocol::ProjectId;
use kernel_storage::StorageError;
#[cfg(unix)]
use kernel_storage::migrations::DATABASE;
use kernel_storage::migrations::V24_VERSION_MAX;
#[cfg(unix)]
use kernel_storage::restore::restore_failed;
pub(crate) use kernel_storage::upgrade::Step;
#[cfg(unix)]
use rusqlite::OpenFlags;
use rusqlite::{Connection, Transaction};
use std::path::Path;

mod landing_step;
mod memory_step;
mod settings_step;
#[cfg(all(test, unix))]
mod tests;
mod worktrees_step;

const _: () = assert!(STEPS.len() as i64 + 1 >= V24_VERSION_MAX);

/// Every engine.db schema step, oldest first, numbered from 2 without gaps. Version 1
/// is the shape engines up to 0.1 wrote, which never set `PRAGMA user_version`. A step
/// must accept that a table open creates lazily, such as owner_meta, may be absent.
pub(crate) const STEPS: &[Step] = &[
    Step {
        to: 2,
        run: adopt_user_version,
    },
    Step {
        to: 3,
        run: widen_empty_team_plans,
    },
    Step {
        to: 4,
        run: master_sessions_parked,
    },
    Step {
        to: 5,
        run: widen_file_trash_kinds,
    },
    Step {
        to: 6,
        run: sweep_orphan_project_plugins,
    },
    Step {
        to: 7,
        run: widen_hook_kinds,
    },
    Step {
        to: 8,
        run: nest_team_agents,
    },
    Step {
        to: 9,
        run: widen_trash_for_account_files,
    },
    Step {
        to: 10,
        run: usage_counts_by_model,
    },
    Step {
        to: 11,
        run: widen_delete_file_names,
    },
    Step {
        to: 12,
        run: app_plugin_store,
    },
    Step {
        to: 13,
        run: worktrees_step::worktrees_on_the_log,
    },
    Step {
        to: 14,
        run: settings_step::settings_on_the_log,
    },
    Step {
        to: 15,
        run: memory_step::memory_on_the_log,
    },
    Step {
        to: 16,
        run: settings_step::sessions_on_the_log,
    },
    Step {
        to: 17,
        run: landing_step::landing_on_the_log,
    },
    Step {
        to: 18,
        run: settings_step::session_turns_on_the_log,
    },
    Step {
        to: 19,
        run: plugin_records,
    },
];

/// The widest engine file name step 11 lets `projects_delete_files` hold, kept as that step
/// shipped: a wider record needs a step of its own, which the check below demands at build
/// time once [`crate::projects_home::RECORDED_NAME_BYTES_MAX`] grows (G1 code r1 F1).
const STEP_11_NAME_BYTES_MAX: usize = 96;
const _: () = assert!(
    crate::projects_home::RECORDED_NAME_BYTES_MAX == STEP_11_NAME_BYTES_MAX,
    "a wider delete record needs a migration step that widens projects_delete_files"
);

/// Step 19: the plugin namespaces' table, empty on an upgrade, filled only by namespace
/// events of the Plugins aggregate; a new database gets it when the engine opens it. Input:
/// the open upgrade transaction. Output: Ok, or the store's refusal.
fn plugin_records(tx: &Transaction<'_>) -> Result<(), StorageError> {
    assert_eq!(
        kernel_storage::state_log::AggregateName::from(crate::state_log::Aggregate::Plugins),
        kernel_storage::namespace::PLUGINS,
        "namespace events log under the engine's Plugins aggregate"
    );
    kernel_storage::namespace::initialize(tx)
}

/// Step 12 (V250-H2): the app plugin store's trust records, switches and secret bindings.
/// An upgrade from 2.4 makes the three empty tables under its pinned backup; a new database
/// gets them when the engine opens it. Input: the open upgrade transaction. Output: Ok, or
/// `app_plugins_unavailable`.
fn app_plugin_store(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::app_plugins::initialize(tx)?;
    Ok(())
}

/// Step 11 (RV-DS241-152): a delete records Overview and roadmap status run names of up to
/// [`STEP_11_NAME_BYTES_MAX`] bytes, so `projects_delete_files` must hold them. An existing
/// table is rebuilt with the wider check, keeping its rows; a missing one gets the current
/// schema when the engine opens it. Input: the open upgrade transaction. Output: any SQLite
/// failure.
fn widen_delete_file_names(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if !has_table(tx, "projects_delete_files")? {
        return Ok(());
    }
    tx.execute_batch(&format!(
        "CREATE TABLE projects_delete_files_new (
            name TEXT PRIMARY KEY CHECK(length(CAST(name AS BLOB)) BETWEEN 1 AND {STEP_11_NAME_BYTES_MAX}),
            inode INTEGER NOT NULL
         );
         INSERT INTO projects_delete_files_new SELECT name, inode FROM projects_delete_files;
         DROP TABLE projects_delete_files;
         ALTER TABLE projects_delete_files_new RENAME TO projects_delete_files;"
    ))
    .map_err(error)?;
    Ok(())
}

/// Step 10 (CODEBURN-COUNT): usage rows gain the model and estimated dollars. A database that
/// never opened the usage store gets the new shape when the store first opens.
/// Input: the open upgrade transaction. Output: done, or the store's failure.
fn usage_counts_by_model(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if !has_table(tx, "usage_tokens")? {
        return Ok(());
    }
    crate::usage::capture::migrate_counts(tx)?;
    Ok(())
}

/// Says whether a table of that name exists. Inputs: the connection or open transaction and
/// the name. Output: true when `sqlite_schema` holds a table row for it.
fn has_table(db: &Connection, name: &str) -> Result<bool, EngineError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(error)
}

/// Step 5 (PP-2): a removed project's skill store folder is now queued in the transactional
/// file trash, as its secrets already are, so the `skill_folder` kind must pass the check.
/// An existing `file_trash` is rebuilt with the wider check, keeping its pending rows; a
/// database that never had the table gets it from the current schema, which already lists
/// the kind. Runs before step 6, which queues that kind for orphaned projects.
fn widen_file_trash_kinds(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if !has_table(tx, "file_trash")? {
        return Ok(super::trash::initialize(tx)?);
    }
    tx.execute_batch(
        "CREATE TABLE file_trash_new (
            kind TEXT NOT NULL CHECK(kind IN ('account_key','mcp_secret','mcp_checks','skill_folder')),
            name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
            PRIMARY KEY(kind, name)
         ) WITHOUT ROWID;
         INSERT INTO file_trash_new SELECT kind, name FROM file_trash;
         DROP TABLE file_trash;
         ALTER TABLE file_trash_new RENAME TO file_trash;",
    )
    .map_err(error)?;
    Ok(())
}

/// Step 8 (N1): a sub-agent can lead workers of its own, so team tasks and agents record
/// the lead that started them.
fn nest_team_agents(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::team::add_parent_columns(tx)?;
    Ok(())
}

/// Step 9: a removed account's sign-in files and generated SDK home go through the file
/// trash, so `file_trash` must take their two kinds. An existing table is rebuilt with the
/// current check, keeping its rows; a missing one gets the current schema when the engine
/// opens it. Input: the transaction. Output: any SQLite failure.
fn widen_trash_for_account_files(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if has_table(tx, "file_trash")? {
        tx.execute_batch(super::trash::WIDEN).map_err(error)?;
    }
    Ok(())
}

/// Step 7 (H2): hooks are plugin items, and their stored folder copies go through the file
/// trash, so `plugin_items` must take the `hook` kind and `file_trash` the `hook_folder`
/// kind. Each existing table is rebuilt with the current check, keeping its rows; a missing
/// one gets the current schema when the engine opens it.
fn widen_hook_kinds(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if has_table(tx, "plugin_items")? {
        tx.execute_batch(super::plugins::WIDEN_ITEMS)
            .map_err(error)?;
    }
    if has_table(tx, "file_trash")? {
        tx.execute_batch(super::trash::WIDEN).map_err(error)?;
    }
    Ok(())
}

/// Step 6 (PP-1): clears plugin rows that removals before `remove_project` held them left
/// behind, which a reused id would otherwise inherit. For every project scope present in
/// `plugin_items` or `plugin_switches` with no `projects` row, `remove_project` drops the
/// rows and queues the stale secrets, check folders and skill folder for the post-start
/// sweep. Runs after step 5, which widened `file_trash`. A database without the plugin
/// tables yet has no rows to sweep.
fn sweep_orphan_project_plugins(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if !has_table(tx, "plugin_items")? {
        return Ok(());
    }
    for id in orphan_project_ids(tx)? {
        let project = ProjectId::new(id).map_err(error)?;
        super::plugins::remove_project(tx, &project)?;
    }
    Ok(())
}

/// The project ids that own plugin rows or switches but have no `projects` row, each once.
/// Input: the transaction, whose `plugin_items`, `plugin_switches` and `projects` tables
/// exist. Output: the orphaned ids.
fn orphan_project_ids(tx: &Transaction<'_>) -> Result<Vec<String>, EngineError> {
    let mut statement = tx
        .prepare(
            "SELECT id FROM (
                 SELECT substr(scope, 9) AS id FROM plugin_items WHERE scope LIKE 'project:%'
                 UNION
                 SELECT project AS id FROM plugin_switches)
             WHERE id NOT IN (SELECT id FROM projects)",
        )
        .map_err(error)?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    Ok(ids)
}

/// Step 3 (DEC-096 addendum 3): an empty sub-harness list now means any harness, so a saved
/// plan that lists none and allows at most one agent, the old "master only" default, gets the
/// team maximum. Runs once with the upgrade, so an owner who later sets one agent keeps it.
/// A body that is not valid JSON is left as it is.
fn widen_empty_team_plans(tx: &Transaction<'_>) -> Result<(), StorageError> {
    let setups: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='project_setups')",
            [],
            |row| row.get(0),
        )
        .map_err(error)?;
    if !setups {
        return Ok(());
    }
    tx.execute(
        "UPDATE project_setups SET body=json_set(body,'$.team.max_agents',?1)
         WHERE CASE WHEN json_valid(body)
             THEN json_type(body,'$.team.sub_harnesses')='array'
                 AND json_array_length(body,'$.team.sub_harnesses')=0
                 AND json_type(body,'$.team.max_agents')='integer'
                 AND json_extract(body,'$.team.max_agents')<=1
             ELSE 0 END",
        [crate::project_setup::TEAM_AGENTS_MAX],
    )
    .map_err(error)?;
    Ok(())
}

/// Step 4: master sessions can be parked and resumed, and team tasks and agents record
/// the session that owns them (DEC-096 addendum 4b).
fn master_sessions_parked(tx: &Transaction<'_>) -> Result<(), StorageError> {
    super::master_session::allow_parked(tx)?;
    crate::master_sessions::add_ownership_columns(tx)?;
    Ok(())
}

/// Step 2: makes `PRAGMA user_version` the database version of record. owner_meta
/// keeps its fixed `schema_version = 1` column as the owner row layout, so every query
/// that filters on it keeps working. Refuses an owner_meta row of another layout.
fn adopt_user_version(tx: &Transaction<'_>) -> Result<(), StorageError> {
    let owner_meta: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='owner_meta')",
            [],
            |row| row.get(0),
        )
        .map_err(error)?;
    if !owner_meta {
        return Ok(());
    }
    let other: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM owner_meta WHERE schema_version IS NOT 1",
            [],
            |row| row.get(0),
        )
        .map_err(error)?;
    if other != 0 {
        return Err(error("owner_meta_layout_unknown").into());
    }
    Ok(())
}

/// Brings engine.db to the newest version before anything else writes to it, through
/// [`kernel_storage::upgrade::upgrade`], which first forgets a finished restore's record. A
/// database with no schema is stamped newest. An older one is backed up, then every
/// pending step runs in one transaction. Inputs: the writable connection, its path,
/// the settings sources to back up and the steps. Output: Ok at the newest version, or
/// an error naming the backup. A newer database is refused and never written.
pub(crate) fn upgrade(
    db: &mut Connection,
    path: &Path,
    settings: Option<&SettingsSources>,
    steps: &[Step],
) -> Result<(), EngineError> {
    Ok(kernel_storage::upgrade::upgrade(
        db,
        path,
        &|| settings_texts(settings),
        steps,
    )?)
}

/// The settings texts a backup keeps beside engine.db, read from the sources when there are
/// any. Input: the sources. Output: their file names and texts, or none.
fn settings_texts(
    settings: Option<&SettingsSources>,
) -> Result<Vec<(&'static str, String)>, StorageError> {
    settings.map_or(Ok(Vec::new()), |sources| {
        sources
            .backup_texts()
            .map_err(|cause| StorageError(cause.0))
    })
}

/// Brings back the pinned 2.4 backup the owner asked for (L5, DEC-192) through
/// [`kernel_storage::restore::restore_pinned`], with this engine's hooks. Inputs: the
/// database path and the settings sources. Output: the folder of the copy kept of the 2.5
/// data with how the pin was checked, or the failure.
#[cfg(unix)]
pub(crate) fn restore_pinned(
    path: &Path,
    settings: Option<&SettingsSources>,
) -> Result<kernel_storage::restore::Restored, EngineError> {
    with_hooks(settings, |hooks| {
        Ok(kernel_storage::restore::restore_pinned(path, hooks)?)
    })
}

/// Finishes a restore that wrote the 2.4 data and stopped before it recorded so, through
/// [`kernel_storage::restore::recovery::finish`] with this engine's key sweep. Inputs: the
/// database path and the settings sources. Output: the kept copy's name, or the refusal.
#[cfg(unix)]
pub(crate) fn finish_restore(
    path: &Path,
    settings: Option<&SettingsSources>,
) -> Result<String, EngineError> {
    with_hooks(settings, |hooks| {
        Ok(kernel_storage::restore::recovery::finish(
            path,
            hooks.after_restore,
        )?)
    })
}

/// Runs `run` with this engine's restore hooks: the settings texts, whether a team agent or
/// a research run still runs, and the key sweep. Inputs: the settings sources and the call.
/// Output: the call's result.
#[cfg(unix)]
fn with_hooks<T>(
    settings: Option<&SettingsSources>,
    run: impl FnOnce(&kernel_storage::restore::Hooks<'_>) -> T,
) -> T {
    let texts = || settings_texts(settings);
    let busy = |db: &Connection| Ok(agents_running(db)?);
    let after_restore =
        |db: &Connection, root: &Path, kept: &Path| sweep_unbound_keys(db, root, settings, kept);
    run(&kernel_storage::restore::Hooks {
        texts: &texts,
        busy: &busy,
        after_restore: &after_restore,
    })
}

/// Settles the owner's secrets the restored 2.4 rows no longer name (V250-L5-N5, N5B): each
/// plugin key no restored app plugin binding holds, so every one for a 2.4 copy, and each
/// account key, generated SDK home and native profile slot neither a restored account nor
/// the live settings name, as the start sweep judges ([`super::trash::referenced`]). First it
/// writes back the key file of each API-key account the restored rows name
/// ([`write_back_keys`]). One a row of the dated copy of the replaced 2.5 data names moves
/// into the same folder of that copy (DEC-192), where it stays with the data that names it;
/// one no row of it names, left by a removal, is deleted as removals delete it, an account
/// key with its store item. A key no row of it names but an older
/// kept copy names ([`replaced_copies`]) stays in place, and a failed read of those copies
/// keeps every key of that folder. No settings, settings that cannot be read,
/// or a copy that cannot be opened keep every account's files in place. A failure is logged
/// by what it swept and its code and never fails the checked restore. Inputs: the restored
/// connection, still held alone, the engine root, the settings sources and the copy's folder.
#[cfg(unix)]
fn sweep_unbound_keys(
    db: &Connection,
    root: &Path,
    settings: Option<&SettingsSources>,
    copy: &Path,
) {
    use super::accounts::{ACCOUNT_KEYS, PLUGIN_KEYS, remove_key_in, settle_unkept_in};
    use super::trash::{ACCOUNT_KEY, referenced, remove_account_key};
    if let Err(cause) = write_back_keys(db, root) {
        sweep_failed(WRITE_BACK, &cause);
    }
    let replaced = match replaced_database(copy) {
        Ok(replaced) => replaced,
        Err(cause) => return sweep_failed(REPLACED_DATABASE, &cause),
    };
    let older_names = std::cell::OnceCell::new();
    let plugin_kept = |name: &str| {
        if plugin_key_bound(db, name)? {
            return Ok(true);
        }
        if plugin_key_bound(&replaced, name)? {
            return Ok(false);
        }
        match older_names
            .get_or_init(|| replaced_key_names(root, crate::app_plugins::copy_key_names))
        {
            Ok(names) => Ok(names.contains(name)),
            Err(cause) => Err(cause.clone()),
        }
    };
    let mut swept = vec![(
        PLUGIN_KEYS,
        settle_unkept_in(
            root,
            PLUGIN_KEYS,
            copy,
            plugin_kept,
            |name| plugin_key_bound(&replaced, name),
            |name| remove_key_in(root, PLUGIN_KEYS, name),
        ),
    )];
    match settings.map(SettingsSources::config) {
        Some(Ok(config)) => {
            let catalog = config.settings.model_access.as_ref();
            let named = |kind: &str, name: &str| referenced(db, catalog, kind, name);
            let older_copies = std::cell::OnceCell::new();
            let account_kept = |name: &str| {
                if named(ACCOUNT_KEY, name)? {
                    return Ok(true);
                }
                if referenced(&replaced, None, ACCOUNT_KEY, name)? {
                    return Ok(false);
                }
                let opened = older_copies.get_or_init(|| {
                    replaced_copies(root)?
                        .into_iter()
                        .map(|older| replaced_database(&older))
                        .collect::<Result<Vec<_>, _>>()
                });
                let older = opened.as_ref().map_err(Clone::clone)?;
                for kept_copy in older {
                    if referenced(kept_copy, None, ACCOUNT_KEY, name)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            };
            let store_keys = std::cell::OnceCell::new();
            let keys = settle_unkept_in(
                root,
                ACCOUNT_KEYS,
                copy,
                account_kept,
                |name| referenced(&replaced, None, ACCOUNT_KEY, name),
                |name| remove_account_key(root, &store_keys, name),
            );
            swept.push((ACCOUNT_KEYS, keys));
            let profiles = sweep_replaced_profiles(root, copy, &replaced, named);
            swept.push((PROFILES, profiles));
        }
        Some(Err(cause)) => swept.push((ACCOUNT_KEYS, Err(cause))),
        None => {}
    }
    for (folder, result) in swept {
        if let Err(cause) = result {
            sweep_failed(folder, &cause);
        }
    }
}

/// Writes back, from the secret store, the key file of every API-key account the restored
/// 2.4 rows name, read from the raw rows so a body the 2.5 decoder refuses still counts,
/// since a 2.4 engine reads account keys only from files. It reads at most
/// [`WRITE_BACK_MAX`] rows and opens the store only for a named key. Inputs: the restored
/// connection and the engine root. Output: none, or the first failure, every key still tried.
#[cfg(unix)]
fn write_back_keys(db: &Connection, root: &Path) -> Result<(), EngineError> {
    let mut statement = db
        .prepare("SELECT CAST(body AS TEXT) FROM accounts LIMIT ?1")
        .map_err(error)?;
    let bodies = statement
        .query_map([WRITE_BACK_MAX], |row| row.get::<_, Option<String>>(0))
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    let named: Vec<crate::protocol::CredentialRef> = bodies
        .iter()
        .flatten()
        .filter_map(|body| serde_json::from_str::<serde_json::Value>(body).ok())
        .filter(|body| {
            body.pointer("/connection/auth/method")
                .and_then(serde_json::Value::as_str)
                == Some("api_key")
        })
        .filter_map(|body| {
            let name = body.pointer("/connection/auth/credential_ref")?.as_str()?;
            crate::protocol::CredentialRef::new(name).ok()
        })
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    let keys = super::account_keys::AccountKeys::open(root);
    let mut failed = None;
    for credential in &named {
        if let Err(cause) = keys.write_back(credential) {
            failed.get_or_insert(cause);
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The most account rows a restore's key write-back reads.
#[cfg(unix)]
const WRITE_BACK_MAX: i64 = 10_000;

/// What a restore's sweep calls its key write-back in its log.
#[cfg(unix)]
const WRITE_BACK: &str = "account-key-write-back";

/// Logs one failed part of a restore's sweep by name and by the code before its first `:`,
/// never a key name or a path. Inputs: what was swept and the failure.
#[cfg(unix)]
fn sweep_failed(folder: &str, cause: &EngineError) {
    let code = cause.0.split(':').next().unwrap_or_default();
    eprintln!("restore_key_sweep_failed folder={folder} cause={code}");
}

/// What a restore's sweep calls the replaced copy's database in its log.
#[cfg(unix)]
const REPLACED_DATABASE: &str = "replaced-database";

/// The most kept copies of replaced 2.5 data the start sweep reads for the plugin key
/// names they hold; with more, every plugin key stays.
#[cfg(unix)]
pub(crate) const REPLACED_SCAN_MAX: usize = 64;

/// Opens the database of the dated copy of the replaced 2.5 data without following a link:
/// read-write like `shape`, so a WAL copy with no -wal or -shm file opens on Apple's SQLite,
/// with no checkpoint on close and `query_only`, so engine.db's bytes and a leftover -wal stay
/// as they are; -wal and -shm files may be made beside it. Input: the copy's folder. Output:
/// the connection, or the failure.
#[cfg(unix)]
fn replaced_database(copy: &Path) -> Result<Connection, EngineError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let opened = Connection::open_with_flags(copy.join(DATABASE), flags).map_err(error)?;
    let kept = opened
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .map_err(error)?;
    if !kept {
        return Err(error("replaced_database_checkpoint_on_close"));
    }
    opened
        .execute_batch("PRAGMA query_only = ON")
        .map_err(error)?;
    Ok(opened)
}

/// Every kept copy of replaced 2.5 data under the engine root's backups: each
/// `backups/replaced-<time>` folder this user owns, read as itself; a link, another
/// account's folder or any other name is skipped. A folder that does not list or more than
/// [`REPLACED_SCAN_MAX`] copies is a failure. Input: the engine root. Output: the folders.
#[cfg(unix)]
pub(crate) fn replaced_copies(root: &Path) -> Result<Vec<std::path::PathBuf>, EngineError> {
    use std::os::unix::fs::MetadataExt;
    let folder = root.join(kernel_storage::migrations::BACKUPS);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(cause) => return Err(error(cause)),
    };
    let user = rustix::process::geteuid().as_raw();
    let mut copies = Vec::new();
    for entry in entries {
        let entry = entry.map_err(error)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !kernel_storage::restore::recovery::copy_name(&name) {
            continue;
        }
        let copy = folder.join(&name);
        let found = std::fs::symlink_metadata(&copy).map_err(error)?;
        if !found.is_dir() || found.uid() != user {
            continue;
        }
        if copies.len() == REPLACED_SCAN_MAX {
            return Err(error("app_plugins_replaced_copies_over_cap"));
        }
        copies.push(copy);
    }
    assert!(copies.len() <= REPLACED_SCAN_MAX);
    Ok(copies)
}

/// Every key name the binding rows of each kept copy of replaced 2.5 data name
/// ([`replaced_copies`]), for the start sweep to keep what a restore whose key settle
/// stopped early left in place. A copy whose database does not open or read, or a failed
/// listing, is a failure, on which the sweep keeps every key. Inputs: the engine root and
/// the plugin store's reader of a copy's key names. Output: the names.
#[cfg(unix)]
pub(crate) fn replaced_key_names(
    root: &Path,
    named: fn(&Connection) -> Result<std::collections::BTreeSet<String>, EngineError>,
) -> Result<std::collections::BTreeSet<String>, EngineError> {
    let mut names = std::collections::BTreeSet::new();
    for copy in replaced_copies(root)? {
        let replaced = replaced_database(&copy)?;
        if has_table(&replaced, "app_plugin_secrets")? {
            names.extend(named(&replaced)?);
        }
    }
    Ok(names)
}

/// What a restore's sweep calls the generated SDK homes and native sign-ins in its log.
#[cfg(unix)]
const PROFILES: &str = "account-profiles";

/// Settles each generated SDK home and native profile slot the replaced 2.5 copy names that
/// `named` does not keep: one a saved account of the copy names moves into the same folder
/// of that dated copy ([`crate::engine::bootstrap::move_aside`]), and one only the copy's
/// trash still notes, of an account the owner removed in 2.5, is deleted through the start
/// sweep's own removal ([`super::trash::delete`]). Every keep test runs before the first
/// change, and a failed one keeps that one in place and does not stop the others. Inputs: the
/// engine root, the copy's folder and database, and the keep test by kind and name. Output:
/// how many were settled, or the copy's or keep test's failure, or the first failed change.
#[cfg(unix)]
fn sweep_replaced_profiles(
    root: &Path,
    copy: &Path,
    replaced: &Connection,
    named: impl Fn(&str, &str) -> Result<bool, EngineError>,
) -> Result<usize, EngineError> {
    let mut unkept = Vec::new();
    for (kind, name, saved) in replaced_profiles(replaced)? {
        if !named(kind, name.as_str())? {
            unkept.push((kind, name, saved));
        }
    }
    let mut failed = None;
    let mut settled = 0;
    let keys = std::cell::OnceCell::new();
    for (kind, name, saved) in &unkept {
        let gone = if *saved {
            let home = *kind == super::trash::GENERATED_HOME;
            crate::protocol::CredentialRef::new(name.as_str())
                .map_err(|_| error("account_key_reference_invalid"))
                .and_then(|reference| {
                    crate::engine::bootstrap::move_aside(root, copy, &reference, home)
                })
        } else {
            super::trash::delete(root, &keys, kind, name)
        };
        match gone {
            Ok(()) => settled += 1,
            Err(cause) => {
                failed.get_or_insert(cause);
            }
        }
    }
    assert!(settled <= unkept.len());
    failed.map_or(Ok(settled), Err)
}

/// The generated SDK homes and native profile slots the replaced 2.5 copy names, once each:
/// those of its saved accounts ([`super::accounts::profile_files`]), marked saved, then those
/// only its trash still notes. Input: the copy's database. Output: each kind with its name
/// and whether a saved account names it, or the copy's failure.
#[cfg(unix)]
fn replaced_profiles(copy: &Connection) -> Result<Vec<(&'static str, String, bool)>, EngineError> {
    use super::trash::{GENERATED_HOME, NATIVE_SIGN_IN};
    use std::collections::BTreeSet;
    let saved: BTreeSet<(&'static str, String)> =
        super::accounts::profile_files(copy)?.into_iter().collect();
    let mut noted = BTreeSet::new();
    if has_table(copy, "file_trash")? {
        let rows = copy
            .prepare("SELECT kind, name FROM file_trash WHERE kind IN (?1, ?2) LIMIT ?3")
            .map_err(error)?
            .query_map(
                rusqlite::params![GENERATED_HOME, NATIVE_SIGN_IN, SWEEP_NOTES_MAX],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)?;
        for (kind, name) in rows {
            let kind = if kind == GENERATED_HOME {
                GENERATED_HOME
            } else {
                NATIVE_SIGN_IN
            };
            if !saved.contains(&(kind, name.clone())) {
                noted.insert((kind, name));
            }
        }
    }
    Ok(saved
        .into_iter()
        .map(|(kind, name)| (kind, name, true))
        .chain(noted.into_iter().map(|(kind, name)| (kind, name, false)))
        .collect())
}

/// The most trash notes a restore's sweep reads from the replaced copy.
#[cfg(unix)]
const SWEEP_NOTES_MAX: i64 = 10_000;

/// Whether a restored app plugin binding holds a plugin key by its file name; a database
/// with no binding table, as every 2.4 copy, holds none. Inputs: the restored connection
/// and the name. Output: the answer, or any SQLite failure.
#[cfg(unix)]
fn plugin_key_bound(db: &Connection, name: &str) -> Result<bool, EngineError> {
    if !has_table(db, "app_plugin_secrets")? {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_plugin_secrets WHERE source='key' AND reference=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(error)
}

/// Whether a team agent or a research run still runs, as engine.db records it: a team_agents
/// row, masters included, that is not stopped or failed, or a research_jobs row running. A
/// table that does not exist holds none. Input: the connection. Output: the answer.
#[cfg(unix)]
pub(crate) fn agents_running(db: &Connection) -> Result<bool, EngineError> {
    let checks = [
        (
            "team_agents",
            "SELECT COUNT(*) FROM team_agents WHERE status NOT IN ('stopped', 'failed')",
        ),
        (
            "research_jobs",
            "SELECT COUNT(*) FROM research_jobs WHERE status = 'running'",
        ),
    ];
    for (table, query) in checks {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(restore_failed)?;
        if !exists {
            continue;
        }
        let running: i64 = db
            .query_row(query, [], |row| row.get(0))
            .map_err(restore_failed)?;
        assert!(running >= 0);
        if running > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}
