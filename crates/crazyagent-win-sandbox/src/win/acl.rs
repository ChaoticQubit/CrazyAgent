use super::spot::{self, Spot, Wanted};
use super::{BoundaryError, Words, owner, windows};
use crate::back::Reach;
use crate::dacl::{ALL_APPLICATION_PACKAGES, converge, explicit, reads_root, without, without_any};
use crate::handed::beyond;
use crate::places::same_entries;
use crate::plan::{ANCHOR, Access, Ace, KEEP_ENTRIES, MODIFY, READ_EXECUTE};
use crate::snapshot::{self, Gone, Snapshot};
use windows_sys::Win32::Foundation::{HLOCAL, LocalFree};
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

/// What a planned role takes on its path: whether the list changes, and whether that changes what others
/// than the container have there, so that all that lies below has to follow for them, too.
#[derive(Clone, Copy, Default)]
pub(super) struct Needs {
    pub(super) change: bool,
    pub(super) others: bool,
}

/// What withdrawing the container from a path did: what the shared record keeps for the path (None removes
/// it), and whether the owner's own list was kept because it changed while guarded.
pub(super) struct Withdrawal {
    pub(super) snapshot: Option<Snapshot>,
    pub(super) owner_changed: bool,
}

/// What the container's role on one path needs, from the path's list now: a guarded path or
/// anchored folder is cut, every other package narrowed. A read root every package already reads
/// ([`reads_root`]) is left alone unless it holds an entry of the container's own. Inputs: the container
/// SID, the role and the path. Output: what it needs, or the refusal or failed step.
pub(super) fn needs(container: &Words, ace: &Ace, spot: &Spot) -> Result<Needs, BoundaryError> {
    let (list, cut) = spot.read(&ace.path)?;
    let sid = container.bytes();
    let refused = BoundaryError::Refused;
    if ace.access == Access::ReadExecute
        && reads_root(&list, &ALL_APPLICATION_PACKAGES, spot.folder())
        && without(&list, &sid).map_err(refused)?.is_none()
    {
        return Ok(Needs::default());
    }
    let Some(target) = converge(&list, &sid, ace.access, spot.folder()).map_err(refused)? else {
        let change = ace.access.cuts() && !cut;
        return Ok(Needs {
            change,
            others: change,
        });
    };
    let others = |list: &[u8]| {
        let others = without(list, &sid).map_err(refused)?;
        Ok::<_, BoundaryError>(others.unwrap_or_else(|| list.to_vec()))
    };
    let alone = !ace.access.cuts() && same_entries(&others(&list)?, &others(&target)?);
    Ok(Needs {
        change: true,
        others: !alone,
    })
}

/// Gives one root its own entries for a role that does not cut, and nothing below it. On a root that others
/// guard the snapshot is kept before each write, as [`cut`] does ([`snapshot::granted`]). Inputs: the
/// container SID, the role, the root, its saved snapshot if any, the containers whose access is being taken
/// back and what keeps a snapshot. Output: whether the list was written, or the refusal or failed step.
pub(super) fn give(
    container: &Words,
    ace: &Ace,
    spot: &Spot,
    saved: Option<&Snapshot>,
    leaving: &[Reach<'_>],
    mut keep: impl FnMut(Snapshot) -> Result<(), BoundaryError>,
) -> Result<bool, BoundaryError> {
    assert!(!ace.access.cuts());
    let sid = container.bytes();
    let refused = BoundaryError::Refused;
    let mut kept: Option<Snapshot> = None;
    spot.change(&ace.path, |list, cut, wrote| {
        let target = converge(list, &sid, ace.access, spot.folder()).map_err(refused)?;
        let before = if wrote { kept.as_ref() } else { saved };
        if let (Some(target), Some(before)) = (&target, before) {
            let noted = snapshot::guard(Some(before), &ace.path, &sid, cut, list, target, leaving)
                .and_then(|noted| snapshot::granted(noted, &sid, ace.access, spot.folder()))
                .map_err(refused)?;
            keep(noted.clone())?;
            kept = Some(noted);
        }
        Ok(target.map(Wanted::Same))
    })
}

/// Cuts one guarded path for the container and nothing below it. The snapshot is kept before each write,
/// worked out from the list right before it: the owner's change that comes before this call's first write
/// is in the original then, and one that comes after it counts as made while guarded. Inputs: the container
/// SID, the role, the path, its saved snapshot, the containers whose access is being taken back and what keeps
/// a snapshot. Output: whether the list was written, or the refusal or failed step.
pub(super) fn cut(
    container: &Words,
    ace: &Ace,
    spot: &Spot,
    saved: Option<&Snapshot>,
    leaving: &[Reach<'_>],
    mut keep: impl FnMut(Snapshot) -> Result<(), BoundaryError>,
) -> Result<bool, BoundaryError> {
    assert!(ace.access.cuts());
    let sid = container.bytes();
    let mut kept: Option<Snapshot> = None;
    spot.change(&ace.path, |list, cut, wrote| {
        let target =
            converge(list, &sid, ace.access, spot.folder()).map_err(BoundaryError::Refused)?;
        let rewrite = target.is_some() || !cut;
        let target = target.unwrap_or_else(|| list.to_vec());
        let before = if wrote { kept.as_ref() } else { saved };
        let snapshot = snapshot::guard(before, &ace.path, &sid, cut, list, &target, leaving);
        let snapshot = snapshot.map_err(BoundaryError::Refused)?;
        keep(snapshot.clone())?;
        kept = Some(snapshot);
        Ok(rewrite.then_some(Wanted::Cut(target)))
    })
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

/// The snapshot of a path that only other containers guard, without what some leave there, to save before the
/// first of them is taken off the path ([`snapshot::without_container`]). Inputs: the saved snapshot, the path,
/// none when nothing is there, and what is taken off. Output: the snapshot to save, none when it stays as it is,
/// or the refusal or failed step.
pub(super) fn unnamed(
    saved: &Snapshot,
    spot: Option<&Spot>,
    reaches: &[Reach<'_>],
) -> Result<Option<Snapshot>, BoundaryError> {
    let current = spot.map(|spot| spot.read(&saved.path)).transpose()?;
    let gone = Gone {
        reaches,
        private: &private_list(spot.map(Spot::folder))?,
    };
    snapshot::without_container(saved, current.as_ref().map(|(list, _)| &list[..]), &gone)
        .map_err(BoundaryError::Refused)
}

/// The private list of a path, as of a folder where it is not there to tell.
fn private_list(folder: Option<bool>) -> Result<Vec<u8>, BoundaryError> {
    let user = owner::user_sid().map_err(windows("read this account's own name"))?;
    Ok(crate::private::list(&user, folder.unwrap_or(true)))
}

/// Takes the container off a path: its own entries go and every other entry stays; a path the shared
/// record keeps a snapshot for is released through it, so the last container guarding it brings back the
/// original list and protection unless the owner changed it. A path that is gone, or is now a link or
/// junction, holds none of the boundary's entries. Nothing below the path is changed. What the record is to say
/// while the list is written is kept first. Inputs: the container SID, the path by name and, when it is there,
/// opened, its saved snapshot, what is taken off that one, this container's first, whether another container still guards the path and what keeps a snapshot. Output:
/// the withdrawal, or the refusal or failed step.
pub(super) fn withdraw(
    container: &Words,
    (path, spot): (&str, Option<&Spot>),
    saved: Option<&Snapshot>,
    reaches: &[Reach<'_>],
    guarded_by_others: bool,
    mut keep: impl FnMut(Snapshot) -> Result<(), BoundaryError>,
) -> Result<Withdrawal, BoundaryError> {
    let Some(spot) = spot else {
        let kept = match saved.filter(|_| guarded_by_others) {
            Some(saved) => Some(unnamed(saved, None, reaches)?.unwrap_or_else(|| saved.clone())),
            None => None,
        };
        return Ok(Withdrawal {
            snapshot: kept,
            owner_changed: false,
        });
    };
    let sid = container.bytes();
    let Some(saved) = saved else {
        spot.change(path, |list, _, _| {
            let left = without(list, &sid).map_err(BoundaryError::Refused)?;
            Ok(left.map(Wanted::Same))
        })?;
        return Ok(Withdrawal {
            snapshot: None,
            owner_changed: false,
        });
    };
    let gone = Gone {
        reaches,
        private: &private_list(Some(spot.folder()))?,
    };
    let mut withdrawal = None;
    spot.change(path, |list, _, wrote| {
        if wrote && let Some(Withdrawal { snapshot: None, .. }) = withdrawal {
            withdrawal = Some(Withdrawal {
                snapshot: None,
                owner_changed: true,
            });
            let left = without(list, &sid).map_err(BoundaryError::Refused)?;
            return Ok(left.map(Wanted::Same));
        }
        let release = snapshot::release(saved, list, &sid, &gone, guarded_by_others)
            .map_err(BoundaryError::Refused)?;
        assert_eq!(guarded_by_others, release.snapshot.is_some());
        let noted = match &release.snapshot {
            Some(snapshot) => Some(snapshot.clone()),
            None => {
                snapshot::without_container(saved, None, &gone).map_err(BoundaryError::Refused)?
            }
        };
        noted.map_or(Ok(()), &mut keep)?;
        withdrawal = Some(Withdrawal {
            snapshot: release.snapshot,
            owner_changed: release.owner_changed,
        });
        Ok(release.list.map(|list| match release.protected {
            None => Wanted::Same(list),
            Some(true) => Wanted::Cut(list),
            Some(false) => Wanted::Own(list),
        }))
    })?;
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
    let named = without_any(&list, &container.bytes()).map_err(BoundaryError::Refused)?;
    Ok(named.is_some() || !reads_root(&list, &ALL_APPLICATION_PACKAGES, spot.folder()))
}

/// Whether the drive a path is on is not there, so nothing can be told about the path. Input: a
/// plain drive path. Output: the answer.
pub(super) fn away(path: &str) -> bool {
    let drive = path.get(..2).expect("a path begins with its drive");
    std::fs::symlink_metadata(format!("{drive}\\")).is_err()
}

/// Whether the list of a path names the container in any way. Inputs: the container SID, the path
/// and whether what it inherits counts, too. Output: the answer, or the failed read.
pub(super) fn names(
    container: &Words,
    (path, spot): (&str, &Spot),
    inherited: bool,
) -> Result<bool, BoundaryError> {
    let (mut list, _) = spot.read(path)?;
    if !inherited {
        list = explicit(&list).map_err(BoundaryError::Refused)?;
    }
    let left = without_any(&list, &container.bytes());
    Ok(left.map_err(BoundaryError::Refused)?.is_some())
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
