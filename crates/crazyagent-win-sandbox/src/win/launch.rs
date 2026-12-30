use super::job::Job;
use super::{BoundaryError, Words, last_error, wide, windows};
use crate::quote::command_line;
use crate::request::Request;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
use windows_sys::Win32::System::Console::HPCON;
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DETACHED_PROCESS,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

const STANDARD_HANDLES: usize = 3;
const RESUME_FAILED: u32 = u32::MAX;
/// A program on pipes gets a hidden console of its own, never the helper's, whose host runs as
/// the user outside the container. What it starts shares that console, so no window opens.
const PIPE_CONSOLE: u32 = CREATE_NO_WINDOW;

/// A started process and its first thread.
pub(super) struct Child {
    pub(super) process: OwnedHandle,
    pub(super) thread: OwnedHandle,
}

/// What a program's input and output are: the helper's own pipes, a live pseudo console, with which
/// it gets none of the helper's handles, or nothing at all, not even a console.
#[derive(Clone, Copy)]
pub(super) enum Screen {
    Pipes,
    Terminal(HPCON),
    Nothing,
}

/// Starts the program on the helper's own pipes and waits for it to exit. Inputs and output:
/// as [`begin`] takes, and the exit code, or why it did not start.
pub(super) fn start(
    request: &Request,
    container: &Words,
    capabilities: &[Words],
    job: &Job,
) -> Result<u32, BoundaryError> {
    finish(&begin(
        request,
        container,
        capabilities,
        job,
        Screen::Pipes,
    )?)
}

/// Starts the program suspended in the container with its capabilities and its screen, then lets it
/// run in the job ([`let_run`]). Inputs: the request, the container and capability SIDs, the job and the screen.
/// Output: the running program, or why it did not start.
pub(super) fn begin(
    request: &Request,
    container: &Words,
    capabilities: &[Words],
    job: &Job,
    screen: Screen,
) -> Result<OwnedHandle, BoundaryError> {
    let program = wide(&request.program);
    let args: Vec<Vec<u16>> = request
        .args
        .iter()
        .map(|arg| arg.encode_wide().collect())
        .collect();
    let mut line = command_line(&program[..program.len() - 1], &args)
        .map_err(|error| BoundaryError::Refused(error.reason()))?;
    line.push(0);
    let child = spawn_suspended(&program, &mut line, container, capabilities, screen)
        .map_err(windows("start the agent"))?;
    let_run(child, job)
}

/// Puts a suspended program in the job, then resumes it, so nothing of it ever runs outside. One
/// that cannot join the job or resume is terminated before it runs. Inputs: the program and the
/// job. Output: the running program, or the failed step.
pub(super) fn let_run(child: Child, job: &Job) -> Result<OwnedHandle, BoundaryError> {
    if let Err(code) = job.assign(&child.process) {
        terminate(&child.process);
        return Err(BoundaryError::Windows {
            step: "put the agent in its job",
            code,
        });
    }
    if let Err(code) = resume(&child.thread) {
        terminate(&child.process);
        return Err(BoundaryError::Windows {
            step: "resume the agent",
            code,
        });
    }
    Ok(child.process)
}

/// Waits for a started program. Input: the program. Output: its exit code, or the failed step.
pub(super) fn finish(process: &OwnedHandle) -> Result<u32, BoundaryError> {
    wait(process).map_err(windows("wait for the agent"))?;
    exit_code(process).map_err(windows("read the agent's exit code"))
}

/// Waits for a started program, but no longer than `limit`. Output: its exit code, none when it still
/// runs, or the failed step.
pub(super) fn ended_within(
    process: &OwnedHandle,
    limit: Duration,
) -> Result<Option<u32>, BoundaryError> {
    let limit = u32::try_from(limit.as_millis()).expect("a short wait");
    assert_ne!(limit, INFINITE);
    // SAFETY: the process handle is live.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), limit) } {
        WAIT_OBJECT_0 => finish(process).map(Some),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(windows("wait for the agent")(last_error())),
    }
}

/// Makes sure no child of the helper, not even a console's host, inherits one of its standard
/// handles. Output: Ok, or the Windows error code.
pub(super) fn keep_standard_handles() -> Result<(), u32> {
    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: the handle is a live standard handle of this process.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(last_error());
        }
    }
    Ok(())
}

/// The helper's own standard handles, marked for a child to receive them. Output: each, or none for
/// one the helper does not have.
pub(super) fn standard_handles() -> [Option<RawHandle>; STANDARD_HANDLES] {
    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    handles.map(|handle| {
        let present = !handle.is_null() && handle != INVALID_HANDLE_VALUE;
        (present && inheritable(handle).is_ok()).then_some(handle)
    })
}

/// Marks one of the helper's own standard handles inheritable so the child can receive it
/// through the handle list. Relies on `handle` being a live standard handle of this process.
fn inheritable(handle: HANDLE) -> Result<(), u32> {
    let set = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    if set == 0 {
        return Err(last_error());
    }
    Ok(())
}

/// A process attribute list, deleted when dropped. Its buffer never moves once initialized.
struct AttributeList {
    buffer: Vec<usize>,
}

impl AttributeList {
    /// Initializes a list with room for `count` attributes. Relies on the first call only
    /// reporting the size, and on the buffer holding at least that many bytes, pointer aligned.
    fn new(count: u32) -> Result<Self, u32> {
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
        if size == 0 {
            return Err(last_error());
        }
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let initialized = unsafe {
            InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), count, 0, &mut size)
        };
        if initialized == 0 {
            return Err(last_error());
        }
        Ok(Self { buffer })
    }
}

impl Drop for AttributeList {
    /// Deletes the list. Relies on it having been initialized and on no process creation using
    /// it any more.
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.buffer.as_mut_ptr().cast()) };
    }
}

/// Creates the child suspended in the AppContainer. Relies on: `program` and `line` being
/// NUL-terminated UTF-16 (the line writable, as `CreateProcessW` may change it); the container
/// and capability SIDs, the capability array, the security capabilities and the handle array
/// being declared before the attribute list, so they stay alive and unmoved until it is
/// deleted; the handle list naming only live, inheritable, distinct handles; and a terminal's
/// console being open. On a terminal the standard handles are named as empty, so the program and
/// what it starts take the console's.
fn spawn_suspended(
    program: &[u16],
    line: &mut [u16],
    container: &Words,
    capabilities: &[Words],
    screen: Screen,
) -> Result<Child, u32> {
    assert_eq!(program.last(), Some(&0));
    assert_eq!(line.last(), Some(&0));
    let mut entries: Vec<SID_AND_ATTRIBUTES> = capabilities
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.words.as_ptr().cast_mut().cast(),
            Attributes: SE_GROUP_ENABLED as u32,
        })
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: container.words.as_ptr().cast_mut().cast(),
        Capabilities: if entries.is_empty() {
            std::ptr::null_mut()
        } else {
            entries.as_mut_ptr()
        },
        CapabilityCount: entries.len() as u32,
        Reserved: 0,
    };
    let standard = match screen {
        Screen::Pipes => standard_handles(),
        Screen::Terminal(_) | Screen::Nothing => [None; STANDARD_HANDLES],
    };
    let mut inherited: Vec<HANDLE> = Vec::with_capacity(STANDARD_HANDLES);
    for handle in standard.iter().flatten() {
        if !inherited.contains(handle) {
            inherited.push(*handle);
        }
    }
    let handles = u32::from(!inherited.is_empty());
    let terminal = u32::from(matches!(screen, Screen::Terminal(_)));
    let mut list = AttributeList::new(1 + handles + terminal)?;
    let list_pointer = list.buffer.as_mut_ptr().cast();
    let updated = unsafe {
        UpdateProcThreadAttribute(
            list_pointer,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&raw const security).cast(),
            size_of::<SECURITY_CAPABILITIES>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if updated == 0 {
        return Err(last_error());
    }
    if !inherited.is_empty() {
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list_pointer,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherited.as_ptr().cast(),
                inherited.len() * size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if updated == 0 {
            return Err(last_error());
        }
    }
    if let Screen::Terminal(console) = screen {
        assert!(inherited.is_empty());
        // SAFETY: the list has room for this attribute, whose value is the live console itself.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                list_pointer,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as *const core::ffi::c_void,
                size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if updated == 0 {
            return Err(last_error());
        }
    }
    let console = match screen {
        Screen::Pipes => PIPE_CONSOLE,
        Screen::Terminal(_) => 0,
        Screen::Nothing => DETACHED_PROCESS,
    };
    let null: HANDLE = std::ptr::null_mut();
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            lpReserved: null.cast(),
            lpDesktop: null.cast(),
            lpTitle: null.cast(),
            dwX: 0,
            dwY: 0,
            dwXSize: 0,
            dwYSize: 0,
            dwXCountChars: 0,
            dwYCountChars: 0,
            dwFillAttribute: 0,
            dwFlags: STARTF_USESTDHANDLES,
            wShowWindow: 0,
            cbReserved2: 0,
            lpReserved2: null.cast(),
            hStdInput: standard[0].unwrap_or(null),
            hStdOutput: standard[1].unwrap_or(null),
            hStdError: standard[2].unwrap_or(null),
        },
        lpAttributeList: list_pointer,
    };
    let mut info = PROCESS_INFORMATION {
        hProcess: null,
        hThread: null,
        dwProcessId: 0,
        dwThreadId: 0,
    };
    let created = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            i32::from(!inherited.is_empty()),
            CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | console,
            std::ptr::null(),
            std::ptr::null(),
            (&raw const startup).cast(),
            &mut info,
        )
    };
    let error = last_error();
    drop(list);
    if created == 0 {
        return Err(error);
    }
    assert!(!info.hProcess.is_null() && !info.hThread.is_null());
    Ok(unsafe {
        Child {
            process: OwnedHandle::from_raw_handle(info.hProcess),
            thread: OwnedHandle::from_raw_handle(info.hThread),
        }
    })
}

/// Resumes the child's suspended first thread. Relies on `thread` being the live thread handle
/// `CreateProcessW` returned.
fn resume(thread: &OwnedHandle) -> Result<(), u32> {
    if unsafe { ResumeThread(thread.as_raw_handle()) } == RESUME_FAILED {
        return Err(last_error());
    }
    Ok(())
}

/// Ends a child that must not run. Relies on `process` being the live process handle
/// `CreateProcessW` returned; a failure leaves the suspended child to the job or to exit.
fn terminate(process: &OwnedHandle) {
    unsafe { TerminateProcess(process.as_raw_handle(), 1) };
}

/// Waits until the child exits. Relies on `process` being a live process handle.
fn wait(process: &OwnedHandle) -> Result<(), u32> {
    if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
        return Err(last_error());
    }
    Ok(())
}

/// Reads the exited child's exit code. Relies on `process` being a live process handle with
/// query rights.
fn exit_code(process: &OwnedHandle) -> Result<u32, u32> {
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Err(last_error());
    }
    Ok(code)
}
