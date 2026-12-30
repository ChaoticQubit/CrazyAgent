#![cfg(windows)]

#[expect(dead_code, reason = "these rows need only a part of it")]
mod agent_windows;
#[path = "logon_windows/keys.rs"]
mod keys;
#[path = "logon_windows/kinds.rs"]
mod kinds;

use agent_windows::{Agent, user_folder};
use crazyagent_win_sandbox::ProcessTree;
use crazyagent_win_sandbox::profile::Capability;
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JobObjectBasicProcessIdList, QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const HELPER: &str = "crazyagent-win-boundary.exe";
const ROLE: &str = "CRAZYAGENT_TEST_ROLE";
/// The longest a row waits for one thing to show or to end.
const STEP: Duration = Duration::from_secs(40);
const PAUSE: Duration = Duration::from_millis(20);
const ECHO_EXIT: i32 = 9;
const ECHO_BYTES: usize = 200 * 1024;
const OUTSIDE: &str = "outside.bin";
const INSIDE: &str = "inside.bin";

fn agent(name: &str, top: &Path) -> Agent {
    Agent::below(
        &format!("crazyagent.test.logon.{name}"),
        vec![Capability::AgentPlaces],
        &top.join("shop"),
        &top.join("grants"),
        &[],
    )
}

/// This test program in the agent's box, where it plays one of the roles of [`plays_a_role`].
fn inside(agent: &Agent, role: &str) -> Command {
    let program = agent.home.join("inside.exe");
    if !program.is_file() {
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    }
    let args = ["plays_a_role", "--exact", "--nocapture"];
    let mut command = agent.command(program.to_str().unwrap(), &args);
    command.env(ROLE, role);
    command
}

/// The program the rows start in the box; without its variable it does nothing.
#[test]
fn plays_a_role() {
    match std::env::var(ROLE).as_deref() {
        Ok("runs") => {
            let mut below = Command::new(std::env::current_exe().unwrap())
                .args(["plays_a_role", "--exact"])
                .env(ROLE, "waits")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            println!("\nIDS {} {}", std::process::id(), below.id());
            std::io::stdin().read_line(&mut String::new()).unwrap();
            drop(below.stdin.take());
            below.wait().unwrap();
        }
        Ok("waits") => {
            std::io::stdin().read_line(&mut String::new()).unwrap();
        }
        Ok("echoes") => {
            let mut heard = Vec::new();
            std::io::stdin().read_to_end(&mut heard).unwrap();
            std::io::stdout().write_all(&heard).unwrap();
            std::io::stderr().write_all(&heard).unwrap();
            std::process::exit(ECHO_EXIT);
        }
        Ok("nothing") => {}
        Ok("asks") => println!("\nWORDS outside word: {}", said(&read(OUTSIDE))),
        Ok("keeps") => {
            println!("\nWORDS box: {}", keys::logon());
            println!("WORDS outside word: {}", said(&read(OUTSIDE)));
            let kept = sealed(b"inside");
            println!("WORDS kept a word: {}", kept.is_ok());
            fs::write(INSIDE, kept.unwrap_or_default()).unwrap();
            println!("WORDS own word: {}", said(&read(INSIDE)));
        }
        Ok("reads") => println!("\nWORDS own word later: {}", said(&read(INSIDE))),
        Ok(role) => panic!("unknown role {role}"),
        Err(_) => {}
    }
}

/// Every process of this computer: its number, its parent's and its program's name.
fn processes() -> Vec<(u32, u32, String)> {
    // SAFETY: the call takes plain values.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert_ne!(snapshot, INVALID_HANDLE_VALUE);
    // SAFETY: the snapshot is new and owned here alone.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is live and the entry carries its own size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        let name = entry.szExeFile.split(|unit| *unit == 0).next().unwrap();
        let name = String::from_utf16_lossy(name);
        found.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
        // SAFETY: as for the first entry.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    found
}

fn opened(pid: u32) -> OwnedHandle {
    // SAFETY: the call takes plain values.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!process.is_null(), "{}", std::io::Error::last_os_error());
    // SAFETY: the handle is new and owned here alone.
    unsafe { OwnedHandle::from_raw_handle(process) }
}

fn gone(process: &OwnedHandle, limit: Duration) -> bool {
    // SAFETY: the handle is live and was opened for waiting.
    let waited = unsafe { WaitForSingleObject(process.as_raw_handle(), limit.as_millis() as u32) };
    waited == WAIT_OBJECT_0
}

/// A job a helper is put in before the host's own, to read who is in it.
struct Outer(OwnedHandle);

impl Outer {
    fn new(helper: &Child) -> Self {
        // SAFETY: no name and no security are allowed values.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!job.is_null());
        // SAFETY: the handle is new and owned here alone.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        // SAFETY: both handles are live.
        let put = unsafe { AssignProcessToJobObject(job.as_raw_handle(), helper.as_raw_handle()) };
        assert_ne!(put, 0, "{}", std::io::Error::last_os_error());
        Self(job)
    }

    fn members(&self) -> Vec<u32> {
        let mut words = [0_usize; 128];
        // SAFETY: the job is live and the buffer is writable for the size passed.
        let read = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicProcessIdList,
                words.as_mut_ptr().cast(),
                size_of_val(&words) as u32,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: Windows wrote this structure into the aligned buffer.
        let list = unsafe { &*words.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
        let first = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        let ids = &words[first / size_of::<usize>()..];
        let ids = &ids[..list.NumberOfProcessIdsInList as usize];
        ids.iter().map(|pid| *pid as u32).collect()
    }
}

/// One agent whose helper was started as the host does it: suspended, then held in a job.
struct Held {
    helper: Child,
    outer: Outer,
    tree: ProcessTree,
    second: u32,
    boxed: [u32; 2],
}

impl Held {
    /// Starts the agent with a program below it. Input: the agent.
    fn new(agent: &Agent) -> Self {
        let mut helper = inside(agent, "runs")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let outer = Outer::new(&helper);
        let tree = ProcessTree::hold(&helper).unwrap();
        let ids = BufReader::new(helper.stdout.take().unwrap())
            .lines()
            .find_map(|line| line.unwrap().strip_prefix("IDS ").map(str::to_owned))
            .expect("the agent runs");
        let (own, below) = ids.split_once(' ').unwrap();
        let boxed = [own, below].map(|id| id.parse().unwrap());
        let all = processes();
        let find = |pid: u32| all.iter().find(|(it, ..)| *it == pid).cloned();
        let second = find(boxed[0]).unwrap().1;
        let (_, parent, name) = find(second).expect("the second helper runs");
        assert_eq!(name, HELPER);
        assert_ne!(second, helper.id());
        println!(
            "LOGON first helper {} second {second}, whose parent is {parent} {:?}; box {boxed:?}",
            helper.id(),
            find(parent).map(|(.., name)| name)
        );
        Self {
            helper,
            outer,
            tree,
            second,
            boxed,
        }
    }
}

/// The host's job holds the second helper, the agent and what the agent started, counts them, and
/// says it ended only when they have.
#[test]
fn the_hosts_job_counts_the_second_helper_and_the_box() {
    let top = user_folder();
    let mut held = Held::new(&agent("job", top.path()));
    let all = [held.helper.id(), held.second, held.boxed[0], held.boxed[1]];
    let members = held.outer.members();
    println!("LOGON the host's job holds {members:?}");
    for pid in all {
        assert!(members.contains(&pid), "{pid} is not in {members:?}");
    }
    let until = Instant::now() + STEP;
    while held.tree.active_processes().unwrap() as usize != held.outer.members().len() {
        assert!(Instant::now() < until, "the two jobs differ");
        std::thread::sleep(PAUSE);
    }
    let processes = all.map(opened);
    while !held.tree.ended().unwrap() {
        assert!(Instant::now() < until, "the job never ended");
        std::thread::sleep(PAUSE);
    }
    for (pid, process) in all.iter().zip(&processes) {
        assert!(gone(process, Duration::from_secs(1)), "{pid} still runs");
    }
    held.helper.wait().unwrap();
}

/// Prints whether a box starts a program from a folder it may not read, and what of the program's
/// file it can open then.
#[test]
#[ignore = "a measurement"]
fn a_program_the_box_may_not_read_is_measured() {
    let top = user_folder();
    let agent = agent("unread", top.path());
    let program = top.path().join("unread.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let path = program.to_str().unwrap().to_owned();
    let done = agent
        .command(&path, &["plays_a_role", "--exact", "--nocapture"])
        .env(ROLE, "echoes")
        .output()
        .unwrap();
    println!("UNREAD {:?}", done.status.code());
    println!("UNREAD {}", String::from_utf8_lossy(&done.stderr).trim());
    println!("UNREAD opens it: {:?}", agent.asks(&[(1, path)]));
}

#[test]
fn asked_from_inside() {
    agent_windows::answer();
}

/// A word Windows encrypts for whoever runs this. Output: the encrypted word, or the error's code.
fn sealed(word: &[u8]) -> Result<Vec<u8>, i32> {
    crypt(word, |given, made| {
        // SAFETY: both structures outlive the call, and `given` names readable bytes.
        unsafe {
            let (none, nothing) = (std::ptr::null(), std::ptr::null());
            let flags = CRYPTPROTECT_UI_FORBIDDEN;
            CryptProtectData(
                given,
                std::ptr::null(),
                none,
                nothing,
                std::ptr::null(),
                flags,
                made,
            )
        }
    })
}

fn unsealed(sealed: &[u8]) -> Result<Vec<u8>, i32> {
    crypt(sealed, |given, made| {
        // SAFETY: both structures outlive the call, and `given` names readable bytes.
        unsafe {
            let (none, nothing) = (std::ptr::null(), std::ptr::null());
            let flags = CRYPTPROTECT_UI_FORBIDDEN;
            let name = std::ptr::null_mut();
            CryptUnprotectData(given, name, none, nothing, std::ptr::null(), flags, made)
        }
    })
}

fn crypt(
    bytes: &[u8],
    call: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32,
) -> Result<Vec<u8>, i32> {
    let given = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut made = CRYPT_INTEGER_BLOB::default();
    if call(&given, &mut made) == 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap());
    }
    // SAFETY: Windows wrote these bytes and hands them over; they are freed once, after the copy.
    unsafe {
        let copy = std::slice::from_raw_parts(made.pbData, made.cbData as usize).to_vec();
        LocalFree(made.pbData.cast());
        Ok(copy)
    }
}

fn read(name: &str) -> Result<Vec<u8>, i32> {
    unsealed(&fs::read(name).unwrap())
}

fn said(word: &Result<Vec<u8>, i32>) -> String {
    match word {
        Ok(word) => format!("read {}", String::from_utf8_lossy(word)),
        Err(code) => format!("refused, error {code}"),
    }
}

/// Everything in a folder and below it: each file's contents and when it was changed.
fn files(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)
            .into_iter()
            .flatten()
            .map(Result::unwrap)
        {
            let (path, facts) = (entry.path(), entry.metadata().unwrap());
            if facts.is_dir() {
                folders.push(path);
            } else {
                let changed = facts.modified().unwrap();
                found.insert(path.clone(), (fs::read(path).unwrap(), changed));
            }
        }
    }
    found
}

/// Prints which files are new or changed since `before`, by name only.
fn differences(
    when: &str,
    before: &BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
    after: &BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
) {
    println!(
        "KEYS {when}: {} files, {} before",
        after.len(),
        before.len()
    );
    for (path, now) in after {
        let how = match before.get(path) {
            None => "new",
            Some(then) if then.0 != now.0 => "other contents",
            Some(then) if then.1 != now.1 => "written again",
            Some(_) => continue,
        };
        println!("KEYS {when}: {} is {how}", path.display());
    }
    for path in before.keys().filter(|path| !after.contains_key(*path)) {
        println!("KEYS {when}: {} is gone", path.display());
    }
}

/// A box that keeps an encrypted word, and more boxes after it, leave the user's own keys as they
/// are, and what he encrypted, before and after, is read as ever. It prints whether a later start
/// reads the box's word.
#[test]
fn the_users_key_folder_and_his_words_are_unchanged_after_a_box_kept_a_word() {
    let folder = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let keys = folder("APPDATA").join(r"Microsoft\Protect");
    let packages = folder("LOCALAPPDATA").join("Packages");
    let top = user_folder();
    let agent = agent("words", top.path());
    let word = sealed(b"outside").unwrap();
    fs::write(agent.project.join(OUTSIDE), &word).unwrap();
    let before = files(&keys);
    assert!(
        !before.is_empty(),
        "the user has keys in {}",
        keys.display()
    );
    for role in ["keeps", "reads", "keeps", "reads"] {
        let done = inside(&agent, role).output().unwrap();
        println!("{}", String::from_utf8_lossy(&done.stdout));
        assert!(done.status.success(), "{done:?}");
        differences(&format!("after a box that {role}"), &before, &files(&keys));
    }
    let own = packages.join("crazyagent.test.logon.words");
    differences("in the box's own folder", &BTreeMap::new(), &files(&own));
    let now = read(agent.project.join(OUTSIDE).to_str().unwrap());
    println!("WORDS the user's own word after it: {}", said(&now));
    let new = sealed(b"later").and_then(|word| unsealed(&word));
    println!("WORDS a new word of the user: {}", said(&new));
    let after = files(&keys);
    differences("after the user kept a new word", &before, &after);
    assert_eq!(now, Ok(b"outside".to_vec()));
    assert_eq!(new, Ok(b"later".to_vec()));
    assert!(before == after, "the user's keys are what they were");
}

/// The agent has the host's three pipes, each whole and by itself, through both helpers: more than a
/// pipe holds goes in and comes out, the end of the input arrives, and the exit code comes back. An
/// input from the null device ends at once. What the second helper refuses is said once.
#[test]
fn the_second_helper_reads_and_writes_the_hosts_pipes() {
    let top = user_folder();
    let agent = agent("pipes", top.path());
    let line: String = (0..ECHO_BYTES)
        .map(|at| char::from(b'0' + (at % 10) as u8))
        .collect();
    let mut helper = inside(&agent, "echoes")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = helper.stdin.take().unwrap();
    let typed = line.clone();
    let writer = std::thread::spawn(move || input.write_all(typed.as_bytes()));
    let done = helper.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert_eq!(done.status.code(), Some(ECHO_EXIT));
    assert_eq!(String::from_utf8_lossy(&done.stderr), line);
    let shown = String::from_utf8_lossy(&done.stdout);
    assert_eq!(shown.matches(&line).count(), 1, "{} bytes", shown.len());

    let done = inside(&agent, "echoes").output().unwrap();
    assert_eq!(done.status.code(), Some(ECHO_EXIT), "{done:?}");
    assert!(done.stderr.is_empty(), "{done:?}");

    let missing = agent.home.join("missing.exe");
    let done = agent.runs(missing.to_str().unwrap(), &[]);
    let said = String::from_utf8_lossy(&done.stderr);
    println!("{said}");
    assert_eq!(done.status.code(), Some(i32::from(REFUSED_EXIT)));
    let refusal = "agent not started: could not start the agent (Windows error 2)";
    assert_eq!(said.matches(refusal).count(), 1);
    assert_eq!(said.trim().lines().count(), 1);
}
