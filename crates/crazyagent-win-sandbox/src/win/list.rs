use super::bounded::bounded;
use super::private::code;
use super::{Words, last_error};
use crate::edit::edited;
use crate::places::same_entries;
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, InitializeSecurityDescriptor, SE_DACL_AUTO_INHERIT_REQ,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

const LIST_BYTES_MAX: usize = 64 * 1024;
const KEPT_CONTROL: u16 = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
const READ: &str = "read its access list";
const CHANGE: &str = "change its access list";

/// Why an opened object's access list was not read, or is not known to hold what was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Fault {
    Windows { step: &'static str, code: u32 },
    Unreadable(&'static str),
    ChangedMeanwhile,
}

/// An object's access list, none when it has none, and the bits that say how it inherits.
#[derive(PartialEq, Eq)]
pub(super) struct Found {
    pub(super) list: Option<Vec<u8>>,
    control: u16,
}

impl Found {
    /// Whether the list takes nothing from the folder above.
    pub(super) fn cut(&self) -> bool {
        self.control & SE_DACL_PROTECTED != 0
    }
}

fn windows(step: &'static str) -> Fault {
    let code = last_error();
    Fault::Windows { step, code }
}

/// Reads the object's access list and the bits that say how it inherits. Relies on the buffer
/// holding the size Windows asked for, aligned for a descriptor, and on the list lying inside
/// that live buffer until it is copied. Input: the object, opened to read its list. Output: both,
/// or why they cannot be read.
pub(super) fn read(held: &File) -> Result<Found, Fault> {
    let object = held.as_raw_handle();
    let mut size = 0_u32;
    // SAFETY: an empty buffer asks only for the size.
    unsafe {
        GetKernelObjectSecurity(
            object,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut size,
        )
    };
    let bytes = size as usize;
    if bytes == 0 {
        return Err(windows(READ));
    }
    if bytes > 2 * LIST_BYTES_MAX {
        return Err(Fault::Unreadable("it is too long"));
    }
    let mut descriptor = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
    let from = descriptor.as_mut_ptr().cast();
    let (mut present, mut defaulted) = (0, 0);
    let mut list: *mut ACL = std::ptr::null_mut();
    let (mut control, mut revision) = (0_u16, 0_u32);
    // SAFETY: the buffer holds the size passed, Windows writes the descriptor whole before the
    // next two calls read it, and every answer outlives its call.
    let read = unsafe {
        GetKernelObjectSecurity(object, DACL_SECURITY_INFORMATION, from, size, &mut size) != 0
            && GetSecurityDescriptorDacl(from, &mut present, &mut list, &mut defaulted) != 0
            && GetSecurityDescriptorControl(from, &mut control, &mut revision) != 0
    };
    if !read {
        return Err(windows(READ));
    }
    let list = if present == 0 || list.is_null() {
        None
    } else {
        // SAFETY: the list lies whole inside the live descriptor and its header gives its size.
        Some(unsafe {
            let size = usize::from((*list).AclSize);
            std::slice::from_raw_parts(list.cast_const().cast::<u8>(), size).to_vec()
        })
    };
    Ok(Found { list, control })
}

/// Changes the object's access list with `edit` and reads it back. The owner, every other entry,
/// their order and the way the list inherits stay as they are, and nothing below the object is
/// touched. Windows has no lock on a list, so it is read once more directly before the write, and a
/// change that another program made by then starts this again, a few times at most ([`edited`]). A
/// change made between that last read and the write, a few microseconds, is still lost. Inputs: the
/// object, opened to read and change its list, and the edit, which gives the new list, or none for
/// no change. Output: whether the list was changed, never for an object without one, or why it is
/// not known to hold the change.
pub(super) fn change(
    held: &File,
    edit: impl Fn(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<bool, Fault> {
    let changed = edited(
        || read(held),
        |found: &Found| match &found.list {
            Some(list) => edit(list).map_err(Fault::Unreadable),
            None => Ok(None),
        },
        |before, wanted: &Vec<u8>| {
            write(held, wanted, before.control)?;
            let after = read(held)?;
            let kept = after.control & KEPT_CONTROL == before.control & KEPT_CONTROL;
            Ok(kept && after.list.is_some_and(|list| same_entries(&list, wanted)))
        },
    )?;
    changed.ok_or(Fault::ChangedMeanwhile)
}

/// Gives an object that has no list one, and reads it back. One it got from another program by the
/// last look before the write stays. Inputs: the object, opened to read and change its list, and the
/// list. Output: nothing, or why it is not known to have it.
pub(super) fn give(held: &File, list: &[u8]) -> Result<(), Fault> {
    let given = edited(
        || read(held),
        |found: &Found| Ok(found.list.is_none().then_some(list)),
        |before, wanted: &&[u8]| {
            write(held, wanted, before.control)?;
            let after = read(held)?.list;
            Ok(after.is_some_and(|after| same_entries(&after, wanted)))
        },
    )?;
    given
        .filter(|given| *given)
        .map(drop)
        .ok_or(Fault::ChangedMeanwhile)
}

/// Writes a list to the opened object alone; this call, unlike those that take a path, passes
/// nothing on to what is below, and a program that keeps a lock on the object ends it in time
/// ([`bounded`]). Relies on the descriptor and the aligned list outliving the calls
/// and on the object being open with the right to change its list. Inputs: the object, the list
/// and the inheritance bits it had. Output: nothing, or why it was not written.
fn write(held: &File, list: &[u8], control: u16) -> Result<(), Fault> {
    let list = Words::from_bytes(list);
    let mut fresh = SECURITY_DESCRIPTOR::default();
    let to = (&raw mut fresh).cast();
    let inherited = control & SE_DACL_AUTO_INHERITED;
    let asked = if inherited == 0 {
        0
    } else {
        SE_DACL_AUTO_INHERIT_REQ
    };
    let bits = (control & SE_DACL_PROTECTED) | inherited | asked;
    // SAFETY: the descriptor and the aligned list outlive the calls, and the object is live and
    // open with the right to change its list.
    let built = unsafe {
        InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(to, 1, list.words.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(to, KEPT_CONTROL, bits) != 0
    };
    if !built {
        return Err(windows(CHANGE));
    }
    let written = bounded(|| {
        // SAFETY: as above, and the descriptor is whole.
        let set =
            unsafe { SetKernelObjectSecurity(held.as_raw_handle(), DACL_SECURITY_INFORMATION, to) };
        if set == 0 {
            return Err(code(last_error()));
        }
        Ok(())
    });
    written.map_err(|error: io::Error| Fault::Windows {
        step: CHANGE,
        code: error.raw_os_error().map_or(0, i32::cast_unsigned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::{holds_allow, with_allow};
    use std::cell::Cell;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
    };

    const GUESTS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 34, 2, 0, 0];
    const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];

    fn folder(path: &Path) -> File {
        OpenOptions::new()
            .access_mode(READ_CONTROL | WRITE_DAC)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap()
    }

    /// Another program gives Guests a right through a handle of its own, right after the list was
    /// read; both entries are there at the end.
    #[test]
    fn an_entry_another_program_adds_during_the_change_is_kept() {
        let top = tempfile::tempdir().unwrap();
        let (ours, theirs) = (folder(top.path()), folder(top.path()));
        let races = Cell::new(1);
        let changed = change(&ours, |list| {
            if races.replace(0) == 1 {
                let wanted = with_allow(list, &GUESTS, READ_CONTROL).unwrap().unwrap();
                let control = read(&theirs).ok().unwrap().control;
                write(&theirs, &wanted, control).unwrap();
            }
            with_allow(list, &EVERYONE, FILE_READ_ATTRIBUTES)
        });
        assert_eq!(changed, Ok(true));
        let list = read(&ours).ok().unwrap().list.unwrap();
        assert!(holds_allow(&list, &EVERYONE, FILE_READ_ATTRIBUTES));
        assert!(holds_allow(&list, &GUESTS, READ_CONTROL));
    }
}
