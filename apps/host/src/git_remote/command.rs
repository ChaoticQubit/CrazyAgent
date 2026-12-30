//! The git a clone runs: one that reads no configuration of the owner or the system, asks
//! only the host's credential helper, runs no program a repository or a setting names, and
//! ends with everything it started.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;

/// The wait between two looks at a running program.
pub(super) const POLL: Duration = Duration::from_millis(20);

/// The longest a killed group is waited for.
#[cfg(unix)]
const GONE_TIME: Duration = Duration::from_secs(5);

/// The variables the credential helper needs to reach the Linux desktop's secret store.
const SESSION_BUS: [&str; 2] = ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"];

/// What every git here is told, whoever runs the host.
const TOLD: [(&str, &str); 5] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ASKPASS", ""),
];

/// Starts a git command with a cleared environment, an empty private home and no system or
/// global configuration. Inputs: the words that start git, the empty home and the one
/// protocol it may use. Output: the command, without arguments of its own.
pub(crate) fn git(git: &[OsString], home: &Path, scheme: &str) -> Command {
    let [program, leading @ ..] = git else {
        unreachable!("git is started by a program");
    };
    let mut command = Command::new(program);
    command.env_clear().envs(TOLD).args(leading);
    for name in ["HOME", "XDG_CONFIG_HOME"] {
        command.env(name, home);
    }
    command
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_ALLOW_PROTOCOL", scheme)
        .current_dir(home);
    command.env("PATH", search(Path::new(program)));
    if cfg!(windows) {
        inherit(&mut command, &["SystemRoot"]);
    }
    if cfg!(target_os = "linux") {
        inherit(&mut command, &SESSION_BUS);
    }
    command
}

/// The folders a git finds programs in, never the owner's own list, which can name one that
/// someone else fills: the git's own folder, which was checked with it, and the system's.
/// Input: the git's file. Output: the search path.
#[cfg(windows)]
fn search(program: &Path) -> OsString {
    assert!(program.is_absolute(), "git is started by its whole path");
    let own = program.parent().map(Path::to_path_buf);
    let system = crazyagent_win_sandbox::system_folder().ok();
    std::env::join_paths(own.into_iter().chain(system)).unwrap_or_default()
}

/// The folders a git finds programs in: the system's. Output: the search path.
#[cfg(not(windows))]
fn search(_: &Path) -> OsString {
    "/usr/bin:/bin".into()
}

/// Passes on those of the named variables the host has.
fn inherit(command: &mut Command, names: &[&str]) {
    let held = names
        .iter()
        .filter_map(|name| Some(name).zip(std::env::var_os(name)));
    command.envs(held);
}

/// Adds the settings of a git that reaches the network: `helper` is the only credential
/// helper, the hooks folder is the empty `none`, no fsmonitor, submodule, prompt or
/// redirect and only `scheme`. Inputs: the command, the helper, the empty folder and the
/// protocol. Output: nothing.
pub(crate) fn reach(command: &mut Command, helper: &str, none: &Path, scheme: &str) {
    let mut hooks = std::ffi::OsString::from("core.hooksPath=");
    hooks.push(none);
    command.arg("-c").arg(hooks);
    for setting in [
        "credential.helper=".to_owned(),
        format!("credential.helper={helper}"),
        "credential.interactive=never".to_owned(),
        "core.fsmonitor=false".to_owned(),
        "core.pager=cat".to_owned(),
        "core.askPass=".to_owned(),
        "submodule.recurse=false".to_owned(),
        "protocol.allow=never".to_owned(),
        format!("protocol.{scheme}.allow=always"),
        "http.followRedirects=false".to_owned(),
    ] {
        command.arg("-c").arg(setting);
    }
}

/// Starts a program that reads nothing and leads a process group of its own. Input: the
/// command, its output already set. Output: the child, or none.
pub(super) fn start(command: &mut Command) -> Option<Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command.stderr(Stdio::null()).stdin(Stdio::null());
    spawn_gate::spawn(command).ok()
}

/// Waits for a started program, then ends everything it started. Inputs: the child and a
/// look that gives the reason to give up, if there is one. Output: how it exited, or that
/// reason or the fallback code.
pub(crate) fn wait(
    mut child: Child,
    failed: &'static str,
    mut give_up: impl FnMut() -> Option<&'static str>,
) -> Result<ExitStatus, &'static str> {
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(_) => break Err(failed),
        }
        if let Some(code) = give_up() {
            break Err(code);
        }
        std::thread::sleep(POLL);
    };
    end_tree(&child);
    let _ = child.kill();
    let _ = child.wait();
    ended
}

#[cfg(unix)]
fn end_tree(child: &Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let number = i32::try_from(child.id()).unwrap_or_default();
    let Some(leader) = Pid::from_raw(number) else {
        unreachable!("a child has a process id");
    };
    assert!(number > 1);
    let _gone_already = kill_process_group(leader, Signal::KILL);
}

#[cfg(windows)]
fn end_tree(child: &Child) {
    let Some(root) = std::env::var_os("SystemRoot") else {
        return;
    };
    let mut kill = Command::new(Path::new(&root).join("System32").join("taskkill.exe"));
    kill.args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null());
    if let Some(mut killer) = start(&mut kill) {
        let _ = killer.wait();
    }
}

/// When a program that has run since `since` must be given up. Inputs: the start, the
/// limit, whether the host is stopping and the codes for both. Output: the reason, or none.
pub(crate) fn overdue(
    since: Instant,
    limit: Duration,
    stopping: &dyn Fn() -> bool,
    stopped: &'static str,
    timed_out: &'static str,
) -> Option<&'static str> {
    if stopping() {
        return Some(stopped);
    }
    (since.elapsed() >= limit).then_some(timed_out)
}

/// One running process: its id, its parent, the group it is in and when it started, as
/// `ps` says it.
#[cfg(unix)]
struct Running {
    pid: u32,
    parent: u32,
    group: u32,
    started: String,
}

/// Every process that has not ended, or none when `ps` cannot say.
#[cfg(unix)]
fn running() -> Option<Vec<Running>> {
    let mut ps = Command::new("/bin/ps");
    ps.args([
        "-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "stat=", "-o", "lstart=",
    ])
    .env_clear()
    .env("LC_ALL", "C")
    .env("TZ", "UTC0")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let listed = spawn_gate::output(&mut ps).ok()?;
    if !listed.status.success() {
        return None;
    }
    let row = |line: &str| {
        let mut words = line.split_whitespace();
        let pid = words.next()?.parse().ok()?;
        let parent = words.next()?.parse().ok()?;
        let group = words.next()?.parse().ok()?;
        if words.next()?.starts_with('Z') {
            return None;
        }
        let started = words.collect::<Vec<_>>().join(" ");
        Some(Running {
            pid,
            parent,
            group,
            started,
        })
    };
    Some(
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(row)
            .collect(),
    )
}

/// When the process `pid` started, in the words [`end_recorded`] compares. Input: the id.
/// Output: the words, or none when it cannot be read.
#[cfg(unix)]
pub(super) fn started(pid: u32) -> Option<String> {
    let found = running()?.into_iter().find(|found| found.pid == pid)?;
    Some(found.started)
}

/// Ends the process group `group` when its leader is still the process that started at
/// `since`, and waits for it to be gone. A group whose leader has ended, or whose number
/// another process now has, is left alone. Inputs: the group and the start. Output: whether
/// nothing of the recorded group is left to wait for.
#[cfg(unix)]
pub(super) fn end_recorded(group: u32, since: &str) -> bool {
    let Some(listed) = running() else {
        return false;
    };
    let ours = listed
        .iter()
        .any(|found| found.pid == group && found.group == group && found.started == since);
    if !ours || group <= 1 {
        return true;
    }
    let Some(pid) = i32::try_from(group)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return true;
    };
    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    let asked = Instant::now();
    while running().is_none_or(|listed| listed.iter().any(|found| found.group == group)) {
        if asked.elapsed() >= GONE_TIME {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

/// The most looks [`end_descendants`] takes for processes started while it ended others.
#[cfg(unix)]
const END_LOOKS: usize = 3;

/// Kills every process descended from `root`, and every group one of them leads, so a group
/// member whose parent already ended goes too. A group led by anything else, `root`'s own
/// included, is never signalled whole. Input: the process whose descendants end.
#[cfg(unix)]
pub(super) fn end_descendants(root: u32) {
    use rustix::process::{Pid, Signal, kill_process, kill_process_group};

    for _ in 0..END_LOOKS {
        let Some(listed) = running() else {
            return;
        };
        let mut below = std::collections::BTreeSet::from([root]);
        loop {
            let before = below.len();
            let children = listed.iter().filter(|found| below.contains(&found.parent));
            let children: Vec<u32> = children.map(|found| found.pid).collect();
            below.extend(children);
            if below.len() == before {
                break;
            }
        }
        below.remove(&root);
        if below.is_empty() {
            return;
        }
        let pid = |id: u32| {
            assert!(id > 1 && id != root);
            i32::try_from(id).ok().and_then(Pid::from_raw)
        };
        for found in listed.iter().filter(|found| below.contains(&found.pid)) {
            if below.contains(&found.group)
                && let Some(group) = pid(found.group)
            {
                let _ = kill_process_group(group, Signal::KILL);
            }
            if let Some(child) = pid(found.pid) {
                let _ = kill_process(child, Signal::KILL);
            }
        }
    }
}

#[cfg(not(unix))]
pub(super) fn started(_pid: u32) -> Option<String> {
    None
}

#[cfg(not(unix))]
pub(super) fn end_recorded(_group: u32, _since: &str) -> bool {
    true
}
