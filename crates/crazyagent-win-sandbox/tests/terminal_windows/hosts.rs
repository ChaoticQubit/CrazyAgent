use super::{
    Case, PAUSE, PROGRAM, ROLE, Run, STAY, STEP, children, gone, note, processes, system, wide,
};
use crazyagent_win_sandbox::{container_sid, wait_for_exit};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{FILE_SYNCHRONOUS_IO_NONALERT, NtOpenFile};
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, LocalFree,
    SetLastError, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    EqualSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    TOKEN_APPCONTAINER_INFORMATION, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TOKEN_USER, TokenAppContainerSid, TokenIntegrityLevel, TokenIsAppContainer, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AddConsoleAliasW, AllocConsole, AttachConsole, CONSOLE_HISTORY_INFO,
    FreeConsole, GetConsoleAliasW, GetConsoleHistoryInfo, GetConsoleWindow, SetConsoleHistoryInfo,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CreateProcessW, DETACHED_PROCESS, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentProcess, GetExitCodeProcess, GetStartupInfoW, InitializeProcThreadAttributeList,
    OpenProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, PROCESS_BASIC_INFORMATION,
    PROCESS_CREATE_PROCESS, PROCESS_CREATE_THREAD, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    PROCESS_VM_OPERATION, PROCESS_VM_WRITE, STARTF_TITLEISLINKNAME, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn ShowWindow(window: *mut c_void, how: i32) -> i32;
}

/// The question `NtQueryInformationProcess` answers with the number of a process's console host.
const CONSOLE_HOST: i32 = 49;
const HIDDEN: i32 = 0;
/// The program every console's host is.
const HOST: &str = "conhost.exe";
/// How long a contained program waits for a console of its own to come up.
const CONSOLE_TIME: Duration = Duration::from_secs(10);
/// How long a program that cannot run is given to end before it counts as running.
const SETTLE: Duration = Duration::from_millis(500);

/// What a process is: its program, whether its token is a container's, whose it is, its
/// integrity level, and whether it is in the run's outermost job.
struct Facts {
    program: String,
    contained: bool,
    in_the_run: bool,
    told: String,
}

/// A process found before a stop, opened so its end can be seen after it.
struct Held {
    name: String,
    process: OwnedHandle,
    facts: Facts,
}

/// A job a run is put in before its own, so it shows what left the run and ends nothing.
struct Outer(OwnedHandle);

impl Outer {
    fn new() -> Self {
        // SAFETY: no name and no security are allowed values.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        assert!(!job.is_null(), "{}", std::io::Error::last_os_error());
        // SAFETY: the handle is new and owned here alone.
        Self(unsafe { OwnedHandle::from_raw_handle(job) })
    }

    fn holds(&self, process: &OwnedHandle) -> bool {
        let mut inside = 0;
        // SAFETY: both handles are live and the answer outlives the call.
        let read =
            unsafe { IsProcessInJob(process.as_raw_handle(), self.0.as_raw_handle(), &mut inside) };
        assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
        inside != 0
    }

    /// Starts `role` as the kernel starts a helper, in this job as well as in its own.
    fn run(&self, case: &Case, terminal: bool, role: &str) -> Run {
        Run::within(case.role(terminal, role, ""), |child| {
            // SAFETY: both handles are live; the helper is suspended, so all it starts follows.
            let put =
                unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) };
            assert_ne!(put, 0, "{}", std::io::Error::last_os_error());
        })
    }

    fn facts(&self, process: &OwnedHandle, program: &str) -> Facts {
        let contained = contained(process);
        let in_the_run = self.holds(process);
        let told = format!(
            "program={program} contained={contained} owner={} integrity={} in-the-run={in_the_run}",
            owner(process),
            integrity(process),
        );
        Facts {
            program: program.into(),
            contained,
            in_the_run,
            told,
        }
    }
}

fn opened(pid: u32) -> Option<OwnedHandle> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // SAFETY: the call takes plain values.
    let process = unsafe { OpenProcess(access, 0, pid) };
    // SAFETY: a handle that is not null is new and owned here alone.
    (!process.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(process) })
}

/// One answer of a process's token, in words aligned for any of the structures read from it.
fn token(process: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> Option<Vec<u64>> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the process handle is live and the token outlives the call.
    if unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: the token is new and owned here alone.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: no buffer asks only for the size.
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size) };
    let mut words = vec![0u64; (size as usize).div_ceil(size_of::<u64>()).max(4)];
    let room = (words.len() * size_of::<u64>()) as u32;
    // SAFETY: the buffer is live and holds the size passed.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            words.as_mut_ptr().cast(),
            room,
            &mut size,
        )
    };
    (read != 0).then_some(words)
}

/// Whether the process of this number runs as a container, none when that cannot be read.
pub(super) fn runs_contained(pid: u32) -> Option<bool> {
    token(&opened(pid)?, TokenIsAppContainer).map(|words| words[0] as u32 != 0)
}

/// Whether a process runs as a container; one whose token cannot be read counts as the user's.
fn contained(process: &OwnedHandle) -> bool {
    token(process, TokenIsAppContainer).is_some_and(|words| words[0] as u32 != 0)
}

fn owner(process: &OwnedHandle) -> String {
    let Some(words) = token(process, TokenUser) else {
        return "unknown".into();
    };
    let mut text = null_mut();
    // SAFETY: Windows wrote this structure into the buffer, which holds the identifier too; the
    // text it makes ends with a zero and is freed once, after it was copied.
    unsafe {
        let user = &*words.as_ptr().cast::<TOKEN_USER>();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return "unknown".into();
        }
        let length = (0..).take_while(|at| *text.add(*at) != 0).count();
        let said = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        said
    }
}

fn integrity(process: &OwnedHandle) -> String {
    let Some(words) = token(process, TokenIntegrityLevel) else {
        return "unknown".into();
    };
    // SAFETY: Windows wrote this structure into the buffer, which holds the identifier too, and
    // an integrity level's identifier has at least one part.
    let level = unsafe {
        let sid = (*words.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        *GetSidSubAuthority(sid, u32::from(*GetSidSubAuthorityCount(sid)) - 1)
    };
    match level {
        0x1000 => "low".into(),
        0x2000 => "medium".into(),
        0x3000 => "high".into(),
        other => format!("{other:#x}"),
    }
}

/// Every process of the whole computer that runs as the container `sid` names.
fn all_contained(sid: &[u8]) -> Vec<(u32, String, OwnedHandle)> {
    let runs_as = |process: &OwnedHandle| {
        let words = token(process, TokenAppContainerSid)?;
        // SAFETY: Windows wrote this structure into the buffer, which holds the identifier too;
        // one that is not null and `sid` are whole identifiers.
        let same = unsafe {
            let its = (*words.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer;
            !its.is_null() && EqualSid(its, sid.as_ptr().cast_mut().cast()) != 0
        };
        same.then_some(())
    };
    processes(None)
        .into_iter()
        .filter_map(|(pid, name)| Some((pid, name, opened(pid)?)))
        .filter(|(_, _, process)| runs_as(process).is_some())
        .collect()
}

/// The number of the host of a process's console, none when it has no console or is gone.
fn host_of(process: HANDLE) -> Option<u32> {
    let mut host = 0usize;
    // SAFETY: the handle is live or this process's own, and the answer has the size passed.
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            CONSOLE_HOST,
            (&raw mut host).cast(),
            size_of::<usize>() as u32,
            null_mut(),
        )
    };
    let pid = (host & !3) as u32;
    (status >= 0 && pid != 0).then_some(pid)
}

/// The processes a contained program noted as `pid <name>=<number>`.
fn noted_processes(case: &Case) -> Vec<(String, u32)> {
    case.note()
        .lines()
        .filter_map(|line| line.strip_prefix("pid ")?.split_once('='))
        .map(|(name, pid)| (name.to_owned(), pid.parse().unwrap()))
        .filter(|(_, pid)| *pid != 0)
        .collect()
}

/// Waits until the contained program noted `word`. Output: false when the run ended or the time
/// passed first.
fn noted(case: &Case, run: &Run, word: &str) -> bool {
    let until = Instant::now() + STEP;
    while !case.note().contains(word) {
        if Instant::now() >= until || wait_for_exit(&run.child, Instant::now() + PAUSE).unwrap() {
            return case.note().contains(word);
        }
    }
    true
}

fn named(terminal: bool) -> &'static str {
    if terminal { "terminal" } else { "pipes" }
}

/// Which console a contained program has from its start, and which it reaches when it asks for
/// the helper's. On pipes no console may be the user's; a terminal's host is the user's by
/// design, so there the answers are only printed. A host that is not found fails the row, on
/// pipes too. Neither start names a shortcut.
#[test]
fn a_program_on_pipes_reaches_no_console_of_the_users() {
    let mut wrong = Vec::new();
    for terminal in [false, true] {
        let kind = named(terminal);
        let case = Case::new(&format!("crazyagent.test.reach.{kind}"));
        let outer = Outer::new();
        let mut run = outer.run(&case, terminal, "reaches");
        if !noted(&case, &run, "reached-all") {
            wrong.push(format!("{kind}: it never asked for all: {:?}", run.text()));
        }
        for line in case.note().lines() {
            println!("MEASURE reach {kind} {line}");
        }
        let program = processes(None);
        let mut hosts = Vec::new();
        for (name, pid) in noted_processes(&case) {
            let Some(process) = opened(pid) else {
                wrong.push(format!("{kind}: {name} is gone"));
                continue;
            };
            let its = program.iter().find(|(it, _)| *it == pid);
            let facts = outer.facts(&process, its.map_or("unknown", |(_, it)| it));
            println!("MEASURE reach {kind} {name} {}", facts.told);
            if !terminal && !facts.contained {
                wrong.push(format!("a console of the user's: {name} {}", facts.told));
            }
            hosts.push((name, facts.program));
        }
        for name in ["host-at-start", "host-of-a-program-below"] {
            if !hosts.contains(&(name.to_owned(), HOST.to_owned())) {
                wrong.push(format!("{kind}: no console's host is {name}: {hosts:?}"));
            }
        }
        for word in ["names-a-shortcut=no", "below-exit=Some(0)"] {
            if !case.note().contains(word) {
                wrong.push(format!("{kind}: not {word}"));
            }
        }
        if !run.text().contains("below-ok") {
            wrong.push(format!("{kind}: the program below was not heard"));
        }
        run.tree = None;
        run.child.wait().unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A contained program asks for a console of its own, starts a program with a new one, and
/// starts another as a child of each host it may open. Whatever came of it is looked for on the
/// whole computer, and all of it ends with the run, both ways a run is stopped. Both hosts run
/// as the box. A host outside the run's job is a way out when it runs as the box or the box may
/// write into it. Anything that is not found before the stop fails the row.
#[test]
fn every_console_a_contained_program_asks_for_ends_with_the_run() {
    let mut holes = Vec::new();
    for terminal in [false, true] {
        let kind = named(terminal);
        let container = format!("crazyagent.test.leave.{kind}");
        let sid = container_sid(&container).unwrap();
        for whole in [true, false] {
            let way = format!("{kind} {}", if whole { "job" } else { "helper" });
            let case = Case::new(&container);
            let outer = Outer::new();
            let mut run = outer.run(&case, terminal, "own-consoles");
            if !noted(&case, &run, "asked-for-consoles") {
                holes.push(format!("{way}: it never asked for all: {:?}", run.text()));
            }
            for line in case.note().lines() {
                println!("MEASURE leave {way} {line}");
            }
            let held = found(&case, &outer, &sid);
            for name in ["own-host", "new-host"] {
                let host = held.iter().find(|it| it.name == name);
                match host.map(|it| &it.facts) {
                    Some(it) if it.program != HOST => {
                        holes.push(format!("{way}: {name} is no console's host: {}", it.told));
                    }
                    Some(it) if !it.contained => {
                        holes.push(format!("{way}: {name} runs as the user: {}", it.told));
                    }
                    Some(_) => {}
                    None => holes.push(format!("{way}: no {name} was found")),
                }
            }
            for (name, pid) in noted_processes(&case) {
                if !held.iter().any(|it| it.name == name) {
                    holes.push(format!("{way}: {name} {pid} ended before the stop"));
                }
            }
            if !held.iter().any(|it| it.facts.program == PROGRAM) {
                holes.push(format!("{way}: no program was found in the box"));
            }
            let tree = run.tree.take();
            if whole {
                drop(tree);
            } else {
                run.child.kill().unwrap();
            }
            run.child.wait().unwrap();
            let until = Instant::now() + STEP;
            for it in &held {
                let left = until.saturating_duration_since(Instant::now());
                let ended = gone(&it.process, left);
                println!(
                    "MEASURE leave {way} {} {} ended={ended}",
                    it.name, it.facts.told
                );
                if !ended {
                    holes.push(format!("{way}: {} outlived the stop", it.name));
                    end(&it.process);
                }
                let writable = format!("writes-into-{}=allowed", it.name);
                let open = it.facts.contained || case.note().contains(&writable);
                if !it.facts.in_the_run && open {
                    holes.push(format!("{way}: {} left the run", it.name));
                }
            }
            for (pid, name, process) in all_contained(&sid) {
                if !gone(&process, STEP) {
                    holes.push(format!("{way}: {name} {pid} still runs"));
                    end(&process);
                }
            }
        }
    }
    assert!(holes.is_empty(), "{holes:#?}");
}

/// What a contained program asked for and got: what it noted, what those hosts started, and
/// everything that runs as its container.
fn found(case: &Case, outer: &Outer, sid: &[u8]) -> Vec<Held> {
    let all = processes(None);
    let mut wanted = noted_processes(case);
    let below: Vec<(String, u32)> = wanted
        .iter()
        .filter(|(name, _)| name.ends_with("host"))
        .flat_map(|(name, pid)| children(*pid).into_iter().map(move |it| (name, it.0)))
        .map(|(name, pid)| (format!("below-{name}"), pid))
        .collect();
    wanted.extend(below);
    let contained = all_contained(sid);
    wanted.extend(contained.iter().map(|it| ("in-the-container".into(), it.0)));
    let mut known = Vec::new();
    wanted.retain(|(_, pid)| {
        let new = !known.contains(pid);
        known.push(*pid);
        new
    });
    wanted
        .into_iter()
        .filter_map(|(name, pid)| {
            let process = opened(pid)?;
            let program = all.iter().find(|(it, _)| *it == pid);
            let facts = outer.facts(&process, program.map_or("unknown", |(_, it)| it));
            Some(Held {
                name,
                process,
                facts,
            })
        })
        .collect()
}

fn end(process: &OwnedHandle) {
    // SAFETY: the handle is live and was opened with the right to end the process.
    unsafe { TerminateProcess(process.as_raw_handle(), 1) };
}

/// Plays one of the roles of the rows above. Output: false for a role that is not one of them.
pub(super) fn plays(role: &str) -> bool {
    match role {
        "waits" => stays(),
        "reaches" => reaches(),
        "own-consoles" => own_consoles(),
        _ => return false,
    }
    true
}

fn stays() {
    // SAFETY: a process may wait for itself; only the limit ends this wait.
    unsafe { WaitForSingleObject(GetCurrentProcess(), STAY.as_millis() as u32) };
    std::process::exit(5);
}

fn answered(done: bool) -> String {
    // SAFETY: the call only reads this thread's own error value.
    let code = unsafe { GetLastError() };
    match code {
        _ if done => "allowed".into(),
        ERROR_ACCESS_DENIED => format!("refused-error-{code}"),
        _ => format!("failed-error-{code}"),
    }
}

fn note_host(name: &str) {
    // SAFETY: the call takes nothing and gives a value that is always live.
    let host = host_of(unsafe { GetCurrentProcess() });
    note(&format!("pid {name}={}", host.unwrap_or(0)));
}

fn note_console(when: &str) {
    for name in ["CONOUT$", "CONIN$"] {
        let opened = OpenOptions::new().read(true).write(true).open(name);
        let told = opened.map_or_else(|error| format!("refused-{error}"), |_| "allowed".into());
        note(&format!("{when} opens {name}={told}"));
    }
}

fn reaches() {
    let mut startup = STARTUPINFOW::default();
    // SAFETY: the structure outlives the call.
    unsafe { GetStartupInfoW(&mut startup) };
    let shortcut = startup.dwFlags & STARTF_TITLEISLINKNAME != 0;
    note(&format!(
        "names-a-shortcut={} start-flags={:#x}",
        if shortcut { "yes" } else { "no" },
        startup.dwFlags
    ));
    note_host("host-at-start");
    note_console("at-start");
    let null = OpenOptions::new().read(true).open(r"\\.\NUL");
    let null = null.map_or_else(|error| format!("refused-{error}"), |_| "allowed".into());
    note(&format!("opens-the-null-device={null}"));
    let below = Command::new(system("cmd.exe"))
        .args(["/D", "/C", "echo below-ok"])
        .status();
    match below {
        Ok(status) => note(&format!("below-exit={:?}", status.code())),
        Err(error) => note(&format!("below-exit=never-ran-{error}")),
    }
    let below = waiting("below", 0, None);
    if let Some(below) = &below {
        note_host_in_time("host-of-a-program-below", below);
    }
    // SAFETY: the call takes nothing; this program draws no more after it.
    let left = unsafe { FreeConsole() } != 0;
    note(&format!("leaves-its-console={}", answered(left)));
    // SAFETY: the call takes a plain value.
    let joined = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
    note(&format!("joins-the-helpers-console={}", answered(joined)));
    note_host("host-after-joining");
    note_console("after-joining");
    note("reached-all");
    stays();
}

/// Notes the host of the console of a program this one started. Until the program has one,
/// Windows answers with the number of the program that started it, so that answer is asked
/// again. Output: the host's number, none when none came in time.
fn note_host_in_time(name: &str, program: &OwnedHandle) -> Option<u32> {
    let until = Instant::now() + CONSOLE_TIME;
    loop {
        let host = host_of(program.as_raw_handle());
        if let Some(host) = host.filter(|host| *host != std::process::id()) {
            note(&format!("pid {name}={host}"));
            return Some(host);
        }
        let ended = gone(program, PAUSE);
        if ended || Instant::now() >= until {
            note(&format!("{name}=none ended={ended}"));
            return None;
        }
    }
}

fn own_consoles() {
    // SAFETY: the call takes nothing; this program draws no more after it.
    let left = unsafe { FreeConsole() } != 0;
    note(&format!("leaves-its-console={}", answered(left)));
    // SAFETY: the call takes nothing.
    let made = unsafe { AllocConsole() } != 0;
    note(&format!("asks-for-a-console={}", answered(made)));
    note_host("own-host");
    // SAFETY: the call takes nothing and gives a value that is always live.
    let own = host_of(unsafe { GetCurrentProcess() });
    let program = waiting("new", CREATE_NEW_CONSOLE, None);
    let new = program
        .as_ref()
        .and_then(|program| note_host_in_time("new-host", program));
    let mut started = vec![("new-program", program)];
    for (name, below, host) in [
        ("own-host", "child-of-own-host", own),
        ("new-host", "child-of-new-host", new),
    ] {
        if let Some(host) = host {
            started.push((below, use_host(name, below, host)));
        }
    }
    for (name, program) in started {
        if let Some(code) = program
            .filter(|it| gone(it, SETTLE))
            .map(|it| exit_code(&it))
        {
            note(&format!("{name} ended exit={code:#x}"));
        }
    }
    note("asked-for-consoles");
    stays();
}

/// Notes whether this program may write into a console's host, end it, or start a program as
/// its child, and does the last, naming that child `below`. Output: the child.
fn use_host(name: &str, below: &str, host: u32) -> Option<OwnedHandle> {
    let open = |access: u32| {
        // SAFETY: the call takes plain values.
        let process = unsafe { OpenProcess(access, 0, host) };
        let told = answered(!process.is_null());
        // SAFETY: a handle that is not null is new and owned here alone.
        let process =
            (!process.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(process) });
        (process, told)
    };
    let write = PROCESS_VM_WRITE | PROCESS_VM_OPERATION | PROCESS_CREATE_THREAD;
    note(&format!("writes-into-{name}={}", open(write).1));
    note(&format!("ends-{name}={}", open(PROCESS_TERMINATE).1));
    let (parent, told) = open(PROCESS_CREATE_PROCESS);
    note(&format!("starts-below-{name}={told}"));
    waiting(below, DETACHED_PROCESS, Some(&parent?))
}

fn exit_code(process: &OwnedHandle) -> u32 {
    let mut code = 0;
    // SAFETY: the handle is live and the code outlives the call.
    let read = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    code
}

/// Starts this program again to wait, with the creation flags given, as the child of this or of
/// another process, and notes its number or why it did not start. Its standard handles are
/// named as empty, so nothing outside the box is opened for it. Output: the program.
fn waiting(name: &str, flags: u32, parent: Option<&OwnedHandle>) -> Option<OwnedHandle> {
    let path = std::env::current_exe().unwrap();
    let program = wide(path.to_str().unwrap());
    let mut line = wide(&format!("{PROGRAM} on_the_terminal --exact --nocapture"));
    // SAFETY: on Windows a change of the environment is safe beside any other thread.
    unsafe { std::env::set_var(ROLE, "waits") };
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    let mut size = 0usize;
    // SAFETY: a null list asks only for the size.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    let mut list = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
    startup.lpAttributeList = list.as_mut_ptr().cast();
    let handle = parent.map(AsRawHandle::as_raw_handle);
    // SAFETY: the buffer holds the size Windows asked for and does not move while in use; a
    // value is a live process handle that outlives the start below.
    let ready = unsafe {
        InitializeProcThreadAttributeList(startup.lpAttributeList, 1, 0, &mut size) != 0
            && handle.as_ref().is_none_or(|handle| {
                UpdateProcThreadAttribute(
                    startup.lpAttributeList,
                    0,
                    PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
                    std::ptr::from_ref(handle).cast(),
                    size_of::<HANDLE>(),
                    null_mut(),
                    null(),
                ) != 0
            })
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: both texts end with a zero and the line is writable; the startup structure
    // carries its extended size, and all it names is alive here.
    let created = ready
        && unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | flags,
                null(),
                null(),
                (&raw const startup).cast(),
                &mut made,
            ) != 0
        };
    let told = answered(created);
    note(&format!("starts-{name}={told}"));
    if !created {
        return None;
    }
    note(&format!("pid {name}-program={}", made.dwProcessId));
    // SAFETY: both handles are new and owned here alone.
    unsafe {
        drop(OwnedHandle::from_raw_handle(made.hThread));
        Some(OwnedHandle::from_raw_handle(made.hProcess))
    }
}

/// Asks the console's host for what only other programs would notice, and notes whether the box
/// was refused.
pub(super) fn asks_more() {
    let (short, long, program) = (wide("probe"), wide("echo probe"), wide("cmd.exe"));
    // SAFETY: every text ends with a zero.
    let done = unsafe { AddConsoleAliasW(short.as_ptr(), long.as_ptr(), program.as_ptr()) } != 0;
    note(&format!("sets-an-alias-for-cmd={}", answered(done)));
    let mut text = [0u16; 64];
    let room = size_of_val(&text) as u32;
    // SAFETY: the names end with a zero and the buffer holds the size passed.
    let read =
        unsafe { GetConsoleAliasW(short.as_ptr(), text.as_mut_ptr(), room, program.as_ptr()) };
    note(&format!("reads-that-alias={}", answered(read != 0)));
    let mut history = CONSOLE_HISTORY_INFO {
        cbSize: size_of::<CONSOLE_HISTORY_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure carries its own size and outlives the call.
    let done = unsafe { GetConsoleHistoryInfo(&mut history) } != 0;
    note(&format!(
        "reads-the-history-size={} lines={} programs={} flags={:#x}",
        answered(done),
        history.HistoryBufferSize,
        history.NumberOfHistoryBuffers,
        history.dwFlags
    ));
    // SAFETY: the structure carries its own size.
    let done = unsafe { SetConsoleHistoryInfo(&history) } != 0;
    note(&format!("sets-the-same-history-size={}", answered(done)));
    history.HistoryBufferSize = 60;
    history.NumberOfHistoryBuffers = 5;
    history.dwFlags = 0;
    // SAFETY: the structure carries its own size.
    let done = unsafe { SetConsoleHistoryInfo(&history) } != 0;
    note(&format!("sets-the-history-size={}", answered(done)));
    note(&format!("opens-the-reference-handle={}", reference()));
    // SAFETY: the call takes nothing.
    let window = unsafe { GetConsoleWindow() };
    // SAFETY: the calls take plain values; a window that is not ours only makes one fail.
    let told = unsafe {
        SetLastError(0);
        let shown = ShowWindow(window, HIDDEN) != 0;
        format!("{} was-shown={shown}", answered(GetLastError() == 0))
    };
    note(&format!("hides-the-window={told}"));
}

/// Opens one more reference to this program's console, which would keep its host running.
/// Output: whether Windows allowed it, or its status, which need not mean a refusal.
fn reference() -> String {
    let mut basic = PROCESS_BASIC_INFORMATION::default();
    // SAFETY: the structure has the size passed and outlives the call.
    let status = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            ProcessBasicInformation,
            (&raw mut basic).cast(),
            size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            null_mut(),
        )
    };
    assert!(status >= 0, "{status:#x}");
    // SAFETY: both structures belong to this live process and stay where they are; the first
    // pointer after the reserved bytes is the console's handle.
    let console = unsafe { (*(*basic.PebBaseAddress).ProcessParameters).Reserved2[0] };
    let mut name: Vec<u16> = r"\Reference".encode_utf16().collect();
    let length = size_of_val(name.as_slice()) as u16;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let about = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: console,
        ObjectName: &name,
        ..Default::default()
    };
    let mut handle: HANDLE = null_mut();
    let mut answer = IO_STATUS_BLOCK::default();
    // SAFETY: everything the attributes name is alive here, and both answers outlive the call.
    let status = unsafe {
        NtOpenFile(
            &mut handle,
            GENERIC_READ | GENERIC_WRITE | SYNCHRONIZE,
            &about,
            &mut answer,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if status < 0 {
        return format!("status-{status:#x}");
    }
    // SAFETY: the handle is new and owned here alone.
    drop(unsafe { OwnedHandle::from_raw_handle(handle) });
    "allowed".into()
}
