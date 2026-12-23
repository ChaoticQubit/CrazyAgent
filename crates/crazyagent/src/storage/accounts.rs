use super::*;
use crate::accounts::AccountDetails;
use crate::config::{ModelAccessEdit, ModelAuthentication, ModelConnection};
use crate::engine::owner::native_auth::NativeAuthPhase;
use serde::{Deserialize, Serialize};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS accounts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE CHECK(length(id) BETWEEN 1 AND 128),
    body BLOB NOT NULL CHECK(length(body) <= 16384)
)";
const REGISTRY_MAX: i64 = 1_000_000;

/// Creates the saved accounts table, so the start sweep can check a key against it, and the
/// usage tables each account's limits and extras live in, so a usage read finds them made and
/// commits nothing. Input: the engine connection. Output: any SQLite or usage schema failure.
pub(crate) fn initialize(db: &Connection) -> Result<(), EngineError> {
    db.execute_batch(SCHEMA).map_err(error)?;
    crate::usage::initialize(db)
}

pub(crate) enum Command {
    Add(Box<ModelConnection>, AccountDetails),
    Rename(CredentialRef, String),
    Remove(CredentialRef),
    List(Option<CredentialRef>, usize),
    Get(CredentialRef),
    /// A new key replaced an account's key: the account and its key reference.
    KeyReplaced(CredentialRef, CredentialRef),
    Held,
}

pub(crate) struct Listed {
    pub(crate) connection: ModelConnection,
    pub(crate) details: AccountDetails,
    pub(crate) sign_in: Option<NativeAuthPhase>,
    pub(crate) launchable: bool,
    pub(crate) rejected: bool,
    pub(crate) rechecking: bool,
    pub(crate) sign_out_unfinished: Option<String>,
}

pub(crate) enum ResultValue {
    Account(Box<Listed>),
    Removed,
    Page(Vec<Listed>, Option<CredentialRef>),
    Held(Vec<CredentialRef>),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    connection: ModelConnection,
    details: AccountDetails,
}

/// The folder beside the engine database that holds account keys, one 0600 file per key
/// named by its credential reference.
pub(crate) const ACCOUNT_KEYS: &str = "account-keys";

/// The folder beside the engine database that holds the keys the owner entered for app
/// plugins, one 0600 file per key named by its reference.
pub(crate) const PLUGIN_KEYS: &str = "plugin-keys";

/// The owner-only key folders beside the engine database, which no agent sandbox may read:
/// account keys and app plugin keys.
pub(crate) const KEY_FOLDERS: [&str; 2] = [ACCOUNT_KEYS, PLUGIN_KEYS];

pub(crate) mod saved_key;
#[cfg(windows)]
mod windows_keys;
#[cfg(windows)]
pub(crate) use windows_keys::{
    key_file_len, key_file_names, key_saved_in, read_key_file, read_key_in, remove_key_file,
    remove_key_in, remove_key_synced, remove_staged_in, remove_unkept_in, replace_key_in,
};
#[cfg(all(windows, test))]
pub(crate) use windows_keys::{replace_key_file, store_key_file};

/// Deletes one account key file from the engine root's owner-only key folder, for the start
/// sweep of keys a committed removal left behind. Inputs: the engine root and the key's
/// credential reference. Output: Ok when the file is gone, including when it or the folder
/// was already missing; `account_key_store_unsafe` for a folder that is not this user's 0700
/// directory.
#[cfg(unix)]
pub(crate) fn remove_key_file(root: &Path, name: &str) -> Result<(), EngineError> {
    remove_key_in(root, ACCOUNT_KEYS, name)
}

/// Deletes one key file from one of the engine root's owner-only key folders. Inputs: the
/// engine root, a folder from [`KEY_FOLDERS`] and the key name. Output: Ok when the file is
/// gone, including when it or the folder was already missing; `account_key_store_unsafe`
/// for a folder that is not this user's 0700 directory.
#[cfg(unix)]
pub(crate) fn remove_key_in(root: &Path, folder: &str, name: &str) -> Result<(), EngineError> {
    use rustix::fs::AtFlags;
    let Some(directory) = key_folder_in(root, folder, name)? else {
        return Ok(());
    };
    match rustix::fs::unlinkat(&directory, name, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(_) => Err(error("account_key_store_unavailable")),
    }
}

/// Deletes one account key file and syncs its folder, so the removal reaches the disk before
/// the key counts as moved. Inputs: the engine root and the key name. Output: Ok once the
/// file is gone and the folder synced, the folder's refusal, or
/// `account_key_store_unavailable`, after which the file may already be gone.
#[cfg(unix)]
pub(crate) fn remove_key_synced(root: &Path, name: &str) -> Result<(), EngineError> {
    use rustix::fs::AtFlags;
    let Some(directory) = key_folder_in(root, ACCOUNT_KEYS, name)? else {
        return Ok(());
    };
    match rustix::fs::unlinkat(&directory, name, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => synced(&directory),
        Err(_) => Err(error("account_key_store_unavailable")),
    }
}

/// The plain key names in the engine root's account key folder, at most [`KEY_SWEEP_MAX`]
/// entries read, a staged copy or a name that is no plain reference left out. Input: the
/// engine root. Output: the names, none when the folder is missing, or the folder's refusal.
#[cfg(unix)]
pub(crate) fn key_file_names(root: &Path) -> Result<Vec<String>, EngineError> {
    let Some(directory) = open_key_folder(root, ACCOUNT_KEYS)? else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    let mut read = 0;
    for entry in rustix::fs::Dir::read_from(&directory)
        .map_err(|_| error("account_key_store_unavailable"))?
    {
        if read == KEY_SWEEP_MAX {
            break;
        }
        read += 1;
        let entry = entry.map_err(|_| error("account_key_store_unavailable"))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name.starts_with('.') && CredentialRef::new(name).is_ok() {
            names.push(name.to_owned());
        }
    }
    assert!(names.len() <= read && read <= KEY_SWEEP_MAX);
    Ok(names)
}

/// The length of one account key file, read without following a link and without opening
/// the file. Inputs: the engine root and the key's reference. Output: the length, none when
/// it or the folder is missing, or the folder's refusal.
#[cfg(unix)]
pub(crate) fn key_file_len(
    root: &Path,
    credential: &CredentialRef,
) -> Result<Option<u64>, EngineError> {
    let Some(directory) = key_folder_in(root, ACCOUNT_KEYS, credential.as_str())? else {
        return Ok(None);
    };
    match rustix::fs::statat(
        &directory,
        credential.as_str(),
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    ) {
        Ok(stat) => Ok(Some(u64::try_from(stat.st_size).unwrap_or(u64::MAX))),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err(error("account_key_store_unavailable")),
    }
}

/// Opens one of the engine root's key folders for one key name, refusing a name that is not
/// a plain credential reference. Inputs: the engine root, a folder from [`KEY_FOLDERS`] and
/// the key name. Output: the folder, none when it does not exist,
/// `account_key_reference_invalid`, or `account_key_store_unsafe` for a folder that is not
/// this user's 0700 directory.
#[cfg(unix)]
fn key_folder_in(
    root: &Path,
    folder: &str,
    name: &str,
) -> Result<Option<std::fs::File>, EngineError> {
    if CredentialRef::new(name).is_err() || name.starts_with('.') {
        return Err(error("account_key_reference_invalid"));
    }
    open_key_folder(root, folder)
}

/// Opens one of the key folders of the engine root or of a restore's dated copy. Inputs: the
/// engine root or the copy, and a folder from [`KEY_FOLDERS`]. Output: the folder, none when
/// it does not exist, or `account_key_store_unsafe` for a folder that is not this user's 0700
/// directory.
#[cfg(unix)]
fn open_key_folder(root: &Path, folder: &str) -> Result<Option<std::fs::File>, EngineError> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    assert!(KEY_FOLDERS.contains(&folder), "a known key folder");
    let directory = match rustix::fs::open(
        root.join(folder),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => std::fs::File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(error("account_key_store_unavailable")),
    };
    let metadata = directory.metadata().map_err(error)?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(error("account_key_store_unsafe"));
    }
    Ok(Some(directory))
}

/// The longest account key the store holds, as the owner transport writes it.
pub(crate) const KEY_BYTES_MAX: u64 = 8192;

/// Reads an open account key file of at most `KEY_BYTES_MAX` bytes into a secret, wiping
/// what was read when the read fails or runs past the bound. Inputs: the open key file and
/// its length. Output: the key, `account_key_store_unavailable`, or
/// `account_key_store_unsafe` for bytes that are not a key.
fn key_text(
    file: std::fs::File,
    len: u64,
) -> Result<kernel_security::secret::SecretString, EngineError> {
    use std::io::Read;
    assert!(len <= KEY_BYTES_MAX);
    let mut bytes = Vec::with_capacity(len as usize);
    let read = file.take(KEY_BYTES_MAX + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > KEY_BYTES_MAX {
        kernel_security::secret::wipe(&mut bytes);
        return Err(error("account_key_store_unavailable"));
    }
    kernel_security::secret::SecretString::new(bytes).map_err(|_| error("account_key_store_unsafe"))
}

/// Reads one saved account key so the engine can hand it to its key relay, never to an agent
/// (DEC-141 PA-4). Inputs: the engine root and the key's credential reference. Output: the
/// key, none when it was never saved, or `account_key_store_unsafe` for a key file that is not
/// this user's single-link 0600 file; a link in its place is `account_key_store_unavailable`.
#[cfg(unix)]
pub(crate) fn read_key_file(
    root: &Path,
    credential: &CredentialRef,
) -> Result<Option<kernel_security::secret::SecretString>, EngineError> {
    read_key_in(root, ACCOUNT_KEYS, credential)
}

/// Reads one saved key from one of the engine root's owner-only key folders into engine
/// memory only. Inputs: the engine root, a folder from [`KEY_FOLDERS`] and the key's
/// reference. Output: the key, none when it was never saved, or the refusals of
/// [`read_key_file`].
#[cfg(unix)]
pub(crate) fn read_key_in(
    root: &Path,
    folder: &str,
    credential: &CredentialRef,
) -> Result<Option<kernel_security::secret::SecretString>, EngineError> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    let Some(directory) = key_folder_in(root, folder, credential.as_str())? else {
        return Ok(None);
    };
    let file = match rustix::fs::openat(
        &directory,
        credential.as_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => std::fs::File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(error("account_key_store_unavailable")),
    };
    let metadata = file.metadata().map_err(error)?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.mode() & 0o7777 != 0o600
        || metadata.len() > KEY_BYTES_MAX
    {
        return Err(error("account_key_store_unsafe"));
    }
    key_text(file, metadata.len()).map(Some)
}

/// Whether a key is saved in one of the engine root's owner-only key folders, without
/// reading it. Inputs: the engine root, a folder from [`KEY_FOLDERS`] and the key's
/// reference. Output: true for a regular file, false when it or the folder is missing, or
/// the folder's refusal.
#[cfg(unix)]
pub(crate) fn key_saved_in(
    root: &Path,
    folder: &str,
    credential: &CredentialRef,
) -> Result<bool, EngineError> {
    let Some(directory) = key_folder_in(root, folder, credential.as_str())? else {
        return Ok(false);
    };
    match rustix::fs::statat(
        &directory,
        credential.as_str(),
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    ) {
        Ok(stat) => {
            Ok(rustix::fs::FileType::from_raw_mode(stat.st_mode)
                == rustix::fs::FileType::RegularFile)
        }
        Err(rustix::io::Errno::NOENT) => Ok(false),
        Err(_) => Err(error("account_key_store_unavailable")),
    }
}

/// Saves or replaces one key in one of the engine root's owner-only key folders, creating
/// the 0700 folder when missing. The key goes to a staged 0600 file renamed over the old
/// one, so no file ever holds a partial key. Inputs: the engine root, a folder from
/// [`KEY_FOLDERS`], the key's reference and the key bytes, which are wiped. Output: Ok with
/// the folder synced, or a refusal with nothing staged: before the rename the old key stays;
/// after it the new key may be in place, and a retry writes it again.
#[cfg(unix)]
pub(crate) fn replace_key_in(
    root: &Path,
    folder: &str,
    credential: &CredentialRef,
    mut key: Vec<u8>,
) -> Result<(), EngineError> {
    let saved = replace_staged(root, folder, credential, &key);
    kernel_security::secret::wipe(&mut key);
    saved
}

/// The disk work of [`replace_key_in`]: checks the key's length, makes the folder, writes
/// and syncs a staged file and renames it over the key. Inputs: as there, with the key
/// borrowed. Output: Ok once the folder is synced; a failed write or rename removes the
/// staged file and is `account_key_store_unavailable`, as is a failed folder sync after the
/// rename, which leaves the new key in place.
#[cfg(unix)]
fn replace_staged(
    root: &Path,
    folder: &str,
    credential: &CredentialRef,
    key: &[u8],
) -> Result<(), EngineError> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    if key.is_empty() || key.len() as u64 > KEY_BYTES_MAX {
        return Err(error("account_key_store_unavailable"));
    }
    assert!(KEY_FOLDERS.contains(&folder), "a known key folder");
    match rustix::fs::mkdir(root.join(folder), Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(_) => return Err(error("account_key_store_unavailable")),
    }
    let directory = key_folder_in(root, folder, credential.as_str())?
        .ok_or_else(|| error("account_key_store_unavailable"))?;
    let staged = format!("{STAGED_KEY}{}", crate::engine::owner::random_id()?);
    let mut file = std::fs::File::from(
        rustix::fs::openat(
            &directory,
            staged.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(|_| error("account_key_store_unavailable"))?,
    );
    let written = std::io::Write::write_all(&mut file, key).and_then(|()| file.sync_all());
    if written.is_err()
        || rustix::fs::renameat(&directory, staged.as_str(), &directory, credential.as_str())
            .is_err()
    {
        let _ = rustix::fs::unlinkat(&directory, staged.as_str(), AtFlags::empty());
        return Err(error("account_key_store_unavailable"));
    }
    synced(&directory)
}

#[cfg(test)]
thread_local! {
    /// Whether the next key folder sync on this thread fails, as a lost disk makes it; the
    /// sync that reads it sets it back to false.
    static FAIL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes a test's next key folder sync on this thread fail. Input: none. Output: none.
#[cfg(test)]
pub(crate) fn fail_next_sync() {
    FAIL_SYNC.with(|fail| fail.set(true));
}

/// Whether a test asked this sync to fail, which clears the ask. Input: none. Output: true
/// once per [`fail_next_sync`].
#[cfg(test)]
fn sync_refused() -> bool {
    FAIL_SYNC.with(|fail| fail.replace(false))
}

/// Syncs one owner-only key folder so a rename or removal in it reaches the disk. Input:
/// the open folder. Output: Ok, or `account_key_store_unavailable`.
#[cfg(unix)]
pub(crate) fn synced(directory: &std::fs::File) -> Result<(), EngineError> {
    #[cfg(test)]
    if sync_refused() {
        return Err(error("account_key_store_unavailable"));
    }
    directory
        .sync_all()
        .map_err(|_| error("account_key_store_unavailable"))
}

/// The name prefix of a key copy a replace stages before renaming it over its key; the
/// account key writer stages under the same prefix.
const STAGED_KEY: &str = ".replace-";

/// The most staged key copies one engine start deletes from one key folder; any more wait
/// for the next start.
const STAGED_SWEEP_MAX: usize = 64;

/// Deletes the staged key copies a crash between a replace's write and its rename left in
/// one of the engine root's owner-only key folders, at most [`STAGED_SWEEP_MAX`]. The engine
/// runs it at start, before any replace can stage one. Inputs: the engine root and a folder
/// from [`KEY_FOLDERS`]. Output: Ok once those found are gone or the folder is missing, the
/// folder's refusal, or `account_key_store_unavailable`.
#[cfg(unix)]
pub(crate) fn remove_staged_in(root: &Path, folder: &str) -> Result<(), EngineError> {
    let Some(directory) = open_key_folder(root, folder)? else {
        return Ok(());
    };
    let mut staged = Vec::new();
    for entry in rustix::fs::Dir::read_from(&directory)
        .map_err(|_| error("account_key_store_unavailable"))?
    {
        let entry = entry.map_err(|_| error("account_key_store_unavailable"))?;
        if entry
            .file_name()
            .to_bytes()
            .starts_with(STAGED_KEY.as_bytes())
        {
            staged.push(entry.file_name().to_owned());
            if staged.len() == STAGED_SWEEP_MAX {
                break;
            }
        }
    }
    assert!(staged.len() <= STAGED_SWEEP_MAX);
    for name in &staged {
        match rustix::fs::unlinkat(&directory, name.as_c_str(), rustix::fs::AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(error("account_key_store_unavailable")),
        }
    }
    directory
        .sync_all()
        .map_err(|_| error("account_key_store_unavailable"))
}

/// The most entries one restore reads from one key folder; any more stay, and the restore
/// logs `restore_key_sweep_bounded`.
const KEY_SWEEP_MAX: usize = 10_000;

/// Settles, after a restore to a 2.4 copy (V250-L5-N5), every key in one of the engine
/// root's owner-only key folders that `kept` does not keep: one `copied` says a row of the
/// restore's dated copy names moves into the same-named new 0700 folder of that copy, so the
/// copy holds the keys its data names (DEC-192), and one no row names, left by a removal, is
/// deleted through `remove`, as that folder's key removal deletes it. The staged copies are
/// deleted. It reads at most [`KEY_SWEEP_MAX`] entries and leaves a name that is no plain
/// reference alone. A key whose move or removal fails stays where it is and does not stop the
/// others; a failed test stops the sweep before any key changes. Inputs: the engine root, a
/// folder from [`KEY_FOLDERS`], the dated copy's folder, the two tests and the removal by key
/// name. Output: how many keys were settled, or the folder's refusal, a test's failure or the
/// first failed change.
#[cfg(unix)]
pub(crate) fn settle_unkept_in(
    root: &Path,
    folder: &str,
    copy: &Path,
    kept: impl Fn(&str) -> Result<bool, EngineError>,
    copied: impl Fn(&str) -> Result<bool, EngineError>,
    remove: impl Fn(&str) -> Result<(), EngineError>,
) -> Result<usize, EngineError> {
    let mut failed = remove_staged_in(root, folder).err();
    let Some(directory) = open_key_folder(root, folder)? else {
        return failed.map_or(Ok(0), Err);
    };
    let mut names = Vec::new();
    let mut read = 0;
    for entry in rustix::fs::Dir::read_from(&directory)
        .map_err(|_| error("account_key_store_unavailable"))?
    {
        if read == KEY_SWEEP_MAX {
            eprintln!("restore_key_sweep_bounded folder={folder}");
            break;
        }
        read += 1;
        let entry = entry.map_err(|_| error("account_key_store_unavailable"))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name.starts_with('.') && CredentialRef::new(name).is_ok() {
            names.push(name.to_owned());
        }
    }
    assert!(names.len() <= read && read <= KEY_SWEEP_MAX);
    let mut unkept = Vec::new();
    for name in names {
        if !kept(name.as_str())? {
            let to_copy = copied(name.as_str())?;
            unkept.push((name, to_copy));
        }
    }
    if unkept.is_empty() {
        return failed.map_or(Ok(0), Err);
    }
    let into = if unkept.iter().any(|(_, to_copy)| *to_copy) {
        match copy_key_folder(copy, folder) {
            Ok(made) => Some(made),
            Err(cause) => return Err(failed.unwrap_or(cause)),
        }
    } else {
        None
    };
    let mut settled = 0;
    for (name, to_copy) in &unkept {
        let gone = match (&into, to_copy) {
            (Some(into), true) => {
                rustix::fs::renameat(&directory, name.as_str(), into, name.as_str())
                    .map_err(|_| error("account_key_store_unavailable"))
            }
            _ => remove(name),
        };
        match gone {
            Ok(()) => settled += 1,
            Err(cause) => {
                failed.get_or_insert(cause);
            }
        }
    }
    assert!(settled <= unkept.len());
    let synced =
        into.as_ref().is_none_or(|into| into.sync_all().is_ok()) && directory.sync_all().is_ok();
    if settled > 0 && !synced {
        failed.get_or_insert(error("account_key_store_unavailable"));
    }
    failed.map_or(Ok(settled), Err)
}

/// Makes and opens one key folder in a restore's dated copy, which must not hold it yet, as
/// this user's 0700 directory, with the copy synced so the new folder lasts. Inputs: the
/// dated copy's folder and a folder from [`KEY_FOLDERS`]. Output: the new folder, the
/// [`open_key_folder`] refusals, or `account_key_store_unavailable`.
#[cfg(unix)]
fn copy_key_folder(copy: &Path, folder: &str) -> Result<std::fs::File, EngineError> {
    rustix::fs::mkdir(copy.join(folder), rustix::fs::Mode::from_raw_mode(0o700))
        .map_err(|_| error("account_key_store_unavailable"))?;
    let made =
        open_key_folder(copy, folder)?.ok_or_else(|| error("account_key_store_unavailable"))?;
    std::fs::File::open(copy)
        .and_then(|parent| parent.sync_all())
        .map_err(|_| error("account_key_store_unavailable"))?;
    Ok(made)
}

/// The display name and API-key reference of one saved account, for an app plugin secret
/// bound to that account's key. Inputs: the engine connection and the account id. Output:
/// none for an unknown account; the key reference is none for an account that does not
/// sign in with an API key.
pub(crate) fn api_key_account(
    db: &Connection,
    id: &CredentialRef,
) -> Result<Option<(String, Option<CredentialRef>)>, EngineError> {
    Ok(registered(db, id)?.map(|(_, record)| {
        let key = match record.connection.auth {
            ModelAuthentication::ApiKey { credential_ref } => Some(credential_ref),
            _ => None,
        };
        (record.details.name, key)
    }))
}

#[cfg(all(test, unix))]
#[path = "account_key_tests.rs"]
mod account_key_tests;

#[cfg(all(test, windows))]
#[path = "account_key_windows_tests.rs"]
mod account_key_windows_tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "accounts_perf_tests.rs"]
mod accounts_perf_tests;

#[cfg(test)]
#[path = "accounts_list_tests.rs"]
mod accounts_list_tests;

fn encode(record: &Record) -> Result<Vec<u8>, EngineError> {
    let body = serde_json::to_vec(record).map_err(error)?;
    if body.len() > 16384 {
        return Err(error("account_record_bounds"));
    }
    Ok(body)
}

/// The generated SDK homes and native sign-ins the saved accounts of a database name, for a
/// restore's sweep of what only the replaced 2.5 data held (V250-L5-N5B), read from at most
/// [`KEY_SWEEP_MAX`] rows; a row that does not decode names nothing. Input: the database.
/// Output: each trash kind with its reference, none without an `accounts` table.
#[cfg(unix)]
pub(crate) fn profile_files(db: &Connection) -> Result<Vec<(&'static str, String)>, EngineError> {
    if !registry_exists(db)? {
        return Ok(Vec::new());
    }
    let limit = i64::try_from(KEY_SWEEP_MAX).map_err(error)?;
    let rows = db
        .prepare("SELECT id, body FROM accounts ORDER BY seq LIMIT ?1")
        .map_err(error)?
        .query_map([limit], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    assert!(rows.len() <= KEY_SWEEP_MAX);
    let mut files = Vec::new();
    for (id, body) in rows {
        let Ok(record) = decode(&id, &body) else {
            continue;
        };
        files.extend(
            account_files(&record.connection.auth)
                .into_iter()
                .filter(|(kind, _)| {
                    matches!(
                        *kind,
                        super::trash::GENERATED_HOME | super::trash::NATIVE_SIGN_IN
                    )
                })
                .map(|(kind, name)| (kind, name.to_owned())),
        );
    }
    Ok(files)
}

fn decode(id: &str, body: &[u8]) -> Result<Record, EngineError> {
    let record: Record =
        serde_json::from_slice(body).map_err(|_| error("account_record_invalid"))?;
    if record.connection.id.as_str() != id {
        return Err(error("account_record_invalid"));
    }
    Ok(record)
}

fn registry_exists(db: &Connection) -> Result<bool, EngineError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='accounts')",
        [],
        |row| row.get(0),
    )
    .map_err(error)
}

pub(crate) fn registered(
    db: &Connection,
    id: &CredentialRef,
) -> Result<Option<(i64, Record)>, EngineError> {
    if !registry_exists(db)? {
        return Ok(None);
    }
    db.query_row(
        "SELECT seq, body FROM accounts WHERE id=?1",
        [id.as_str()],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )
    .optional()
    .map_err(error)?
    .map(|(seq, body)| decode(id.as_str(), &body).map(|record| (seq, record)))
    .transpose()
}

/// Lists saved accounts that a pool edit names but the config does not hold yet, so the
/// same settings publication can add them before saving the pool. Inputs: database, the
/// current config and the edit. Output: the connections to add, in member order.
pub(super) fn pool_materialization(
    db: &Connection,
    config: &EffectiveConfig,
    edit: &ModelAccessEdit,
) -> Result<Vec<ModelConnection>, EngineError> {
    let pool = match edit {
        ModelAccessEdit::CreatePool { pool } | ModelAccessEdit::ReplacePool { pool } => pool,
        _ => return Ok(Vec::new()),
    };
    let held = config
        .settings
        .model_access
        .as_ref()
        .map(|catalog| &catalog.connections);
    let mut found = Vec::new();
    for member in &pool.members {
        if held.is_some_and(|connections| connections.iter().any(|c| c.id == *member)) {
            continue;
        }
        if let Some((_, record)) = registered(db, member)? {
            found.push(record.connection);
        }
    }
    assert!(found.len() <= pool.members.len());
    Ok(found)
}

/// Runs one Settings > Accounts command in the storage actor. Saved accounts live in the
/// `accounts` table; the config holds only accounts routing needs (subscriptions and pool
/// members). Inputs: database, live config, writable sources, owner admission, command.
/// Output: the changed or listed accounts with their latest managed sign-in phase.
pub(super) fn execute(
    db: &mut Connection,
    config: &mut EffectiveConfig,
    sources: Option<&settings::SettingsSources>,
    admission: &Admission,
    command: Command,
) -> Result<ResultValue, EngineError> {
    initialize(db)?;
    match command {
        Command::List(after, limit) => list(db, config, admission, after.as_ref(), limit),
        Command::Held => {
            let tx = db.transaction().map_err(error)?;
            check_owner_admission(&tx, admission)?;
            let held = config
                .settings
                .model_access
                .as_ref()
                .map(|catalog| catalog.connections.iter().map(|c| c.id.clone()).collect())
                .unwrap_or_default();
            Ok(ResultValue::Held(held))
        }
        Command::Get(id) => {
            let tx = db.transaction().map_err(error)?;
            check_owner_admission(&tx, admission)?;
            let (connection, details) =
                find(&tx, config, &id)?.ok_or_else(|| error("account_not_found"))?;
            Ok(ResultValue::Account(Box::new(listed(
                &tx, admission, connection, details,
            )?)))
        }
        Command::KeyReplaced(id, credential) => {
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            check_owner_admission(&tx, admission)?;
            let Some((connection, details)) = find(&tx, config, &id)? else {
                super::trash::put(&tx, super::trash::ACCOUNT_KEY, credential.as_str())?;
                tx.commit().map_err(error)?;
                #[cfg(unix)]
                settle_removed(
                    db,
                    config.settings.model_access.as_ref(),
                    super::trash::ACCOUNT_KEY,
                    credential.as_str(),
                );
                return Err(error("account_not_found"));
            };
            if !matches!(connection.auth, ModelAuthentication::ApiKey { .. }) {
                return Err(error("account_key_not_allowed"));
            }
            super::master_session::lift_account_holds(&tx, &connection)?;
            let account = listed(&tx, admission, connection, details)?;
            assert!(!account.rejected);
            tx.commit().map_err(error)?;
            Ok(ResultValue::Account(Box::new(account)))
        }
        Command::Add(connection, details) => {
            {
                let tx = db.transaction().map_err(error)?;
                check_owner_admission(&tx, admission)?;
                let count: i64 = tx
                    .query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))
                    .map_err(error)?;
                if count >= REGISTRY_MAX {
                    return Err(error("accounts_full"));
                }
            }
            if matches!(connection.auth, ModelAuthentication::NativeManaged { .. }) {
                publish(
                    db,
                    config,
                    sources,
                    admission,
                    ModelAccessEdit::AddConnectedAccount {
                        connection: (*connection).clone(),
                    },
                )?;
            }
            let record = Record {
                connection: *connection,
                details,
            };
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            check_owner_admission(&tx, admission)?;
            tx.execute(
                "INSERT INTO accounts(id, body) VALUES (?1, ?2)",
                params![record.connection.id.as_str(), encode(&record)?],
            )
            .map_err(|_| error("account_exists"))?;
            let account = listed(&tx, admission, record.connection, record.details)?;
            tx.commit().map_err(error)?;
            Ok(ResultValue::Account(Box::new(account)))
        }
        Command::Rename(id, name) => {
            let name = crate::accounts::account_name(&name)?;
            if name.is_empty() {
                return Err(error("account_name_invalid"));
            }
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            check_owner_admission(&tx, admission)?;
            let (connection, mut details) =
                find(&tx, config, &id)?.ok_or_else(|| error("account_not_found"))?;
            details.name = name;
            let record = Record {
                connection,
                details,
            };
            tx.execute(
                "INSERT INTO accounts(id, body) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
                params![id.as_str(), encode(&record)?],
            )
            .map_err(error)?;
            let account = listed(&tx, admission, record.connection, record.details)?;
            tx.commit().map_err(error)?;
            Ok(ResultValue::Account(Box::new(account)))
        }
        Command::Remove(id) => {
            let (connection, _) = {
                let tx = db.transaction().map_err(error)?;
                check_owner_admission(&tx, admission)?;
                find(&tx, config, &id)?.ok_or_else(|| error("account_not_found"))?
            };
            if held(config, &id) {
                publish(
                    db,
                    config,
                    sources,
                    admission,
                    ModelAccessEdit::RemoveConnectedAccount { id: id.clone() },
                )?;
            }
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            check_owner_admission(&tx, admission)?;
            #[cfg(unix)]
            let saved = registered(&tx, &id)?.map(|(_, record)| record.connection.auth);
            tx.execute("DELETE FROM accounts WHERE id=?1", [id.as_str()])
                .map_err(error)?;
            crate::usage::forget_limits(&tx, &id)?;
            #[cfg(not(unix))]
            if let ModelAuthentication::ApiKey { credential_ref } = &connection.auth {
                super::trash::put(&tx, super::trash::ACCOUNT_KEY, credential_ref.as_str())?;
            }
            #[cfg(unix)]
            let left: std::collections::BTreeSet<(&str, &str)> = account_files(&connection.auth)
                .into_iter()
                .chain(saved.iter().flat_map(account_files))
                .collect();
            #[cfg(unix)]
            for (kind, name) in &left {
                super::trash::put(&tx, kind, name)?;
            }
            tx.commit().map_err(error)?;
            #[cfg(unix)]
            for (kind, name) in &left {
                settle_removed(db, config.settings.model_access.as_ref(), kind, name);
            }
            Ok(ResultValue::Removed)
        }
    }
}

/// Names the files an account's authentication leaves to delete once nothing names it: an
/// API key account's key and generated SDK home, or a native account's sign-in.
/// Input: the authentication. Output: each trash kind with its reference, none for others.
#[cfg(unix)]
fn account_files(auth: &ModelAuthentication) -> Vec<(&'static str, &str)> {
    match auth {
        ModelAuthentication::ApiKey { credential_ref } => vec![
            (super::trash::ACCOUNT_KEY, credential_ref.as_str()),
            (super::trash::GENERATED_HOME, credential_ref.as_str()),
        ],
        ModelAuthentication::NativeManaged { profile_ref } => {
            vec![(super::trash::NATIVE_SIGN_IN, profile_ref.as_str())]
        }
        _ => Vec::new(),
    }
}

/// Names the files a settings change leaves no connection naming: each file of a connection
/// before the change that no connection after it names with the same kind and reference.
/// Inputs: the catalogs before and after. Output: those kinds with their references, once each.
#[cfg(unix)]
pub(super) fn dropped_files(
    before: Option<&crate::config::ModelAccess>,
    after: Option<&crate::config::ModelAccess>,
) -> std::collections::BTreeSet<(&'static str, String)> {
    let files = |catalog: Option<&crate::config::ModelAccess>| {
        catalog
            .into_iter()
            .flat_map(|access| &access.connections)
            .flat_map(|connection| account_files(&connection.auth))
            .map(|(kind, name)| (kind, name.to_owned()))
            .collect::<std::collections::BTreeSet<_>>()
    };
    files(before).difference(&files(after)).cloned().collect()
}

/// Deletes a removed account's files, or a dropped connection's, straight after the change
/// commits; what cannot go now stays noted for the next start. Inputs: the connection, the
/// catalog left after the change, the kind and the reference.
#[cfg(unix)]
pub(super) fn settle_removed(
    db: &Connection,
    catalog: Option<&crate::config::ModelAccess>,
    kind: &str,
    name: &str,
) {
    let settled = db
        .path()
        .and_then(|path| std::path::Path::new(path).parent())
        .ok_or_else(|| error("account_file_root_unknown"))
        .and_then(|root| {
            super::trash::settle(db, root, catalog, &std::cell::OnceCell::new(), kind, name)
        });
    if let Err(problem) = settled {
        eprintln!("file_trash_not_removed kind={kind} cause={}", problem.0);
    }
}

fn held(config: &EffectiveConfig, id: &CredentialRef) -> bool {
    config
        .settings
        .model_access
        .as_ref()
        .is_some_and(|catalog| catalog.connections.iter().any(|c| c.id == *id))
}

fn fallback(connection: &ModelConnection) -> AccountDetails {
    let provider = crate::accounts::provider_of(connection);
    AccountDetails {
        name: crate::accounts::provider_name(provider).into(),
        provider,
    }
}

fn find(
    db: &Connection,
    config: &EffectiveConfig,
    id: &CredentialRef,
) -> Result<Option<(ModelConnection, AccountDetails)>, EngineError> {
    let current = config
        .settings
        .model_access
        .as_ref()
        .and_then(|catalog| catalog.connections.iter().find(|c| c.id == *id).cloned());
    Ok(match (registered(db, id)?, current) {
        (Some((_, record)), Some(connection)) => Some((connection, record.details)),
        (Some((_, record)), None) => Some((record.connection, record.details)),
        (None, Some(connection)) => {
            let details = fallback(&connection);
            Some((connection, details))
        }
        (None, None) => None,
    })
}

/// Takes a project Delete everything removed out of every pool in the saved settings, as
/// choosing no pool for it does, so no pool lists it or counts it toward its project cap
/// (rv-sec2 bgjobs-3b F2). A delete that kept the project's records keeps its pool too.
/// Inputs: the database, the config, the settings sources, the owner's admission and the
/// project. Output: Ok once no pool lists a removed project, else the error.
pub(super) fn forget_pool_project(
    db: &mut Connection,
    config: &mut EffectiveConfig,
    sources: Option<&settings::SettingsSources>,
    admission: &Admission,
    project: &ProjectId,
) -> Result<(), EngineError> {
    let kept: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [project.as_str()],
            |row| row.get(0),
        )
        .map_err(error)?;
    if kept {
        return Ok(());
    }
    let reference = CredentialRef::new(project.as_str()).map_err(error)?;
    let pooled = |config: &EffectiveConfig| {
        config.settings.model_access.as_ref().is_some_and(|access| {
            access
                .pools
                .iter()
                .any(|pool| pool.projects.contains(&reference))
        })
    };
    if !pooled(&*config) {
        return Ok(());
    }
    publish(
        db,
        config,
        sources,
        admission,
        ModelAccessEdit::AssignProjectPool {
            project: reference.clone(),
            pool: None,
        },
    )?;
    assert!(
        !pooled(&*config),
        "a published no-pool edit leaves no pool listing the project"
    );
    Ok(())
}

/// Gives a demo just made exactly the pool its Create picked when another pool still lists
/// an earlier demo of the same id, so that pool never serves the new one (rv-sa241 LOW-1);
/// when the picked pool can't take it, the demo leaves every pool. With no such pool it
/// changes nothing and the client assigns the pool as before. Inputs: the database, the
/// config, the settings sources, the owner's admission, the demo and the picked pool.
/// Output: Ok, else the error, with the demo in no pool.
pub(super) fn settle_demo_pool(
    db: &mut Connection,
    config: &mut EffectiveConfig,
    sources: Option<&settings::SettingsSources>,
    admission: &Admission,
    project: &ProjectId,
    pool: &CredentialRef,
) -> Result<(), EngineError> {
    let reference = CredentialRef::new(project.as_str()).map_err(error)?;
    let listing = |config: &EffectiveConfig| -> Vec<CredentialRef> {
        config
            .settings
            .model_access
            .as_ref()
            .map(|access| {
                access
                    .pools
                    .iter()
                    .filter(|listed| listed.projects.contains(&reference))
                    .map(|listed| listed.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    if listing(&*config).iter().all(|listed| listed == pool) {
        return Ok(());
    }
    let assigned = publish(
        db,
        config,
        sources,
        admission,
        ModelAccessEdit::AssignProjectPool {
            project: reference.clone(),
            pool: Some(pool.clone()),
        },
    );
    if let Err(problem) = assigned {
        if !listing(&*config).is_empty() {
            publish(
                db,
                config,
                sources,
                admission,
                ModelAccessEdit::AssignProjectPool {
                    project: reference.clone(),
                    pool: None,
                },
            )?;
        }
        assert!(
            listing(&*config).is_empty(),
            "a refused assign leaves the demo in no pool"
        );
        return Err(problem);
    }
    assert_eq!(listing(&*config), std::slice::from_ref(pool));
    Ok(())
}

fn publish(
    db: &mut Connection,
    config: &mut EffectiveConfig,
    sources: Option<&settings::SettingsSources>,
    admission: &Admission,
    edit: ModelAccessEdit,
) -> Result<(), EngineError> {
    let request = {
        let tx = db.transaction().map_err(error)?;
        check_owner_admission(&tx, admission)?;
        let revision = owner_revision(&tx)?;
        let source_hash = settings::verified_source_hash(config, sources)?;
        OwnerRequest {
            protocol_version: crate::protocol::PROTOCOL_VERSION,
            request_id: RequestId::new(crate::engine::owner::random_id()?).map_err(error)?,
            expected_revision: Cursor::new(revision),
            operation: OwnerOperation::Apply {
                mutation: OwnerMutation::ModelAccess {
                    expected_config_id: config.id.clone(),
                    expected_source_hash: source_hash,
                    edit,
                },
            },
        }
    };
    let applied = settings::apply(db, config, sources, admission, &request)?;
    if let OwnerResult::Rejected { code } = applied.result {
        return Err(error(code));
    }
    Ok(())
}

fn list(
    db: &mut Connection,
    config: &EffectiveConfig,
    admission: &Admission,
    after: Option<&CredentialRef>,
    limit: usize,
) -> Result<ResultValue, EngineError> {
    if !(1..=crate::accounts::ACCOUNTS_PAGE_MAX).contains(&limit) {
        return Err(error("accounts_page_limit"));
    }
    let tx = db.transaction().map_err(error)?;
    check_owner_admission(&tx, admission)?;
    let catalog = config.settings.model_access.clone().unwrap_or_default();
    let mut unregistered = Vec::new();
    for connection in &catalog.connections {
        if registered(&tx, &connection.id)?.is_none() {
            unregistered.push(connection);
        }
    }
    let (skip, after_seq) = match after {
        None => (0, 0),
        Some(id) => match unregistered.iter().position(|c| c.id == *id) {
            Some(index) => (index + 1, 0),
            None => (
                unregistered.len(),
                registered(&tx, id)?
                    .ok_or_else(|| error("accounts_cursor_stale"))?
                    .0,
            ),
        },
    };
    let mut items = Vec::with_capacity(limit);
    for connection in unregistered.iter().skip(skip).take(limit) {
        items.push(listed(
            &tx,
            admission,
            (*connection).clone(),
            fallback(connection),
        )?);
    }
    let wanted = limit - items.len();
    assert!(wanted <= crate::accounts::ACCOUNTS_PAGE_MAX);
    let (page, registered_more) = registered_page(&tx, admission, &catalog, after_seq, wanted)?;
    let more = skip + items.len() < unregistered.len() || registered_more;
    items.extend(page.into_iter().map(|(_, listed)| listed));
    let next = if more {
        items.last().map(|item| item.connection.id.clone())
    } else {
        None
    };
    assert!(items.len() <= limit);
    Ok(ResultValue::Page(items, next))
}

/// Reads registered accounts in `seq` order past `after_seq`, the one read both the
/// desktop list and the bus account page take. Inputs: the transaction, the seq to read
/// past (0 for the first) and how many rows at most. Output: (seq, id, body) per row.
fn registered_after(
    tx: &Transaction<'_>,
    after_seq: i64,
    count: usize,
) -> Result<Vec<(i64, String, Vec<u8>)>, EngineError> {
    assert!(count <= crate::accounts::ACCOUNTS_PAGE_MAX + 1);
    let mut statement = tx
        .prepare("SELECT seq, id, body FROM accounts WHERE seq>?1 ORDER BY seq LIMIT ?2")
        .map_err(error)?;
    let rows = statement
        .query_map(params![after_seq, count as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    assert!(rows.len() <= count);
    assert!(
        rows.windows(2)
            .all(|pair: &[(i64, String, Vec<u8>)]| pair[0].0 < pair[1].0)
    );
    Ok(rows)
}

/// One page of registered accounts in `seq` order past `after_seq`, each listed with the
/// catalog's copy of its connection when the catalog holds one: the read the desktop list
/// and the bus account page both take. Inputs: the transaction, the admitted owner, the
/// catalog, the seq to read past (0 for the first) and the page size, at most the list's
/// page cap. Output: (seq, listed) per account and whether more follow.
pub(crate) fn registered_page(
    tx: &Transaction<'_>,
    admission: &Admission,
    catalog: &crate::config::ModelAccess,
    after_seq: i64,
    limit: usize,
) -> Result<(Vec<(u64, Listed)>, bool), EngineError> {
    assert!(limit <= crate::accounts::ACCOUNTS_PAGE_MAX && after_seq >= 0);
    let rows = registered_after(tx, after_seq, limit + 1)?;
    let more = rows.len() > limit;
    let mut page = Vec::with_capacity(limit);
    for (seq, id, body) in rows.into_iter().take(limit) {
        let record = decode(&id, &body)?;
        let connection = catalog
            .connections
            .iter()
            .find(|c| c.id == record.connection.id)
            .cloned()
            .unwrap_or(record.connection);
        let seq = u64::try_from(seq).map_err(|_| error("accounts_seq"))?;
        page.push((seq, listed(tx, admission, connection, record.details)?));
    }
    assert!(page.len() <= limit);
    Ok((page, more))
}

/// The connection id of a registered account seq. Inputs: the transaction and the seq.
/// Output: the id, or none for a seq no row holds. Its first caller outside the tests is
/// the bus usage read a T2 plugin's `model.usage` reaches (phase 4).
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn id_of(tx: &Transaction<'_>, seq: u64) -> Result<Option<String>, EngineError> {
    let Ok(seq) = i64::try_from(seq) else {
        return Ok(None);
    };
    tx.query_row("SELECT id FROM accounts WHERE seq=?1", [seq], |row| {
        row.get(0)
    })
    .optional()
    .map_err(error)
}

/// Lists one account: its latest sign-in, a provider rejection, the launch check every turn
/// uses on this run (so status never says signed in when a launch would refuse), a pending
/// re-check (DEC-108; one that cannot be read counts as none), and why its newest sign-out
/// did not finish in the harness. Inputs: the transaction, the admitted owner, the
/// connection and its details. Output: the listed account.
fn listed(
    tx: &Transaction<'_>,
    admission: &Admission,
    connection: ModelConnection,
    details: AccountDetails,
) -> Result<Listed, EngineError> {
    let (sign_in, rejected, launchable) = launch_state(tx, admission, &connection)?;
    let host = HostStamp {
        db_instance: admission.db_instance.clone(),
        engine_epoch: admission.engine_epoch.clone(),
    };
    assert!(!launchable || sign_in == Some(NativeAuthPhase::AuthenticatedObserved));
    let rechecking = sign_in == Some(NativeAuthPhase::AuthenticatedObserved)
        && !launchable
        && !rejected
        && crate::storage::sign_in_rechecking(tx, &host, &connection).unwrap_or(false);
    assert!(!(launchable && rechecking));
    let sign_out_unfinished = match (&connection.auth, sign_in) {
        (ModelAuthentication::NativeManaged { profile_ref }, Some(_)) => {
            super::native_auth::unfinished_sign_out(
                tx,
                &kernel_common::hash(profile_ref.as_str().as_bytes()),
            )?
        }
        _ => None,
    };
    assert!(sign_out_unfinished.is_none() || !launchable);
    Ok(Listed {
        connection,
        details,
        sign_in,
        launchable,
        rejected,
        rechecking,
        sign_out_unfinished,
    })
}

/// Whether a sign-in passes the launch check every turn uses on this run: observed
/// authenticated, not rejected by the provider, and proved for this engine run. Inputs:
/// the transaction, the host, the connection, its latest sign-in phase and whether the
/// provider rejected it. Output: the answer.
fn launch_passes(
    tx: &Transaction<'_>,
    host: &HostStamp,
    connection: &ModelConnection,
    sign_in: Option<NativeAuthPhase>,
    rejected: bool,
) -> bool {
    sign_in == Some(NativeAuthPhase::AuthenticatedObserved)
        && !rejected
        && crate::storage::native_sign_in(tx, host, connection, None).is_ok()
}

/// A connection's launch state as the launch check reads it from stored state: its latest
/// sign-in phase (none unless managed), whether the provider rejected it and whether it
/// passes the check every turn uses on this run. The account list and the bus choice both
/// read it. Inputs: the transaction, the admitted owner and the connection. Output: the
/// three values.
pub(crate) fn launch_state(
    tx: &Transaction<'_>,
    admission: &Admission,
    connection: &ModelConnection,
) -> Result<(Option<NativeAuthPhase>, bool, bool), EngineError> {
    let sign_in = match &connection.auth {
        ModelAuthentication::NativeManaged { profile_ref } => latest_sign_in(tx, profile_ref)?,
        _ => None,
    };
    let rejected = crate::model_gateway::sign_in_rejected(tx, connection)?;
    let host = HostStamp {
        db_instance: admission.db_instance.clone(),
        engine_epoch: admission.engine_epoch.clone(),
    };
    let launchable = launch_passes(tx, &host, connection, sign_in, rejected);
    assert!(!launchable || sign_in.is_some());
    Ok((sign_in, rejected, launchable))
}

fn latest_sign_in(
    tx: &Connection,
    profile_ref: &CredentialRef,
) -> Result<Option<NativeAuthPhase>, EngineError> {
    let exists: bool = tx
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='native_auth_operations')", [], |row| row.get(0))
        .map_err(error)?;
    if !exists {
        return Ok(None);
    }
    let key = kernel_common::hash(profile_ref.as_str().as_bytes());
    let row: Option<Vec<u8>> = tx
        .query_row(
            "SELECT fact FROM native_auth_operations WHERE profile_key=?1 ORDER BY generation DESC LIMIT 1",
            [&key],
            |row| row.get(0),
        )
        .optional()
        .map_err(error)?;
    let Some(bytes) = row else {
        return Ok(None);
    };
    let phase = crate::engine::owner::native_auth::decode_fact(&bytes)?.phase;
    if super::native_auth::profile_fenced(tx, &key)? {
        return Ok(Some(phase.releasing()));
    }
    Ok(Some(phase))
}
