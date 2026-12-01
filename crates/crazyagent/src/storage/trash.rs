use super::account_keys::AccountKeys;
use super::error;
use crate::config::ModelAccess;
use crate::config::ModelAuthentication;
use crate::engine::EngineError;
use rusqlite::{Connection, params};
use std::cell::OnceCell;
use std::path::Path;

pub(crate) const ACCOUNT_KEY: &str = "account_key";
pub(crate) const MCP_SECRET: &str = "mcp_secret";
pub(crate) const MCP_CHECKS: &str = "mcp_checks";
pub(crate) const SKILL_FOLDER: &str = "skill_folder";
pub(crate) const HOOK_FOLDER: &str = "hook_folder";
pub(crate) const NATIVE_SIGN_IN: &str = "native_sign_in";
pub(crate) const GENERATED_HOME: &str = "generated_home";
const SWEEP_MAX: i64 = 10_000;

macro_rules! trash_columns {
    () => {
        "(
    kind TEXT NOT NULL CHECK(kind IN ('account_key','mcp_secret','mcp_checks','skill_folder','hook_folder','native_sign_in','generated_home')),
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
    PRIMARY KEY(kind, name)
) WITHOUT ROWID"
    };
}

const SCHEMA: &str = concat!(
    "CREATE TABLE IF NOT EXISTS file_trash ",
    trash_columns!(),
    ";"
);
/// Rebuilds a trash table from before hook folders with the current check, keeping every
/// note, for the upgrade step that lets it hold hook folders.
pub(super) const WIDEN: &str = concat!(
    "CREATE TABLE file_trash_next ",
    trash_columns!(),
    ";
INSERT INTO file_trash_next(kind,name) SELECT kind,name FROM file_trash;
DROP TABLE file_trash;
ALTER TABLE file_trash_next RENAME TO file_trash;"
);

/// Creates the table of files a committed removal left to delete.
/// Input: the engine connection. Output: any SQLite failure.
pub(crate) fn initialize(connection: &Connection) -> Result<(), EngineError> {
    connection.execute_batch(SCHEMA).map_err(error)
}

/// Records, inside the removal's own transaction, a file the removal leaves to delete, so
/// a crash before the file is gone still leaves a durable note for the next start.
/// Inputs: the transaction, the kind and the file's name. Output: any SQLite failure.
pub(crate) fn put(tx: &Connection, kind: &str, name: &str) -> Result<(), EngineError> {
    tx.execute(
        "INSERT OR IGNORE INTO file_trash(kind,name) VALUES (?1,?2)",
        params![kind, name],
    )
    .map_err(error)?;
    Ok(())
}

/// Deletes what the removals left noted when the engine starts, after a pending settings
/// write is recovered, so the catalog it checks is the one the engine runs on. It also runs the
/// plugin store's start sweeps ([`crate::app_plugins::sweep_at_start`]); on Windows it first
/// releases orphaned check containers ([`super::plugins::sweep_check_containers`]).
/// Inputs: the engine connection and the catalog. Output: any failure of the noted removals.
pub(crate) fn sweep_at_start(
    connection: &Connection,
    catalog: Option<&ModelAccess>,
) -> Result<(), EngineError> {
    let root = engine_root(connection)?;
    #[cfg(not(unix))]
    super::plugins::sweep_check_containers(connection, root)?;
    crate::app_plugins::sweep_at_start(connection, root);
    super::account_keys::move_files_at_start(root);
    sweep(connection, root, catalog).map(|_| ())
}

/// Names the engine root, the folder that holds the engine database.
/// Input: the engine connection. Output: the root, or `file_trash_root_unknown`.
pub(crate) fn engine_root(connection: &Connection) -> Result<&Path, EngineError> {
    connection
        .path()
        .and_then(|path| Path::new(path).parent())
        .ok_or_else(|| error("file_trash_root_unknown"))
}

/// Deletes every file the trash names under the engine root, at most `SWEEP_MAX` a start,
/// and forgets each one that is gone. A name a live record or a catalog connection still
/// refers to is forgotten without deleting it. A file that cannot be deleted stays noted
/// for the next start. The secret store opens once for all noted account keys. Inputs: the
/// engine connection, root and catalog. Output: how many notes are left.
pub(crate) fn sweep(
    connection: &Connection,
    root: &Path,
    catalog: Option<&ModelAccess>,
) -> Result<usize, EngineError> {
    let notes = connection
        .prepare("SELECT kind,name FROM file_trash ORDER BY kind,name LIMIT ?1")
        .map_err(error)?
        .query_map([SWEEP_MAX], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    let keys = OnceCell::new();
    for (kind, name) in notes {
        settle(connection, root, catalog, &keys, &kind, &name)?;
    }
    let left: i64 = connection
        .query_row("SELECT count(*) FROM file_trash", [], |row| row.get(0))
        .map_err(error)?;
    usize::try_from(left).map_err(error)
}

/// Deletes one noted file unless a live record or a catalog connection still names it, and
/// forgets the note once the file is gone; a file that cannot be deleted stays noted for the
/// next sweep. Inputs: the engine connection, root and catalog, the account keys opened at
/// most once per call site, the kind and the name. Output: any SQLite failure.
pub(crate) fn settle(
    connection: &Connection,
    root: &Path,
    catalog: Option<&ModelAccess>,
    keys: &OnceCell<AccountKeys>,
    kind: &str,
    name: &str,
) -> Result<(), EngineError> {
    let gone = if referenced(connection, catalog, kind, name)? {
        Ok(())
    } else {
        delete(root, keys, kind, name)
    };
    match gone {
        Ok(()) => {
            connection
                .execute(
                    "DELETE FROM file_trash WHERE kind=?1 AND name=?2",
                    params![kind, name],
                )
                .map_err(error)?;
        }
        Err(problem) => eprintln!("file_trash_not_removed kind={kind} cause={}", problem.0),
    }
    Ok(())
}

/// Tells whether a connection left in the catalog still names a reference, the one name of
/// an account's key, generated home or native profile. Inputs: the catalog and the name.
/// Output: true when one does.
fn in_catalog(catalog: Option<&ModelAccess>, name: &str) -> bool {
    catalog.is_some_and(|access| {
        access
            .connections
            .iter()
            .any(|connection| match &connection.auth {
                ModelAuthentication::ApiKey { credential_ref }
                | ModelAuthentication::Oauth { credential_ref } => credential_ref.as_str() == name,
                ModelAuthentication::NativeManaged { profile_ref } => profile_ref.as_str() == name,
                ModelAuthentication::None {} => false,
            })
    })
}

/// Whether a live record or a catalog connection still names a file of a kind, so neither
/// the start sweep nor a restore's key sweep deletes it. Inputs: the engine connection, the
/// catalog, the kind and the name. Output: the answer, `file_trash_kind_unknown`, or any
/// SQLite failure, a missing table included.
pub(super) fn referenced(
    connection: &Connection,
    catalog: Option<&ModelAccess>,
    kind: &str,
    name: &str,
) -> Result<bool, EngineError> {
    if matches!(kind, ACCOUNT_KEY | NATIVE_SIGN_IN | GENERATED_HOME) && in_catalog(catalog, name) {
        return Ok(true);
    }
    let quoted = format!("\"{name}\"");
    let scoped = format!("project:{name}");
    let stored = format!("/{name}\"");
    let (query, value) = match kind {
        ACCOUNT_KEY | NATIVE_SIGN_IN | GENERATED_HOME => (
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE instr(CAST(body AS TEXT), ?1) > 0)",
            quoted.as_str(),
        ),
        MCP_SECRET => (
            "SELECT EXISTS(SELECT 1 FROM plugin_items WHERE instr(body, ?1) > 0)",
            quoted.as_str(),
        ),
        MCP_CHECKS => (
            "SELECT EXISTS(SELECT 1 FROM plugin_items WHERE id=?1)",
            name,
        ),
        SKILL_FOLDER => (
            "SELECT EXISTS(SELECT 1 FROM plugin_items WHERE kind='skill' AND lower(scope)=lower(?1))",
            scoped.as_str(),
        ),
        HOOK_FOLDER => (
            "SELECT EXISTS(SELECT 1 FROM plugin_items WHERE kind='hook' AND instr(body, ?1) > 0)",
            stored.as_str(),
        ),
        _ => return Err(error("file_trash_kind_unknown")),
    };
    connection
        .query_row(query, [value], |row| row.get(0))
        .map_err(error)
}

/// Reads a note's name as a credential reference. Input: the name. Output: the reference,
/// or `account_key_reference_invalid`.
#[cfg(unix)]
fn reference(name: &str) -> Result<crate::protocol::CredentialRef, EngineError> {
    crate::protocol::CredentialRef::new(name).map_err(|_| error("account_key_reference_invalid"))
}

/// Removes one account key a committed removal noted: its secret store item and any key
/// file left, or only the file for a name that is no credential reference. Inputs: the
/// engine root, the account keys opened on first use and the noted name. Output: Ok once it
/// is gone, or the removal's refusal.
pub(super) fn remove_account_key(
    root: &Path,
    keys: &OnceCell<AccountKeys>,
    name: &str,
) -> Result<(), EngineError> {
    match crate::protocol::CredentialRef::new(name) {
        Ok(credential) => keys
            .get_or_init(|| AccountKeys::open(root))
            .remove(&credential),
        Err(_) => super::accounts::remove_key_file(root, name),
    }
}

/// Deletes one file of a kind under the engine root through its own removal, for the start
/// sweep and a restore's sweep of what only the replaced data's trash still noted. Inputs: the
/// engine root, the account keys opened on first use, the kind and the name. Output: Ok once
/// it is gone, or the removal's refusal.
pub(super) fn delete(
    root: &Path,
    keys: &OnceCell<AccountKeys>,
    kind: &str,
    name: &str,
) -> Result<(), EngineError> {
    match kind {
        ACCOUNT_KEY => remove_account_key(root, keys, name),
        MCP_SECRET => super::plugins::remove_secret(root, name),
        MCP_CHECKS => super::plugins::remove_check_folder(root, name),
        SKILL_FOLDER => super::plugins::remove_skill_project_folder(root, name),
        HOOK_FOLDER => super::plugins::remove_hook_folder(root, name),
        #[cfg(unix)]
        NATIVE_SIGN_IN => crate::engine::bootstrap::remove_sign_in(root, &reference(name)?),
        #[cfg(unix)]
        GENERATED_HOME => crate::engine::bootstrap::remove_generated_home(root, &reference(name)?),
        #[cfg(not(unix))]
        NATIVE_SIGN_IN | GENERATED_HOME => Err(error("native_profile_custody_unavailable")),
        _ => Err(error("file_trash_kind_unknown")),
    }
}

#[cfg(all(test, unix))]
#[path = "trash_tests.rs"]
mod tests;
