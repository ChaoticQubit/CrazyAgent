use super::bounded::bounded;
use super::private::code;
use super::{Words, last_error};
use crate::edit::{edited, placed};
use crate::held::Leave;
use crate::places::{same_but_repeats, same_entries};
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetSecurityDescriptorControl,
    GetSecurityDescriptorDacl, InitializeSecurityDescriptor, SE_DACL_AUTO_INHERIT_REQ,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;

const LIST_BYTES_MAX: usize = 64 * 1024;
/// The room a list is read into first, which most fit in.
const FIRST_BYTES: usize = 1024;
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

impl From<Fault> for io::Error {
    /// The Windows error, or the words of what was found.
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Windows { code, .. } => super::private::code(code),
            Fault::Unreadable(why) => Self::new(io::ErrorKind::InvalidData, why),
            Fault::ChangedMeanwhile => Self::other("it changed meanwhile"),
        }
    }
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

    /// Whether the list says which of its entries it has from the folder above.
    pub(super) fn marked(&self) -> bool {
        self.control & SE_DACL_AUTO_INHERITED != 0
    }
}

fn windows(step: &'static str) -> Fault {
    let code = last_error();
    Fault::Windows { step, code }
}

/// Reads the object's access list and the bits that say how it inherits. Another helper may change the
/// list meanwhile: one that outgrew the room it is read into is read again into more. Relies on the
/// buffer being aligned for a descriptor and as large as told, and on the list lying inside that live
/// buffer until it is copied. Input: the object, opened to read its list. Output: both, or why they
/// cannot be read.
pub(super) fn read(held: &File) -> Result<Found, Fault> {
    let object = held.as_raw_handle();
    let mut descriptor = vec![0_usize; FIRST_BYTES / size_of::<usize>()];
    loop {
        let room = u32::try_from(size_of_val(descriptor.as_slice())).expect("a list is short");
        let (from, mut needed) = (descriptor.as_mut_ptr().cast(), 0);
        // SAFETY: the buffer is writable for the size passed, and both outlive the call.
        let read = unsafe {
            GetKernelObjectSecurity(object, DACL_SECURITY_INFORMATION, from, room, &mut needed)
        };
        if read != 0 {
            break;
        }
        let code = last_error();
        if code != ERROR_INSUFFICIENT_BUFFER {
            return Err(Fault::Windows { step: READ, code });
        }
        let more = (needed as usize).max(2 * size_of_val(descriptor.as_slice()));
        if needed as usize > 2 * LIST_BYTES_MAX || more > 4 * LIST_BYTES_MAX {
            return Err(Fault::Unreadable("it is too long"));
        }
        descriptor = vec![0_usize; more.div_ceil(size_of::<usize>())];
    }
    let from = descriptor.as_mut_ptr().cast();
    let (mut present, mut defaulted) = (0, 0);
    let mut list: *mut ACL = std::ptr::null_mut();
    let (mut control, mut revision) = (0_u16, 0_u32);
    // SAFETY: the buffer holds a whole descriptor Windows wrote, and every answer outlives its call.
    let told = unsafe {
        GetSecurityDescriptorDacl(from, &mut present, &mut list, &mut defaulted) != 0
            && GetSecurityDescriptorControl(from, &mut control, &mut revision) != 0
    };
    if !told {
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
/// object, opened to read and change its list, leave to write it and the edit, which gives the new list, or none for
/// no change. Output: whether the list was changed, never for an object without one, or why it is
/// not known to hold the change.
pub(super) fn change(
    held: &File,
    leave: &Leave,
    edit: impl Fn(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<bool, Fault> {
    change_as_found(held, leave, |found| {
        found.list.as_deref().map_or(Ok(None), &edit)
    })
}

/// Changes the object's access list as [`change`] does with an edit that also sees how the list inherits.
pub(super) fn change_as_found(
    held: &File,
    leave: &Leave,
    edit: impl Fn(&Found) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<bool, Fault> {
    let changed = edited(
        || read(held),
        |found: &Found| edit(found).map_err(Fault::Unreadable),
        |before, wanted: &Vec<u8>| {
            write(held, leave, wanted, before.control)?;
            let after = read(held)?;
            let kept = after.control & KEPT_CONTROL == before.control & KEPT_CONTROL;
            Ok(kept && after.list.is_some_and(|list| same_entries(&list, wanted)))
        },
    )?;
    changed.ok_or(Fault::ChangedMeanwhile)
}

/// Writes the object's access list and how it inherits, and reads both back. Nothing below the object is
/// touched. Inputs: the object, opened to read and change its list, leave to write it, the list, whether it takes
/// nothing from the folder above and whether it says which entries it has from there. Output: whether the object
/// has just that now, or why it was not written.
pub(super) fn set(
    held: &File,
    leave: &Leave,
    list: &[u8],
    (cut, marked): (bool, bool),
) -> Result<bool, Fault> {
    let bit = |set: bool, bit| if set { bit } else { 0 };
    let wanted = bit(cut, SE_DACL_PROTECTED) | bit(marked, SE_DACL_AUTO_INHERITED);
    write(held, leave, list, wanted)?;
    let after = read(held)?;
    let inherits = after.cut() == cut && after.marked() == marked;
    let holds = after
        .list
        .is_some_and(|after| same_but_repeats(&after, list));
    Ok(inherits && holds)
}

/// Gives an object that has no list one, and reads it back. One it got from another program by the
/// last look before the write stays. Inputs: the object, opened to read and change its list, leave to write
/// it and the list. Output: nothing, or why it is not known to have it.
pub(super) fn give(held: &File, leave: &Leave, list: &[u8]) -> Result<(), Fault> {
    let given = placed(
        || Ok(read(held)?.list.is_some()),
        || {
            let before = read(held)?;
            if before.list.is_some() {
                return Ok(false);
            }
            write(held, leave, list, before.control)?;
            let after = read(held)?.list;
            Ok(after.is_some_and(|after| same_entries(&after, list)))
        },
    )?;
    given.then_some(()).ok_or(Fault::ChangedMeanwhile)
}

/// Writes a list to the opened object alone. Every access list this crate changes is changed here, and none
/// without leave ([`Leave`]). This call, unlike those that take a path, passes
/// nothing on to what is below, and a program that keeps a lock on the object ends it in time
/// ([`bounded`]). Relies on the descriptor and the aligned list outliving the calls
/// and on the object being open with the right to change its list. Inputs: the object, the leave, the list
/// and the inheritance bits it is to have. Output: nothing, or why it was not written.
///
/// # Panics
///
/// When the leave came with a turn or a file that is given back.
pub(super) fn write(held: &File, leave: &Leave, list: &[u8], control: u16) -> Result<(), Fault> {
    leave.stands();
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows_sys::Win32::Security::PROTECTED_DACL_SECURITY_INFORMATION;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
    };

    /// A list with the same entry twice holds each entry of the list that was set, and no other, whether it
    /// is set by the path or through a handle. Windows may keep the second one or not.
    #[test]
    fn a_list_with_the_same_entry_twice_holds_what_was_set() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("twice");
        std::fs::write(&path, "x").unwrap();
        let held = OpenOptions::new()
            .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
            .open(&path)
            .unwrap();
        let count = |list: &[u8]| crate::dacl::spans(list).unwrap().len();
        let own = crate::private::list(&crate::win::private::user_sid().unwrap(), false);
        let entry = |list: &[u8]| {
            let first = crate::dacl::spans(list).unwrap().remove(0);
            list[first.range].to_vec()
        };
        let mut entries = vec![entry(&own)];
        entries.push(entries[0].clone());
        let twice = crate::dacl::list_from(&own[..8], &entries).unwrap();
        assert_eq!(count(&twice), 2);
        assert!(set(&held, &Leave::apart(), &twice, (true, true)).unwrap());
        let by_handle = read(&held).unwrap().list.unwrap();
        let words = Words::from_bytes(&twice);
        let wide = crate::win::wide(path.to_str().unwrap());
        // SAFETY: the path ends with a null, the list is aligned and whole, and both outlive the call.
        let status = unsafe {
            SetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                words.words.as_ptr().cast(),
                std::ptr::null(),
            )
        };
        assert_eq!(status, 0);
        let by_path = read(&held).unwrap().list.unwrap();
        eprintln!(
            "the same entry twice: {} kept through a handle, {} by the path",
            count(&by_handle),
            count(&by_path)
        );
        for list in [&by_handle, &by_path] {
            assert!(same_but_repeats(list, &twice));
        }
    }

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
        let leave = Leave::apart();
        let changed = change(&ours, &leave, |list| {
            if races.replace(0) == 1 {
                let wanted = with_allow(list, &GUESTS, READ_CONTROL).unwrap().unwrap();
                let control = read(&theirs).ok().unwrap().control;
                write(&theirs, &leave, &wanted, control).unwrap();
            }
            with_allow(list, &EVERYONE, FILE_READ_ATTRIBUTES)
        });
        assert_eq!(changed, Ok(true));
        let list = read(&ours).ok().unwrap().list.unwrap();
        assert!(holds_allow(&list, &EVERYONE, FILE_READ_ATTRIBUTES));
        assert!(holds_allow(&list, &GUESTS, READ_CONTROL));
    }

    /// A list that grows and shrinks while it is read is read whole each time, as it was or as it is.
    #[test]
    fn a_list_others_change_while_it_is_read_is_always_read() {
        const READS: usize = 200_000;
        let top = tempfile::tempdir().unwrap();
        let (ours, theirs) = (folder(top.path()), folder(top.path()));
        let found = read(&ours).ok().unwrap();
        let (control, mut long) = (found.control, found.list.unwrap());
        let short = long.clone();
        for right in 0..60 {
            let sid = [&GUESTS[..12], &[right, 3, 0, 0]].concat();
            long = with_allow(&long, &sid, READ_CONTROL).unwrap().unwrap();
        }
        assert!(long.len() > FIRST_BYTES);
        let done = AtomicBool::new(false);
        let (mut shorts, mut longs) = (0, 0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let leave = Leave::apart();
                while !done.load(Ordering::Relaxed) {
                    write(&theirs, &leave, &long, control).unwrap();
                    write(&theirs, &leave, &short, control).unwrap();
                }
            });
            let mut failed = Vec::new();
            for _ in 0..READS {
                match read(&ours).map(|found| found.list.unwrap()) {
                    Ok(list) if same_entries(&list, &short) => shorts += 1,
                    Ok(list) if same_entries(&list, &long) => longs += 1,
                    Ok(_) => failed.push(Fault::ChangedMeanwhile),
                    Err(fault) => failed.push(fault),
                }
            }
            done.store(true, Ordering::Relaxed);
            let of = failed.len();
            assert!(failed.is_empty(), "{of} of {READS}, first {:?}", failed[0]);
        });
        println!("read {shorts} times as the short list and {longs} times as the long one");
        assert!(shorts > 0 && longs > 0);
    }
}
