use super::{BoundaryError, last_error, wide, windows};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{Builder, JoinHandle};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE, LocalFree, NTSTATUS,
    OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, STILL_ACTIVE, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOBOBJECT_ASSOCIATE_COMPLETION_PORT, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JobObjectAssociateCompletionPortInformation, JobObjectBasicProcessIdList,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::SystemServices::JOB_OBJECT_MSG_NEW_PROCESS;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, TerminateProcess,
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
/// The key of the message that ends the watch; Windows' own messages carry 0.
const STOP: usize = 1;
/// As many process numbers as a box can hold, and the two counts before them.
const NUMBERS: usize = 4096 + 2;
const ENDED_EXIT_CODE: u32 = 1;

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
struct Names {
    table: OwnedHandle,
    _pipe: OwnedHandle,
}

impl Names {
    fn new() -> Result<Self, u32> {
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
    fn give(&self, process: &OwnedHandle) -> Result<(), u32> {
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

/// Gives the table of pipe names to every process of one job, from a thread that runs before all
/// others. Dropping it stops the thread; the processes keep the table.
pub(super) struct Watch {
    names: Arc<Names>,
    port: Arc<OwnedHandle>,
    lost: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Makes the table and starts to watch. Input: a job that is still empty. Output: the watch, or
    /// the failed step.
    pub(super) fn over(job: &OwnedHandle) -> Result<Self, BoundaryError> {
        const STEP: &str = "watch the agent's job for new programs";
        let names = Arc::new(Names::new().map_err(windows("make the agent's pipe names"))?);
        let port = Arc::new(told(job).map_err(windows(STEP))?);
        let lost = Arc::new(AtomicBool::new(false));
        let failed = |error: std::io::Error| BoundaryError::Windows {
            step: STEP,
            code: error.raw_os_error().map_or(0, i32::cast_unsigned),
        };
        let watcher = Watcher {
            names: names.clone(),
            port: port.clone(),
            job: job.try_clone().map_err(failed)?,
            lost: lost.clone(),
        };
        let thread = Builder::new()
            .name("pipe-names".into())
            .spawn(move || watcher.run())
            .map_err(failed)?;
        let raw = thread.as_raw_handle();
        let watch = Self {
            names,
            port,
            lost,
            thread: Some(thread),
        };
        // SAFETY: the thread's handle is live until it is joined.
        if unsafe { SetThreadPriority(raw, THREAD_PRIORITY_TIME_CRITICAL) } == 0 {
            return Err(windows(STEP)(last_error()));
        }
        Ok(watch)
    }

    /// Gives the table to a process that does not run yet. Output: Ok, or the Windows error code.
    pub(super) fn give(&self, process: &OwnedHandle) -> Result<(), u32> {
        self.names.give(process)
    }

    /// What turns true when the watch had to end the whole job.
    pub(super) fn lost(&self) -> Arc<AtomicBool> {
        self.lost.clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the port is live and the message carries no memory.
        let sent =
            unsafe { PostQueuedCompletionStatus(self.port.as_raw_handle(), 0, STOP, null()) };
        if let Some(thread) = self.thread.take()
            && sent != 0
        {
            let _ = thread.join();
        }
    }
}

/// Has Windows tell a new port of every process that starts in the job. Output: the port, or the
/// Windows error code.
fn told(job: &OwnedHandle) -> Result<OwnedHandle, u32> {
    // SAFETY: no file and no earlier port are named, which asks for a new port.
    let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) };
    if port.is_null() {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    let port = unsafe { OwnedHandle::from_raw_handle(port) };
    let of = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: null_mut(),
        CompletionPort: port.as_raw_handle(),
    };
    // SAFETY: the job and the port are live and the structure has the size passed.
    let set = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectAssociateCompletionPortInformation,
            (&raw const of).cast(),
            size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
        )
    };
    if set == 0 {
        return Err(last_error());
    }
    Ok(port)
}

/// What the watching thread holds.
struct Watcher {
    names: Arc<Names>,
    port: Arc<OwnedHandle>,
    job: OwnedHandle,
    lost: Arc<AtomicBool>,
}

impl Watcher {
    /// Meets each process Windows tells of, until the watch is dropped. When the port fails, no
    /// later process could be met, so the whole job is ended.
    fn run(self) {
        let mut times = Times::default();
        loop {
            let (mut message, mut key, mut number) = (0, 0, null_mut());
            // SAFETY: the port is live and every answer outlives the call.
            let got = unsafe {
                GetQueuedCompletionStatus(
                    self.port.as_raw_handle(),
                    &mut message,
                    &mut key,
                    &mut number,
                    INFINITE,
                )
            };
            if got == 0 {
                self.end_all("no longer hears of new programs");
                return;
            }
            if key == STOP {
                times.tell();
                return;
            }
            if message == JOB_OBJECT_MSG_NEW_PROCESS {
                let pid = number as usize as u32;
                self.meet(pid);
                times.note(pid);
            }
        }
    }

    /// Gives one reported process the table, or ends it. A process that ended meanwhile, whose
    /// number another program may have by now, is left alone. Input: its number.
    fn meet(&self, pid: u32) {
        let code = match open(pid, PROCESS_SET_INFORMATION) {
            Ok(process) if !self.has(&process) => return,
            Ok(process) => match self.names.give(&process) {
                Ok(()) => return,
                Err(code) => code,
            },
            Err(code) => code,
        };
        self.refuse(pid, code);
    }

    /// Ends a process that has no table and names it on the helper's error output. When it can not
    /// be ended alone, the whole job is ended. Inputs: its number and why it has no table.
    fn refuse(&self, pid: u32, code: u32) {
        match open(pid, PROCESS_TERMINATE) {
            Ok(process) if !self.has(&process) || ending(&process) => return,
            Ok(process) => {
                let program = program_of(&process);
                // SAFETY: the handle is live and was opened for ending the process.
                let ended =
                    unsafe { TerminateProcess(process.as_raw_handle(), ENDED_EXIT_CODE) } != 0;
                if ended {
                    eprintln!(
                        "crazyagent-win-boundary: ended {program} (process {pid}), which could not \
                         be given its pipe names (Windows error {code})"
                    );
                }
                if ended || ending(&process) {
                    return;
                }
            }
            Err(ERROR_INVALID_PARAMETER) => return,
            Err(_) if !self.lists(pid) => return,
            Err(_) => {}
        }
        self.end_all(&format!(
            "could neither give process {pid} its pipe names (Windows error {code}) nor end it"
        ));
    }

    fn end_all(&self, why: &str) {
        eprintln!("crazyagent-win-boundary: ends the agent, as it {why}");
        self.lost.store(true, Ordering::Release);
        // SAFETY: the job's handle is live and carries every right.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), ENDED_EXIT_CODE) };
    }

    /// Whether an open process is in the job.
    fn has(&self, process: &OwnedHandle) -> bool {
        let mut inside = 0;
        // SAFETY: both handles are live and the answer outlives the call.
        let read = unsafe {
            IsProcessInJob(
                process.as_raw_handle(),
                self.job.as_raw_handle(),
                &mut inside,
            )
        };
        read != 0 && inside != 0
    }

    /// Whether the job lists a process that can not be opened. A list Windows does not give counts
    /// as a yes.
    fn lists(&self, pid: u32) -> bool {
        let mut words = vec![0_usize; NUMBERS];
        // SAFETY: the job is live and the buffer is writable for the size passed.
        let read = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                words.as_mut_ptr().cast(),
                size_of_val(words.as_slice()) as u32,
                null_mut(),
            )
        };
        if read == 0 {
            return true;
        }
        // SAFETY: Windows wrote this structure into the aligned buffer.
        let count = unsafe { &*words.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() }
            .NumberOfProcessIdsInList as usize;
        let first = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        words[first / size_of::<usize>()..]
            .iter()
            .take(count)
            .any(|listed| *listed == pid as usize)
    }
}

/// Opens a process for one right and for reading what it is. Output: the process, or the Windows
/// error code.
fn open(pid: u32, right: u32) -> Result<OwnedHandle, u32> {
    // SAFETY: the call takes plain values.
    let process = unsafe { OpenProcess(right | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

/// Whether a process has ended or is about to.
fn ending(process: &OwnedHandle) -> bool {
    let mut code = 0;
    // SAFETY: the handle is live and the answer outlives the call.
    let read = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
    read != 0 && code != STILL_ACTIVE as u32
}

fn program_of(process: &OwnedHandle) -> String {
    let mut path = [0_u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is live and the buffer holds the length passed.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut length,
        )
    };
    if read == 0 {
        return "a program".into();
    }
    String::from_utf16_lossy(&path[..length as usize])
}

/// Test only: when each process was met, told on the error output once the watch ends.
#[cfg(feature = "test-times")]
#[derive(Default)]
struct Times(Vec<(u32, u64)>);

#[cfg(feature = "test-times")]
impl Times {
    fn note(&mut self, pid: u32) {
        let mut now = windows_sys::Win32::Foundation::FILETIME::default();
        // SAFETY: the answer outlives the call.
        unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime(&mut now)
        };
        let now = u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime);
        self.0.push((pid, now));
    }

    fn tell(&self) {
        let lines: String = self
            .0
            .iter()
            .map(|(pid, at)| format!("GIVEN {pid} {at}\n"))
            .collect();
        eprint!("{lines}");
    }
}

#[cfg(not(feature = "test-times"))]
#[derive(Default)]
struct Times(());

#[cfg(not(feature = "test-times"))]
impl Times {
    fn note(&mut self, _pid: u32) {}

    fn tell(&self) {}
}
