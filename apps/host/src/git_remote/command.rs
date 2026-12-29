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

/// The variables the credential helper needs to reach the Linux desktop's secret store.
const SESSION_BUS: [&str; 2] = ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"];

/// Starts a git command with a cleared environment, an empty private home and no system or
/// global configuration. Inputs: the words that start git, the empty home and the one
/// protocol it may use. Output: the command, without arguments of its own.
pub(super) fn git(git: &[OsString], home: &Path, scheme: &str) -> Command {
    let (program, first) = git.split_first().expect("git is started by a program");
    let mut command = Command::new(program);
    command
        .args(first)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ASKPASS", "")
        .env("GIT_ALLOW_PROTOCOL", scheme)
        .current_dir(home);
    #[cfg(not(windows))]
    command.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    for name in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if cfg!(target_os = "linux") {
        for name in SESSION_BUS {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    command
}

/// Adds the settings of a git that reaches the network: `helper` is the only credential
/// helper, the hooks folder is the empty `none`, no fsmonitor, submodule, prompt or
/// redirect and only `scheme`. Inputs: the command, the helper, the empty folder and the
/// protocol. Output: nothing.
pub(super) fn reach(command: &mut Command, helper: &str, none: &Path, scheme: &str) {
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
    command.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    spawn_gate::spawn(command).ok()
}

/// Waits for a started program, then ends everything it started. Inputs: the child and a
/// look that gives the reason to give up, if there is one. Output: how it exited, or that
/// reason or the fallback code.
pub(super) fn wait(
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
    let group = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .expect("a child has a process id");
    assert!(group.as_raw_nonzero().get() > 1);
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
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
