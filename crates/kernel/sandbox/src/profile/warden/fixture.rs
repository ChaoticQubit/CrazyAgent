use super::super::{SandboxNetwork, SandboxRemote};
use crate::profile::env::agent_command;
use crate::profile::{ProfileHooks, ProjectSandbox};
use rustix::process::Pid;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A run that leaves what a Claude Code Bash tool shell can leave: a process in its own
/// session with its own stdio, and a `nohup` command whose setsid shell already exited. It
/// writes their ids and its own into its working folder, then sleeps.
const DETACHING_RUN: &str = r#"/usr/bin/perl -mPOSIX -e 'POSIX::setsid() > 0 or exit 1; open(my $file, ">", "descendant.pid") or exit 1; print $file "$$\n"; close($file); sleep 30' < /dev/null > /dev/null 2>&1 &
/usr/bin/perl -mPOSIX -e 'POSIX::setsid() > 0 or exit 1; exec "/bin/sh", "-c", q(/usr/bin/nohup /bin/sleep 30 < /dev/null > /dev/null 2>&1 & echo $! > orphan.pid)' < /dev/null > /dev/null 2>&1
echo $$ > leader.pid
exec /bin/sleep 30
"#;

/// The most detached processes [`RESPAWNING_RUN`] starts in all, so a run that keeps
/// respawning stays bounded in the test.
pub const RESPAWNS_MAX: usize = 200;

/// A run whose detached respawner, in a session of its own, starts a detached process, waits
/// for it to end and starts the next, [`RESPAWNS_MAX`] times at most, each writing its id to
/// `spawn-<n>.pid`; the respawner writes its own id to `respawner.pid`, then the leader sleeps.
pub const RESPAWNING_RUN: &str = r#"/usr/bin/perl -mPOSIX -e 'POSIX::setsid() > 0 or exit 1; open(my $own, ">", "respawner.pid") or exit 1; print $own "$$\n"; close($own); for my $n (0 .. 199) { defined(my $child = fork()) or exit 1; if (!$child) { POSIX::setsid(); open(my $file, ">", "spawn-$n.pid") or POSIX::_exit(1); print $file "$$\n"; close($file); sleep 30; POSIX::_exit(0) } waitpid($child, 0) }' < /dev/null > /dev/null 2>&1 &
echo $$ > leader.pid
exec /bin/sleep 30
"#;

/// A private project, home and temp folder under the canonical `/tmp` with the agent profile every
/// project agent gets installed for them, for tests that start a detaching run in it.
pub struct DetachingRun {
    _root: Option<tempfile::TempDir>,
    pub project: PathBuf,
    pub profile: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
}

impl DetachingRun {
    /// Makes the folders and installs the profile under the given profile hooks. Takes the
    /// hooks. Returns the run.
    pub fn new(hooks: &'static ProfileHooks) -> Self {
        Self::named(hooks, "project")
    }

    /// Makes the folders, the project one under `name`, and installs the profile under the
    /// given profile hooks. Takes the hooks and the project folder's name. Returns the run.
    pub fn named(hooks: &'static ProfileHooks, name: &str) -> Self {
        assert!(!name.is_empty() && !name.contains('/') && name != "home" && name != "tmp");
        let root = tempfile::Builder::new()
            .prefix("crazyagent-warden-")
            .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
            .unwrap();
        let folder = |name: &str| {
            let folder = root.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::canonicalize(folder).unwrap()
        };
        let (project, home, tmp) = (folder(name), folder("home"), folder("tmp"));
        let profile = root.path().join("agent.sb");
        ProjectSandbox::new(
            hooks,
            &project,
            &home,
            &tmp,
            SandboxNetwork::Only(vec![SandboxRemote::AnyHost(443)]),
        )
        .unwrap()
        .install(&profile)
        .unwrap();
        Self {
            _root: Some(root),
            project,
            profile,
            home,
            tmp,
        }
    }

    /// A second run under this run's profile, home and temp folder, working in a new folder
    /// `name` inside this run's project, as two agents launched from one profile file are.
    /// Takes the folder name. Returns the run, whose folders are removed with this run's.
    pub fn beside(&self, name: &str) -> Self {
        let project = self.project.join(name);
        std::fs::create_dir(&project).unwrap();
        Self {
            _root: None,
            project,
            profile: self.profile.clone(),
            home: self.home.clone(),
            tmp: self.tmp.clone(),
        }
    }

    /// The detaching run as the one sandboxed agent command, under `profile`, with null stdio.
    /// Takes the profile. Returns the command.
    pub fn command(&self, profile: &Path) -> Command {
        self.command_running(profile, DETACHING_RUN)
    }

    /// A shell script as the one sandboxed agent command, under `profile`, with null stdio, in
    /// the project. Takes the profile and the script. Returns the command.
    pub fn command_running(&self, profile: &Path, script: &str) -> Command {
        let mut command = agent_command(
            profile,
            Path::new("/bin/sh"),
            &[
                ("HOME", self.home.as_os_str()),
                ("TMPDIR", self.tmp.as_os_str()),
                ("PATH", OsStr::new("/usr/bin:/bin")),
            ],
            std::iter::empty::<(&OsStr, Option<&OsStr>)>(),
        )
        .unwrap();
        command
            .args(["-c", script])
            .current_dir(&self.project)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Waits up to ten seconds for a process id file in the project. Takes its name.
    /// Returns the process.
    pub fn written(&self, name: &str) -> Pid {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(process) = self.read(name) {
                return process;
            }
            assert!(Instant::now() < deadline, "{name} never written");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Reads every `spawn-<n>.pid` file [`RESPAWNING_RUN`] wrote. Takes nothing. Returns the
    /// processes, at most [`RESPAWNS_MAX`] of them.
    pub fn respawned(&self) -> Vec<Pid> {
        let spawned: Vec<Pid> = (0..RESPAWNS_MAX)
            .filter_map(|n| self.read(&format!("spawn-{n}.pid")))
            .collect();
        assert!(spawned.len() <= RESPAWNS_MAX);
        spawned
    }

    /// Reads a process id file in the project. Takes its name. Returns the process, if any.
    fn read(&self, name: &str) -> Option<Pid> {
        std::fs::read_to_string(self.project.join(name))
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
            .and_then(Pid::from_raw)
    }

    /// Waits up to ten seconds for the run's three ids and checks the two detached processes
    /// left its group and are alive. Takes nothing. Returns the harness, session and orphan.
    pub fn processes(&self) -> [Pid; 3] {
        let read = |name: &str| self.read(name);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let (Some(leader), Some(session), Some(orphan)) = (
                read("leader.pid"),
                read("descendant.pid"),
                read("orphan.pid"),
            ) {
                for detached in [session, orphan] {
                    assert_ne!(rustix::process::getpgid(Some(detached)), Ok(leader));
                    assert_eq!(rustix::process::test_kill_process(detached), Ok(()));
                }
                return [leader, session, orphan];
            }
            assert!(Instant::now() < deadline, "the run never started");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Waits up to `wait` for a child to be reaped. Takes the child and the wait. Returns true
/// once it is.
pub fn reaped_within(child: &mut Child, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits up to `wait` for processes to be gone, then kills any left. Takes the processes and
/// the wait. Returns those that were still alive.
pub fn survivors(processes: [Pid; 3], wait: Duration) -> Vec<Pid> {
    survivors_in(&processes, wait)
}

/// Waits up to `wait` for any number of processes to be gone, then kills any left. Takes the
/// processes and the wait. Returns those that were still alive.
pub fn survivors_in(processes: &[Pid], wait: Duration) -> Vec<Pid> {
    let deadline = Instant::now() + wait;
    loop {
        let alive: Vec<Pid> = processes
            .iter()
            .copied()
            .filter(|process| {
                rustix::process::test_kill_process(*process) != Err(rustix::io::Errno::SRCH)
            })
            .collect();
        if alive.is_empty() || Instant::now() >= deadline {
            for process in &alive {
                let _ = rustix::process::kill_process(*process, rustix::process::Signal::KILL);
            }
            return alive;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// This user's processes whose command line contains `needle`, read with `ps`. Input: the
/// text. Output: their ids and command lines.
pub fn processes_naming(needle: &str) -> Vec<(i32, String)> {
    let listing = kernel_processes::spawn_gate::output(
        std::process::Command::new("/bin/ps")
            .args(["-A", "-ww", "-o", "pid=,uid=,command="])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .unwrap();
    assert!(
        listing.status.success(),
        "{}",
        String::from_utf8_lossy(&listing.stderr)
    );
    assert!(!listing.stdout.is_empty());
    naming(
        &String::from_utf8_lossy(&listing.stdout),
        &rustix::process::getuid().as_raw().to_string(),
        i32::try_from(std::process::id()).unwrap(),
        needle,
    )
}

/// Picks from a `ps -o pid=,uid=,command=` listing the processes of `user` other than `own`
/// whose command line contains `needle`. Inputs: the listing, the user id, this process's id
/// and the text. Output: their ids and command lines.
pub fn naming(listing: &str, user: &str, own: i32, needle: &str) -> Vec<(i32, String)> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid: i32 = fields.next()?.parse().ok()?;
            let owner = fields.next()?;
            let command = fields.collect::<Vec<_>>().join(" ");
            (owner == user && pid != own && command.contains(needle)).then_some((pid, command))
        })
        .collect()
}

/// Waits until `deadline` for no process of this user to name any of `needles`, then kills
/// by id whatever still does, so a failing run leaves nothing behind. Inputs: the deadline
/// and the texts. Output: the processes that outlived it.
pub fn detached_survivors(deadline: std::time::Instant, needles: &[&str]) -> Vec<(i32, String)> {
    loop {
        let left: Vec<(i32, String)> = needles
            .iter()
            .flat_map(|needle| processes_naming(needle))
            .collect();
        if left.is_empty() || std::time::Instant::now() >= deadline {
            for (pid, _) in &left {
                if still_naming(*pid, needles)
                    && let Some(pid) = rustix::process::Pid::from_raw(*pid)
                {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            }
            return left;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether process `pid` of this user still names one of `needles`, read again with `ps` just
/// before it is killed, so an id that ended and was reused by another process is never hit.
/// Inputs: the id and the texts. Output: true when it still names one.
fn still_naming(pid: i32, needles: &[&str]) -> bool {
    let listing = kernel_processes::spawn_gate::output(
        Command::new("/bin/ps")
            .args(["-ww", "-o", "pid=,uid=,command=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap();
    naming(
        &String::from_utf8_lossy(&listing.stdout),
        &rustix::process::getuid().as_raw().to_string(),
        i32::try_from(std::process::id()).unwrap(),
        "",
    )
    .iter()
    .any(|(found, command)| *found == pid && needles.iter().any(|needle| command.contains(needle)))
}

/// Kills, by id, the warden of every running harness of this user started from `harness`:
/// the child the session shim forked, which keeps the shim's command line naming the harness
/// after the shim itself became the harness, as an agent that killed its own warden leaves
/// the run. Input: the harness path, unique to the test. Output: the wardens killed.
pub fn kill_wardens_of(harness: &str) -> Vec<i32> {
    let listing = kernel_processes::spawn_gate::output(
        Command::new("/bin/ps")
            .args(["-A", "-ww", "-o", "pid=,uid=,command="])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap();
    assert!(listing.status.success());
    let shim = format!(
        "{} {} {} setpgrp(0, getpgrp(getppid()))",
        super::super::SESSION_SHIM[0],
        super::super::SESSION_SHIM[1],
        super::super::SESSION_SHIM[2]
    );
    let named = format!(" -- {harness}");
    let wardens: Vec<i32> = naming(
        &String::from_utf8_lossy(&listing.stdout),
        &rustix::process::getuid().as_raw().to_string(),
        i32::try_from(std::process::id()).unwrap(),
        &named,
    )
    .into_iter()
    .filter(|(_, command)| command.starts_with(&shim))
    .map(|(pid, _)| pid)
    .collect();
    for warden in &wardens {
        rustix::process::kill_process(
            Pid::from_raw(*warden).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
    }
    wardens
}
