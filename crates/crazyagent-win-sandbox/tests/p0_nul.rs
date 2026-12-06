#![cfg(windows)]

use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability, Guard, Guarded, check_path};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, GetLastError, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    READ_CONTROL,
};

const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-win-boundary");
const CHILD_ENV: &str = "CRAZYAGENT_P0_NUL_CHILD";
const CHILD: [&str; 5] = [
    "p0_nul_child",
    "--exact",
    "--nocapture",
    "--test-threads",
    "1",
];
const NUL: &str = r"\\.\NUL";
const NUL_OBJECT: &str = r"\\?\GLOBALROOT\Device\Null";
const O_RDWR: i32 = 2;
const OPENS: usize = 4;
const CASES: [(&str, bool, bool); 4] = [
    ("agent-none", true, false),
    ("agent-internet", true, true),
    ("bare-none", false, false),
    ("bare-internet", false, true),
];

unsafe extern "C" {
    fn _wopen(path: *const u16, flags: i32, ...) -> i32;
    fn _close(fd: i32) -> i32;
    fn _errno() -> *mut i32;
}

/// UTF-16 text with a trailing zero for a Win32 or CRT call. Input: the text. Output: the
/// words.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opens `path` through `CreateFileW` with `access` and closes it again. Relies on `name`
/// staying alive for the call and on closing only a handle the call returned. Inputs: the
/// path and the access mask. Output: `ok`, or `err` with the `GetLastError` code.
fn open_handle(path: &str, access: u32) -> String {
    let name = wide(path);
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return format!("err {}", unsafe { GetLastError() });
    }
    unsafe { CloseHandle(handle) };
    "ok".into()
}

/// Opens `path` the way Git for Windows opens `/dev/null`: the CRT `_wopen` read-write.
/// Relies on `name` staying alive for the call and on closing only a descriptor it returned.
/// Input: the path. Output: `ok`, or `err` with `errno` and `GetLastError`.
fn open_crt(path: &str) -> String {
    let name = wide(path);
    let fd = unsafe { _wopen(name.as_ptr(), O_RDWR) };
    if fd < 0 {
        let errno = unsafe { *_errno() };
        let last = unsafe { GetLastError() };
        return format!("err errno {errno} last {last}");
    }
    unsafe { _close(fd) };
    "ok".into()
}

/// The four opens of the null device this probe reports, each as one line naming where it
/// ran. Input: the place label. Output: the four result lines.
fn opens(place: &str) -> Vec<String> {
    vec![
        format!("P0 OPEN {place} read => {}", open_handle(NUL, GENERIC_READ)),
        format!(
            "P0 OPEN {place} write => {}",
            open_handle(NUL, GENERIC_WRITE)
        ),
        format!(
            "P0 OPEN {place} read-write => {}",
            open_handle(NUL, GENERIC_READ | GENERIC_WRITE)
        ),
        format!("P0 OPEN {place} wopen-nul-rdwr => {}", open_crt("nul")),
    ]
}

/// The owner, group, DACL and label of `path` as SDDL, read through a `READ_CONTROL` handle.
/// Relies on freeing only the buffers the calls allocated, once each. Input: the path.
/// Output: the SDDL text, or which step failed and its code.
fn sddl(path: &str) -> String {
    let name = wide(path);
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return format!("open err {}", unsafe { GetLastError() });
    }
    let info = OWNER_SECURITY_INFORMATION
        | GROUP_SECURITY_INFORMATION
        | DACL_SECURITY_INFORMATION
        | LABEL_SECURITY_INFORMATION;
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let read = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    unsafe { CloseHandle(handle) };
    if read != 0 {
        return format!("read err {read}");
    }
    let mut text: *mut u16 = std::ptr::null_mut();
    let mut len = 0u32;
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            info,
            &mut text,
            &mut len,
        )
    };
    let answer = if converted == 0 {
        format!("convert err {}", unsafe { GetLastError() })
    } else {
        let words = unsafe { std::slice::from_raw_parts(text, len as usize) };
        let found = String::from_utf16_lossy(words)
            .trim_end_matches('\0')
            .to_owned();
        unsafe { LocalFree(text.cast()) };
        found
    };
    unsafe { LocalFree(descriptor) };
    answer
}

/// A path as the plain drive text a boundary profile takes. Input: the path. Output: the
/// text, checked by the crate's own path rule.
fn plain(path: &Path) -> String {
    let text = path.to_str().unwrap().to_owned();
    assert_eq!(check_path(&text), Ok(()), "{text}");
    text
}

/// Writes one probe case's profile under `root`: an agent-shaped profile (project, home and
/// tmp writable, a read-only context folder, a hidden key folder) or a bare one (one empty
/// writable folder), with or without `internetClient`. Inputs: the root, the case name and
/// the two switches. Output: the profile file and the folder the probe runs from.
fn profile(root: &Path, name: &str, agent: bool, internet: bool) -> (PathBuf, PathBuf) {
    let base = root.join(name);
    let grants = base.join("grants");
    let work = base.join("work");
    for folder in [&grants, &work] {
        fs::create_dir_all(folder).unwrap();
    }
    let mut write_roots = vec![plain(&work)];
    let mut guarded = Vec::new();
    if agent {
        let project = base.join("project");
        let tmp = base.join("tmp");
        let keys = base.join("owner").join(".ssh");
        for folder in [&project.join("context"), &tmp, &keys] {
            fs::create_dir_all(folder).unwrap();
        }
        write_roots.push(plain(&project));
        write_roots.push(plain(&tmp));
        guarded.push(Guarded {
            path: plain(&project.join("context")),
            guard: Guard::ReadOnly,
        });
        guarded.push(Guarded {
            path: plain(&keys),
            guard: Guard::Hidden,
        });
    }
    let profile = BoundaryProfile {
        container: format!("crazyagent.p0-{name}"),
        capabilities: if internet {
            vec![Capability::InternetClient]
        } else {
            Vec::new()
        },
        read_roots: Vec::new(),
        write_roots,
        guarded,
        active_processes: 32,
        grants: plain(&grants),
    };
    let path = base.join("agent.profile");
    fs::write(&path, profile.encode().unwrap()).unwrap();
    (path, work)
}

/// Starts `program` with `args` through the boundary helper under `profile`, from `work`.
/// Inputs: the profile, the folder, the program, its arguments and an optional child label.
/// Output: what the run printed and its exit.
fn boundary(
    profile: &Path,
    work: &Path,
    program: &Path,
    args: &[&str],
    label: Option<&str>,
) -> Output {
    let mut command = Command::new(HELPER);
    command
        .arg("--profile")
        .arg(profile)
        .arg("--")
        .arg(program)
        .args(args)
        .current_dir(work)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(label) = label {
        command.env(CHILD_ENV, label);
    }
    command.output().unwrap()
}

/// The git on this runner's PATH, as `where.exe` names it first. Output: the path.
fn git() -> PathBuf {
    let found = Command::new("where.exe").arg("git").output().unwrap();
    let text = String::from_utf8_lossy(&found.stdout);
    let first = text.lines().next().unwrap_or_default().trim();
    assert!(!first.is_empty(), "no git on PATH: {found:?}");
    PathBuf::from(first)
}

/// The probe: prints the null device's security descriptor, the four opens outside any
/// container, the four opens inside each of the four boundary cases, and `git --version`
/// inside the agent case without capabilities. A denied open is data; the row fails only
/// when a case printed fewer than its four result lines.
#[test]
fn p0_nul_probe() {
    if std::env::var_os(CHILD_ENV).is_some() {
        return;
    }
    println!("P0 SDDL {NUL} => {}", sddl(NUL));
    println!("P0 SDDL {NUL_OBJECT} => {}", sddl(NUL_OBJECT));
    let outside = opens("outside");
    for line in &outside {
        println!("{line}");
    }
    let temp = tempfile::tempdir().unwrap();
    let mut printed = 0;
    let mut agent_none = None;
    for (name, agent, internet) in CASES {
        let (profile_path, work) = profile(temp.path(), name, agent, internet);
        let probe = work.join("p0-nul.exe");
        fs::copy(std::env::current_exe().unwrap(), &probe).unwrap();
        let out = boundary(&profile_path, &work, &probe, &CHILD, Some(name));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("P0 OPEN "))
            .collect();
        for line in &lines {
            println!("{line}");
        }
        println!(
            "P0 CASE {name} helper exit {:?} lines {}",
            out.status.code(),
            lines.len()
        );
        if lines.len() != OPENS {
            println!(
                "P0 CASE {name} stderr {:?}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        printed += lines.len();
        if name == "agent-none" {
            agent_none = Some((profile_path, work));
        }
    }
    let (profile_path, work) = agent_none.unwrap();
    let program = git();
    let out = boundary(&profile_path, &work, &program, &["--version"], None);
    println!(
        "P0 GIT agent-none {} exit {:?} stdout {:?} stderr {:?}",
        program.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(outside.len(), OPENS);
    assert_eq!(
        printed,
        CASES.len() * OPENS,
        "every boundary case printed its four opens"
    );
}

/// The child the probe starts inside each boundary case: makes the four opens and prints
/// one line each; without its label in the environment, as in a normal run, it does nothing.
#[test]
fn p0_nul_child() {
    let Ok(label) = std::env::var(CHILD_ENV) else {
        return;
    };
    for line in opens(&label) {
        println!("{line}");
    }
}
