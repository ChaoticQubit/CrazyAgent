use super::names::Names;
use super::{BoundaryError, failing, last_error, windows};
use std::collections::HashMap;
use std::io::Write;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, ERROR_PROCESS_ABORTED,
    INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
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
    GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, TerminateProcess, WaitForSingleObject,
};

/// The key of the message that ends the watch; Windows' own messages carry 0.
const STOP: usize = 1;
/// As many process numbers as a box can hold, and the two counts before them.
const NUMBERS: usize = 4096 + 2;
const ENDED_EXIT_CODE: u32 = 1;
/// The longest a process that is ending is waited for, in milliseconds.
const LONGEST_END: u32 = 1_000;
/// How often the processes met are compared with the job's own list: Windows does not promise to
/// tell of every new process.
const EVERY: Duration = Duration::from_millis(100);

/// The longest the watching thread is waited for, in milliseconds: it may be writing to an error output
/// that is full and that nobody reads.
const LONGEST_STOP: u32 = 5_000;

/// How a watch ended: with why it ended the whole job, or with none because it was stopped.
pub(super) type End = OnceLock<Option<String>>;

/// Gives the table of pipe names to every process of one job, from a thread that runs before all
/// others. Dropping it stops the thread; the processes keep the table.
pub(super) struct Watch {
    names: Arc<Names>,
    port: Arc<OwnedHandle>,
    end: Arc<End>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Makes the table and starts to watch. Input: a job that is still empty. Output: the watch, or
    /// the failed step.
    pub(super) fn over(job: &OwnedHandle) -> Result<Self, BoundaryError> {
        const STEP: &str = "watch the agent's job for new programs";
        let names = Arc::new(Names::new().map_err(windows("make the agent's pipe names"))?);
        let port = Arc::new(told(job).map_err(windows(STEP))?);
        let end = Arc::new(End::new());
        let failed = |error: std::io::Error| BoundaryError::Windows {
            step: STEP,
            code: error.raw_os_error().map_or(0, i32::cast_unsigned),
        };
        let watcher = Watcher {
            names: names.clone(),
            port: port.clone(),
            job: job.try_clone().map_err(failed)?,
            end: end.clone(),
            met: HashMap::new(),
            numbers: vec![0; NUMBERS],
        };
        let thread = Builder::new()
            .name("pipe-names".into())
            .spawn(move || watcher.run())
            .map_err(failed)?;
        let raw = thread.as_raw_handle();
        let watch = Self {
            names,
            port,
            end,
            thread: Some(thread),
        };
        // SAFETY: the thread's handle is live until it is joined.
        if unsafe { SetThreadPriority(raw, THREAD_PRIORITY_TIME_CRITICAL) } == 0 {
            return Err(windows(STEP)(last_error()));
        }
        Ok(watch)
    }

    /// Gives the table to a process that is in the job and does not run yet. Output: Ok, or the
    /// Windows error code, also when the watch has ended and would meet nothing this process starts.
    pub(super) fn give(&self, process: &OwnedHandle) -> Result<(), u32> {
        if self.end.get().is_some() {
            return Err(ERROR_PROCESS_ABORTED);
        }
        self.names.give(process)
    }

    /// How the watch ended, once it did.
    pub(super) fn end(&self) -> Arc<End> {
        self.end.clone()
    }

    /// Has the thread end no process any more and stop. It is not waited for.
    pub(super) fn stop(&self) {
        let _ = self.end.set(None);
        // SAFETY: the port is live and the message carries no memory.
        unsafe { PostQueuedCompletionStatus(self.port.as_raw_handle(), 0, STOP, null()) };
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            // SAFETY: the thread's handle is live, as it was not joined.
            unsafe { WaitForSingleObject(thread.as_raw_handle(), LONGEST_STOP) };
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

/// What the watching thread holds. A process it met stays open here until the job no longer lists
/// it, so its number stands for no other process meanwhile.
struct Watcher {
    names: Arc<Names>,
    port: Arc<OwnedHandle>,
    job: OwnedHandle,
    end: Arc<End>,
    met: HashMap<u32, OwnedHandle>,
    numbers: Vec<usize>,
}

impl Watcher {
    /// Meets each process Windows tells of at once, and each one the job lists and Windows did not
    /// tell of at the next comparison, until the watch is dropped or had to end the job.
    fn run(mut self) {
        let (deaf, blind) = (failing("deaf") || failing("blind"), failing("blind"));
        let mut times = Times::default();
        let mut due = Instant::now() + EVERY;
        while self.end.get().is_none() {
            match self.heard(due.saturating_duration_since(Instant::now())) {
                Ok(Heard::Stop) => break,
                Ok(Heard::New(pid)) if !deaf => self.meet(pid, &mut times),
                Ok(_) => {}
                Err(code) => self.end_all(format!(
                    "CrazyAgent no longer hears of the programs it starts (Windows error {code}), \
                     and one without its pipe names would fail or hang"
                )),
            }
            if Instant::now() >= due {
                if !blind {
                    self.compare(&mut times);
                }
                due = Instant::now() + EVERY;
            }
        }
        times.tell(self.met.len());
    }

    /// Waits for the next message at most this long. Output: what it says, or the Windows error code
    /// of a port that no longer works.
    fn heard(&self, wait: Duration) -> Result<Heard, u32> {
        let wait = u32::try_from(wait.as_millis()).expect("a short wait") + 1;
        let (mut message, mut key, mut number) = (0, 0, null_mut());
        // SAFETY: the port is live and every answer outlives the call.
        let got = unsafe {
            GetQueuedCompletionStatus(
                self.port.as_raw_handle(),
                &mut message,
                &mut key,
                &mut number,
                wait,
            )
        };
        if got == 0 {
            return match last_error() {
                WAIT_TIMEOUT if number.is_null() => Ok(Heard::Nothing),
                code => Err(code),
            };
        }
        Ok(match (key, message) {
            (STOP, _) => Heard::Stop,
            (_, JOB_OBJECT_MSG_NEW_PROCESS) => Heard::New(number as usize as u32),
            _ => Heard::Nothing,
        })
    }

    /// Meets every process the job lists that was not met, and forgets those it no longer lists.
    /// Without the list nothing can be compared, so the whole job is ended.
    fn compare(&mut self, times: &mut Times) {
        let mut listed = match self.listed() {
            Ok(listed) => listed.to_vec(),
            Err(code) => {
                return self.end_all(format!(
                    "Windows did not tell CrazyAgent which programs it runs (error {code}), and one \
                     without its pipe names would fail or hang"
                ));
            }
        };
        listed.sort_unstable();
        self.met
            .retain(|pid, _| listed.binary_search(&(*pid as usize)).is_ok());
        for pid in listed {
            self.meet(pid as u32, times);
        }
    }

    /// Gives one process the table, or ends it. One that was met already or that ended meanwhile,
    /// whose number another program may have by now, is left alone. Input: its number.
    fn meet(&mut self, pid: u32, times: &mut Times) {
        if self.met.contains_key(&pid) {
            return;
        }
        let code = match open(pid, PROCESS_SET_INFORMATION) {
            Ok(process) if !self.has(&process) => return,
            Ok(process) if asked("refused", &process) => ERROR_ACCESS_DENIED,
            Ok(process) if asked("lost", &process) => {
                return self.end_all("a row asked for it".into());
            }
            Ok(process) => match self.names.give(&process) {
                Ok(()) => {
                    times.note(pid);
                    self.met.insert(pid, process);
                    return;
                }
                Err(code) => code,
            },
            Err(code) => code,
        };
        self.refuse(pid, code);
    }

    /// Ends a process that has no table and names it on the helper's error output. When it can not
    /// be ended alone, the whole job is ended. Inputs: its number and why it has no table.
    fn refuse(&mut self, pid: u32, code: u32) {
        let program = match open(pid, PROCESS_TERMINATE) {
            Ok(process) if !self.has(&process) || ended(&process, 0) => return,
            Ok(process) => {
                let program = named(Some(&process), pid);
                // SAFETY: the handle is live and was opened for ending the process.
                if unsafe { TerminateProcess(process.as_raw_handle(), ENDED_EXIT_CODE) } != 0 {
                    let _ = writeln!(
                        std::io::stderr(),
                        "crazyagent-win-boundary: ended {program} (process {pid}): Windows did not \
                         let CrazyAgent give it the pipe names it needs (error {code}), and without \
                         them it would fail or hang"
                    );
                    return;
                }
                if ended(&process, LONGEST_END) {
                    return;
                }
                program
            }
            Err(ERROR_INVALID_PARAMETER) => return,
            Err(_) => {
                let process = open(pid, 0).ok().filter(|process| self.has(process));
                let program = named(process.as_ref(), pid);
                let gone = self
                    .listed()
                    .is_ok_and(|listed| !listed.contains(&(pid as usize)));
                if gone {
                    return;
                }
                program
            }
        };
        self.end_all(format!(
            "Windows let CrazyAgent neither give {program} (process {pid}) the pipe names it needs \
             (error {code}) nor end it, and without them it would fail or hang"
        ));
    }

    /// Ends every process of the job, unless the watch was stopped. Input: why, in words that follow
    /// "agent ended:".
    fn end_all(&self, why: String) {
        if self.end.set(Some(why)).is_err() {
            return;
        }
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

    /// The numbers of the processes in the job and in the jobs inside it. Output: the numbers, or
    /// the Windows error code.
    fn listed(&mut self) -> Result<&[usize], u32> {
        const FIRST: usize = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / size_of::<usize>();
        // SAFETY: the job is live and the buffer is writable for the size passed.
        let read = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                self.numbers.as_mut_ptr().cast(),
                size_of_val(self.numbers.as_slice()) as u32,
                null_mut(),
            )
        };
        if read == 0 {
            return Err(last_error());
        }
        // SAFETY: Windows wrote this structure into the aligned buffer.
        let count = unsafe {
            &*self
                .numbers
                .as_ptr()
                .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()
        }
        .NumberOfProcessIdsInList as usize;
        self.numbers
            .get(FIRST..FIRST + count)
            .ok_or(ERROR_INVALID_DATA)
    }
}

/// What the port said.
enum Heard {
    New(u32),
    Stop,
    Nothing,
}

/// Opens a process for one right, for reading what it is and, unless it shuts this user out of that,
/// for waiting for its end. Output: the process, or the Windows error code.
fn open(pid: u32, right: u32) -> Result<OwnedHandle, u32> {
    let least = right | PROCESS_QUERY_LIMITED_INFORMATION;
    match open_for(pid, least | PROCESS_SYNCHRONIZE) {
        Err(ERROR_ACCESS_DENIED) => open_for(pid, least),
        opened => opened,
    }
}

fn open_for(pid: u32, rights: u32) -> Result<OwnedHandle, u32> {
    // SAFETY: the call takes plain values.
    let process = unsafe { OpenProcess(rights, 0, pid) };
    if process.is_null() {
        return Err(last_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

/// Whether a process has ended or is about to. One that ended with 259, the code Windows also gives
/// for a running one, is known by waiting for it, where its handle allows that. Inputs: the process
/// and the longest wait in milliseconds.
fn ended(process: &OwnedHandle, longest: u32) -> bool {
    let mut code = 0;
    // SAFETY: the handle is live and the answer outlives the call.
    let read = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
    if read != 0 && code != STILL_ACTIVE as u32 {
        return true;
    }
    // SAFETY: the handle is live.
    unsafe { WaitForSingleObject(process.as_raw_handle(), longest) == WAIT_OBJECT_0 }
}

/// The program of a process, for its owner to read: its whole path or, when the process shuts this
/// user out, the name Windows lists for its number. Inputs: the open process, whose number no other
/// program can have meanwhile, or none, and its number.
fn named(process: Option<&OwnedHandle>, pid: u32) -> String {
    process
        .and_then(path_of)
        .or_else(|| listed_name(pid))
        .unwrap_or_else(|| "a program".into())
}

/// Test only: whether a row asks the helper to fail in one way for the rows' own program.
fn asked(how: &str, process: &OwnedHandle) -> bool {
    failing(how) && path_of(process).is_some_and(|path| path.ends_with("first-pipe.exe"))
}

fn path_of(process: &OwnedHandle) -> Option<String> {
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
    (read != 0).then(|| String::from_utf16_lossy(&path[..length as usize]))
}

fn listed_name(pid: u32) -> Option<String> {
    // SAFETY: the call takes plain values.
    let all = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if all == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: the handle is new and nothing else owns it.
    let all = unsafe { OwnedHandle::from_raw_handle(all) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is live and the entry says its own size.
    let mut found = unsafe { Process32FirstW(all.as_raw_handle(), &mut entry) } != 0;
    while found {
        if entry.th32ProcessID == pid {
            let name = entry.szExeFile.split(|unit| *unit == 0).next()?;
            return Some(String::from_utf16_lossy(name));
        }
        // SAFETY: as above.
        found = unsafe { Process32NextW(all.as_raw_handle(), &mut entry) } != 0;
    }
    None
}

/// Test only: when each process was met, told on the error output once the watch ends, with how many
/// processes it still held, when a row asks for it.
#[cfg(feature = "test-watch")]
#[derive(Default)]
struct Times(Vec<(u32, u64)>);

#[cfg(feature = "test-watch")]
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

    fn tell(&self, held: usize) {
        if std::env::var_os("CRAZYAGENT_TEST_TIMES").is_none() {
            return;
        }
        let lines: String = self
            .0
            .iter()
            .map(|(pid, at)| format!("GIVEN {pid} {at}\n"))
            .collect();
        eprintln!("{lines}HELD {held}");
    }
}

#[cfg(not(feature = "test-watch"))]
#[derive(Default)]
struct Times(());

#[cfg(not(feature = "test-watch"))]
impl Times {
    fn note(&mut self, _pid: u32) {}

    fn tell(&self, _held: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A program that ended with 259, the code Windows also gives for a running one, has ended, and one
    /// that still runs has not.
    #[test]
    fn a_program_that_ended_with_the_code_of_a_running_one_has_ended() {
        let mut done = Command::new("cmd")
            .args(["/d", "/c", "exit 259"])
            .spawn()
            .unwrap();
        assert_eq!(done.wait().unwrap().code(), Some(STILL_ACTIVE));
        assert!(ended(&open(done.id(), PROCESS_TERMINATE).unwrap(), 0));

        let mut running = Command::new("cmd")
            .args(["/d", "/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let runs = !ended(&open(running.id(), PROCESS_TERMINATE).unwrap(), 0);
        running.kill().unwrap();
        running.wait().unwrap();
        assert!(runs);
    }
}
