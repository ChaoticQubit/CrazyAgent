use super::job::Job;
use super::launch::{self, Screen};
use super::{BoundaryError, Words, last_error, wide, windows};
use crate::request::{PIPE_FLAG, Request};
use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::time::Duration;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{
    HANDLE, INVALID_HANDLE_VALUE, LocalFree, NTSTATUS, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError,
    UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, QueryDosDeviceW,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};

/// The name every program looks a pipe up below, for the logon of the process that makes it.
const NAME: &str = r"\??\pipe";
/// Where Windows keeps a container's own pipes, the only ones a program in a box may make.
const OWN_PIPES: &str = r"\Device\NamedPipe\LOCAL";
/// Everything for this user, the system and administrators; a box follows the name and may not
/// change it.
const WHO: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x20001;;;AC)";
/// Every right on such a name.
const ALL: u32 = 0x000F_0001;
/// The longest the check in the box may take. A whole start takes at most half of it on a computer
/// whose every processor is busy.
const LONGEST: Duration = Duration::from_secs(10);
const LEAD: &str = "lead the agent's pipes into its box";
const MISSING: &str = "this version of Windows lacks a call that agents need for their pipes. \
                       Update CrazyAgent.";
const ELSEWHERE: &str = "the agent's pipes do not lead into its box.";
const NO_PIPES: &str = "programs in the agent's box cannot make a pipe on this computer, so Node \
                        and Python would hang.";

/// The call that makes a name, which Windows has but does not document.
type Make = unsafe extern "system" fn(
    *mut HANDLE,
    u32,
    *const OBJECT_ATTRIBUTES,
    *const UNICODE_STRING,
) -> NTSTATUS;

/// The name `pipe` of this process's logon, which leads to the container's own pipes for as long as
/// this is kept.
pub(super) struct PipeName {
    _link: OwnedHandle,
}

/// Leads `pipe` into the box for this process's logon and every program in it, then reads it back
/// and makes a pipe by it. Only the second helper calls this, in a logon that is not the user's own:
/// there it would take the pipes from his other programs. Output: the name, or the refusal.
pub(super) fn led_into_the_box() -> Result<PipeName, BoundaryError> {
    let make = found().ok_or(BoundaryError::Refused(MISSING))?;
    let link = made(make).map_err(windows(LEAD))?;
    if leads_to().map_err(windows(LEAD))? != OWN_PIPES {
        return Err(BoundaryError::Refused(ELSEWHERE));
    }
    makes_a_pipe().map_err(windows("make a pipe for the agent"))?;
    Ok(PipeName { _link: link })
}

/// Has this helper's own program make a pipe by a plain name in the box, before the agent runs.
/// Inputs: the container and capability SIDs and the agent's job. Output: Ok, or the refusal when it
/// cannot, or not in time.
pub(super) fn checked_in_the_box(
    container: &Words,
    capabilities: &[Words],
    job: &Job,
) -> Result<(), BoundaryError> {
    let step = "start the pipe check in the agent's box";
    let program = std::env::current_exe().map_err(|error| BoundaryError::Windows {
        step,
        code: error.raw_os_error().map_or(0, |code| code.cast_unsigned()),
    })?;
    let program = program.into_os_string().into_string().map_err(|_| {
        BoundaryError::Refused("the path of the agent's helper is not Unicode text")
    })?;
    let check = Request::of_our_own(program, PIPE_FLAG);
    let running =
        launch::begin(&check, container, capabilities, job, Screen::Nothing).map_err(|error| {
            match error {
                BoundaryError::Windows { code, .. } => windows(step)(code),
                other => other,
            }
        })?;
    match launch::ended_within(&running, LONGEST)? {
        Some(0) => Ok(()),
        _ => Err(BoundaryError::Refused(NO_PIPES)),
    }
}

/// Makes one pipe by a plain name, as Node and Python do, and closes it. Output: Ok, or the Windows
/// error code.
pub fn makes_a_pipe() -> Result<(), u32> {
    let name = wide(&format!(
        r"\\.\pipe\crazyagent-check-{}",
        std::process::id()
    ));
    // SAFETY: the name ends in a zero and outlives the call; no security means Windows' own.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            0,
            0,
            std::ptr::null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    // SAFETY: the pipe is new and nothing else owns it.
    drop(unsafe { OwnedHandle::from_raw_handle(pipe) });
    Ok(())
}

/// Looks the undocumented call up while the helper runs, so the helper starts, and refuses with a
/// reason, on a Windows that lacks it.
fn found() -> Option<Make> {
    // SAFETY: the name ends in a zero; every process has this library and never unloads it.
    let library = unsafe { GetModuleHandleW(wide("ntdll.dll").as_ptr()) };
    if library.is_null() {
        return None;
    }
    // SAFETY: the library is loaded and the name ends in a zero.
    let call = unsafe { GetProcAddress(library, c"NtCreateSymbolicLinkObject".as_ptr().cast()) }?;
    // SAFETY: the call has this shape: a handle to write, rights, attributes and the target's text.
    Some(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Make>(call) })
}

fn made(make: Make) -> Result<OwnedHandle, u32> {
    let who = List::new(WHO)?;
    let (name, target) = (Text::new(NAME), Text::new(OWN_PIPES));
    let (name, target) = (name.told(), target.told());
    let of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        ObjectName: &raw const name,
        SecurityDescriptor: who.0.cast(),
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut link: HANDLE = std::ptr::null_mut();
    // SAFETY: the attributes, both texts, the list and `link` outlive the call.
    let status = unsafe { make(&mut link, ALL, &of, &target) };
    if status < 0 {
        // SAFETY: the call takes a plain value.
        return Err(unsafe { RtlNtStatusToDosError(status) });
    }
    assert!(!link.is_null());
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(link) })
}

/// What `pipe` leads to for this process. Output: the newest target, or the Windows error code.
fn leads_to() -> Result<String, u32> {
    let mut target = [0_u16; 512];
    // SAFETY: the name ends in a zero and the buffer holds the length passed.
    let read = unsafe {
        QueryDosDeviceW(
            wide("pipe").as_ptr(),
            target.as_mut_ptr(),
            target.len() as u32,
        )
    };
    if read == 0 {
        return Err(last_error());
    }
    let newest = target.split(|unit| *unit == 0).next().unwrap_or_default();
    Ok(String::from_utf16_lossy(newest))
}

/// A text as the kernel takes it: counted, with no zero at its end.
struct Text(Vec<u16>);

impl Text {
    fn new(text: &str) -> Self {
        Self(text.encode_utf16().collect())
    }

    /// The counted form, which points into this text and must not outlive it.
    fn told(&self) -> UNICODE_STRING {
        let bytes = u16::try_from(size_of_val(self.0.as_slice())).expect("a short text");
        UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: self.0.as_ptr().cast_mut(),
        }
    }
}

/// An access list Windows made from its text, freed when dropped.
struct List(*mut c_void);

impl List {
    fn new(text: &str) -> Result<Self, u32> {
        let mut list: *mut c_void = std::ptr::null_mut();
        // SAFETY: the text ends in a zero and `list` outlives the call.
        let read = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(text).as_ptr(),
                SDDL_REVISION_1,
                &mut list,
                std::ptr::null_mut(),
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
