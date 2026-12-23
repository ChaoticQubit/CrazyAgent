//! A projects home move: each planned folder moved from the held old home into the held new
//! home, then the pending move settled from what is on disk.

use super::held::{self, Held};
use super::home;
use super::platform::Tree;
use super::refused;
use super::walk::{self, Spot};
use crate::StorageError;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[cfg(test)]
type SettleStep = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    static FORCE_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    static BEFORE_PUT_BACK: super::walk::TestStep = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static BETWEEN_SETTLE_TXS: SettleStep = const { std::cell::RefCell::new(None) };
}

/// How a pending home move settled: its exchange and new home, the planned folders that
/// arrived there, and the refusal that kept the new home from being recorded, if any.
#[derive(Debug)]
pub struct Settled {
    pub exchange: u64,
    pub target: PathBuf,
    pub arrived: Vec<String>,
    pub refused: Option<StorageError>,
}

/// How the disk work of a pending home move ended: it never ran, it ran and every folder it
/// moved is back in the old home, or it ran and folders may be in either home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    Not,
    RolledBack,
    Through,
}

/// Which way the owner ends an unfinished home move: at the new home or back at the old.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Finish,
    Undo,
}

/// How one folder of a home move went: renamed between the held homes, or copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    Renamed,
    Copied,
}

/// Moves each named folder from the held old home into the held new home: a rename on one
/// volume, else a checked copy whose source is cleared only after its check, putting
/// every moved folder back when one fails or when the new home's path no longer names the
/// held folder. Callers pass `std::fs::canonicalize` paths. Inputs: both held homes, the
/// names and the exchange. Output: Ok, `home_folder_name_invalid` before any disk work for a
/// name that is not one plain path part, `fs_scope` for a moved new home, or the move's code.
pub fn move_folders(
    from: &Held,
    to: &Held,
    folders: &[String],
    exchange: u64,
) -> Result<(), StorageError> {
    if !folders.iter().all(|name| super::watch::plain_name(name)) {
        return Err(refused("home_folder_name_invalid"));
    }
    let staging = home_staging(exchange);
    let mut moved: Vec<(&str, Went)> = Vec::with_capacity(folders.len());
    let mut failure = None;
    for name in folders {
        match move_one(from, to, name, &staging) {
            Ok(went) => moved.push((name, went)),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let failure = failure.or_else(|| (!to.in_place()).then(|| refused("fs_scope")));
    let Some(failure) = failure else {
        assert_eq!(moved.len(), folders.len());
        return Ok(());
    };
    #[cfg(test)]
    super::walk::run_step(&BEFORE_PUT_BACK);
    for (back, went) in moved.into_iter().rev() {
        if put_back(from, to, back, went, &staging).is_err() {
            return Err(refused("home_move_partial"));
        }
    }
    Err(failure)
}

/// Finishes the pending home move from what is on disk: records its new home when every
/// planned folder arrived and the checks pass, puts back claimed entries of the folders that
/// did not arrive and sweeps the move's staging from both homes. The pending row is cleared
/// only once the new home is saved, the move's work left every folder in the old home, or it
/// never ran; else it stays for [`finish_or_undo`]. A stop between the two writes settles
/// again at the next start. Callers pass
/// `std::fs::canonicalize` paths. Inputs: the store with no open transaction, the state root,
/// the exchange the move must belong to (None at start), how its disk work ended and the
/// held homes (None at start). Output: None when no such move is pending or its work never
/// ran, else how it settled. A not-arrived folder in the new home that is not the move's own,
/// holding folders named like claim folders, has their entries moved up one level, never
/// replacing and never unlinked. At start the new home is checked by its path only. A home
/// it cannot hold at start keeps its leftovers and the row is cleared anyway.
pub fn settle(
    db: &Connection,
    state_root: &Path,
    exchange: Option<u64>,
    ran: Ran,
    held: Option<(&Held, &Held)>,
) -> Result<Option<Settled>, StorageError> {
    assert!(
        db.is_autocommit(),
        "a home move settles outside any open transaction"
    );
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(store)?;
    let Some(pending) = home::pending(&tx)? else {
        return Ok(None);
    };
    if exchange.is_some_and(|exchange| exchange != pending.exchange) {
        return Ok(None);
    }
    if ran == Ran::Not {
        home::clear_pending(&tx, pending.exchange)?;
        tx.commit().map_err(store)?;
        return Ok(None);
    }
    let names: Vec<String> = pending
        .folders
        .iter()
        .filter(|name| super::watch::plain_name(name))
        .cloned()
        .collect();
    let arrived: Vec<String> = arrived(&pending.origin, &pending.target, &names)
        .into_iter()
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    let refusal = if arrived.len() == pending.folders.len() {
        record_check(state_root, &pending.target, held).err()
    } else {
        Some(refused("home_move_partial"))
    };
    if refusal.is_none() {
        home::set_home(&tx, &pending.target)?;
    }
    let over = ran == Ran::RolledBack
        || names.len() != pending.folders.len()
        || home::home(&tx)?.as_ref() == Some(&pending.target);
    assert!(home::pending(&tx)?.is_some());
    tx.commit().map_err(store)?;
    #[cfg(test)]
    if let Some(step) = BETWEEN_SETTLE_TXS.with(|step| step.borrow_mut().take()) {
        step();
    }
    clean_up(&pending, &names, &arrived, held);
    if over {
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(store)?;
        home::clear_pending(&tx, pending.exchange)?;
        assert!(home::pending(&tx)?.is_none_or(|left| left.exchange != pending.exchange));
        tx.commit().map_err(store)?;
    }
    Ok(Some(Settled {
        exchange: pending.exchange,
        target: pending.target,
        arrived,
        refused: refusal,
    }))
}

/// The store failure as a refusal carrying its text. Input: the error. Output: the refusal.
/// Converges a home move that a stop cut short, so every planned folder is whole in one home
/// and the record is gone. A move already saved, or whose folders all arrived, ends at the new
/// home; any other is undone. A file is removed only after its twin is checked byte for byte.
/// Inputs: the store, with no transaction open, and the state root. Output: Ok, also with no
/// move pending, or the code; then the record stays for another try.
pub fn recover(db: &Connection, state_root: &Path) -> Result<(), StorageError> {
    converge(db, state_root, None)
}

/// Ends an unfinished home move the way the owner chose: [`Way::Finish`] moves the folders
/// still in the old home on and saves the new one, [`Way::Undo`] moves every folder back.
/// A move already saved ends saved. Inputs, output and file safety as [`recover`];
/// `home_move_folder_missing` when a planned folder is in neither home.
pub fn finish_or_undo(db: &Connection, state_root: &Path, way: Way) -> Result<(), StorageError> {
    converge(db, state_root, Some(way))
}

/// Whether a home move on record has a folder away from the old home. Input: the store.
/// Output: false with no move or one that has moved nothing.
pub fn unfinished(db: &Connection) -> Result<bool, StorageError> {
    Ok(home::pending(db)?.is_some_and(|pending| {
        pending
            .folders
            .iter()
            .filter(|name| super::watch::plain_name(name))
            .any(|name| {
                !is_folder(&pending.origin.join(name)) || is_folder(&pending.target.join(name))
            })
    }))
}

/// Forgets a planned home move that moved nothing; one that did stays on record. No folder is
/// touched. Inputs: the store, with no transaction open, and the state root. Output: Ok.
pub fn drop_unstarted(db: &Connection, state_root: &Path) -> Result<(), StorageError> {
    let Some(pending) = home::pending(db)? else {
        return Ok(());
    };
    if unfinished(db)? {
        return Ok(());
    }
    settle(db, state_root, Some(pending.exchange), Ran::Not, None).map(drop)
}

/// The body of [`recover`] and [`finish_or_undo`]; with no way chosen a move whose folders
/// all arrived is finished and any other undone.
fn converge(db: &Connection, state_root: &Path, way: Option<Way>) -> Result<(), StorageError> {
    let Some(pending) = home::pending(db)? else {
        return Ok(());
    };
    let exchange = Some(pending.exchange);
    if home::home(db)?.as_ref() == Some(&pending.target) {
        return settle(db, state_root, exchange, Ran::Through, None).map(drop);
    }
    if !pending
        .folders
        .iter()
        .all(|name| super::watch::plain_name(name))
    {
        return Err(refused("home_folder_name_invalid"));
    }
    let from = held::hold(&pending.origin)?;
    let to = held::hold(&pending.target)?;
    if way == Some(Way::Undo) {
        held::check_apart(&from, &to)?;
        held::check_target(&from, state_root)?;
    } else {
        held::check_scope(&from, &to, state_root)?;
    }
    for name in &pending.folders {
        keep_one_copy(&from, &to, name)?;
    }
    sweep_target(&from, pending.exchange);
    sweep_target(&to, pending.exchange);
    let there = || arrived(&pending.origin, &pending.target, &pending.folders).len();
    let all = pending.folders.len();
    let finish = way.map_or(all > 0 && there() == all, |way| way == Way::Finish);
    let staging = home_staging(pending.exchange);
    if finish {
        for name in &pending.folders {
            if is_folder(&pending.origin.join(name)) {
                move_one(&from, &to, name, &staging)?;
            }
        }
        if there() != all {
            return Err(refused("home_move_folder_missing"));
        }
        let settled = settle(db, state_root, exchange, Ran::Through, Some((&from, &to)))?;
        return settled
            .and_then(|settled| settled.refused)
            .map_or(Ok(()), Err);
    }
    for name in &pending.folders {
        if is_folder(&pending.target.join(name)) {
            move_one(&to, &from, name, &staging)?;
        }
    }
    if !pending
        .folders
        .iter()
        .all(|name| is_folder(&pending.origin.join(name)))
    {
        return Err(refused("home_move_folder_missing"));
    }
    settle(db, state_root, exchange, Ran::Not, None).map(drop)
}

fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Leaves one copy of a folder that a stopped checked copy left in both homes. The side that
/// holds nothing the other lacks is removed; when each holds something, the new home's copy is
/// merged back over the old one. Inputs: both held homes and the folder name. Output: Ok, or
/// the code with every file still on disk.
fn keep_one_copy(from: &Held, to: &Held, name: &str) -> Result<(), StorageError> {
    if !is_folder(&from.path.join(name)) || !is_folder(&to.path.join(name)) {
        return Ok(());
    }
    let (home, next) = trees(from, to)?;
    let name = OsStr::new(name);
    let old = Spot {
        folder: &home,
        name,
    };
    let new = Spot {
        folder: &next,
        name,
    };
    walk::drop_duplicate(old, new)
        .or_else(|_| walk::drop_duplicate(new, old))
        .or_else(|_| walk::restore(new, old))
}

fn store(error: rusqlite::Error) -> StorageError {
    StorageError(error.to_string())
}

/// Whether the new home may be recorded: in a move's own settle the held homes pass the scope
/// check and the new home's path still names the held folder; at start the path is held
/// again and checked against the state root. Inputs: the state root, the new home's path and
/// the held homes. Output: Ok, or the refusal.
fn record_check(
    state_root: &Path,
    target: &Path,
    held: Option<(&Held, &Held)>,
) -> Result<(), StorageError> {
    let Some((from, to)) = held else {
        return held::check_target(&held::hold(target)?, state_root);
    };
    held::check_scope(from, to, state_root)?;
    if to.in_place() {
        Ok(())
    } else {
        Err(refused("fs_scope"))
    }
}

/// The planned folders a pending home move landed: each a real folder in the new home and
/// gone from the old one, read by path as a settle reads them. Inputs: the old home, the
/// new home and the planned names. Output: the names that arrived.
fn arrived<'a>(origin: &Path, target: &Path, folders: &'a [String]) -> Vec<&'a OsStr> {
    folders
        .iter()
        .map(OsStr::new)
        .filter(|name| {
            std::fs::symlink_metadata(target.join(name))
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
                && std::fs::symlink_metadata(origin.join(name)).is_err()
        })
        .collect()
}

/// Puts back what a stopped removal left claimed in each planned folder that did not arrive,
/// in both homes, then sweeps the move's staging from both, logged by count and side, never
/// by path. Inputs: the pending move, its names that are one plain path part each, the names
/// that arrived and the held homes, None at start, when each home is held again by its path.
fn clean_up(
    pending: &home::PendingHome,
    names: &[String],
    arrived: &[String],
    held: Option<(&Held, &Held)>,
) {
    let again;
    let homes = match held {
        Some((from, to)) => [Some(from), Some(to)],
        None => {
            again = [
                held::hold(&pending.origin).ok(),
                held::hold(&pending.target).ok(),
            ];
            [again[0].as_ref(), again[1].as_ref()]
        }
    };
    let left: Vec<&String> = names
        .iter()
        .filter(|name| !arrived.contains(name))
        .collect();
    let mut kept = 0usize;
    let mut swept = 0usize;
    for (side, home) in ["old", "new"].into_iter().zip(homes) {
        let Some((home, tree)) =
            home.and_then(|home| Some((home, Tree::held(handle(home), &home.path).ok()?)))
        else {
            eprintln!("home_move_settle_cleanup_skipped side={side}");
            continue;
        };
        for name in &left {
            let spot = Spot {
                folder: &tree,
                name: OsStr::new(name.as_str()),
            };
            if walk::unclaim(spot).is_err() {
                kept += 1;
            }
        }
        swept += sweep_target(home, pending.exchange);
    }
    if kept > 0 {
        eprintln!("home_move_settle_unclaim_kept folders={kept}");
    }
    eprintln!("home_move_settle_swept staging={swept}");
}

/// The name prefix of a home move's copy staging folders, unique to its exchange: the add
/// staging prefix, `h`, the exchange as 16 hex digits and `-`. Input: the exchange. Output:
/// the prefix.
pub(crate) fn home_staging(exchange: u64) -> String {
    let staging = format!("{}h{exchange:016x}-", super::copy::ADD_STAGING);
    assert_eq!(staging.len(), super::copy::ADD_STAGING.len() + 18);
    staging
}

/// The test for a staging folder of the exchange's move: its prefix followed by exactly the
/// 16 lowercase hex digits a copy appends, so no claim folder or user folder matches. Input:
/// the exchange. Output: the test.
fn staging_of(exchange: u64) -> impl Fn(&str) -> bool {
    let staging = home_staging(exchange);
    move |name: &str| {
        name.strip_prefix(staging.as_str()).is_some_and(|token| {
            token.len() == 16
                && token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    }
}

/// Removes the copy staging folders the exchange's move left in a held home, links never
/// followed. Inputs: the held home and the exchange. Output: how many were removed.
pub(crate) fn sweep_target(home: &Held, exchange: u64) -> usize {
    Tree::held(handle(home), &home.path).map_or(0, |tree| walk::sweep(&tree, &staging_of(exchange)))
}

/// The open folder a held home keeps, as [`Tree::held`] takes it. Input: the held home.
/// Output: its descriptor.
#[cfg(unix)]
fn handle(home: &Held) -> &std::os::fd::OwnedFd {
    &home.fd
}

/// The open folder a held home keeps, as [`Tree::held`] takes it. Input: the held home.
/// Output: its handle.
#[cfg(windows)]
fn handle(home: &Held) -> &std::fs::File {
    &home.handle
}

/// Moves one folder between the held homes: renamed without replacing, or copied when the
/// rename cannot cross volumes. Inputs: both homes, the name and the staging prefix. Output:
/// how it went, or the code.
#[cfg(unix)]
fn move_one(from: &Held, to: &Held, name: &str, staging: &str) -> Result<Went, StorageError> {
    use rustix::io::Errno;
    #[cfg(test)]
    if FORCE_COPY.with(std::cell::Cell::get) {
        return copy_one(from, to, name, staging).map(|()| Went::Copied);
    }
    match rename_between(&from.fd, &to.fd, name) {
        Ok(()) => Ok(Went::Renamed),
        Err(Errno::XDEV | Errno::DEADLK) => {
            copy_one(from, to, name, staging).map(|()| Went::Copied)
        }
        Err(Errno::EXIST | Errno::NOTEMPTY) => Err(refused("home_destination_exists")),
        Err(errno) => Err(super::copy::failed_step(
            "rename",
            &std::io::Error::from(errno),
            "home_move_failed",
        )),
    }
}

/// Moves one folder between the homes on Windows: one checked rename on one drive, or a
/// checked copy when the rename cannot cross drives. Inputs: both homes, the name and the
/// staging prefix. Output: how it went, or the code.
#[cfg(windows)]
fn move_one(from: &Held, to: &Held, name: &str, staging: &str) -> Result<Went, StorageError> {
    use super::move_dir::{MoveRefusal, move_into};
    #[cfg(test)]
    if FORCE_COPY.with(std::cell::Cell::get) {
        return copy_one(from, to, name, staging).map(|()| Went::Copied);
    }
    match move_into(&to.path, &from.path.join(name), name) {
        Ok(()) => Ok(Went::Renamed),
        Err(MoveRefusal::CrossVolume) => copy_one(from, to, name, staging).map(|()| Went::Copied),
        Err(refusal) => Err(move_refused(&refusal)),
    }
}

/// A project move's refusal read as a home move's code; one between drives reads
/// `home_move_failed`, since [`move_one`] copies such a folder rather than refusing it.
/// Input: the refusal. Output: the code.
#[cfg(windows)]
fn move_refused(refusal: &super::move_dir::MoveRefusal) -> StorageError {
    use super::move_dir::MoveRefusal;
    refused(match refusal {
        MoveRefusal::Scope => "fs_scope",
        MoveRefusal::Link => "fs_link",
        MoveRefusal::Owner => "fs_owner",
        MoveRefusal::Exists => "home_destination_exists",
        MoveRefusal::CrossVolume | MoveRefusal::Failed(_) => "home_move_failed",
    })
}

/// Renames a folder between two held folders, never replacing. Inputs: both folders and the
/// name. Output: Ok, or the errno.
#[cfg(unix)]
fn rename_between(
    from: &std::os::fd::OwnedFd,
    to: &std::os::fd::OwnedFd,
    name: &str,
) -> rustix::io::Result<()> {
    rustix::fs::renameat_with(from, name, to, name, rustix::fs::RenameFlags::NOREPLACE)
}

/// Both held homes as open trees. Inputs: both homes. Output: the trees, or
/// `home_move_failed`.
fn trees(from: &Held, to: &Held) -> Result<(Tree, Tree), StorageError> {
    let tree =
        |held: &Held| Tree::held(handle(held), &held.path).map_err(|_| refused("home_move_failed"));
    Ok((tree(from)?, tree(to)?))
}

/// Moves one folder by a checked copy: what a stopped removal left claimed is put back first,
/// so a later `home_move_source_left` always follows a placed copy, which is then restored
/// over the source. Inputs: both homes, the name and the staging prefix. Output: Ok, or the
/// code: `home_move_failed` when the copy was taken back, `home_move_partial` when not.
fn copy_one(from: &Held, to: &Held, name: &str, staging: &str) -> Result<(), StorageError> {
    let (home, next) = trees(from, to)?;
    let name = OsStr::new(name);
    let source = Spot {
        folder: &home,
        name,
    };
    let landed = Spot {
        folder: &next,
        name,
    };
    walk::unclaim(source)?;
    match walk::move_unclaimed(source, landed, staging) {
        Err(failure) if failure.0 == "home_move_source_left" => {
            if walk::unclaim(source).is_err() {
                return Err(refused("home_move_partial"));
            }
            Err(match walk::restore(landed, source) {
                Ok(()) => refused("home_move_failed"),
                Err(_) => refused("home_move_partial"),
            })
        }
        moved => moved,
    }
}

/// Puts one moved folder back into the old home: renamed back, or copied back. Inputs: both
/// homes, the name, how it went and the staging prefix. Output: Ok, or the code.
fn put_back(
    from: &Held,
    to: &Held,
    name: &str,
    went: Went,
    staging: &str,
) -> Result<(), StorageError> {
    match went {
        Went::Renamed => rename_back(from, to, name),
        Went::Copied => {
            let (home, next) = trees(from, to)?;
            let name = OsStr::new(name);
            walk::move_by_copy(
                Spot {
                    folder: &next,
                    name,
                },
                Spot {
                    folder: &home,
                    name,
                },
                staging,
            )
        }
    }
}

/// Renames one moved folder back from the new home into the old one, never replacing.
/// Inputs: both homes and the name. Output: Ok, or `home_move_partial`.
#[cfg(unix)]
fn rename_back(from: &Held, to: &Held, name: &str) -> Result<(), StorageError> {
    rename_between(&to.fd, &from.fd, name).map_err(|_| refused("home_move_partial"))
}

/// Renames one moved folder back from the new home into the old one on Windows, one checked
/// rename. Inputs: both homes and the name. Output: Ok, or the code.
#[cfg(windows)]
fn rename_back(from: &Held, to: &Held, name: &str) -> Result<(), StorageError> {
    super::move_dir::move_into(&from.path, &to.path.join(name), name)
        .map_err(|refusal| move_refused(&refusal))
}

#[cfg(test)]
mod recover_tests;
#[cfg(test)]
mod tests;
