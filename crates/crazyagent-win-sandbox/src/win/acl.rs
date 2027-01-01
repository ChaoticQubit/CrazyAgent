use super::list::{self, Fault};
use super::walk::{self, Stopped};
use super::{
    BoundaryError, Words, access_list, failing, last_error, owner, private, wide, windows,
};
use crate::back::Reach;
use crate::dacl::{ALL_APPLICATION_PACKAGES, converge, explicit, reads_root, without, without_any};
use crate::places::same_entries;
use crate::plan::{ANCHOR, Access, Ace, KEEP_ENTRIES, MODIFY, READ_EXECUTE};
use crate::snapshot::{self, Gone, Snapshot};
use std::io::ErrorKind;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, OBJECT_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FileAttributeTagInfo, WRITE_DAC, WRITE_OWNER,
};

const _: () = assert!(READ_EXECUTE == FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
const _: () =
    assert!(MODIFY == FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE);
const _: () = assert!(MODIFY & (FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER) == 0);
const _: () = assert!(ANCHOR == MODIFY & !DELETE);
const _: () = assert!(KEEP_ENTRIES == ANCHOR & !(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY));

pub(super) const ACL_BYTES_MAX: usize = 64 * 1024;
const CHANGES: &str = "change an access list";

/// A path's access list as Windows holds it, whether its inheritance is cut, and whether what it
/// inherited is marked as that.
struct Dacl {
    list: Vec<u8>,
    protected: bool,
    marked: bool,
}

/// One access list to write: the path, the list and the security information that says
/// whether Windows cuts the path's inheritance, turns it back on, or keeps it as it is.
pub(super) struct Change {
    path: String,
    list: Vec<u8>,
    info: OBJECT_SECURITY_INFORMATION,
}

/// What one planned role takes on its path: the list to write, if any, whether that changes a root
/// for this container alone, so that [`hand_on`](super::given::hand_on) can do the rest, and for a
/// role that cuts, the snapshot to save before that write.
pub(super) struct Step {
    pub(super) change: Option<Change>,
    pub(super) alone: bool,
    pub(super) snapshot: Option<Snapshot>,
}

/// What withdrawing the container from a path takes: the list to write, if any, what the
/// shared record keeps for the path (None removes it), and whether the owner's own list was
/// kept because it changed while guarded.
pub(super) struct Withdrawal {
    pub(super) change: Option<Change>,
    pub(super) snapshot: Option<Snapshot>,
    pub(super) owner_changed: bool,
}

/// What the container's role on one path needs, from the path's list now (DEC-193): a granted
/// root must exist and not be a link or junction, and a guarded path or anchored folder is cut,
/// every other package narrowed. A read root every package already reads ([`reads_root`]) is
/// left alone unless it holds an entry of the container's own. Inputs: the container SID, the
/// role and the path's saved snapshot. Output: the step, or the refusal or failed step.
pub(super) fn role(
    container: &Words,
    ace: &Ace,
    saved: Option<&Snapshot>,
) -> Result<Step, BoundaryError> {
    let none = || Step {
        change: None,
        alone: false,
        snapshot: None,
    };
    let Some(folder) = kind(&ace.path, ace.access.cuts())? else {
        return Ok(none());
    };
    let current = read(&ace.path)?;
    let sid = container.bytes();
    if ace.access == Access::ReadExecute
        && reads_root(&current.list, &ALL_APPLICATION_PACKAGES, folder)
        && without(&current.list, &sid)
            .map_err(BoundaryError::Refused)?
            .is_none()
    {
        return Ok(none());
    }
    let target =
        converge(&current.list, &sid, ace.access, folder).map_err(BoundaryError::Refused)?;
    let cut = ace.access.cuts();
    let rewrite = target.is_some() || (cut && !current.protected);
    let list = target.unwrap_or_else(|| current.list.clone());
    let snapshot = if cut {
        let snapshot = snapshot::guard(
            saved,
            &ace.path,
            &sid,
            current.protected,
            &current.list,
            &list,
        )
        .map_err(BoundaryError::Refused)?;
        Some(snapshot)
    } else {
        None
    };
    let others = |list: &[u8]| {
        let others = without(list, &sid).map_err(BoundaryError::Refused)?;
        Ok::<_, BoundaryError>(others.unwrap_or_else(|| list.to_vec()))
    };
    let alone = rewrite
        && !cut
        && folder
        && current.marked
        && !failing("windows")
        && same_entries(&others(&current.list)?, &others(&list)?);
    let protect = cut || current.protected;
    let change = rewrite.then(|| Change {
        path: ace.path.clone(),
        info: info(protect, current.protected),
        list,
    });
    assert!(!cut || snapshot.is_some());
    assert!(change.as_ref().is_none_or(|change| change.path == ace.path));
    Ok(Step {
        change,
        alone,
        snapshot,
    })
}

/// Gives one root its own entries for a role that does not cut, and nothing below it. The list is read
/// and changed through one handle. Inputs: the container SID and the role. Output: Ok, or the refusal
/// or failed step.
pub(super) fn give(container: &Words, ace: &Ace) -> Result<(), BoundaryError> {
    const GONE: BoundaryError = BoundaryError::Refused("a granted folder cannot be read");
    assert!(!ace.access.cuts());
    let failed = |stopped| match stopped {
        Stopped::Windows(error) | Stopped::Unread(error) => {
            access_list(CHANGES, &ace.path)(error.raw_os_error().map_or(0, i32::cast_unsigned))
        }
        Stopped::List(Fault::Windows { code, .. }) => access_list(CHANGES, &ace.path)(code),
        Stopped::List(Fault::Unreadable(why)) => BoundaryError::Refused(why),
        Stopped::List(Fault::ChangedMeanwhile) => BoundaryError::Refused(
            "the access list of a granted folder kept changing while CrazyAgent wrote it",
        ),
        Stopped::Fixed | Stopped::Elsewhere | Stopped::Away | Stopped::Busy | Stopped::Endless => {
            GONE
        }
    };
    let (above, name) = walk::above(&ace.path).map_err(failed)?.ok_or(GONE)?;
    let (held, changeable) = walk::opened(&above, name).map_err(failed)?.ok_or(GONE)?;
    let tag: FILE_ATTRIBUTE_TAG_INFO =
        private::info(&held, FileAttributeTagInfo).map_err(|error| failed(error.into()))?;
    if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(BoundaryError::Refused(
            "a granted folder is a link or junction",
        ));
    }
    if !changeable {
        return Err(access_list(CHANGES, &ace.path)(ERROR_ACCESS_DENIED));
    }
    let folder = tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    let sid = container.bytes();
    let given = list::change(&held, |list| converge(list, &sid, ace.access, folder));
    given.map(drop).map_err(|fault| failed(fault.into()))
}

/// The snapshot of a path that only other containers guard, without what some leave there
/// ([`snapshot::without_container`]). Inputs: the saved snapshot and what is taken off. Output: the
/// snapshot to save, none when it stays as it is, or the refusal or failed step.
pub(super) fn unnamed(
    saved: &Snapshot,
    reaches: &[Reach<'_>],
) -> Result<Option<Snapshot>, BoundaryError> {
    let folder = kind(&saved.path, true)?;
    let current = folder.map(|_| read(&saved.path)).transpose()?;
    let gone = Gone {
        reaches,
        private: &private_list(folder)?,
    };
    snapshot::without_container(saved, current.as_ref().map(|found| &found.list[..]), &gone)
        .map_err(BoundaryError::Refused)
}

/// The private list of a path, as of a folder where it is not there to tell.
fn private_list(folder: Option<bool>) -> Result<Vec<u8>, BoundaryError> {
    let user = owner::user_sid().map_err(windows("read this account's own name"))?;
    Ok(crate::private::list(&user, folder.unwrap_or(true)))
}

/// What taking the container off a path needs: its own entries go and every other entry
/// stays; a path the shared record keeps a snapshot for is released through it, so the last
/// container guarding it brings back the original list and protection unless the owner
/// changed it. A path that is gone, or is now a link or junction, holds none of the
/// boundary's entries. Inputs: the container SID, the path, its saved snapshot, what is taken off that
/// one, this container's among it, and whether another container still guards the path. Output: the
/// withdrawal, or the refusal or failed step.
pub(super) fn withdrawal(
    container: &Words,
    path: &str,
    saved: Option<&Snapshot>,
    reaches: &[Reach<'_>],
    guarded_by_others: bool,
) -> Result<Withdrawal, BoundaryError> {
    let Some(folder) = kind(path, true)? else {
        let kept = match saved.filter(|_| guarded_by_others) {
            Some(saved) => Some(unnamed(saved, reaches)?.unwrap_or_else(|| saved.clone())),
            None => None,
        };
        return Ok(Withdrawal {
            change: None,
            snapshot: kept,
            owner_changed: false,
        });
    };
    let current = read(path)?;
    let sid = container.bytes();
    let Some(saved) = saved else {
        let list = without(&current.list, &sid).map_err(BoundaryError::Refused)?;
        let change = list.map(|list| Change {
            path: path.to_owned(),
            info: info(current.protected, current.protected),
            list,
        });
        return Ok(Withdrawal {
            change,
            snapshot: None,
            owner_changed: false,
        });
    };
    let gone = Gone {
        reaches,
        private: &private_list(Some(folder))?,
    };
    let release = snapshot::release(saved, &current.list, &sid, &gone, guarded_by_others)
        .map_err(BoundaryError::Refused)?;
    let protect = release.protected.unwrap_or(current.protected);
    let change = release.list.map(|list| Change {
        path: path.to_owned(),
        info: info(protect, current.protected),
        list,
    });
    assert!(!guarded_by_others || release.snapshot.is_some());
    assert!(guarded_by_others || release.snapshot.is_none());
    Ok(Withdrawal {
        change,
        snapshot: release.snapshot,
        owner_changed: release.owner_changed,
    })
}

/// Whether a read root or something below it may hold an entry of the container: one it names is, and
/// so is any other that some packaged program could not read already, since a grant that was stopped
/// before its end is below the root before it is on it. Inputs: the container SID and the root.
/// Output: the answer, no for a root that is gone, or the failed read.
pub(super) fn granted(container: &Words, path: &str) -> Result<bool, BoundaryError> {
    let Some(folder) = kind(path, true)? else {
        return Ok(false);
    };
    let list = read(path)?.list;
    let named = without_any(&list, &container.bytes()).map_err(BoundaryError::Refused)?;
    Ok(named.is_some() || !reads_root(&list, &ALL_APPLICATION_PACKAGES, folder))
}

/// Whether the drive a path is on is not there, so nothing can be told about the path. Input: a
/// plain drive path. Output: the answer.
pub(super) fn away(path: &str) -> bool {
    let drive = path.get(..2).expect("a path begins with its drive");
    std::fs::symlink_metadata(format!("{drive}\\")).is_err()
}

/// Whether the list of a path names the container in any way. Inputs: the container SID, the path
/// and whether what it inherits counts, too. Output: the answer, no for a path that is gone or is a
/// link, or the failed read.
pub(super) fn names(container: &Words, path: &str, inherited: bool) -> Result<bool, BoundaryError> {
    if kind(path, true)?.is_none() {
        return Ok(false);
    }
    let mut list = read(path)?.list;
    if !inherited {
        list = explicit(&list).map_err(BoundaryError::Refused)?;
    }
    let left = without_any(&list, &container.bytes());
    Ok(left.map_err(BoundaryError::Refused)?.is_some())
}

/// Writes one change. Input: the change. Output: Ok, or the failed step.
pub(super) fn write(change: &Change) -> Result<(), BoundaryError> {
    let wide_path = wide(&change.path);
    let list = Words::from_bytes(&change.list);
    write_dacl(&wide_path, &list, change.info).map_err(access_list(CHANGES, &change.path))
}

/// Whether a path is present as the boundary counts it for a plan: a real file or folder, not
/// a link or junction, the only kind it puts entries on. Input: a plain drive path. Output:
/// true when present.
pub(super) fn present(path: &str) -> bool {
    std::fs::symlink_metadata(Path::new(path))
        .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

/// Whether the container may read and run `path` through its list as it is now, by allow
/// entries for ALL APPLICATION PACKAGES or for the container itself: a file itself, a folder
/// with what lies below it ([`reads_root`], rv-code4 #541 F1). Inputs: the container SID and a
/// plain drive path. Output: the answer, or the failed read naming it.
pub(super) fn reached(container: &Words, path: &str) -> Result<bool, BoundaryError> {
    let current = read(path)?;
    let folder = std::fs::symlink_metadata(Path::new(path)).is_ok_and(|meta| meta.is_dir());
    Ok(reads_root(&current.list, &ALL_APPLICATION_PACKAGES, folder)
        || reads_root(&current.list, &container.bytes(), folder))
}

/// Whether a path is a folder, or None when it is missing, a link or a junction and `optional`
/// lets it be skipped; a path that must be there and is not is refused. Inputs: the path and
/// whether it may be skipped. Output: true for a folder, or the refusal.
fn kind(path: &str, optional: bool) -> Result<Option<bool>, BoundaryError> {
    let meta = match std::fs::symlink_metadata(Path::new(path)) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound && optional => return Ok(None),
        Err(_) => return Err(BoundaryError::Refused("a granted folder cannot be read")),
    };
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(Some(meta.is_dir()));
    }
    if optional {
        return Ok(None);
    }
    Err(BoundaryError::Refused(
        "a granted folder is a link or junction",
    ))
}

/// The security information for writing a list: cut the inheritance when `protect` holds,
/// turn it back on when it was cut and is no longer, and say nothing of it otherwise, the
/// way every unprotected list has been written. Inputs: the protection to set and the one
/// the path has now. Output: the information flags.
fn info(protect: bool, protected: bool) -> OBJECT_SECURITY_INFORMATION {
    let info = match (protect, protected) {
        (true, _) => DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
        (false, true) => DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
        (false, false) => DACL_SECURITY_INFORMATION,
    };
    assert_ne!(info & DACL_SECURITY_INFORMATION, 0);
    assert_eq!(
        info & PROTECTED_DACL_SECURITY_INFORMATION != 0,
        protect,
        "a cut is always stated"
    );
    info
}

/// Frees memory the system allocated with `LocalAlloc` for this caller when dropped.
pub(super) struct Local(pub(super) HLOCAL);

impl Drop for Local {
    /// Frees the block. Relies on it being a `LocalAlloc` block owned by this value alone.
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

/// Reads a copy of the path's access list and whether its inheritance is cut; a path with no
/// list, which grants everyone everything, is refused. Input: a plain drive path. Output:
/// the list, or the refusal or failed step.
fn read(path: &str) -> Result<Dacl, BoundaryError> {
    let wide_path = wide(path);
    let (list, control) =
        read_dacl(&wide_path).map_err(access_list("read an access list", path))?;
    let list = list.ok_or(BoundaryError::Refused("a granted path has no access list"))?;
    let list = list.bytes();
    assert!(list.len() >= 8);
    Ok(Dacl {
        list,
        protected: control & SE_DACL_PROTECTED != 0,
        marked: control & SE_DACL_AUTO_INHERITED != 0,
    })
}

/// Reads a copy of the path's access list, or None when it has none, with the control bits
/// of its security descriptor. Relies on `path` being NUL-terminated UTF-16 that outlives the
/// call, on the list pointing into the security descriptor the call allocated, and on that
/// descriptor staying alive until the copy is made and its control bits are read.
fn read_dacl(path: &[u16]) -> Result<(Option<Words>, u16), u32> {
    assert_eq!(path.last(), Some(&0));
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let descriptor = Local(descriptor);
    assert!(!descriptor.0.is_null());
    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(last_error());
    }
    if dacl.is_null() {
        return Ok((None, control));
    }
    let size = usize::from(unsafe { (*dacl).AclSize });
    assert!((8..=ACL_BYTES_MAX).contains(&size));
    let copy = unsafe { Words::copy_from(dacl.cast_const().cast(), size) };
    drop(descriptor);
    Ok((Some(copy), control))
}

/// Replaces the path's access list, keeping its owner and group, with the inheritance setting
/// `info` names; Windows passes inheritable entries on to existing files and folders below.
/// Relies on `path` being NUL-terminated UTF-16 and `dacl` an aligned, well-formed access
/// list, both outliving the call.
fn write_dacl(path: &[u16], dacl: &Words, info: OBJECT_SECURITY_INFORMATION) -> Result<(), u32> {
    assert_eq!(path.last(), Some(&0));
    assert_ne!(info & DACL_SECURITY_INFORMATION, 0);
    let status = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl.words.as_ptr().cast(),
            std::ptr::null(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    Ok(())
}
