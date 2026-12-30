use super::job::Job;
use super::launch::{self, Child};
use super::{BoundaryError, last_error, owner, wide, windows};
use crate::handover::{Handover, carries};
use crate::request::LOGON_FLAG;
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use windows_sys::Win32::Foundation::{ERROR_SERVICE_DISABLED, HANDLE, LUID};
use windows_sys::Win32::Security::{TOKEN_STATISTICS, TokenStatistics};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithLogonW,
    LOGON_NETCREDENTIALS_ONLY, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};

/// Who the box is to other computers: nobody. Windows uses these only there and checks none of
/// them, so the box signs in nowhere as the user.
const NOBODY: [&str; 3] = ["agent", "crazyagent.invalid", "unused"];
const START: &str = "start the agent's helper in a logon of its own";
const SERVICE_OFF: &str = "the Windows service \"Secondary Logon\" is switched off, and agents need \
                           it. Switch it on in Windows' Services, or ask whoever manages this \
                           computer.";
const SAME_LOGON: &str = "the agent's helper did not get a logon of its own.";

/// The number of the logon this process runs in. Output: the number, or the failed step.
pub(super) fn number() -> Result<u64, BoundaryError> {
    let mut statistics = TOKEN_STATISTICS::default();
    owner::own_token(TokenStatistics, &mut statistics)
        .map_err(windows("read the helper's logon"))?;
    let LUID { LowPart, HighPart } = statistics.AuthenticationId;
    Ok(u64::from(HighPart.cast_unsigned()) << 32 | u64::from(LowPart))
}

/// Starts this program again as the second helper, in a new logon that is still the same user on
/// this computer, and waits for it. It has this helper's standard handles and no other one, and is
/// in a job that ends it, and with it the box, when this helper ends. Input: what it is told.
/// Output: its exit code, or why it did not start.
pub(super) fn start(told: &Handover) -> Result<u32, BoundaryError> {
    let program = std::env::current_exe().map_err(|error| BoundaryError::Windows {
        step: "find the agent's helper",
        code: error.raw_os_error().map_or(0, |code| code.cast_unsigned()),
    })?;
    let job = Job::of_the_second_helper()?;
    let child = spawn_suspended(&program, &told.variables()).map_err(|code| match code {
        ERROR_SERVICE_DISABLED => BoundaryError::Refused(SERVICE_OFF),
        code => windows(START)(code),
    })?;
    launch::finish(&launch::let_run(child, &job)?)
}

/// What the first helper told this one, and the folder it named entered. All of it is taken out of
/// this process's variables, so the agent gets the ones the host gave and no others. Output: the
/// handover, or the refusal when this process was not told, runs in the first helper's own logon,
/// or cannot open the folder.
pub(super) fn told() -> Result<Handover, BoundaryError> {
    let variables: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (name, word) in variables.iter().filter(|(name, _)| carries(name)) {
        let blank = "x".repeat(word.encode_wide().count());
        // SAFETY: Windows guards its environment itself, so changing it is always sound there.
        unsafe {
            std::env::set_var(name, blank);
            std::env::remove_var(name);
        }
    }
    let told = Handover::read(variables).map_err(BoundaryError::Refused)?;
    if number()? == told.logon {
        return Err(BoundaryError::Refused(SAME_LOGON));
    }
    std::env::set_current_dir(&told.folder).map_err(|error| BoundaryError::Folder {
        path: told.folder.display().to_string(),
        code: error.raw_os_error().map_or(0, |code| code.cast_unsigned()),
    })?;
    Ok(told)
}

/// This process's variables with `more` after them, as Windows takes them for a new process: each
/// ends in a zero, and one more zero ends them all.
fn block(more: &[(OsString, OsString)]) -> Vec<u16> {
    let mut block = Vec::new();
    let own = std::env::vars_os().filter(|(name, _)| !carries(name));
    for (name, value) in own.chain(more.iter().cloned()) {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Creates the second helper suspended in the new logon, in the folder of its program. Inputs: the
/// program and the variables it gets beside this process's. Output: the child, or the Windows error
/// code.
fn spawn_suspended(program: &Path, more: &[(OsString, OsString)]) -> Result<Child, u32> {
    let [name, domain, word] = NOBODY.map(wide);
    let path: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let mut line: Vec<u16> = [u16::from(b'"')]
        .into_iter()
        .chain(program.as_os_str().encode_wide())
        .chain(wide(&format!("\" {LOGON_FLAG}")))
        .collect();
    let folder = program.parent().expect("a program lies in a folder");
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let block = block(more);
    let null: HANDLE = std::ptr::null_mut();
    let [input, output, error] = launch::standard_handles().map(|handle| handle.unwrap_or(null));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: input,
        hStdOutput: output,
        hStdError: error,
        ..Default::default()
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every text and the block of variables end in zero and outlive the call, the line is
    // writable, and the handles are live ones of this process or null.
    let started = unsafe {
        CreateProcessWithLogonW(
            name.as_ptr(),
            domain.as_ptr(),
            word.as_ptr(),
            LOGON_NETCREDENTIALS_ONLY,
            path.as_ptr(),
            line.as_mut_ptr(),
            CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr().cast(),
            folder.as_ptr(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return Err(last_error());
    }
    assert!(!made.hProcess.is_null() && !made.hThread.is_null());
    // SAFETY: both handles are new and nothing else owns them.
    Ok(unsafe {
        Child {
            process: OwnedHandle::from_raw_handle(made.hProcess),
            thread: OwnedHandle::from_raw_handle(made.hThread),
        }
    })
}
