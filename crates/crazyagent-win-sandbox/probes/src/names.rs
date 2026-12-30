use crate::case::text;
use crate::sys::{Handle, last, wide};
use std::ffi::c_void;
use std::path::Path;
use std::time::Duration;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DefineDosDeviceW,
};
use windows_sys::Win32::System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus};
use windows_sys::Win32::System::JobObjects::{
    JOBOBJECT_ASSOCIATE_COMPLETION_PORT, JobObjectAssociateCompletionPortInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::JOB_OBJECT_MSG_NEW_PROCESS;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithLogonW, INFINITE,
    LOGON_NETCREDENTIALS_ONLY, OpenProcess, PROCESS_INFORMATION, PROCESS_SET_INFORMATION,
    STARTUPINFOW,
};

/// The process information class that gives a process its own table of device names.
const PROCESS_DEVICE_MAP: u32 = 23;
const DIRECTORY_ALL: u32 = 0x000F_000F;
const LINK_ALL: u32 = 0x000F_0001;
const IGNORE_CASE: u32 = 0x40;
/// Where Windows puts a container's own pipes.
const OWN_PIPES: &str = r"\Device\NamedPipe\LOCAL";
/// Everything for the user and the system, looking up for every container.
const LIST: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x20003;;;AC)";

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateDirectoryObject(made: *mut HANDLE, access: u32, of: *const OBJECT_ATTRIBUTES)
    -> i32;
    fn NtCreateSymbolicLinkObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
        target: *const UNICODE_STRING,
    ) -> i32;
    fn NtSetInformationProcess(process: HANDLE, class: u32, value: *const c_void, size: u32)
    -> i32;
}

/// A table of device names with one entry of its own: `pipe` leads to the container's pipes.
/// Every other name is looked up where it always is.
pub struct Names {
    table: Handle,
    _link: Handle,
}

// SAFETY: both handles are kernel objects of this process that any thread may use; nothing else is
// held.
unsafe impl Send for Names {}

fn string(units: &mut [u16]) -> UNICODE_STRING {
    let bytes = size_of_val(units) as u16;
    UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_mut_ptr(),
    }
}

impl Names {
    pub fn new() -> Result<Self, String> {
        let mut list: *mut c_void = std::ptr::null_mut();
        // SAFETY: the text is zero-terminated and the answer outlives the call.
        let read = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(LIST).as_ptr(),
                SDDL_REVISION_1,
                &mut list,
                std::ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(format!("list=error-{}", last()));
        }
        let mut of = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            SecurityDescriptor: list.cast(),
            Attributes: IGNORE_CASE,
            ..Default::default()
        };
        let (mut table, mut link): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut name: Vec<u16> = "pipe".encode_utf16().collect();
        let mut target: Vec<u16> = OWN_PIPES.encode_utf16().collect();
        let (name, target) = (string(&mut name), string(&mut target));
        // SAFETY: every structure, text and answer outlives both calls, and the list Windows
        // allocated is freed once, after its last use.
        let (first, second) = unsafe {
            let first = NtCreateDirectoryObject(&mut table, DIRECTORY_ALL, &of);
            of.RootDirectory = table;
            of.ObjectName = &raw const name;
            let second = if first < 0 {
                first
            } else {
                NtCreateSymbolicLinkObject(&mut link, LINK_ALL, &of, &target)
            };
            LocalFree(list);
            (first, second)
        };
        let (table, link) = (Handle(table), Handle(link));
        if first < 0 || second < 0 {
            return Err(format!("table=0x{first:08X} link=0x{second:08X}"));
        }
        Ok(Self { table, _link: link })
    }

    /// Gives one process this table. Output: the status Windows answered, 0 when done.
    pub fn give(&self, process: HANDLE) -> i32 {
        let table = self.table.0;
        // SAFETY: the process and the table are live; the value is one handle, as the class asks.
        unsafe {
            NtSetInformationProcess(
                process,
                PROCESS_DEVICE_MAP,
                (&raw const table).cast(),
                size_of::<HANDLE>() as u32,
            )
        }
    }
}

/// Gives the table to every process that starts in the job from now on, as soon as Windows
/// tells of it; the process already runs by then.
pub fn give_to_each(names: Names, job: &Handle) -> Result<(), String> {
    // SAFETY: no file and no earlier port are named, which asks for a new port.
    let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
    if port.is_null() {
        return Err(format!("port=error-{}", last()));
    }
    let told = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: std::ptr::null_mut(),
        CompletionPort: port,
    };
    // SAFETY: the job and the port are live and the structure has the size passed.
    let set = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectAssociateCompletionPortInformation,
            (&raw const told).cast(),
            size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
        )
    };
    if set == 0 {
        return Err(format!("tell=error-{}", last()));
    }
    let port = port as usize;
    std::thread::spawn(move || {
        loop {
            let (mut message, mut key, mut number) = (0u32, 0usize, std::ptr::null_mut());
            // SAFETY: the port lives as long as this program and every answer outlives the call.
            let got = unsafe {
                let port = port as HANDLE;
                GetQueuedCompletionStatus(port, &mut message, &mut key, &mut number, INFINITE)
            };
            if got == 0 {
                return;
            }
            if message == JOB_OBJECT_MSG_NEW_PROCESS {
                // SAFETY: for this message the third answer is a process number, not a pointer.
                let process = Handle(unsafe {
                    OpenProcess(PROCESS_SET_INFORMATION, 0, number as usize as u32)
                });
                if !process.0.is_null() {
                    names.give(process.0);
                }
            }
        }
    });
    Ok(())
}

/// Leads `pipe` to the container's pipes for every program of the calling process's logon, and
/// for no other. Only a process started by [`in_own_logon`] may call this.
pub fn lead_pipes() -> Result<(), String> {
    let (name, target) = (wide("pipe"), wide(OWN_PIPES));
    let how = DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM;
    // SAFETY: both texts are zero-terminated and outlive the call.
    if unsafe { DefineDosDeviceW(how, name.as_ptr(), target.as_ptr()) } == 0 {
        return Err(format!("name=error-{}", last()));
    }
    Ok(())
}

/// Starts this program again in a logon of its own that is still the same user on this
/// computer, with these variables, and waits for it. Output: how that went.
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
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr().cast(),
            wide(&text(folder)).as_ptr(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return format!("own-logon=error-{}", last());
    }
    let (process, _thread) = (Handle(made.hProcess), Handle(made.hThread));
    if crate::sys::wait(process.0, limit) {
        return "own-logon=ended".into();
    }
    crate::sys::end(&process);
    "own-logon=stopped-at-limit".into()
}
