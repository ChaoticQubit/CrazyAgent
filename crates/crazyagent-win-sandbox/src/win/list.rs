use super::{Words, last_error};
use crate::places::same_entries;
use std::fs::File;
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
pub(super) struct Found {
    pub(super) list: Option<Vec<u8>>,
    control: u16,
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
/// touched. Inputs: the object, opened to read and change its list, and the edit, which gives the
/// new list, or none for no change. Output: whether the list was changed, never for an object
/// without one, or why the object was left as it was.
pub(super) fn change(
    held: &File,
    edit: impl Fn(&[u8]) -> Result<Option<Vec<u8>>, &'static str>,
) -> Result<bool, Fault> {
    let before = read(held)?;
    let Some(list) = before.list else {
        return Ok(false);
    };
    let Some(wanted) = edit(&list).map_err(Fault::Unreadable)? else {
        return Ok(false);
    };
    write(held, &wanted, before.control)?;
    let after = read(held)?;
    let kept = after.control & KEPT_CONTROL == before.control & KEPT_CONTROL;
    if !kept || !after.list.is_some_and(|list| same_entries(&list, &wanted)) {
        return Err(Fault::ChangedMeanwhile);
    }
    Ok(true)
}

/// Writes a list to the opened object alone; this call, unlike those that take a path, passes
/// nothing on to what is below. Relies on the descriptor and the aligned list outliving the calls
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
    let written = unsafe {
        InitializeSecurityDescriptor(to, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(to, 1, list.words.as_ptr().cast(), 0) != 0
            && SetSecurityDescriptorControl(to, KEPT_CONTROL, bits) != 0
            && SetKernelObjectSecurity(held.as_raw_handle(), DACL_SECURITY_INFORMATION, to) != 0
    };
    if written {
        Ok(())
    } else {
        Err(windows(CHANGE))
    }
}
