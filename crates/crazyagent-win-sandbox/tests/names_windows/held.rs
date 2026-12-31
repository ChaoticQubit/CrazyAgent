use super::agent_windows::user_folder;
use super::starts::{Cell, command, counted};
use super::{HANDLE, OwnedHandle, null_mut, show, wide};
use std::ffi::c_void;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::process::Stdio;
use std::time::Instant;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{
    CloseHandle, DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, EXCEPTION_BREAKPOINT, LocalFree,
    NTSTATUS, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenIsAppContainer};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CREATE_PROCESS_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT,
    EXIT_PROCESS_DEBUG_EVENT, LOAD_DLL_DEBUG_EVENT, WaitForDebugEventEx,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, DEBUG_PROCESS, OpenProcessToken};

/// The helper from before the table, which gives no process its pipe names.
const BEFORE: &str = "CRAZYAGENT_TEST_HELPER";
/// The longest one cell may be silent, in milliseconds.
const SILENCE: u32 = 60_000;
const LIST: &str = "D:(A;;GA;;;OW)(A;;0x20003;;;AC)";
const DIRECTORY_ALL: u32 = 0x000F_000F;
const LINK_ALL: u32 = 0x000F_0001;
const IGNORE_CASE: u32 = 0x40;
const PROCESS_DEVICE_MAP: i32 = 23;

#[link(name = "ntdll")]
unsafe extern "system" {
    pub fn NtCreateDirectoryObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
    ) -> NTSTATUS;
    pub fn NtCreateSymbolicLinkObject(
        made: *mut HANDLE,
        access: u32,
        of: *const OBJECT_ATTRIBUTES,
        target: *const UNICODE_STRING,
    ) -> NTSTATUS;
    pub fn NtSetInformationProcess(
        process: HANDLE,
        class: i32,
        value: *const c_void,
        size: u32,
    ) -> NTSTATUS;
}

/// A text as the kernel takes it, which must not outlive `units`.
pub fn counted_text(units: &[u16]) -> UNICODE_STRING {
    let bytes = size_of_val(units) as u16;
    UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_ptr().cast_mut(),
    }
}

/// This row's own table of names, in which `pipe` leads to `target`. Output: the table and its
/// entry, or the status Windows gave.
pub fn own_table(target: &str) -> Result<(OwnedHandle, OwnedHandle), NTSTATUS> {
    let mut list: *mut c_void = null_mut();
    // SAFETY: the text ends in a zero and the answer outlives the call.
    let read = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(LIST).as_ptr(),
            SDDL_REVISION_1,
            &mut list,
            null_mut(),
        )
    };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    let [name, target] = ["pipe", target].map(|text| text.encode_utf16().collect::<Vec<u16>>());
    let (name, target) = (counted_text(&name), counted_text(&target));
    let mut of = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        SecurityDescriptor: list.cast(),
        Attributes: IGNORE_CASE,
        ..Default::default()
    };
    let (mut table, mut link): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: every structure, text and answer outlives both calls; each new handle is owned here
    // alone, and the list is freed once.
    unsafe {
        let first = NtCreateDirectoryObject(&mut table, DIRECTORY_ALL, &of);
        if first < 0 {
            LocalFree(list);
            return Err(first);
        }
        let table = OwnedHandle::from_raw_handle(table);
        of.RootDirectory = table.as_raw_handle();
        of.ObjectName = &raw const name;
        let second = NtCreateSymbolicLinkObject(&mut link, LINK_ALL, &of, &target);
        LocalFree(list);
        if second < 0 {
            return Err(second);
        }
        Ok((table, OwnedHandle::from_raw_handle(link)))
    }
}

pub fn give(process: HANDLE, table: &OwnedHandle) -> NTSTATUS {
    let table = table.as_raw_handle();
    // SAFETY: both handles are live and the value is one handle, as the class asks.
    unsafe {
        NtSetInformationProcess(
            process,
            PROCESS_DEVICE_MAP,
            (&raw const table).cast(),
            size_of::<HANDLE>() as u32,
        )
    }
}

fn boxed(process: HANDLE) -> bool {
    let (mut token, mut answer, mut size) = (null_mut(), 0_u32, 0);
    // SAFETY: the process is live and stopped, and every answer outlives its call; the token is
    // closed once.
    unsafe {
        assert_ne!(OpenProcessToken(process, TOKEN_QUERY, &mut token), 0);
        let read = GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&raw mut answer).cast(),
            size_of::<u32>() as u32,
            &mut size,
        );
        CloseHandle(token);
        assert_ne!(read, 0);
    }
    answer != 0
}

/// Who gets the table while Windows holds a new process still.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Gives {
    Nobody,
    TheAgentOnly,
    Everyone,
}

/// Runs one cell with the helper from before the table, as the debugger of the whole box. Windows
/// stops each new process before its first step and waits for this row. Output: both outputs, how
/// often the table was not taken, and the milliseconds it took.
fn debugged(mut line: std::process::Command, gives: Gives) -> (String, String, usize, u128) {
    let (table, _entry) = own_table(r"\Device\NamedPipe\LOCAL").unwrap();
    let began = Instant::now();
    let mut helper = line
        .env("_NO_DEBUG_HEAP", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(DEBUG_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let (mut output, mut errors) = (helper.stdout.take().unwrap(), helper.stderr.take().unwrap());
    let reads = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let hears = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        errors.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let (mut alive, mut given, mut failed) = (0_usize, 0_usize, 0_usize);
    loop {
        let mut event = DEBUG_EVENT::default();
        // SAFETY: the event outlives the call.
        let came = unsafe { WaitForDebugEventEx(&mut event, SILENCE) };
        assert_ne!(
            came,
            0,
            "nothing happened: {}",
            std::io::Error::last_os_error()
        );
        let mut answer = DBG_CONTINUE;
        // SAFETY: the code says which part of the event Windows wrote; the files it hands over are
        // closed once, the process's handle belongs to Windows.
        unsafe {
            match event.dwDebugEventCode {
                CREATE_PROCESS_DEBUG_EVENT => {
                    let new = event.u.CreateProcessInfo;
                    alive += 1;
                    let wanted = match gives {
                        Gives::Nobody => false,
                        Gives::TheAgentOnly => given == 0,
                        Gives::Everyone => true,
                    };
                    if wanted && boxed(new.hProcess) {
                        given += 1;
                        failed += usize::from(give(new.hProcess, &table) < 0);
                    }
                    if !new.hFile.is_null() {
                        CloseHandle(new.hFile);
                    }
                }
                LOAD_DLL_DEBUG_EVENT => {
                    let file = event.u.LoadDll.hFile;
                    if !file.is_null() {
                        CloseHandle(file);
                    }
                }
                EXCEPTION_DEBUG_EVENT => {
                    let code = event.u.Exception.ExceptionRecord.ExceptionCode;
                    if code != EXCEPTION_BREAKPOINT {
                        answer = DBG_EXCEPTION_NOT_HANDLED;
                    }
                }
                EXIT_PROCESS_DEBUG_EVENT => alive -= 1,
                _ => {}
            }
            ContinueDebugEvent(event.dwProcessId, event.dwThreadId, answer);
        }
        if alive == 0 {
            break;
        }
    }
    let ended = helper.wait().unwrap();
    let took = began.elapsed().as_millis();
    show(&format!(
        "HELD {gives:?}: {ended:?}, the table given to {given} processes"
    ));
    (reads.join().unwrap(), hears.join().unwrap(), failed, took)
}

/// Prints how the same starts go when no process gets the table, when the agent's alone gets it, and
/// when Windows holds every process of the box for a debugger that gives it the table before the
/// first step.
#[test]
#[ignore = "a measurement"]
fn a_box_held_by_a_debugger_is_measured() {
    assert!(
        std::env::var_os(BEFORE).is_some(),
        "{BEFORE} names no helper"
    );
    let top = user_folder();
    let agent = super::agent("held", top.path());
    let few = |gives, program, depth, count, at_once| {
        let cell = Cell {
            program,
            way: "plain",
            depth,
            count,
            at_once,
        };
        let mut line = command(&agent, &cell);
        if gives != Gives::Everyone {
            line.env("CRAZYAGENT_TEST_PATIENCE", "0");
        }
        let (output, errors, failed, took) = debugged(line, gives);
        let name = format!("held, table to {gives:?}, {program} {depth} below, {at_once} at once");
        let counts = counted(&name, &output, &errors, took);
        show(&format!("HELD {name}: table not taken by {failed}"));
        counts
    };
    for gives in [Gives::Nobody, Gives::TheAgentOnly] {
        let counts = few(gives, "first", 0, 100, 1);
        assert_eq!((counts.first, counts.refused), (100, 100), "{gives:?}");
    }
    let mut whole = 0;
    for (program, count) in [
        ("first", 1000),
        ("node", 100),
        ("python", 100),
        ("deno", 100),
    ] {
        for (depth, at_once) in [(0, 1), (2, 8)] {
            let counts = few(Gives::Everyone, program, depth, count, at_once);
            whole += counts.refused + counts.hung + counts.failed;
        }
    }
    show(&format!(
        "HELD refused, hung or failed with the table to everyone: {whole}"
    ));
}
