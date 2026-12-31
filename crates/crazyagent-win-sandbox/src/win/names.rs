use super::{failing, last_error, wide};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{
    HANDLE, LocalFree, NTSTATUS, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};

/// Where Windows keeps a container's own pipes, the only ones a program in a box may make.
const OWN_PIPES: &str = r"\Device\NamedPipe\LOCAL";
/// Everything for this user, the system and administrators; a box may look names up.
const TABLE_LIST: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x20003;;;AC)";
/// Everything for this user, the system and administrators; a box may follow the name.
const NAME_LIST: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x20001;;;AC)";
const TABLE_ALL: u32 = 0x000F_000F;
const NAME_ALL: u32 = 0x000F_0001;
/// The process information class that gives a process its own table of device names.
const PROCESS_DEVICE_MAP: i32 = 23;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateDirectoryObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
    fn NtCreateSymbolicLinkObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
        target: *const UNICODE_STRING,
    ) -> NTSTATUS;
    fn NtSetInformationProcess(
        process: HANDLE,
        class: i32,
        value: *const c_void,
        size: u32,
    ) -> NTSTATUS;
}

/// A table of device names with one entry, `pipe`, which leads to the container's own pipes. A
/// process that has it looks every other name up where it always is. Both objects are gone when
/// this is dropped and no process has the table any more.
pub(super) struct Names {
    table: OwnedHandle,
    _pipe: OwnedHandle,
}

impl Names {
    /// Makes the table and its entry. Output: the table, or the Windows error code.
    pub(super) fn new() -> Result<Self, u32> {
        let table = made(TABLE_LIST, None, |made, of| {
            // SAFETY: the attributes and the answer outlive the call.
            unsafe { NtCreateDirectoryObject(made, TABLE_ALL, of) }
        })?;
        let units: Vec<u16> = OWN_PIPES.encode_utf16().collect();
        let target = counted(&units);
        let pipe = made(NAME_LIST, Some((&table, "pipe")), |made, of| {
            // SAFETY: the attributes, the target and the answer outlive the call.
            unsafe { NtCreateSymbolicLinkObject(made, NAME_ALL, of, &target) }
        })?;
        Ok(Self { table, _pipe: pipe })
    }

    /// Gives one process this table, for all names it looks up from now on. Input: the process,
    /// open for setting its information. Output: Ok, or the Windows error code.
    pub(super) fn give(&self, process: &OwnedHandle) -> Result<(), u32> {
        if failing("nameless") {
            return Ok(());
        }
        let table = self.table.as_raw_handle();
        // SAFETY: both handles are live, and the value is one handle, as the class asks.
        let status = unsafe {
            NtSetInformationProcess(
                process.as_raw_handle(),
                PROCESS_DEVICE_MAP,
                (&raw const table).cast(),
                size_of::<HANDLE>() as u32,
            )
        };
        done(status)
    }
}

/// Makes one kernel object. Inputs: its access list, the table it is named in with its name, and
/// the call that makes it. Output: the object, or the Windows error code.
fn made(
    list: &str,
    place: Option<(&OwnedHandle, &str)>,
    call: impl FnOnce(*mut HANDLE, *const OBJECT_ATTRIBUTES) -> NTSTATUS,
) -> Result<OwnedHandle, u32> {
    let list = List::new(list)?;
    let units: Vec<u16> = place
        .map(|(_, name)| name.encode_utf16().collect())
        .unwrap_or_default();
    let name = counted(&units);
    let of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: place.map_or(null_mut(), |(table, _)| table.as_raw_handle()),
        ObjectName: if place.is_some() { &name } else { null() },
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: list.0.cast(),
        SecurityQualityOfService: null(),
    };
    let mut object: HANDLE = null_mut();
    done(call(&mut object, &of))?;
    assert!(!object.is_null());
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(object) })
}

/// A text as the kernel takes it: counted, with no zero at its end. It points into `units` and must
/// not outlive them.
fn counted(units: &[u16]) -> UNICODE_STRING {
    let bytes = u16::try_from(size_of_val(units)).expect("a short text");
    UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_ptr().cast_mut(),
    }
}

fn done(status: NTSTATUS) -> Result<(), u32> {
    if status < 0 {
        // SAFETY: the call takes a plain value.
        return Err(unsafe { RtlNtStatusToDosError(status) });
    }
    Ok(())
}

/// An access list Windows made from its text, freed when dropped.
struct List(*mut c_void);

impl List {
    fn new(text: &str) -> Result<Self, u32> {
        let mut list: *mut c_void = null_mut();
        // SAFETY: the text ends in a zero and `list` outlives the call.
        let read = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(text).as_ptr(),
                SDDL_REVISION_1,
                &mut list,
                null_mut(),
            )
        };
        if read == 0 {
            return Err(last_error());
        }
        Ok(Self(list))
    }
}

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: Windows allocated the list for this value alone.
        unsafe { LocalFree(self.0) };
    }
}
