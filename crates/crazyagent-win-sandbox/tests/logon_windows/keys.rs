use super::agent_windows::{Agent, GIT, user_folder};
use super::{BTreeMap, INSIDE, OUTSIDE, ROLE, SystemTime, files, inside, read, said, sealed};
use crazyagent_win_sandbox::container_sid;
use crazyagent_win_sandbox::profile::Capability;
use std::fs;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_STATISTICS, TokenGroups, TokenStatistics,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_LOGON_ID;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const TURNS: usize = 10;
/// A folder with `node.exe`, and the full paths of the two harnesses, when the run has them.
const NODE: &str = "CRAZYAGENT_TEST_NODE";
const CLAUDE: &str = "CRAZYAGENT_TEST_CLAUDE";
const CODEX: &str = "CRAZYAGENT_TEST_CODEX";
const SITE: &str = "https://github.com";

/// One program an agent may run in its box: its label, its path, its arguments and, for this test
/// program, the role it plays.
pub struct Program {
    pub label: &'static str,
    pub path: String,
    pub args: Vec<String>,
    pub role: &'static str,
}

/// An agent that may use the network, and the test program in its home.
pub fn agent(name: &str, top: &Path) -> Agent {
    let agent = Agent::below(
        &container(name),
        vec![Capability::AgentPlaces, Capability::InternetClient],
        &top.join("shop"),
        &top.join("grants"),
        &[],
    );
    fs::write(agent.project.join(OUTSIDE), sealed(b"outside").unwrap()).unwrap();
    let ready = inside(&agent, "nothing").output().unwrap();
    assert!(ready.status.success(), "{ready:?}");
    agent
}

pub fn container(name: &str) -> String {
    format!("crazyagent.test.logon.{name}")
}

/// What agents and their tools do that may use the user's keys.
pub fn programs(agent: &Agent) -> Vec<Program> {
    let system = |name: &str| format!(r"{}\System32\{name}", std::env::var("SystemRoot").unwrap());
    let own = agent.home.join("inside.exe").to_str().unwrap().to_owned();
    let role = |label, role| Program {
        label,
        path: own.clone(),
        args: ["plays_a_role", "--exact", "--nocapture"]
            .map(str::to_owned)
            .to_vec(),
        role,
    };
    let runs = |label, path: String, args: &[&str]| Program {
        label,
        path,
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        role: "nothing",
    };
    let shell = |label, line: &str| {
        let path = system(r"WindowsPowerShell\v1.0\powershell.exe");
        runs(label, path, &["-NoLogo", "-NoProfile", "-Command", line])
    };
    let mut all = vec![
        role("nothing", "nothing"),
        role("keeps-a-word", "keeps"),
        role("reads-its-word", "reads"),
        role("reads-the-users-word", "asks"),
        runs(
            "curl",
            system("curl.exe"),
            &["-sS", "-o", "NUL", "-w", "%{http_code}", SITE],
        ),
        shell(
            "powershell-web",
            &format!("(Invoke-WebRequest -UseBasicParsing {SITE}).StatusCode"),
        ),
        shell(
            "powershell-secret-in-memory",
            "$s = ConvertTo-SecureString 'word' -AsPlainText -Force; $s.Length",
        ),
        shell(
            "powershell-secret-as-text",
            "(ConvertTo-SecureString 'word' -AsPlainText -Force | ConvertFrom-SecureString).Length",
        ),
        shell(
            "powershell-stored-key",
            "$n = [guid]::NewGuid().ToString(); Add-Type -AssemblyName System.Core; \
             $k = [Security.Cryptography.CngKey]::Create('ECDsaP256', $n); $k.KeyName -eq $n; \
             $k.Delete()",
        ),
        runs(
            "windows-sign-in-store",
            system("cmdkey.exe"),
            &["/generic:crazyagent-row", "/user:row", "/pass:row"],
        ),
        runs("git", GIT.into(), &["--version"]),
        runs(
            "git-https",
            GIT.into(),
            &["ls-remote", "https://github.com/git/git", "HEAD"],
        ),
        runs(
            "git-https-by-windows",
            GIT.into(),
            &[
                "-c",
                "http.sslBackend=schannel",
                "ls-remote",
                "https://github.com/git/git",
                "HEAD",
            ],
        ),
    ];
    if let Ok(folder) = std::env::var(NODE) {
        let line = format!("fetch('{SITE}').then((answer) => console.log(answer.status))");
        all.push(runs("node", format!(r"{folder}\node.exe"), &["-e", &line]));
    }
    for (label, name) in [("claude", CLAUDE), ("codex", CODEX)] {
        if let Ok(path) = std::env::var(name) {
            all.push(runs(label, path, &["--version"]));
        }
    }
    all
}

/// The user's keys: each file, its contents and when it was changed.
pub fn keys() -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    files(&key_folder())
}

fn key_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap()).join(r"Microsoft\Protect")
}

/// How many key files there are and the first bytes of the name of the one Windows uses next.
fn state() -> (usize, String) {
    let keys = keys();
    let next = keys
        .iter()
        .find(|(path, _)| path.ends_with("Preferred"))
        .map(|(_, (bytes, _))| {
            bytes[..4]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        });
    (keys.len(), next.unwrap_or_default())
}

pub fn line(bytes: &[u8]) -> String {
    let text: String = String::from_utf8_lossy(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    text.chars().take(300).collect()
}

/// The logon this process runs in and the group that stands for it on access lists.
pub fn logon() -> String {
    let mut token = std::ptr::null_mut();
    // SAFETY: the answer outlives the call.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    assert_ne!(opened, 0);
    // SAFETY: the token is new and owned here alone.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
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
        assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
        words
    };
    let words = ask(TokenStatistics);
    // SAFETY: Windows wrote this structure into the aligned buffer.
    let id = unsafe { &*words.as_ptr().cast::<TOKEN_STATISTICS>() }.AuthenticationId;
    let words = ask(TokenGroups);
    // SAFETY: Windows wrote this structure into the aligned buffer, with as many groups as it says.
    let groups = unsafe {
        let list = &*words.as_ptr().cast::<TOKEN_GROUPS>();
        std::slice::from_raw_parts(list.Groups.as_ptr(), list.GroupCount as usize)
    };
    let own: Vec<String> = groups
        .iter()
        .filter(|group| group.Attributes & SE_GROUP_LOGON_ID as u32 == SE_GROUP_LOGON_ID as u32)
        .map(|group| {
            // SAFETY: a logon's SID has three parts after its 8 bytes, in the live buffer.
            let parts = unsafe { std::slice::from_raw_parts(group.Sid.cast::<u32>().add(2), 3) };
            format!("S-1-5-{}-{}-{}", parts[0], parts[1], parts[2])
        })
        .collect();
    format!("logon 0x{:x}{:08x} group {own:?}", id.HighPart, id.LowPart)
}

/// Prints how many key files the user has, and which one Windows uses next, after each of ten turns
/// of a box and the user, for each thing a box does, and whether all his words are still read.
#[test]
#[ignore = "a measurement"]
fn turns_of_a_box_and_the_user_are_measured() {
    println!("TURNS outside: {}", logon());
    let top = user_folder();
    let agent = agent("turns", top.path());
    let first = inside(&agent, "keeps").output().unwrap();
    println!("TURNS first box: {}", line(&first.stdout));
    let mut words = Vec::new();
    for program in programs(&agent) {
        let args: Vec<&str> = program.args.iter().map(String::as_str).collect();
        let mut counts = vec![format!("{:?}", state())];
        for turn in 0..TURNS {
            let done = agent
                .command(&program.path, &args)
                .env(ROLE, program.role)
                .output()
                .unwrap();
            if turn == 0 {
                println!(
                    "TURNS {} ended with {:?}: {} {}",
                    program.label,
                    done.status.code(),
                    line(&done.stdout),
                    line(&done.stderr)
                );
            }
            let boxed = state();
            words.push(sealed(format!("word {}", words.len()).as_bytes()).unwrap());
            let (count, next) = state();
            counts.push(format!("{}/{} {count}/{next}", boxed.0, boxed.1));
        }
        println!("TURNS {} box, user: {}", program.label, counts.join(", "));
    }
    let whole = words
        .iter()
        .enumerate()
        .filter(|(at, word)| super::unsealed(word) == Ok(format!("word {at}").into_bytes()))
        .count();
    println!("TURNS the user reads {whole} of {} words", words.len());
    let kept = agent.project.join(INSIDE);
    println!(
        "TURNS the user reads the box's word: {}",
        said(&read(kept.to_str().unwrap()))
    );
}

/// Prints whether a box still adds to the user's keys while an entry on their folder refuses writing
/// to the system, to the user, to every container or to this one, and what the user can still do.
/// Each entry is taken back.
#[test]
#[ignore = "a measurement"]
fn an_entry_on_the_key_folder_is_measured() {
    let top = user_folder();
    let agent = agent("closed", top.path());
    let one: Vec<String> = container_sid(&container("closed")).unwrap()[8..]
        .chunks(4)
        .map(|part| u32::from_le_bytes(part.try_into().unwrap()).to_string())
        .collect();
    let folder = keys()
        .keys()
        .find(|path| path.ends_with("Preferred"))
        .and_then(|path| path.parent().map(Path::to_owned))
        .expect("the user has keys");
    let user = folder.file_name().unwrap().to_str().unwrap().to_owned();
    for (label, who) in [
        ("nobody", None),
        ("the system", Some("S-1-5-18".to_owned())),
        ("the user", Some(user)),
        ("every container", Some("S-1-15-2-1".to_owned())),
        ("this container", Some(format!("S-1-15-{}", one.join("-")))),
    ] {
        let own = sealed(b"before").unwrap();
        let entry = |args: &[&str]| {
            let done = Command::new("icacls")
                .arg(&folder)
                .args(args)
                .output()
                .unwrap();
            (done.status.success(), line(&done.stderr))
        };
        let set = who
            .as_ref()
            .map(|who| entry(&["/deny", &format!("*{who}:(OI)(CI)(WD,AD,WEA,WA,DE,DC)")]));
        let before = state();
        let boxed = inside(&agent, "keeps").output().unwrap();
        let after = state();
        let new = sealed(b"during").map(|word| super::unsealed(&word).is_ok());
        let old = super::unsealed(&own).is_ok();
        let taken = who
            .as_ref()
            .map(|who| entry(&["/remove:d", &format!("*{who}")]));
        println!(
            "CLOSED to {label}: set {set:?}; keys {before:?} then {after:?}; box: {}; user: new \
             word {new:?}, old word read {old}; taken back {taken:?}",
            line(&boxed.stdout)
        );
    }
}
