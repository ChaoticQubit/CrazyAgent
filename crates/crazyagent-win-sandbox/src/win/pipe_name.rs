use super::job::Job;
use super::launch::{self, Screen};
use super::{BoundaryError, Words, failing, last_error, wide, windows};
use crate::request::{PIPE_FLAG, Request};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::time::Duration;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};

/// The longest the check in the box may take.
const LONGEST: Duration = Duration::from_secs(10);
const NO_PIPES: &str = "programs in the agent's box cannot make a pipe on this computer, so Node \
                        and Python would hang.";
const TOO_LATE: &str = "a program in the agent's box did not make a pipe within 10 seconds, so Node \
                        and Python could hang. Try again when the computer is less busy.";

/// Has this helper's own program make a pipe by a plain name in the box, before the agent runs.
/// Inputs: the container and capability SIDs and the agent's job. Output: Ok, or the refusal when it
/// cannot, or not in time; the program is ended with the job then.
pub(super) fn checked_in_the_box(
    container: &Words,
    capabilities: &[Words],
    job: &Job,
) -> Result<(), BoundaryError> {
    let step = "start the pipe check in the agent's box";
    let program = std::env::current_exe().map_err(|error| BoundaryError::Windows {
        step,
        code: error.raw_os_error().map_or(0, i32::cast_unsigned),
    })?;
    let program = program.into_os_string().into_string().map_err(|_| {
        BoundaryError::Refused("the path of the agent's helper is not Unicode text")
    })?;
    let check = Request {
        profile: PathBuf::new(),
        terminal: None,
        pipes_checked: true,
        program,
        args: vec![PIPE_FLAG.into()],
    };
    let running =
        launch::begin(&check, container, capabilities, job, Screen::Nothing).map_err(|error| {
            match error {
                BoundaryError::Windows { code, .. } => windows(step)(code),
                other => other,
            }
        })?;
    match launch::ended_within(&running, LONGEST)? {
        Some(0) => Ok(()),
        Some(_) => Err(BoundaryError::Refused(NO_PIPES)),
        None => Err(BoundaryError::Refused(TOO_LATE)),
    }
}

/// Makes one pipe by a plain name, as Node and Python do, and closes it. The name is random, so that
/// no other program in the same box can have taken it. Output: Ok, or the Windows error code.
pub fn makes_a_pipe() -> Result<(), u32> {
    if failing("stuck") {
        std::thread::sleep(LONGEST * 3);
    }
    let name = wide(&format!(
        r"\\.\pipe\crazyagent-check-{:016x}",
        RandomState::new().build_hasher().finish()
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
