use super::agent_windows::user_folder;
use super::keys::{Program, agent, container, keys, line, logon, programs};
use super::{ROLE, sealed};
use crazyagent_win_sandbox::container_sid;
use crazyagent_win_sandbox::profile::Capability;
use std::ffi::c_void;
use std::fs::{self, File};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DeriveCapabilitySidsFromName, GetTokenInformation, PSID,
    SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, TOKEN_ALL_ACCESS, TOKEN_GROUPS, TOKEN_USER,
    TokenGroups, TokenUser,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::{SE_GROUP_ENABLED, SE_GROUP_INTEGRITY};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    CreateProcessWithLogonW, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess,
    INFINITE, InitializeProcThreadAttributeList, LOGON_NETCREDENTIALS_ONLY, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

const KIND: &str = "CRAZYAGENT_TEST_KIND";
const LINE: &str = "CRAZYAGENT_TEST_LINE";
const BOX: &str = "CRAZYAGENT_TEST_BOX";
const LIMIT: u32 = 60_000;
/// The kinds of box: as today; with a token that Windows takes for a restricted one, though every
/// group of the user is on its second list; and two less privileged ones, without and with the
/// capability for Windows' services that keep keys.
const KINDS: [&str; 4] = ["today", "restricted", "less", "less-with-keys"];
const LESS: [&str; 4] = [
    "registryRead",
    "lpacCom",
    "lpacInstrumentation",
    "lpacServicesManagement",
];
const KEYS: &str = "lpacCryptoServices";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn failed(step: &str) -> String {
    format!("{step}: {}", std::io::Error::last_os_error())
}

fn inheritable(file: &File) -> HANDLE {
    let handle: RawHandle = file.as_raw_handle();
    // SAFETY: the file is open.
    let set = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    assert_ne!(set, 0);
    handle
}

/// Waits for a process that was made stopped, lets it run in a job that ends with this call, and
/// ends it after a minute. Output: its exit code or what went wrong.
fn ended(made: PROCESS_INFORMATION) -> String {
    // SAFETY: both handles are new and owned here alone; no name and no security are allowed values
    // of a job; the limits outlive their call.
    unsafe {
        let process = OwnedHandle::from_raw_handle(made.hProcess);
        let thread = OwnedHandle::from_raw_handle(made.hThread);
        let job = OwnedHandle::from_raw_handle(CreateJobObjectW(null(), null()));
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        );
        assert_ne!(set, 0);
        if AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) == 0 {
            return failed("job");
        }
        assert_ne!(ResumeThread(thread.as_raw_handle()), u32::MAX);
        if WaitForSingleObject(process.as_raw_handle(), LIMIT) != WAIT_OBJECT_0 {
            return "stopped after a minute".into();
        }
        let mut code = 0;
        assert_ne!(GetExitCodeProcess(process.as_raw_handle(), &mut code), 0);
        format!("0x{code:X}")
    }
}

/// Starts [`starts_one_box`] in a logon of its own, with these variables beside this program's.
/// Inputs: the variables, the working folder and the file for all it says. Output: how it ended.
fn in_own_logon(more: &[(&str, &str)], folder: &Path, said: &File) -> String {
    let [name, domain, word] = ["agent", "crazyagent.invalid", "unused"].map(wide);
    let program = std::env::current_exe().unwrap();
    let program = program.to_str().unwrap();
    let mut line = wide(&format!(
        "\"{program}\" kinds::starts_one_box --exact --nocapture"
    ));
    let mut block: Vec<u16> = Vec::new();
    let kept = std::env::vars_os().filter(|(name, _)| !more.iter().any(|(new, _)| name == new));
    for (name, value) in kept {
        block.extend(name.encode_wide().chain([u16::from(b'=')]));
        block.extend(value.encode_wide().chain([0]));
    }
    for (name, value) in more {
        block.extend(wide(&format!("{name}={value}")));
    }
    block.push(0);
    let nothing = File::open("NUL").unwrap();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: inheritable(&nothing),
        hStdOutput: inheritable(said),
        hStdError: inheritable(said),
        ..Default::default()
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: every text and the block end in zero and outlive the call; the handles are live.
    let started = unsafe {
        CreateProcessWithLogonW(
            name.as_ptr(),
            domain.as_ptr(),
            word.as_ptr(),
            LOGON_NETCREDENTIALS_ONLY,
            wide(program).as_ptr(),
            line.as_mut_ptr(),
            CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr().cast(),
            wide(folder.to_str().unwrap()).as_ptr(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return failed("logon");
    }
    ended(made)
}

/// The SID of a capability by its name; it is never freed, as this program ends soon.
fn capability(name: &str) -> PSID {
    let (mut groups, mut group_count) = (null_mut(), 0);
    let (mut sids, mut count) = (null_mut(), 0);
    // SAFETY: the name ends in a zero and all four answers outlive the call.
    let made = unsafe {
        DeriveCapabilitySidsFromName(
            wide(name).as_ptr(),
            &mut groups,
            &mut group_count,
            &mut sids,
            &mut count,
        )
    };
    assert!(made != 0 && count == 1, "{}", failed(name));
    // SAFETY: Windows wrote one SID pointer there.
    unsafe { *sids }
}

fn token() -> OwnedHandle {
    let mut token = null_mut();
    // SAFETY: the answer outlives the call.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) };
    assert_ne!(opened, 0, "{}", failed("token"));
    // SAFETY: the token is new and owned here alone.
    unsafe { OwnedHandle::from_raw_handle(token) }
}

/// This process's token with a second list that names the user and every group he is in, so that it
/// may do the same and is still a restricted one.
fn restricted(token: &OwnedHandle) -> OwnedHandle {
    let ask = |class| {
        let mut words = vec![0_u64; 2048];
        let mut size = 0;
        // SAFETY: the token is live and the buffer is writable for the size passed.
        let read = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                class,
                words.as_mut_ptr().cast(),
                (words.len() * 8) as u32,
                &mut size,
            )
        };
        assert_ne!(read, 0, "{}", failed("ask"));
        words
    };
    let (user, groups) = (ask(TokenUser), ask(TokenGroups));
    // SAFETY: Windows wrote these structures into the aligned buffers, which outlive the slice.
    let (user, groups) = unsafe {
        let list = &*groups.as_ptr().cast::<TOKEN_GROUPS>();
        let groups = std::slice::from_raw_parts(list.Groups.as_ptr(), list.GroupCount as usize);
        ((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, groups)
    };
    let mut sids = vec![SID_AND_ATTRIBUTES {
        Sid: user,
        Attributes: 0,
    }];
    for group in groups {
        let on = group.Attributes & SE_GROUP_ENABLED as u32 != 0;
        if on && group.Attributes & SE_GROUP_INTEGRITY as u32 == 0 {
            sids.push(SID_AND_ATTRIBUTES {
                Sid: group.Sid,
                Attributes: 0,
            });
        }
    }
    let mut made = null_mut();
    // SAFETY: the token is live and the list and its SIDs outlive the call.
    let done = unsafe {
        CreateRestrictedToken(
            token.as_raw_handle(),
            0,
            0,
            null(),
            0,
            null(),
            sids.len() as u32,
            sids.as_ptr(),
            &mut made,
        )
    };
    assert_ne!(done, 0, "{}", failed("restrict"));
    // SAFETY: the token is new and owned here alone.
    unsafe { OwnedHandle::from_raw_handle(made) }
}

/// Starts a program in a box of this kind, on this program's own output. Inputs: the kind, the
/// container's name and the start line. Output: how it ended.
fn boxed(kind: &str, container: &str, line: &str) -> String {
    let sid = container_sid(container).unwrap();
    let mut names = vec![
        Capability::AgentPlaces.name(),
        Capability::InternetClient.name(),
    ];
    let less = kind.starts_with("less");
    if less {
        names.extend(LESS);
    }
    if kind == "less-with-keys" {
        names.push(KEYS);
    }
    let mut capabilities: Vec<SID_AND_ATTRIBUTES> = names
        .into_iter()
        .map(|name| SID_AND_ATTRIBUTES {
            Sid: capability(name),
            Attributes: SE_GROUP_ENABLED as u32,
        })
        .collect();
    let sid: Vec<u32> = sid
        .chunks(4)
        .map(|part| u32::from_le_bytes(part.try_into().unwrap()))
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid.as_ptr().cast_mut().cast(),
        Capabilities: capabilities.as_mut_ptr(),
        CapabilityCount: capabilities.len() as u32,
        Reserved: 0,
    };
    let opt_out = 1_u32;
    let mut list = vec![0_usize; 256];
    let mut size = size_of_val(list.as_slice());
    let list = list.as_mut_ptr().cast::<c_void>();
    let count = 1 + u32::from(less);
    // SAFETY: the buffer is larger than any list of two and outlives the start below.
    let ready = unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) };
    assert_ne!(ready, 0, "{}", failed("list"));
    let set = |what: u32, value: *const c_void, size: usize| {
        // SAFETY: the list has room for this one, and the value outlives the start below.
        let done = unsafe {
            UpdateProcThreadAttribute(list, 0, what as usize, value, size, null_mut(), null())
        };
        assert_ne!(done, 0, "{}", failed("attribute"));
    };
    set(
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        (&raw const security).cast(),
        size_of_val(&security),
    );
    if less {
        set(
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            (&raw const opt_out).cast(),
            size_of_val(&opt_out),
        );
    }
    let own = token();
    let token = if kind == "restricted" {
        restricted(&own)
    } else {
        own
    };
    let (input, output, error) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    let handles = [
        input.as_raw_handle(),
        output.as_raw_handle(),
        error.as_raw_handle(),
    ];
    for handle in handles {
        // SAFETY: this program was started with these three handles.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: handles[0],
            hStdOutput: handles[1],
            hStdError: handles[2],
            ..Default::default()
        },
        lpAttributeList: list,
    };
    let mut made = PROCESS_INFORMATION::default();
    // SAFETY: the line ends in a zero and is writable, and everything named outlives the call.
    let started = unsafe {
        CreateProcessAsUserW(
            token.as_raw_handle(),
            null(),
            wide(line).as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
            null(),
            null(),
            (&raw const startup).cast(),
            &mut made,
        )
    };
    if started == 0 {
        return failed("start");
    }
    ended(made)
}

/// The program the row below starts in a logon of its own; without its variable it does nothing.
#[test]
fn starts_one_box() {
    let Ok(kind) = std::env::var(KIND) else {
        return;
    };
    let [name, line] = [BOX, LINE].map(|name| std::env::var(name).unwrap());
    let how = boxed(&kind, &name, &line);
    println!("\nBOX ended {how}, starter {}", logon());
}

/// Prints for each kind of box in a logon of its own how each program ends, what it says, and how
/// many key files the user has before and after it. He uses his keys before each start, so that a
/// box that may add one has to.
#[test]
#[ignore = "a measurement"]
fn other_kinds_of_box_are_measured() {
    const { assert!(INFINITE > LIMIT) };
    let top = user_folder();
    let agent = agent("kinds", top.path());
    let container = container("kinds");
    let note = top.path().join("said.txt");
    for kind in KINDS {
        for Program {
            label,
            path,
            args,
            role,
        } in programs(&agent)
        {
            let line_of = args.iter().fold(format!("\"{path}\""), |line, arg| {
                format!("{line} \"{}\"", arg.replace('"', "\\\""))
            });
            sealed(b"own").unwrap();
            let before = keys().len();
            let said = File::create(&note).unwrap();
            let home = agent.home.to_str().unwrap();
            let tmp = agent.root.join("tmp");
            let tmp = tmp.to_str().unwrap();
            let how = in_own_logon(
                &[
                    (KIND, kind),
                    (BOX, &container),
                    (LINE, &line_of),
                    (ROLE, role),
                    ("HOME", home),
                    ("USERPROFILE", home),
                    ("TEMP", tmp),
                    ("TMP", tmp),
                ],
                &agent.project,
                &said,
            );
            drop(said);
            println!(
                "KIND {kind} {label}: keys {before} then {}; {how}; {}",
                keys().len(),
                line(&fs::read(&note).unwrap())
            );
        }
    }
}
