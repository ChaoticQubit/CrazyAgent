use super::record::STOPPED_EXIT;
use super::spot::{self, Spot};
use super::{BoundaryError, Words, access_list, failing, owner, windows};
use crate::cuts::{self, Edit, Found, Needs, Role, Tries, Wanted, Withdrawal};
use crate::dacl::{ALL_APPLICATION_PACKAGES, converge, reads_root, without};
use crate::handed::beyond;
use crate::held::Leave;
use crate::others::Standing;
use crate::places::same_entries;
use crate::plan::{ANCHOR, Ace, KEEP_ENTRIES, MODIFY, READ_EXECUTE};
use crate::say::say;
use crate::snapshot::{self, Gone, Snapshot};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HLOCAL, LocalFree};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, WRITE_DAC, WRITE_OWNER,
};

const _: () = assert!(READ_EXECUTE == FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
const _: () =
    assert!(MODIFY == FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE);
const _: () = assert!(MODIFY & (FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER) == 0);
const _: () = assert!(ANCHOR == MODIFY & !DELETE);
const _: () = assert!(KEEP_ENTRIES == ANCHOR & !(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY));

pub(super) const ACL_BYTES_MAX: usize = 64 * 1024;

/// What the container's role on one path needs, from the path's list now ([`cuts::needs`]). Inputs: the
/// container SID, the role and the path. Output: what it needs, or the refusal or failed step.
pub(super) fn needs(container: &Words, ace: &Ace, spot: &Spot) -> Result<Needs, BoundaryError> {
    let (list, cut) = spot.read(&ace.path)?;
    let sid = container.bytes();
    cuts::needs(role(&sid, ace), found(&list, cut, spot)).map_err(BoundaryError::Refused)
}

const fn role<'a>(sid: &'a [u8], ace: &Ace) -> Role<'a> {
    Role {
        sid,
        access: ace.access,
    }
}

const fn found<'a>(list: &'a [u8], cut: bool, spot: &Spot) -> Found<'a> {
    Found {
        list,
        cut,
        folder: spot.folder(),
    }
}

/// Gives one root its own entries for a role that does not cut, and nothing below it ([`cuts::giving`]). The
/// snapshot of one that others guard is kept before each write. Inputs: the container SID, the role, the
/// root, leave to write its list, its saved snapshot if any, the containers whose access is being taken back and
/// what keeps a snapshot, or forgets it. Output: whether the list was written, or the refusal or failed step.
pub(super) fn give(
    container: &Words,
    ace: &Ace,
    spot: &Spot,
    leave: &Leave,
    saved: Option<&Snapshot>,
    gone: &Gone<'_>,
    keep: impl FnMut(Option<Snapshot>) -> Result<(), BoundaryError>,
) -> Result<bool, BoundaryError> {
    assert!(!ace.access.cuts());
    let saved = (saved, gone);
    noted(container, ace, spot, leave, saved, cuts::giving, keep)
}

/// Cuts one guarded path for the container and nothing below it ([`cuts::cutting`]). The snapshot is kept before each
/// write, worked out from the list right before it: the owner's change that comes before this call's first write is in
/// the original then, and one that comes after it counts as made while guarded. Where the last write fails, what was
/// kept for it is undone ([`undo`]). Inputs: the container SID, the role, the path, leave to write its list, its saved
/// snapshot, the containers whose access is being taken back and what keeps a snapshot, or forgets it. Output: whether
/// the list was written, or the refusal or failed step.
pub(super) fn cut(
    container: &Words,
    ace: &Ace,
    spot: &Spot,
    leave: &Leave,
    saved: Option<&Snapshot>,
    gone: &Gone<'_>,
    keep: impl FnMut(Option<Snapshot>) -> Result<(), BoundaryError>,
) -> Result<bool, BoundaryError> {
    assert!(ace.access.cuts());
    let saved = (saved, gone);
    noted(container, ace, spot, leave, saved, cuts::cutting, keep)
}

/// What [`cuts::cutting`] and [`cuts::giving`] are.
type Decides =
    fn(Role<'_>, (&str, Found<'_>), Option<&Snapshot>, &Gone<'_>) -> Result<Edit, &'static str>;

/// Writes what a role gives a path, the snapshot of it kept before each write. Inputs: as [`cut`], with what
/// decides. Output: whether the list was written, or the refusal or failed step.
fn noted(
    container: &Words,
    ace: &Ace,
    spot: &Spot,
    leave: &Leave,
    (saved, gone): (Option<&Snapshot>, &Gone<'_>),
    decides: Decides,
    mut keep: impl FnMut(Option<Snapshot>) -> Result<(), BoundaryError>,
) -> Result<bool, BoundaryError> {
    let sid = container.bytes();
    let path = ace.path.as_str();
    let mut tries = Tries::of(saved);
    let changed = spot.change(path, leave, |list, cut, writes| {
        let found = found(list, cut, spot);
        let known = tries.known(found, writes);
        let edit = decides(role(&sid, ace), (path, found), known, gone);
        let edit = edit.map_err(BoundaryError::Refused)?;
        tells(path, edit.unclear);
        if let Some(noted) = tries.note(edit.noted) {
            keep(Some(noted))?;
        }
        if failing("noted") {
            std::process::exit(STOPPED_EXIT);
        }
        if failing("unwritten") {
            return Err(access_list(spot::CHANGES, path)(ERROR_ACCESS_DENIED));
        }
        Ok(edit.wanted)
    });
    if changed.is_err() {
        undo((path, spot), tries, keep);
    }
    changed
}

/// Says in the helper's log that a list stays as it was found, where nobody can tell who made it.
fn tells(path: &str, unclear: bool) {
    if unclear {
        let line = cuts::left_as_found(path);
        say(format_args!("crazyagent-win-boundary: {line}"));
    }
}

/// Has the record say again of a path what it said before a change that failed, where the change wrote nothing
/// ([`Tries::undone`]). Where that cannot be done, the helper's log says so, and the next helper looks whose the
/// list is. Inputs: the path by name and opened, the tries and what keeps a snapshot, or forgets it.
fn undo(
    (path, spot): (&str, &Spot),
    tries: Tries,
    keep: impl FnOnce(Option<Snapshot>) -> Result<(), BoundaryError>,
) {
    let now = spot.read(path);
    let undone = now.and_then(|now| tries.undone(now).map_or(Ok(()), keep));
    if let Err(error) = undone {
        say(format_args!(
            "crazyagent-win-boundary: the record of {path} still names a list it may not have ({error:?})"
        ));
    }
}

/// Whether a guarded path is as the role wants it but for the container's own entry, which it may lack: it takes
/// nothing from above, and neither this container nor any other program can do more there than the role lets
/// it. Inputs: the container SID, the role and the path. Output: the answer, or the failed step.
pub(super) fn stands(container: &Words, ace: &Ace, spot: &Spot) -> Result<bool, BoundaryError> {
    let (list, cut) = spot.read(&ace.path)?;
    let sid = container.bytes();
    let refused = BoundaryError::Refused;
    let Some(target) = converge(&list, &sid, ace.access, spot.folder()).map_err(refused)? else {
        return Ok(cut);
    };
    let others = |list: &[u8]| {
        let others = without(list, &sid).map_err(refused)?;
        Ok::<_, BoundaryError>(others.unwrap_or_else(|| list.to_vec()))
    };
    let same = same_entries(&others(&list)?, &others(&target)?);
    Ok(cut && same && !beyond(&list, &target, &sid, true).map_err(refused)?)
}

/// The snapshot of a path that only other containers guard, without what some leave there, to save before the first of
/// them is taken off the path ([`snapshot::without_container`]). Inputs: the saved snapshot, the path, none when
/// nothing is there, and the containers that are gone. Output: the snapshot to save, none when it stays as it is, and
/// whether what the path had before may be forgotten then ([`snapshot::settles`]), or the refusal or failed step.
pub(super) fn unnamed(
    saved: &Snapshot,
    spot: Option<&Spot>,
    gone: &Gone<'_>,
) -> Result<(Option<Snapshot>, bool), BoundaryError> {
    let current = spot.map(|spot| spot.read(&saved.path)).transpose()?;
    let current = current.as_ref().map(|(list, cut)| (&list[..], *cut));
    let gone = Gone {
        private: &private_list(spot.map(Spot::folder))?,
        ..*gone
    };
    let unclear = current.map(|(list, cut)| saved.unclear(list, cut, &gone));
    let unclear = unclear.transpose().map_err(BoundaryError::Refused)?;
    tells(&saved.path, unclear.unwrap_or(false));
    let settles = current.map(|current| snapshot::settles(saved, current, &gone));
    let settles = settles.transpose().map_err(BoundaryError::Refused)?;
    let kept = snapshot::without_container(saved, current, &gone);
    Ok((
        kept.map_err(BoundaryError::Refused)?,
        settles.unwrap_or(false),
    ))
}

/// The private list of a path, as of a folder where it is not there to tell.
fn private_list(folder: Option<bool>) -> Result<Vec<u8>, BoundaryError> {
    let user = owner::user_sid().map_err(windows("read this account's own name"))?;
    Ok(crate::private::list(&user, folder.unwrap_or(true)))
}

/// Takes the container off a path: its own entries go and every other entry stays; a path the shared record keeps a
/// snapshot for is released through it, so the last container guarding it brings back the original list and protection
/// unless the owner changed it. A path that is gone, or is now a link or junction, holds none of the boundary's
/// entries. Nothing below the path is changed. What the record is to say while the list is written is kept first, and
/// undone where that fails ([`undo`]). Inputs: the container SID, the path by name and, when it is there, opened,
/// leave to write its list, its saved snapshot, the containers that are gone, this one first, how other containers
/// still guard the path and what keeps a snapshot, or forgets it. Output: the withdrawal, or the refusal or failed
/// step.
pub(super) fn withdraw(
    container: &Words,
    (path, spot): (&str, Option<&Spot>),
    leave: &Leave,
    saved: Option<&Snapshot>,
    gone: &Gone<'_>,
    standing: Standing,
    mut keep: impl FnMut(Option<Snapshot>) -> Result<(), BoundaryError>,
) -> Result<Withdrawal, BoundaryError> {
    let Some(spot) = spot else {
        let kept = match saved.filter(|_| standing.here) {
            Some(saved) => Some(
                unnamed(saved, None, gone)?
                    .0
                    .unwrap_or_else(|| saved.clone()),
            ),
            None => None,
        };
        return Ok(Withdrawal {
            snapshot: kept,
            owner_changed: false,
        });
    };
    let sid = container.bytes();
    let Some(saved) = saved else {
        spot.change(path, leave, |list, _, _| {
            let left = without(list, &sid).map_err(BoundaryError::Refused)?;
            Ok(left.map(Wanted::Same))
        })?;
        return Ok(Withdrawal {
            snapshot: None,
            owner_changed: false,
        });
    };
    let gone = Gone {
        private: &private_list(Some(spot.folder()))?,
        ..*gone
    };
    let mut withdrawal: Option<Withdrawal> = None;
    let mut tries = Tries::of(Some(saved));
    let changed = spot.change(path, leave, |list, cut, writes| {
        let given_back = writes > 0
            && withdrawal
                .as_ref()
                .is_some_and(|did| did.snapshot.is_none());
        let found = found(list, cut, spot);
        tries.known(found, writes);
        let (edit, did) = cuts::withdrawing(&sid, found, saved, &gone, standing, given_back)
            .map_err(BoundaryError::Refused)?;
        tells(path, edit.unclear);
        tries.note(edit.noted.clone());
        if edit.noted.is_some() {
            keep(edit.noted)?;
        }
        withdrawal = Some(did);
        Ok(edit.wanted)
    });
    if let Err(error) = changed {
        undo((path, spot), tries, keep);
        return Err(error);
    }
    Ok(withdrawal.expect("the list was looked at"))
}

/// Whether a read root or something below it may hold an entry of the container: one it names is, and
/// so is any other that some packaged program could not read already, since a grant that was stopped
/// before its end is below the root before it is on it. Inputs: the container SID, the root and the ones the
/// container was granted. Output: the answer, no for a root that is gone, or the failed read.
pub(super) fn granted(
    container: &Words,
    path: &str,
    roots: &[&str],
) -> Result<bool, BoundaryError> {
    let Some(spot) = spot::guarded(path, roots)?.spot() else {
        return Ok(false);
    };
    let (list, _) = spot.read(path)?;
    cuts::may_name(&list, &container.bytes(), spot.folder()).map_err(BoundaryError::Refused)
}

/// Whether the drive a path is on is not there, so nothing can be told about the path. Input: a
/// plain drive path. Output: the answer.
pub(super) fn away(path: &str) -> bool {
    let drive = path.get(..2).expect("a path begins with its drive");
    std::fs::symlink_metadata(format!("{drive}\\")).is_err()
}

/// Whether a path still names the container once its guard is taken back ([`cuts::stays`]). Inputs: the
/// container SID, the path and whether the plan keeps a folder around it. Output: the answer, or the failed read.
pub(super) fn stays(
    container: &Words,
    (path, spot): (&str, &Spot),
    kept_around: bool,
) -> Result<bool, BoundaryError> {
    let (list, cut) = spot.read(path)?;
    cuts::stays(&container.bytes(), found(&list, cut, spot), kept_around)
        .map_err(BoundaryError::Refused)
}

/// Whether the container may read and run `path` through its list as it is now, by allow
/// entries for ALL APPLICATION PACKAGES or for the container itself: a file itself, a folder
/// with what lies below it ([`reads_root`], rv-code4 #541 F1). One that is not there, a link or a junction
/// counts as reached. Inputs: the container SID and a plain drive path. Output: the answer, or the failed
/// read naming it.
pub(super) fn reached(container: &Words, path: &str) -> Result<bool, BoundaryError> {
    let Some(spot) = spot::looked_at(path)?.spot() else {
        return Ok(true);
    };
    let ((list, _), folder) = (spot.read(path)?, spot.folder());
    Ok(reads_root(&list, &ALL_APPLICATION_PACKAGES, folder)
        || reads_root(&list, &container.bytes(), folder))
}

/// Frees memory the system allocated with `LocalAlloc` for this caller when dropped.
pub(super) struct Local(pub(super) HLOCAL);

impl Drop for Local {
    /// Frees the block. Relies on it being a `LocalAlloc` block owned by this value alone.
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the block came from `LocalAlloc`, and this value alone owns it.
            unsafe { LocalFree(self.0) };
        }
    }
}
