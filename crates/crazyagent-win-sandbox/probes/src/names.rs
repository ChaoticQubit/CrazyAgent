use crate::case::text;
use crate::sys::{CREATE_NO_WINDOW, Handle, assign, end, job, last, wait, wide};
use std::ffi::c_void;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    PIPE_ACCESS_DUPLEX, QueryDosDeviceW,
};
use windows_sys::Win32::System::Pipes::CreateNamedPipeW;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithLogonW,
    LOGON_NETCREDENTIALS_ONLY, PROCESS_INFORMATION, ResumeThread, STARTUPINFOW,
};

/// Where Windows puts a container's own pipes.
const OWN_PIPES: &str = r"\Device\NamedPipe\LOCAL";

/// Everything for the owner, reading and writing for every container, at the lowest level.
const TO_BOXES: &str = "D:(A;;GA;;;OW)(A;;GRGW;;;AC)S:(ML;;NW;;;LW)";

/// Defines a device name for the calling process's logon only. Output: the code Windows gave.
pub fn define(name: &str, target: &str) -> Result<(), u32> {
    let (name, target) = (wide(name), wide(target));
    let how = DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM;
    // SAFETY: both texts are zero-terminated and outlive the call.
    if unsafe { DefineDosDeviceW(how, name.as_ptr(), target.as_ptr()) } == 0 {
        return Err(last());
    }
    Ok(())
}

/// Takes back the newest definition of a name in the calling process's logon.
pub fn undefine(name: &str) {
    let name = wide(name);
    let how = DDD_REMOVE_DEFINITION | DDD_NO_BROADCAST_SYSTEM;
    // SAFETY: the name is zero-terminated, and no target means the newest definition.
    unsafe { DefineDosDeviceW(how, name.as_ptr(), std::ptr::null()) };
}

/// What a device name leads to for the calling process, or the code Windows gave.
pub fn leads_to(name: &str) -> String {
    let name = wide(name);
    let mut answer = [0u16; 512];
    // SAFETY: the name is zero-terminated and the buffer holds the length passed.
    let length = unsafe { QueryDosDeviceW(name.as_ptr(), answer.as_mut_ptr(), 512) };
    if length == 0 {
        return format!("error-{}", last());
    }
    let end = answer.iter().position(|unit| *unit == 0).unwrap_or(0);
    String::from_utf16_lossy(&answer[..end])
}

/// Leads `pipe` to the container's pipes for the calling process's logon. Only a process
/// started by [`in_own_logon`] may call this.
pub fn lead_pipes() -> Result<(), String> {
    define("pipe", OWN_PIPES).map_err(|code| format!("name=error-{code}"))
}

/// Makes `count` instances of a pipe, with Windows' default access list or, with `to_boxes`, one
/// that also admits every container. Output: the pipes, or the code Windows gave.
pub fn listen(name: &str, count: usize, to_boxes: bool) -> Result<Vec<Handle>, u32> {
    let name = wide(name);
    let mut list: *mut c_void = std::ptr::null_mut();
    // SAFETY: the text is zero-terminated and the answer outlives the call.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(TO_BOXES).as_ptr(),
            SDDL_REVISION_1,
            &mut list,
            std::ptr::null_mut(),
        )
    };
    if read == 0 {
        return Err(last());
    }
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: list.cast(),
        bInheritHandle: 0,
    };
    let security = if to_boxes {
        &raw const security
    } else {
        std::ptr::null()
    };
    let made = (0..count).map(|_| {
        // SAFETY: the name is zero-terminated, and the access list outlives the call.
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                0,
                32,
                512,
                512,
                0,
                security,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            Err(last())
        } else {
            Ok(Handle(pipe))
        }
    });
    let made = made.collect();
    // SAFETY: Windows allocated the list, and nothing uses it after this.
    unsafe { LocalFree(list) };
    made
}

/// Starts this program again in a logon of its own that is still the same user on this
/// computer, with these variables, in a job that ends with the calling process, and waits for
/// it. Output: how that went.
pub fn in_own_logon(args: &[String], variables: &[(String, String)], limit: Duration) -> String {
    let program = std::env::current_exe().expect("this program's path");
    let line = args
        .iter()
        .fold(format!("\"{}\"", text(&program)), |line, arg| {
            format!("{line} \"{arg}\"")
        });
    let mut block: Vec<u16> = variables
        .iter()
        .flat_map(|(name, value)| wide(&format!("{name}={value}")))
        .collect();
    block.push(0);
    let folder = program.parent().unwrap_or(Path::new(r"C:\"));
    let job = match job() {
        Ok(job) => job,
        Err(code) => return format!("job=error-{code}"),
    };
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every text and the block of variables end in zero and outlive the call, the line
    // is writable. The name and the word are used for other computers only and are made up.
    let started = unsafe {
        CreateProcessWithLogonW(
            wide("probe").as_ptr(),
            wide("nowhere.invalid").as_ptr(),
            wide("unused").as_ptr(),
            LOGON_NETCREDENTIALS_ONLY,
            wide(&text(&program)).as_ptr(),
            wide(&line).as_mut_ptr(),
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            block.as_ptr().cast(),
            wide(&text(folder)).as_ptr(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return format!("own-logon=error-{}", last());
    }
    let (process, thread) = (Handle(made.hProcess), Handle(made.hThread));
    if let Err(code) = assign(&job, process.0) {
        end(&process);
        return format!("own-logon-job=error-{code}");
    }
    // SAFETY: the thread is live and was made suspended.
    unsafe { ResumeThread(thread.0) };
    if wait(process.0, limit) {
        "own-logon=ended".into()
    } else {
        "own-logon=stopped-at-limit".into()
    }
}
