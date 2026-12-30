use super::copy::{ADD_STAGING, COPY_BOUNDS, CopyProgress};
use super::held::{self, Held};
#[cfg(unix)]
use super::landing::FolderMark;
#[cfg(unix)]
use super::move_home::staging_of;
use super::platform::Tree;
use super::refused;
use super::walk::{self, Copying, Placing, Spot};
use crate::StorageError;
use rusqlite::{Connection, OptionalExtension, Transaction};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// The most bytes of an added folder's name.
const NAME_BYTES_MAX: usize = 255;

/// The most folders kept where they are.
pub const PLACES_MAX: usize = 256;

/// The most bytes of a picked path.
const PATH_BYTES_MAX: usize = 1_024;

/// System folders: neither one of them nor anything in one is ever added.
#[cfg(unix)]
const SYSTEM: &[&str] = &[
    "/System",
    "/Library",
    "/Applications",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/private/etc",
    "/var/db",
    "/private/var/db",
    "/var/root",
    "/private/var/root",
    "/var/lib",
    "/dev",
    "/proc",
    "/sys",
    "/boot",
    "/lib",
    "/lib64",
    "/run",
    "/cores",
    "/opt",
];

/// A folder that passed every check, by its real path and the name its project takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub path: PathBuf,
    pub name: String,
}

fn system(path: &Path) -> bool {
    #[cfg(unix)]
    return SYSTEM.iter().any(|root| path.starts_with(root));
    #[cfg(windows)]
    [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .iter()
    .filter_map(|name| std::env::var_os(name))
    .filter_map(|root| std::fs::canonicalize(root).ok())
    .any(|root| path.starts_with(root))
}

fn owner_home() -> Result<PathBuf, StorageError> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable)
        .and_then(|home| std::fs::canonicalize(home).ok())
        .ok_or_else(|| refused("home_source_unsafe"))
}

/// Refuses the owner's private places: a hidden folder anywhere under the home folder, the
/// library of applications' own data but for iCloud Drive, and Windows' application data.
fn private(path: &Path, owner: &Path) -> Result<(), StorageError> {
    let Ok(below) = path.strip_prefix(owner) else {
        return Ok(());
    };
    let parts: Vec<String> = below
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if parts.iter().any(|part| part.starts_with('.')) {
        return Err(refused("home_source_hidden"));
    }
    match parts.first().map(String::as_str) {
        Some("appdata") if cfg!(windows) => Err(refused("home_source_unsafe")),
        Some("library")
            if cfg!(target_os = "macos")
                && parts.get(1).map(String::as_str) != Some("mobile documents") =>
        {
            Err(refused("home_source_unsafe"))
        }
        _ => Ok(()),
    }
}

/// The name a picked folder's project takes: one plain part that is no hidden name.
fn named(path: &Path) -> Result<String, StorageError> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| refused("home_source_name"))?;
    if name.starts_with('.') {
        return Err(refused("home_source_hidden"));
    }
    let plain = name.len() <= NAME_BYTES_MAX
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|mark| {
            mark.is_control()
                || matches!(mark, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        });
    if plain {
        Ok(name.to_owned())
    } else {
        Err(refused("home_source_name"))
    }
}

/// Holds a picked folder that is this user's and reached through no link.
fn owned(path: &Path) -> Result<Held, StorageError> {
    held::hold(path).map_err(|refusal| match refusal.0.as_str() {
        "fs_owner" => refused("home_source_owner"),
        "fs_link" => refused("home_source_not_folder"),
        _ => refused("home_source_missing"),
    })
}

/// The folder above a checked one, opened to read; another user may own it.
#[cfg(unix)]
fn above(path: &Path) -> Result<Tree, StorageError> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty())
        .map_err(std::io::Error::from)
        .and_then(|folder| Tree::held(&folder, path))
        .map_err(|_| refused("home_copy_failed"))
}

/// The folder above a checked one; Windows accepts a trusted owner of it.
#[cfg(windows)]
fn above(path: &Path) -> Result<Tree, StorageError> {
    tree(&owned(path)?, path)
}

/// The walk's tree over a held folder.
fn tree(held: &Held, path: &Path) -> Result<Tree, StorageError> {
    #[cfg(unix)]
    let handle = &held.fd;
    #[cfg(windows)]
    let handle = &held.handle;
    Tree::held(handle, path).map_err(|_| refused("home_copy_failed"))
}

/// Checks a folder the owner picked to add from outside the projects folder. It is refused
/// when it is a link or no folder, another user's, the home folder or one holding it, a
/// system or private folder, or one that holds, or lies in, the projects folder or the
/// app's own data, and when the projects folder already has its name.
///
/// Inputs: the projects folder, the app's data folder and the picked path.
///
/// # Errors
///
/// A `home_source_*` code, or `home_destination_exists`.
pub fn check(home: &Path, data: &Path, picked: &str) -> Result<Source, StorageError> {
    let path = picked_folder(picked)?;
    let home = std::fs::canonicalize(home).map_err(|_| refused("projects_home_missing"))?;
    if path.starts_with(&home) {
        return Err(refused("home_source_in_home"));
    }
    apart(&path, &home, data)?;
    let name = named(&path)?;
    owned(&path)?;
    if std::fs::symlink_metadata(home.join(&name)).is_ok() {
        return Err(refused("home_destination_exists"));
    }
    Ok(Source { path, name })
}

/// The real path of a picked folder, which is no link itself.
fn picked_folder(picked: &str) -> Result<PathBuf, StorageError> {
    let given = Path::new(picked);
    if !given.is_absolute() || picked.len() > PATH_BYTES_MAX || picked.contains('\0') {
        return Err(refused("home_source_invalid"));
    }
    let found = std::fs::symlink_metadata(given).map_err(|_| refused("home_source_missing"))?;
    if !found.is_dir() {
        return Err(refused("home_source_not_folder"));
    }
    std::fs::canonicalize(given).map_err(|_| refused("home_source_missing"))
}

/// Refuses a folder no project may be kept in: one that holds the home folder, the projects
/// folder or the app's own data, or lies in that data, and a system or private one.
fn apart(path: &Path, home: &Path, data: &Path) -> Result<(), StorageError> {
    let data = std::fs::canonicalize(data).map_err(|_| refused("home_source_unsafe"))?;
    let owner = owner_home()?;
    if path.parent().is_none()
        || owner.starts_with(path)
        || home.starts_with(path)
        || path.starts_with(&data)
        || data.starts_with(path)
        || system(path)
    {
        return Err(refused("home_source_unsafe"));
    }
    private(path, &owner)
}

/// Checks a folder the owner says is a project the app already has. It passes in the projects
/// folder only under the project's own name; anywhere else it is checked as [`check`] does,
/// under any name, and may not hold or lie in the kept folder of another project.
///
/// Inputs: the store, the projects folder, which may be away, with the app's data folder, the
/// picked path and the project's folder name. Output: the folder's real path.
///
/// # Errors
///
/// A `home_source_*` code, `projects_folder_renamed`, or `home_places_unreadable`.
pub fn check_found(
    db: &Connection,
    (home, data): (&Path, &Path),
    picked: &str,
    name: &str,
) -> Result<PathBuf, StorageError> {
    let path = picked_folder(picked)?;
    apart(&path, home, data)?;
    if path.starts_with(home) && path != home.join(name) {
        return Err(refused("projects_folder_renamed"));
    }
    owned(&path)?;
    let taken = recorded(db)?.iter().any(|(held, at)| {
        !held.eq_ignore_ascii_case(name) && (at.starts_with(&path) || path.starts_with(at))
    });
    if taken {
        return Err(refused("home_source_added"));
    }
    Ok(path)
}

/// Copies a checked folder into the projects folder under its own name, through a staging
/// folder that is checked against the original before it takes that name. The original is
/// only read. A checkout linked to a repository elsewhere, by a git link file or by a `.git`
/// that is a link itself, is refused, as its copy would still share that repository.
///
/// Inputs: the projects folder and the checked folder.
///
/// # Errors
///
/// `home_copy_linked_checkout`, `home_destination_exists`, or a `home_copy_*` code.
pub fn copy_in(home: &Path, source: &Source) -> Result<(), StorageError> {
    copy_through(home, source, ADD_STAGING, &|_, _| Ok(()))
}

/// The staging prefix of the copy a project move makes, which no other copy uses.
#[cfg(unix)]
fn move_staging(exchange: u64) -> String {
    format!("{ADD_STAGING}p{exchange:016x}-")
}

/// Copies as [`copy_in`] for one project move, and tells which folder it copies into: once
/// it is made and still empty, once it is filled, and right before it takes the name, so the
/// move has it on record before the name shows and after a stop.
///
/// Inputs: the projects folder, the folder, the move's exchange and what is told.
///
/// # Errors
///
/// As [`copy_in`], or what `placing` refuses with, and then nothing took the name.
#[cfg(unix)]
pub fn copy_for_move(
    home: &Path,
    source: &Source,
    exchange: u64,
    placing: &dyn Fn(FolderMark) -> Result<(), StorageError>,
) -> Result<(), StorageError> {
    let real = std::fs::canonicalize(home).map_err(|_| refused("projects_home_missing"))?;
    copy_through(&real, source, &move_staging(exchange), &|name, id| {
        FolderMark::of(&real.join(name))
            .filter(|mark| (mark.device, mark.inode) == id)
            .ok_or_else(|| refused("home_copy_unverified"))
            .and_then(placing)
    })
}

/// Removes the staging folder a stopped copy of one project move left in the projects folder:
/// the one with a name only that move gives that is also the folder the move has on record,
/// never through a link. No copy of that move may be running. Inputs: the projects folder,
/// the move's exchange and the folder on record. Output: how many were removed.
#[cfg(unix)]
pub fn sweep_move(home: &Path, exchange: u64, made: &FolderMark) -> usize {
    let Ok(home) = std::fs::canonicalize(home) else {
        return 0;
    };
    let named = staging_of(move_staging(exchange));
    let ours = |name: &str| {
        named(name) && FolderMark::of(&home.join(name)).is_some_and(|at| made.same(&at))
    };
    owned(&home)
        .and_then(|held| tree(&held, &home))
        .map_or(0, |tree| walk::sweep(&tree, &ours))
}

fn copy_through(
    home: &Path,
    source: &Source,
    staging: &str,
    placing: Placing<'_>,
) -> Result<(), StorageError> {
    let git = std::fs::symlink_metadata(source.path.join(".git"));
    if git.is_ok_and(|found| found.is_file() || found.is_symlink()) {
        return Err(refused("home_copy_linked_checkout"));
    }
    let parent = source
        .path
        .parent()
        .ok_or_else(|| refused("home_source_unsafe"))?;
    let entry = source
        .path
        .file_name()
        .ok_or_else(|| refused("home_source_name"))?;
    let from = above(parent)?;
    let home = std::fs::canonicalize(home).map_err(|_| refused("projects_home_missing"))?;
    let into = tree(&owned(&home)?, &home)?;
    let skip = |_: &Path, _: bool| false;
    let left = RefCell::new(Vec::new());
    walk::copy_into(
        Spot {
            folder: &from,
            name: entry,
        },
        Spot {
            folder: &into,
            name: std::ffi::OsStr::new(&source.name),
        },
        staging,
        Copying::Exact,
        COPY_BOUNDS,
        &CopyProgress::default(),
        &skip,
        &left,
        placing,
    )?;
    Ok(())
}

fn unread(_: rusqlite::Error) -> StorageError {
    refused("home_places_unreadable")
}

/// Every folder kept where it is, as saved, by name, whether it still stands or not.
///
/// # Errors
///
/// `home_places_unreadable`.
pub fn recorded(db: &Connection) -> Result<Vec<(String, PathBuf)>, StorageError> {
    let mut read = db
        .prepare("SELECT name, path FROM fs_home_places ORDER BY name LIMIT 256")
        .map_err(unread)?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                PathBuf::from(row.get::<_, String>(1)?),
            ))
        })
        .map_err(unread)?;
    rows.collect::<Result<_, _>>().map_err(unread)
}

/// Whether a saved folder is still the same real folder of this user, reached through no
/// link.
fn stands(path: &Path) -> Result<(), StorageError> {
    if std::fs::canonicalize(path).map_err(|_| refused("home_source_missing"))? != path {
        return Err(refused("home_source_not_folder"));
    }
    owned(path).map(|_| ())
}

/// Refuses a checked folder whose name is taken by a folder kept where it is, or that
/// holds or lies in one.
///
/// # Errors
///
/// `home_destination_exists`, `home_source_added`, `home_places_full` or
/// `home_places_unreadable`.
pub fn free(db: &Connection, source: &Source) -> Result<(), StorageError> {
    let held = recorded(db)?;
    if held.len() >= PLACES_MAX {
        return Err(refused("home_places_full"));
    }
    if held
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(&source.name))
    {
        return Err(refused("home_destination_exists"));
    }
    if held
        .iter()
        .any(|(_, path)| path.starts_with(&source.path) || source.path.starts_with(path))
    {
        return Err(refused("home_source_added"));
    }
    Ok(())
}

/// Keeps a checked folder where it is, under its own name. Nothing on disk changes.
///
/// # Errors
///
/// As [`free`], or `home_places_unreadable`.
pub fn keep(db: &Connection, source: &Source) -> Result<(), StorageError> {
    free(db, source)?;
    let path = source
        .path
        .to_str()
        .ok_or_else(|| refused("home_source_name"))?;
    db.execute(
        "INSERT INTO fs_home_places (name, path) VALUES (?1, ?2)",
        [source.name.as_str(), path],
    )
    .map_err(unread)?;
    Ok(())
}

/// Keeps a project's folder at a path under its name in place of any kept before, or, with
/// none, in the projects folder. Nothing on disk changes. Inputs: the open transaction, the
/// project's folder name and the checked path.
///
/// # Errors
///
/// `home_source_name` or `home_places_unreadable`.
pub fn set_place(
    tx: &Transaction<'_>,
    name: &str,
    path: Option<&Path>,
) -> Result<(), StorageError> {
    tx.execute("DELETE FROM fs_home_places WHERE name = ?1", [name])
        .map_err(unread)?;
    let Some(path) = path else {
        return Ok(());
    };
    let path = path.to_str().ok_or_else(|| refused("home_source_name"))?;
    tx.execute(
        "INSERT INTO fs_home_places (name, path) VALUES (?1, ?2)",
        [name, path],
    )
    .map(drop)
    .map_err(unread)
}

/// Stops keeping the folder kept at a path, once its project is somewhere else. Nothing on
/// disk changes.
///
/// # Errors
///
/// `home_places_unreadable`.
pub fn drop_place(db: &Connection, path: &Path) -> Result<(), StorageError> {
    let Some(kept) = path.to_str() else {
        return Err(refused("home_source_name"));
    };
    db.prepare("DELETE FROM fs_home_places WHERE path = ?1")
        .and_then(|mut forgotten| forgotten.execute([kept]))
        .map(drop)
        .map_err(unread)
}

/// The folder kept under a name, checked again as it stands now; none when the name is not
/// one kept where it is.
///
/// # Errors
///
/// `home_source_missing`, `home_source_not_folder`, `home_source_owner` or
/// `home_places_unreadable`.
pub fn place(db: &Connection, name: &str) -> Result<Option<PathBuf>, StorageError> {
    let found = db
        .query_row(
            "SELECT path FROM fs_home_places WHERE name = ?1 COLLATE BINARY",
            [name],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(unread)?;
    found
        .map(|path| {
            let path = PathBuf::from(path);
            stands(&path).map(|()| path)
        })
        .transpose()
}

/// The names of the folders kept where they are that still stand.
///
/// # Errors
///
/// `home_places_unreadable`.
pub fn places(db: &Connection) -> Result<Vec<String>, StorageError> {
    Ok(recorded(db)?
        .into_iter()
        .filter(|(_, path)| stands(path).is_ok())
        .map(|(name, _)| name)
        .collect())
}

#[cfg(test)]
mod tests;
