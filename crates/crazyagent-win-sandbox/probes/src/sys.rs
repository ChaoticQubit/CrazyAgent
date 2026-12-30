use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    DeriveCapabilitySidsFromName, DuplicateToken, GetLengthSid, GetSidSubAuthority,
    GetSidSubAuthorityCount, GetTokenInformation, ImpersonateLoggedOnUser, PSID, RevertToSelf,
    SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SecurityImpersonation, TOKEN_DUPLICATE,
    TOKEN_IMPERSONATE, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TOKEN_STATISTICS, TokenElevation, TokenIntegrityLevel, TokenIsAppContainer, TokenSessionId,
    TokenStatistics,
};
use windows_sys::Win32::System::Console::HPCON;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, GetProcessTimes, InitializeProcThreadAttributeList, OpenProcess,
    OpenProcessToken, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A Windows handle this program owns, closed when dropped.
pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is live and owned by this value alone.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// The calling thread's last Windows error code.
pub fn last() -> u32 {
    // SAFETY: the call takes nothing and only reads the thread's own error value.
    unsafe { GetLastError() }
}

/// Text as UTF-16 with its closing zero.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A job whose processes all end when its last handle closes.
pub fn job() -> Result<Handle, u32> {
    // SAFETY: both pointers may be null, which asks for an unnamed job with default security.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(last());
    }
    let job = Handle(job);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the job is live and the structure outlives the call with its exact size passed.
    let set = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if set == 0 { Err(last()) } else { Ok(job) }
}

/// Puts a live process in a job.
pub fn assign(job: &Handle, process: HANDLE) -> Result<(), u32> {
    // SAFETY: both handles are live for the call.
    if unsafe { AssignProcessToJobObject(job.0, process) } == 0 {
        return Err(last());
    }
    Ok(())
}

/// Whether a process is in this job, as text.
pub fn in_job(job: &Handle, process: &Handle) -> String {
    let mut inside = 0;
    // SAFETY: both handles are live and the answer outlives the call.
    if unsafe { IsProcessInJob(process.0, job.0, &mut inside) } == 0 {
        return format!("error-{}", last());
    }
    if inside == 0 { "no" } else { "yes" }.into()
}

/// Opens a process by its number for waiting, reading its token and ending it.
pub fn open(pid: u32) -> Result<Handle, u32> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // SAFETY: the call takes plain values only.
    let process = unsafe { OpenProcess(access, 0, pid) };
    if process.is_null() {
        return Err(last());
    }
    Ok(Handle(process))
}

/// Waits for a handle to be signalled. Output: true when it was, within the limit.
pub fn wait(handle: HANDLE, limit: Duration) -> bool {
    // SAFETY: the handle is live for the call.
    unsafe { WaitForSingleObject(handle, limit.as_millis() as u32) == WAIT_OBJECT_0 }
}

/// Ends a process this probe started or whose console it made.
pub fn end(process: &Handle) {
    // SAFETY: the handle is live and was opened with the right to end the process.
    unsafe { TerminateProcess(process.0, 1) };
}

/// The exit code of an ended process.
pub fn exit_code(process: &Handle) -> Option<i32> {
    let mut code = 0u32;
    // SAFETY: the handle is live and the code outlives the call.
    let read = unsafe { GetExitCodeProcess(process.0, &mut code) };
    (read != 0).then_some(code as i32)
}

/// The programs at work below a process, seen for `during`: name, share of one core, how much of it
/// was spent inside Windows, and whether the program file still holds the pipe name Node had before
/// its repair.
pub fn busy(root: u32, during: Duration) -> Vec<String> {
    let mut below: Vec<(u32, String)> = children(root);
    let mut at = 0;
    while at < below.len() && below.len() < 64 {
        below.extend(children(below[at].0));
        at += 1;
    }
    let opened: Vec<(Handle, String)> = below
        .into_iter()
        .filter_map(|(pid, name)| Some((open(pid).ok()?, name)))
        .collect();
    let before: Vec<[u64; 2]> = opened.iter().map(|(process, _)| worked(process)).collect();
    std::thread::sleep(during);
    let mut found = Vec::new();
    for ((process, name), before) in opened.iter().zip(before) {
        let now = worked(process);
        let whole = 100 * during.as_millis() as u64;
        let [inside, own] = [0, 1].map(|at| (now[at] - before[at]) / whole);
        let share = inside + own;
        let old = share > 50 && holds_old_name(process);
        found.push(format!(
            "{name} core={share}% in-windows={inside}% old-pipe-name={old}"
        ));
    }
    found
}

/// The time a process has worked inside Windows and in its own code, in units of 100 nanoseconds.
fn worked(process: &Handle) -> [u64; 2] {
    let mut times = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut times;
    // SAFETY: the process is live and every answer outlives the call.
    unsafe { GetProcessTimes(process.0, made, ended, kernel, user) };
    let whole =
        |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    [whole(&times[2]), whole(&times[3])]
}

fn holds_old_name(process: &Handle) -> bool {
    const OLD: &[u8] = br"\\?\pipe\uv\";
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the process is live and the buffer holds the length passed.
    let read = unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut length) };
    if read == 0 {
        return false;
    }
    let program = std::fs::read(String::from_utf16_lossy(&path[..length as usize]));
    program.is_ok_and(|bytes| {
        bytes
            .split(|byte| *byte == b'?')
            .skip(1)
            .any(|rest| rest.starts_with(&OLD[3..]))
    })
}

/// The processes whose parent is `parent`: number and program name each.
pub fn children(parent: u32) -> Vec<(u32, String)> {
    // SAFETY: the call takes plain values only.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let snapshot = Handle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is live and the entry carries its own size.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while more != 0 {
        if entry.th32ParentProcessID == parent {
            let end = entry.szExeFile.iter().position(|unit| *unit == 0);
            let name = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
            found.push((entry.th32ProcessID, String::from_utf16_lossy(name)));
        }
        // SAFETY: as for the first entry.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    found
}

fn token(process: &Handle, access: u32) -> Result<Handle, u32> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the process handle is live and the token pointer outlives the call.
    if unsafe { OpenProcessToken(process.0, access, &mut token) } == 0 {
        return Err(last());
    }
    Ok(Handle(token))
}

/// One value of a token. `room` is the bytes offered: Windows wants the exact size for a value of
/// one number.
fn token_value(
    token: &Handle,
    class: TOKEN_INFORMATION_CLASS,
    room: usize,
) -> Result<Vec<u64>, u32> {
    let mut buffer = vec![0u64; room.div_ceil(size_of::<u64>())];
    let mut size = 0;
    // SAFETY: the token is live and the buffer holds the size passed, aligned for any answer.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            class,
            buffer.as_mut_ptr().cast(),
            room as u32,
            &mut size,
        )
    };
    if read == 0 { Err(last()) } else { Ok(buffer) }
}

/// What a process runs as: whether its token is a container's, whether it is elevated, and its
/// integrity level.
pub fn token_facts(process: &Handle) -> String {
    let token = match token(process, TOKEN_QUERY) {
        Ok(token) => token,
        Err(code) => return format!("token=error-{code}"),
    };
    let flag = |class| match token_value(&token, class, 4) {
        Ok(value) if value[0] as u32 == 0 => "no".to_owned(),
        Ok(_) => "yes".to_owned(),
        Err(code) => format!("error-{code}"),
    };
    let level = match token_value(&token, TokenIntegrityLevel, 256) {
        Err(code) => format!("error-{code}"),
        Ok(value) => {
            let label = value.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
            // SAFETY: Windows wrote a label structure at the start of the live buffer, and its
            // SID points into that buffer and holds at least one part.
            let level = unsafe {
                let sid = (*label).Label.Sid;
                let parts = *GetSidSubAuthorityCount(sid);
                *GetSidSubAuthority(sid, u32::from(parts) - 1)
            };
            match level {
                0x1000 => "low".into(),
                0x2000 => "medium".into(),
                0x3000 => "high".into(),
                0x4000 => "system".into(),
                other => format!("0x{other:X}"),
            }
        }
    };
    let session = token_value(&token, TokenSessionId, 4).map_or(0, |value| value[0] as u32);
    let logon = token_value(&token, TokenStatistics, size_of::<TOKEN_STATISTICS>())
        .map_or(0, |value| value[1]);
    format!(
        "container={} elevated={} integrity={level} session={session} logon=0x{logon:X}",
        flag(TokenIsAppContainer),
        flag(TokenElevation)
    )
}

/// Runs `act` on this thread with a copy of a process's token, so Windows answers as it would
/// answer that process.
pub fn acting_as<T>(process: &Handle, act: impl FnOnce() -> T) -> Result<T, u32> {
    let token = token(process, TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_IMPERSONATE)?;
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: the token is live and the copy's pointer outlives the call.
    if unsafe { DuplicateToken(token.0, SecurityImpersonation, &mut copy) } == 0 {
        return Err(last());
    }
    let copy = Handle(copy);
    // SAFETY: the copy is a live impersonation token.
    if unsafe { ImpersonateLoggedOnUser(copy.0) } == 0 {
        return Err(last());
    }
    let answer = act();
    // SAFETY: the call takes nothing and gives the thread its own token back.
    assert_ne!(
        unsafe { RevertToSelf() },
        0,
        "the thread's own token is back"
    );
    Ok(answer)
}

/// The identifier Windows derives for a capability of this name, which access lists may name
/// and a container may be started with.
pub fn capability(name: &str) -> Result<Vec<u8>, u32> {
    let (mut groups, mut own): (*mut PSID, *mut PSID) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut group_count, mut own_count) = (0u32, 0u32);
    let name = wide(name);
    // SAFETY: the name is zero-terminated and every answer outlives the call.
    let made = unsafe {
        DeriveCapabilitySidsFromName(
            name.as_ptr(),
            &mut groups,
            &mut group_count,
            &mut own,
            &mut own_count,
        )
    };
    if made == 0 {
        return Err(last());
    }
    assert_eq!(own_count, 1, "one name gives one capability");
    // SAFETY: Windows wrote that many identifiers to both arrays and gave each identifier and
    // each array to this caller to free; the wanted one is copied out first.
    unsafe {
        let sid = std::slice::from_raw_parts((*own).cast::<u8>(), GetLengthSid(*own) as usize);
        let sid = sid.to_vec();
        for (array, count) in [(groups, group_count), (own, own_count)] {
            for at in 0..count as usize {
                LocalFree(*array.add(at));
            }
            LocalFree(array.cast());
        }
        Ok(sid)
    }
}

fn aligned(sid: &[u8]) -> Vec<u32> {
    let parts = sid.as_chunks::<4>().0;
    parts.iter().map(|part| u32::from_ne_bytes(*part)).collect()
}

/// One start of a program attached to a pseudo console, in a container or outside one, with one
/// capability or none.
pub struct Launch<'a> {
    pub program: &'a str,
    pub args: &'a [&'a str],
    pub folder: &'a str,
    pub container: Option<&'a [u8]>,
    pub capability: Option<&'a [u8]>,
    pub console: HPCON,
    pub empty_handles: bool,
    /// What is done to the program after it is in the job and before it runs.
    pub before: Option<&'a dyn Fn(HANDLE) -> Result<(), u32>>,
}

/// Starts the program suspended with its console and container set in one call, puts it in the
/// job and lets it run. Output: the process and its number, or the step that failed and its code.
pub fn launch(start: &Launch<'_>, job: &Handle) -> Result<(Handle, u32), (&'static str, u32)> {
    let program = wide(start.program);
    let mut line = wide(&format!("\"{}\" {}", start.program, start.args.join(" ")));
    let folder = wide(start.folder);
    let sid = aligned(start.container.unwrap_or_default());
    let held = start.capability.map(aligned);
    let mut capabilities: Vec<SID_AND_ATTRIBUTES> = held
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.as_ptr().cast_mut().cast(),
            Attributes: SE_GROUP_ENABLED as u32,
        })
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid.as_ptr().cast_mut().cast(),
        Capabilities: capabilities.as_mut_ptr(),
        CapabilityCount: capabilities.len() as u32,
        Reserved: 0,
    };
    let count = if start.container.is_some() { 2 } else { 1 };
    let mut size = 0usize;
    // SAFETY: a null list asks only for the size.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
    let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
    let list = buffer.as_mut_ptr().cast();
    // SAFETY: the buffer holds the size Windows asked for and does not move while in use.
    if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
        return Err(("attribute-list", last()));
    }
    // SAFETY: the list is initialized; for this attribute the value is the console itself.
    let console = unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            start.console as *const core::ffi::c_void,
            size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if console == 0 {
        return Err(("console-attribute", last()));
    }
    if start.container.is_some() {
        // SAFETY: the list is initialized, and the structure and its SIDs outlive the start.
        let boxed = unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                (&raw const security).cast(),
                size_of::<SECURITY_CAPABILITIES>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if boxed == 0 {
            return Err(("container-attribute", last()));
        }
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    if start.empty_handles {
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    }
    startup.lpAttributeList = list;
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every string is zero-terminated and the line is writable; the startup structure
    // carries its extended size, and everything its list names is alive here.
    let created = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            folder.as_ptr(),
            (&raw const startup).cast(),
            &mut made,
        )
    };
    let code = last();
    // SAFETY: the list was initialized above and no start uses it any more.
    unsafe { DeleteProcThreadAttributeList(list) };
    if created == 0 {
        return Err(("start", code));
    }
    let (process, thread) = (Handle(made.hProcess), Handle(made.hThread));
    if let Err(code) = assign(job, process.0) {
        end(&process);
        return Err(("job", code));
    }
    if let Some(Err(code)) = start.before.map(|before| before(process.0)) {
        end(&process);
        return Err(("before", code));
    }
    // SAFETY: the thread handle is the live one the start returned.
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        let code = last();
        end(&process);
        return Err(("resume", code));
    }
    Ok((process, made.dwProcessId))
}
