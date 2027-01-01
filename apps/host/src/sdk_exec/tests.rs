#[cfg(unix)]
use super::AGENT_GIT_NEEDS_TOOLS;
#[cfg(target_os = "macos")]
use super::LAUNCH_TAKEN;
use super::release::{Kept, Release};
use super::{
    ExecCaps, PROGRAM_MISSING, PROGRAM_REFUSED, RUN_UNBOUND, RunBinding, SANDBOX_REFUSED,
    TERMINAL_UNSERVED, removed_after, sweep_leftovers, torn_down,
};
use crate::gateway::HostRefusals;
#[cfg(unix)]
use crate::layout::SANDBOXED_GIT;
use crate::layout::{HOST_HOOKS, HostLayout, LayoutScope, host_finding_seed};
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_common::names::ENGINE_DATABASE;
#[cfg(target_os = "macos")]
use kernel_exec_cap::UNCONFINED_REFUSED;
use kernel_exec_cap::{ENV_REFUSED, OUTSIDE_GRANT};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
#[cfg(target_os = "macos")]
use kernel_processes::exec::{
    NOT_TERMINAL, READ_BYTES_MAX as READ_MAX, RUNS_FULL, RUNS_PER_OWNER_MAX as RUNS_MAX,
    WRITE_BYTES_MAX as WRITE_MAX, WRITE_TOO_LARGE,
};
use kernel_processes::exec::{Owner, RUN_UNKNOWN};
use kernel_processes::finding::Places;
use kernel_sandbox::profile::consts::ENGINE_SECRET_FILES;
#[cfg(unix)]
use kernel_sandbox::toolchains::{TMP_PARENT, make_tmp, tmp_path};
use kernel_storage::private_files::fresh_in_home;
#[cfg(target_os = "macos")]
use sdk::LIST_ITEMS_MAX as LIST_MAX;
use sdk::generated::exec::{self, EnvVar, Launch, LaunchKind, Output, Run};
use sdk::{Access, Refusal, Tier};
use sdk_host::{Bound, Providers};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The plugin that holds `exec.start`.
const A: &str = "exec-a";
/// A second plugin that holds `exec.start`, with a run binding of its own.
const B: &str = "exec-b";
/// A plugin without `exec.start`.
const NO_EXEC: &str = "no-exec";
/// The longest a row waits for a run to end or to show its output.
const WAIT: Duration = Duration::from_secs(60);

/// One provider over a fresh prepared layout under a temp home, with a project, a worktree
/// inside it, and the grant table of the three test plugins, its layout entered for the
/// row's thread. Fields drop in order: the provider first, so its teardown runs under its own
/// layout, then the grants, the refusal sink and the folders, then the layout scope, then
/// the temp folder.
struct Case {
    caps: ExecCaps,
    grants: Grants,
    refusals: HostRefusals,
    project: PathBuf,
    worktree: PathBuf,
    profiles: PathBuf,
    agents: PathBuf,
    _scope: LayoutScope,
    _root: tempfile::TempDir,
}

impl Case {
    /// A case with no 2.4.4 root set. Output: the case.
    fn new() -> Self {
        Self::with_legacy(None)
    }

    /// A case whose environment names `legacy` as `CRAZYAGENT_HOME`, the 2.4.4 root the
    /// layout keeps out of every sandbox. Input: the folder name under the temp root, or
    /// none. Output: the case, with the legacy folder made when named.
    fn with_legacy(legacy: Option<&str>) -> Self {
        let root = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(root.path()).expect("the temp folder resolves");
        let home = base.join("home");
        let data = base.join("data");
        let project = base.join("project");
        for folder in [&home, &data] {
            fs::create_dir_all(folder).expect("a fixture folder");
        }
        let worktree = linked_worktree(&project);
        let legacy = legacy.map(|name| {
            name.split('/')
                .fold(base.clone(), |path, part| path.join(part))
        });
        if let Some(legacy) = &legacy {
            fs::create_dir_all(legacy).expect("the legacy folder");
            fs::write(legacy.join("engine.db"), b"legacy-secret").expect("the legacy store");
        }
        let env = move |name: &str| -> Option<OsString> {
            match name {
                "HOME" => Some(home.clone().into_os_string()),
                "LOCALAPPDATA" => Some(data.clone().into_os_string()),
                "CRAZYAGENT_HOME" => legacy.clone().map(PathBuf::into_os_string),
                _ => None,
            }
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout resolves");
        layout
            .prepare()
            .expect("the fixture layout folders are made");
        fs::write(layout.state_root().join(ENGINE_DATABASE), b"")
            .expect("the fixture engine database");
        let profiles = layout.profiles().to_path_buf();
        let agents = layout.agents().to_path_buf();
        let scope = LayoutScope::enter(&layout);
        let home = PathBuf::from(env("HOME").expect("the fixture home"));
        let places = Places::new(system_folders(), Some(home), host_finding_seed(&layout));
        let grants = Grants::new(&[
            (A, Tier::T1, &["exec.start"]),
            (B, Tier::T1, &["exec.start"]),
            (NO_EXEC, Tier::T1, &[]),
        ])
        .expect("the test grant table builds");
        Self {
            caps: ExecCaps::new(layout, places),
            grants,
            refusals: HostRefusals::new(),
            project,
            worktree,
            profiles,
            agents,
            _scope: scope,
            _root: root,
        }
    }

    /// Binds `plugin` to the case's project and worktree. Input: the plugin. Output: none.
    fn bind(&self, plugin: &'static str) {
        self.bind_to(plugin, &self.project, &self.worktree);
    }

    /// Binds `plugin` to a project and worktree. Inputs: the plugin, the project and the
    /// worktree. Output: none.
    fn bind_to(&self, plugin: &'static str, project: &Path, worktree: &Path) {
        self.caps.bind(
            plugin,
            RunBinding {
                project_root: project.to_path_buf(),
                worktree: worktree.to_path_buf(),
                paths: LaunchPaths::default(),
            },
        );
    }

    /// Runs `call` as `plugin` through the gateway and the generated binding, with only the
    /// `exec` provider set. Inputs: the plugin and the call. Output: the call's result.
    fn host<T>(&self, plugin: &'static str, call: impl FnOnce(&Bound<'_, '_>) -> T) -> T {
        let gateway = Gateway::new(&self.grants, &self.refusals, &AllOn);
        let providers = Providers {
            exec: &self.caps,
            ..Providers::NONE
        };
        let host = Bound::new(gateway.bind(plugin), &providers);
        call(&host)
    }

    /// Starts a launch as `plugin`. Inputs: the plugin and the launch. Output: the run or
    /// the refusal.
    fn start(&self, plugin: &'static str, launch: Launch) -> Result<Run, Refusal> {
        self.host(plugin, |host| exec::start(host, launch))
    }

    /// Reads a run as `plugin` from a position. Inputs: the plugin, the run and the
    /// position. Output: the output or the refusal.
    fn read(&self, plugin: &'static str, run: Run, from: u64) -> Result<Output, Refusal> {
        self.host(plugin, |host| exec::read(host, run, from))
    }

    /// Writes to a run's input as `plugin`. Inputs: the plugin, the run and the bytes.
    /// Output: done or the refusal.
    #[cfg(target_os = "macos")]
    fn write(&self, plugin: &'static str, run: Run, data: &[u8]) -> Result<(), Refusal> {
        self.host(plugin, |host| exec::write(host, run, data.to_vec()))
    }

    /// Resizes a run as `plugin`. Inputs: the plugin and the run. Output: done or the
    /// refusal.
    fn resize(&self, plugin: &'static str, run: Run) -> Result<(), Refusal> {
        self.host(plugin, |host| exec::resize(host, run, 24, 80))
    }

    /// Stops a run as `plugin`. Inputs: the plugin and the run. Output: done or the
    /// refusal.
    fn stop(&self, plugin: &'static str, run: Run) -> Result<(), Refusal> {
        self.host(plugin, |host| exec::stop(host, run))
    }

    /// Reads a run until it has ended, asserting it ends within [`WAIT`]. Inputs: the
    /// plugin and the run. Output: every byte it wrote and its exit code.
    fn output(&self, plugin: &'static str, run: Run) -> (String, Option<u32>) {
        let mut text = Vec::new();
        let mut next = 0;
        let mut exit_code = None;
        let ended = poll_until(Instant::now() + WAIT, || {
            let out = self.read(plugin, run, next).expect("the run reads");
            assert_eq!(out.dropped, 0, "no output is dropped");
            text.extend_from_slice(&out.data);
            next = out.next;
            exit_code = out.exit_code;
            out.ended
        });
        assert!(ended, "the run ends: {text:?}");
        (String::from_utf8_lossy(&text).into_owned(), exit_code)
    }

    /// Reads a run until its output holds `want`, asserting it does within [`WAIT`]. Inputs:
    /// the plugin, the run and the bytes. Output: none.
    #[cfg(target_os = "macos")]
    fn read_until(&self, plugin: &'static str, run: Run, want: &[u8]) {
        let mut last = None;
        let shown = poll_until(Instant::now() + WAIT, || {
            let out = self.read(plugin, run, 0).expect("the run reads");
            let held = out.data.windows(want.len()).any(|seen| seen == want);
            last = Some(out);
            held
        });
        assert!(shown, "the run shows {want:?}: {last:?}");
    }

    /// How many profile files and run folders the provider holds once nothing goes on for the runs
    /// that ended. Output: the two counts.
    fn leaves(&self) -> (usize, usize) {
        #[cfg(windows)]
        assert!(self.caps.later.idle(WAIT), "the runs that ended are done");
        let count = |folder: &Path| fs::read_dir(folder).expect("a layout folder").count();
        (count(&self.profiles), count(&self.agents))
    }
}

/// The system tool a row starts when it reads none of the tool's output: `env` in
/// `/usr/bin` on Unix and `where.exe` in `System32` on Windows, each one the resolver finds
/// in [`system_folders`].
const STAND_IN: &str = if cfg!(windows) { "where.exe" } else { "env" };

/// The folders a test looks for system tools in: on Windows `System32` and, where Git for
/// Windows is installed, its `cmd` folder under `ProgramFiles`, so the provider finds a git.
/// Output: the folders.
fn system_folders() -> Vec<PathBuf> {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").expect("Windows names its system folder");
        let mut folders = vec![PathBuf::from(root).join("System32")];
        let git = std::env::var_os("ProgramFiles")
            .map(|files| PathBuf::from(files).join("Git").join("cmd"));
        folders.extend(git.filter(|folder| folder.join("git.exe").is_file()));
        folders
    } else {
        vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")]
    }
}

/// A worktree in the project's state `worktrees/`, made by `git worktree add` on a project
/// with one commit, so git takes it as a linked worktree. Input: the canonical project
/// folder. Output: the worktree.
fn linked_worktree(project: &Path) -> PathBuf {
    fs::create_dir_all(project).expect("the project folder");
    fs::write(project.join("owner.txt"), "owner\n").expect("the project's first file");
    git(project, &["init", "-q"]);
    git(project, &["add", "owner.txt"]);
    git(project, &["commit", "-q", "-m", "start"]);
    let worktrees = (HOST_HOOKS.access.state_folder)(project).join("worktrees");
    fs::create_dir_all(&worktrees).expect("the worktrees folder");
    let worktree = worktrees.join("w");
    let path = worktree.to_str().expect("the worktree path is UTF-8");
    git(
        project,
        &["worktree", "add", "-q", "--detach", path, "HEAD"],
    );
    worktree
}

/// Runs git in `folder` with a fixed row identity, no commit signing and no hooks, and
/// asserts it succeeds. git's repository variables are removed and its global and system
/// config are not read, so a caller's `GIT_DIR`, index, work tree, config or hooks never
/// redirect or fail it. Inputs: the folder and the git arguments. Output: none.
fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(folder)
        .args([
            "-c",
            "user.name=row",
            "-c",
            "user.email=row@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .stdout(Stdio::null());
    let status = kernel_processes::spawn_gate::status(&mut command).expect("git starts");
    assert!(status.success(), "git {args:?}");
}

/// A pipe launch of a bare tool name in a folder with no variables set. Inputs: the tool,
/// its arguments and the working folder. Output: the launch.
fn pipe(program: &str, args: &[&str], folder: &Path) -> Launch {
    Launch {
        kind: LaunchKind::Pipe,
        program: program.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        folder: folder.to_str().expect("a UTF-8 fixture folder").to_owned(),
        env: Vec::new(),
        terminal: false,
        rows: 0,
        cols: 0,
    }
}

/// One variable for a launch. Inputs: the name and the value. Output: the variable.
fn var(name: &str, value: &str) -> EnvVar {
    EnvVar {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

/// A refusal of the caller's input. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A refusal the host met while serving the call. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// A plugin without the `exec.start` grant is refused by the gateway, which logs it once,
/// and the provider builds nothing.
#[test]
fn a_plugin_without_the_exec_grant_is_refused() {
    let case = Case::new();
    case.bind(NO_EXEC);
    let started = case.start(NO_EXEC, pipe(STAND_IN, &[], &case.worktree));
    assert_eq!(
        started.err(),
        Some(Refusal::NotGranted {
            capability: exec::START.name,
            needs: exec::START.needs,
        })
    );
    assert_eq!(case.refusals.count(NO_EXEC), 1);
    assert_eq!(case.leaves(), (0, 0));
}

/// A plugin with the grant but no run binding is refused `exec_run_unbound` before any
/// build, and so is one whose binding was taken back.
#[test]
fn an_unbound_plugin_is_refused() {
    let case = Case::new();
    let started = case.start(A, pipe(STAND_IN, &[], &case.worktree));
    assert_eq!(started.err(), Some(failed(RUN_UNBOUND)));
    case.bind(A);
    case.caps.unbind(A);
    let started = case.start(A, pipe(STAND_IN, &[], &case.worktree));
    assert_eq!(started.err(), Some(failed(RUN_UNBOUND)));
    assert_eq!(case.leaves(), (0, 0));
}

/// A boundary that reads as unconfined is refused `exec_unconfined_refused` before any
/// launch, and the run's profile file and agent folders are removed.
#[cfg(target_os = "macos")]
#[test]
fn an_unconfined_boundary_is_refused() {
    let mut case = Case::new();
    case.caps = case.caps.unconfined();
    case.bind(A);
    let started = case.start(A, pipe("env", &[], &case.worktree));
    assert_eq!(started.err(), Some(failed(UNCONFINED_REFUSED)));
    assert_eq!(case.leaves(), (0, 0));
}

/// The home made for a run is one that takes the files an agent reads there, at its top and in a
/// folder below, each written anew over the last.
#[test]
fn a_runs_home_takes_the_files_its_agent_reads() {
    let case = Case::new();
    let leaves = case.caps.reserve("files", Owner(1)).expect("reserved");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&leaves.home).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    fs::create_dir_all(leaves.home.join("skills/one")).unwrap();
    for file in ["sign-in", "skills/one/SKILL.md"].map(|name| leaves.home.join(name)) {
        for words in ["first", "second"] {
            fresh_in_home(&leaves.home, &file, words.as_bytes()).expect("written");
            assert_eq!(fs::read_to_string(&file).unwrap(), words);
        }
    }
    assert!(torn_down(&leaves.folder, &leaves.profile));
    assert_eq!(case.leaves(), (0, 0));
}

/// A working folder outside the bound worktree is refused `exec_outside_grant` before any
/// build: the project root, a folder outside the project and, on Unix, a link out.
#[test]
fn a_folder_outside_the_worktree_is_refused() {
    let case = Case::new();
    case.bind(A);
    let elsewhere = case.project.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    #[cfg(unix)]
    let link = {
        let link = case.worktree.join("out");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        Some(link)
    };
    #[cfg(not(unix))]
    let link = None;
    let folders = [case.project.clone(), elsewhere].into_iter().chain(link);
    for folder in folders {
        let started = case.start(A, pipe(STAND_IN, &[], &folder));
        assert_eq!(started.err(), Some(rejected(OUTSIDE_GRANT)), "{folder:?}");
    }
    assert_eq!(case.leaves(), (0, 0));
}

/// A launch folder that names a link inside the worktree starts the run in the folder the
/// check resolved, even when the link is re-pointed out of the worktree after the check.
#[cfg(target_os = "macos")]
#[test]
fn a_link_repointed_after_the_check_does_not_move_the_run() {
    let mut case = Case::new();
    let sub = case.worktree.join("sub");
    fs::create_dir(&sub).expect("the checked folder");
    let elsewhere = case.project.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("the folder outside");
    let link = case.worktree.join("link");
    std::os::unix::fs::symlink(&sub, &link).expect("the link to the checked folder");
    let (moved, outside) = (link.clone(), elsewhere.clone());
    case.caps = case.caps.after_check(move || {
        fs::remove_file(&moved).expect("the link goes");
        std::os::unix::fs::symlink(&outside, &moved).expect("the link points out");
    });
    case.bind(A);
    let run = case
        .start(A, pipe("pwd", &["-P"], &link))
        .expect("the pwd run starts");
    let (text, code) = case.output(A, run);
    let checked = fs::canonicalize(&sub).expect("the checked folder resolves");
    assert_eq!(
        text.trim_end(),
        checked.to_str().expect("a UTF-8 fixture folder"),
        "exit {code:?}"
    );
    assert_eq!(code, Some(0), "{text}");
}

/// A pipe launch runs the tool the resolver finds with the caller's allowed variable and the
/// run's own agent home; a `cat` run echoes its input, and its id is unknown once stopped.
#[cfg(target_os = "macos")]
#[test]
fn a_pipe_launch_runs_the_resolved_tool() {
    let case = Case::new();
    case.bind(A);
    let mut launch = pipe("env", &[], &case.worktree);
    launch.env = vec![var("TERM", "xterm-test")];
    let run = case.start(A, launch).expect("the env run starts");
    let (text, code) = case.output(A, run);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.lines().any(|line| line == "TERM=xterm-test"), "{text}");
    let home = text
        .lines()
        .find_map(|line| line.strip_prefix("HOME="))
        .expect("the child has a HOME");
    assert!(Path::new(home).starts_with(&case.agents), "{home}");
    let run = case
        .start(A, pipe("cat", &[], &case.worktree))
        .expect("the cat run starts");
    case.write(A, run, b"ping\n").expect("the write lands");
    case.read_until(A, run, b"ping\n");
    case.stop(A, run).expect("the run stops");
    assert_eq!(case.read(A, run, 0).err(), Some(rejected(RUN_UNKNOWN)));
}

/// A git launch runs the resolved git with the git kind's fixed pairs; a pipe launch of the
/// same alias does not have them.
#[cfg(target_os = "macos")]
#[test]
fn a_git_launch_sees_the_git_kind_pairs() {
    let case = Case::new();
    case.bind(A);
    let args = ["-c", "alias.shown=!env", "shown"];
    let mut launch = pipe("", &args, &case.worktree);
    launch.kind = LaunchKind::Git;
    let run = case.start(A, launch).expect("the git run starts");
    let (text, code) = case.output(A, run);
    assert_eq!(code, Some(0), "{text}");
    for pair in [
        "GIT_ATTR_NOSYSTEM=1",
        "GIT_GRAFT_FILE=/dev/null",
        "GIT_ALLOW_PROTOCOL=",
    ] {
        assert!(text.lines().any(|line| line == pair), "{pair}: {text}");
    }
    let run = case
        .start(A, pipe("git", &args, &case.worktree))
        .expect("the plain git run starts");
    let (text, _) = case.output(A, run);
    assert!(!text.contains("GIT_GRAFT_FILE="), "{text}");
}

/// A program that is a path, an empty name, or a git launch naming its own program is
/// refused `exec_program_refused`, and a tool the resolver misses `exec_program_missing`,
/// each before any build.
#[test]
fn a_program_path_or_unknown_tool_is_refused() {
    let case = Case::new();
    case.bind(A);
    for program in ["/bin/sh", "..\\x", "bin/sh", ""] {
        let started = case.start(A, pipe(program, &[], &case.worktree));
        assert_eq!(
            started.err(),
            Some(rejected(PROGRAM_REFUSED)),
            "{program:?}"
        );
    }
    let mut git = pipe("git", &["status"], &case.worktree);
    git.kind = LaunchKind::Git;
    assert_eq!(case.start(A, git).err(), Some(rejected(PROGRAM_REFUSED)));
    let missing = case.start(A, pipe("crazyagent-no-such-tool", &[], &case.worktree));
    assert_eq!(missing.err(), Some(failed(PROGRAM_MISSING)));
    assert_eq!(case.leaves(), (0, 0));
}

/// A terminal launch is refused `exec_terminal_unserved` before any build; a resize of a run
/// the plugin does not hold is `exec_run_unknown`, and on macOS a resize of a live pipe run is
/// `exec_not_terminal`.
#[test]
fn a_terminal_launch_is_refused() {
    let case = Case::new();
    case.bind(A);
    let mut launch = pipe(STAND_IN, &[], &case.worktree);
    launch.terminal = true;
    launch.rows = 24;
    launch.cols = 80;
    assert_eq!(
        case.start(A, launch).err(),
        Some(rejected(TERMINAL_UNSERVED))
    );
    let unknown = Run::from_kernel(1);
    assert_eq!(case.resize(A, unknown), Err(rejected(RUN_UNKNOWN)));
    assert_eq!(case.leaves(), (0, 0));
    #[cfg(target_os = "macos")]
    {
        let run = case
            .start(A, pipe("cat", &[], &case.worktree))
            .expect("the cat run starts");
        assert_eq!(case.resize(A, run), Err(rejected(NOT_TERMINAL)));
        case.stop(A, run).expect("the cat run stops");
        assert_eq!(case.leaves(), (0, 0));
    }
}

/// Each exec bound refuses at its limit: the ninth live run, a write one byte over the
/// write bound, a launch with one variable or one argument over the list bound; a read
/// returns at most the read bound.
#[cfg(target_os = "macos")]
#[test]
fn each_exec_bound_is_refused_at_its_limit() {
    let case = Case::new();
    case.bind(A);
    let cats: Vec<Run> = (0..RUNS_MAX)
        .map(|_| {
            case.start(A, pipe("cat", &[], &case.worktree))
                .expect("a cat run starts")
        })
        .collect();
    let ninth = case.start(A, pipe("cat", &[], &case.worktree));
    assert_eq!(ninth.err(), Some(failed(RUNS_FULL)));
    assert_eq!(case.leaves(), (RUNS_MAX, RUNS_MAX));
    let over = vec![b'x'; WRITE_MAX + 1];
    assert_eq!(
        case.write(A, cats[0], &over),
        Err(rejected(WRITE_TOO_LARGE))
    );
    case.write(A, cats[0], &over[..WRITE_MAX])
        .expect("a write at the bound lands");
    for cat in cats {
        case.stop(A, cat).expect("a cat run stops");
    }
    let mut vars = pipe("env", &[], &case.worktree);
    vars.env = vec![var("TERM", "dumb"); LIST_MAX + 1];
    assert_eq!(
        case.start(A, vars).err(),
        Some(rejected("cap_input_too_large"))
    );
    let args = vec!["x"; LIST_MAX + 1];
    let many = case.start(A, pipe("echo", &args, &case.worktree));
    assert_eq!(many.err(), Some(rejected("cap_input_too_large")));
    let run = case
        .start(
            A,
            pipe("head", &["-c", "200000", "/dev/zero"], &case.worktree),
        )
        .expect("the long output run starts");
    let mut last = None;
    let full = poll_until(Instant::now() + WAIT, || {
        let out = case.read(A, run, 0).expect("the run reads");
        let done = out.data.len() == READ_MAX || out.ended;
        last = Some(out);
        done
    });
    let read = last.expect("poll_until reads at least once");
    assert!(full, "{} bytes", read.data.len());
    assert_eq!(read.data.len(), READ_MAX);
    assert_eq!(read.next, READ_MAX as u64);
    case.stop(A, run).expect("the long output run stops");
    assert_eq!(case.leaves(), (0, 0));
}

/// A variable off the allowlist, or one named twice, is refused `exec_env_refused` before
/// any build.
#[test]
fn a_repeated_or_unlisted_env_name_is_refused() {
    let case = Case::new();
    case.bind(A);
    let sets = [
        vec![var("PATH", "/tmp")],
        vec![var("DYLD_INSERT_LIBRARIES", "/tmp/x.dylib")],
        vec![var("HTTPS_PROXY", "http://127.0.0.1:1")],
        vec![var("TERM", "dumb"), var("TERM", "xterm")],
    ];
    for env in sets {
        let mut launch = pipe(STAND_IN, &[], &case.worktree);
        launch.env = env.clone();
        let names: Vec<&str> = env.iter().map(|var| var.name.as_str()).collect();
        assert_eq!(
            case.start(A, launch).err(),
            Some(rejected(ENV_REFUSED)),
            "{names:?}"
        );
    }
    assert_eq!(case.leaves(), (0, 0));
}

/// Another plugin's read, write, resize and stop of a run answer `exec_run_unknown`, and the
/// run is untouched for its own plugin.
#[cfg(target_os = "macos")]
#[test]
fn another_plugins_run_answers_unknown() {
    let case = Case::new();
    case.bind(A);
    case.bind(B);
    let run = case
        .start(A, pipe("cat", &[], &case.worktree))
        .expect("plugin A's run starts");
    assert_eq!(case.read(B, run, 0).err(), Some(rejected(RUN_UNKNOWN)));
    assert_eq!(case.write(B, run, b"x"), Err(rejected(RUN_UNKNOWN)));
    assert_eq!(case.resize(B, run), Err(rejected(RUN_UNKNOWN)));
    assert_eq!(case.stop(B, run), Err(rejected(RUN_UNKNOWN)));
    case.write(A, run, b"still-mine\n")
        .expect("plugin A still writes");
    case.read_until(A, run, b"still-mine\n");
    case.stop(A, run).expect("plugin A stops its run");
}

/// The 2.4.4 root is kept from a confined child, through the host's one sandbox entry
/// point: a root inside the bound project or a worktree inside the root refuses the start
/// `exec_sandbox_refused`; with the root outside every grant, the child reads a worktree
/// control file and is refused the root and each 2.4.4 secret file and folder. On Linux,
/// whose kernel refuses a worktree-confined launch, and on Windows, where the host builds no
/// agent sandbox, the control read is refused the same.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn each_2_4_4_secret_path_read_from_a_confined_child_is_refused() {
    let held = Case::with_legacy(Some("project/legacy"));
    held.bind(A);
    let started = held.start(A, pipe(STAND_IN, &[], &held.worktree));
    assert_eq!(started.err(), Some(failed(SANDBOX_REFUSED)));
    assert_eq!(held.leaves(), (0, 0));

    let case = Case::with_legacy(Some("legacy"));
    let legacy = case.project.parent().unwrap().join("legacy");
    let inner = legacy.join("worktree");
    fs::create_dir_all(&inner).unwrap();
    case.bind_to(A, &legacy, &inner);
    let started = case.start(A, pipe(STAND_IN, &[], &inner));
    assert_eq!(started.err(), Some(failed(SANDBOX_REFUSED)));
    assert_eq!(case.leaves(), (0, 0));

    case.bind(A);
    let control = case.worktree.join("control.txt");
    fs::write(&control, b"control-bytes").unwrap();
    if cfg!(any(target_os = "linux", windows)) {
        let started = case.start(A, reading(&case, &control, false));
        assert_eq!(started.err(), Some(failed(SANDBOX_REFUSED)));
        assert_eq!(case.leaves(), (0, 0));
        return;
    }
    let (text, code) = case.output(A, reader(&case, &control, false));
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("control-bytes"), "{text}");
    for name in ENGINE_SECRET_FILES {
        fs::write(legacy.join(name), b"legacy-secret").unwrap();
    }
    for name in SECRET_FOLDERS_2_4_4 {
        fs::create_dir_all(legacy.join(name)).unwrap();
        fs::write(legacy.join(name).join("held"), b"legacy-secret").unwrap();
    }
    let files = ENGINE_SECRET_FILES
        .iter()
        .map(|name| (legacy.join(name), false));
    let folders = SECRET_FOLDERS_2_4_4
        .iter()
        .map(|name| (legacy.join(name), true));
    let paths = std::iter::once((legacy.clone(), true))
        .chain(files)
        .chain(folders);
    for (path, folder) in paths {
        let (text, code) = case.output(A, reader(&case, &path, folder));
        assert_ne!(code, Some(0), "{path:?}: {text}");
        assert!(!text.contains("legacy-secret"), "{path:?}: {text}");
        assert!(!text.contains("held"), "{path:?}: {text}");
    }
    assert_eq!(case.leaves(), (0, 0));
}

/// The 2.4.4 engine's secret and key folders under its root, as that release named them.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
const SECRET_FOLDERS_2_4_4: &[&str] = &[
    "account-keys",
    "terminal",
    "ide",
    "native-profiles",
    "configured-sdk-homes",
    "plugin-keys",
    #[cfg(unix)]
    "backups",
];

/// A launch that prints a file or lists a folder. Inputs: the case, the path and whether it
/// is a folder. Output: the launch.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn reading(case: &Case, path: &Path, folder: bool) -> Launch {
    let path = path.to_str().expect("a UTF-8 fixture path");
    match (cfg!(windows), folder) {
        (true, false) => pipe("cmd.exe", &["/c", "type", path], &case.worktree),
        (true, true) => pipe("cmd.exe", &["/c", "dir", "/b", path], &case.worktree),
        (false, false) => pipe("cat", &[path], &case.worktree),
        (false, true) => pipe("ls", &["-a", path], &case.worktree),
    }
}

/// Starts a confined child that prints a file or lists a folder. Inputs: as [`reading`].
/// Output: the run.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn reader(case: &Case, path: &Path, folder: bool) -> Run {
    let launch = reading(case, path, folder);
    case.start(A, launch).expect("the reader starts")
}

/// The generated `exec` capabilities and their permissions are exactly the five reviewed
/// verbs, each kernel tier under `exec.start`, with their access.
#[test]
fn the_exec_table_is_exact() {
    let want = [
        ("exec.read", Access::Read),
        ("exec.resize", Access::Write),
        ("exec.start", Access::Write),
        ("exec.stop", Access::Write),
        ("exec.write", Access::Write),
    ];
    let mut seen: Vec<(&str, Access)> = sdk::generated::CAPABILITIES
        .iter()
        .filter(|capability| capability.name.starts_with("exec."))
        .inspect(|capability| {
            assert_eq!(capability.tier, Tier::Kernel, "{}", capability.name);
            assert_eq!(capability.needs, "exec.start", "{}", capability.name);
        })
        .map(|capability| (capability.name, capability.access))
        .collect();
    seen.sort_by(|left, right| left.0.cmp(right.0));
    assert_eq!(seen, want);
    let mut permitted: Vec<(&str, &str)> = PERMISSIONS
        .iter()
        .filter(|permission| permission.name.starts_with("exec."))
        .map(|permission| (permission.name, permission.needs))
        .collect();
    permitted.sort();
    let names: Vec<(&str, &str)> = want.iter().map(|(name, _)| (*name, "exec.start")).collect();
    assert_eq!(permitted, names);
}

/// A run's profile file and agent folders exist while it is live and are gone after its
/// stop, after it ends, and after a start refused once they were made; a name already
/// taken refuses `exec_launch_taken` and leaves the taken leaf as it was.
#[cfg(target_os = "macos")]
#[test]
fn a_launch_profile_and_agent_folders_are_removed_when_its_run_ends() {
    let case = Case::new();
    case.bind(A);
    let run = case
        .start(A, pipe("cat", &[], &case.worktree))
        .expect("the cat run starts");
    assert_eq!(case.leaves(), (1, 1));
    let folder = fs::read_dir(&case.agents)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(folder.join("home").is_dir() && folder.join("tmp").is_dir());
    case.stop(A, run).expect("the cat run stops");
    assert_eq!(case.leaves(), (0, 0));

    let run = case
        .start(A, pipe("env", &[], &case.worktree))
        .expect("the env run starts");
    case.output(A, run);
    assert_eq!(case.leaves(), (0, 0));

    let held = Case::with_legacy(Some("project/legacy"));
    held.bind(A);
    assert_eq!(
        held.start(A, pipe("env", &[], &held.worktree)).err(),
        Some(failed(SANDBOX_REFUSED))
    );
    assert_eq!(held.leaves(), (0, 0));

    let fresh = Case::new();
    fresh.bind(A);
    let taken = fresh
        .profiles
        .join(format!("exec-{}-1.sb", std::process::id()));
    fs::write(&taken, b"kept").unwrap();
    let started = fresh.start(A, pipe("env", &[], &fresh.worktree));
    assert_eq!(started.err(), Some(failed(LAUNCH_TAKEN)));
    assert_eq!(fs::read(&taken).unwrap(), b"kept");
    assert_eq!(fresh.leaves(), (1, 0));
    let folder = fresh.agents.join(format!("{}-2", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let started = fresh.start(A, pipe("env", &[], &fresh.worktree));
    assert_eq!(started.err(), Some(failed(LAUNCH_TAKEN)));
    assert!(fs::read_dir(&folder).unwrap().next().is_none());
    assert_eq!(fresh.leaves(), (1, 1));
}

/// The Command Line Tools git, the agent git on macOS.
#[cfg(target_os = "macos")]
const TOOLS_GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";

/// A launch's agent home holds, in its short temp folder, the agent's own `git` naming the
/// resolved git, which the agent's search path puts first, so `git` by name runs inside the
/// sandbox; the folder is removed with the run. On Linux, whose kernel refuses a
/// worktree-confined launch, the first start is refused `exec_sandbox_refused`.
#[cfg(unix)]
#[test]
fn a_launch_puts_the_agent_git_copy_of_the_resolved_git_first() {
    let case = Case::new();
    case.bind(A);
    let git = SANDBOXED_GIT
        .get()
        .expect("the provider filled the agent git")
        .clone();
    assert!(git.is_absolute(), "{git:?}");
    #[cfg(target_os = "macos")]
    assert_eq!(git, Path::new(TOOLS_GIT));
    if cfg!(target_os = "linux") {
        let started = case.start(A, pipe("cat", &[], &case.worktree));
        assert_eq!(started.err(), Some(failed(SANDBOX_REFUSED)));
        assert_eq!(case.leaves(), (0, 0));
        return;
    }
    let run = case
        .start(A, pipe("cat", &[], &case.worktree))
        .expect("the cat run starts");
    let home = fs::read_dir(&case.agents)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("home");
    let tmp = tmp_path(&home);
    let copy = tmp.join("bin").join("git");
    let metadata = fs::symlink_metadata(&copy).expect("the agent git copy");
    assert!(metadata.is_file(), "{copy:?}");
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o777,
        0o700
    );
    let script = fs::read_to_string(&copy).unwrap();
    let named = format!("git='{}'", git.to_str().unwrap());
    assert!(script.lines().any(|line| line == named), "{script}");

    let version = case
        .start(A, pipe("env", &["git", "--version"], &case.worktree))
        .expect("the git by name run starts");
    let (text, code) = case.output(A, version);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("git version"), "{text}");
    let listed = case
        .start(A, pipe("env", &[], &case.worktree))
        .expect("the env run starts");
    let (text, _) = case.output(A, listed);
    let first = text
        .lines()
        .find_map(|line| line.strip_prefix("PATH="))
        .and_then(|path| path.split(':').next())
        .expect("the child has a PATH");
    assert!(first.starts_with(&format!("{TMP_PARENT}/ca-")), "{first}");
    assert!(first.ends_with("/bin"), "{first}");

    case.stop(A, run).expect("the cat run stops");
    assert!(fs::symlink_metadata(&tmp).is_err(), "{tmp:?}");
    assert_eq!(case.leaves(), (0, 0));
}

/// A provider without the agent git refuses every launch kind `agent_git_needs_tools`
/// before any run key, leaf or build, so no agent home and no short temp folder exist.
#[cfg(unix)]
#[test]
fn a_launch_without_the_agent_git_is_refused() {
    let mut case = Case::new();
    case.caps = case.caps.without_git();
    case.bind(A);
    let started = case.start(A, pipe("env", &[], &case.worktree));
    assert_eq!(started.err(), Some(failed(AGENT_GIT_NEEDS_TOOLS)));
    let mut git = pipe("", &["--version"], &case.worktree);
    git.kind = LaunchKind::Git;
    assert_eq!(
        case.start(A, git).err(),
        Some(failed(AGENT_GIT_NEEDS_TOOLS))
    );
    assert_eq!(case.leaves(), (0, 0));
}

/// A code in neither refusal table panics, so no code reaches a plugin with a guessed class.
#[test]
#[should_panic(expected = "an exec code has one class")]
fn an_exec_code_without_a_class_panics() {
    super::refusal("exec_unclassified");
}

/// Every code the provider and the kernel exec calls return has exactly one class, the
/// caller's when rejected and the host's when failed, and the two tables hold no other code.
#[test]
fn each_exec_code_has_one_class() {
    let codes = [
        super::AGENT_GIT_NEEDS_TOOLS,
        super::LAUNCH_TAKEN,
        super::PROGRAM_MISSING,
        super::PROGRAM_REPLACEABLE,
        super::PROGRAM_SECOND_NAME,
        super::PROGRAM_REFUSED,
        super::RUN_UNBOUND,
        super::SANDBOX_REFUSED,
        super::TERMINAL_UNSERVED,
        super::GIT_UNAVAILABLE_WINDOWS,
        kernel_exec_cap::ENV_REFUSED,
        kernel_exec_cap::OUTSIDE_GRANT,
        kernel_exec_cap::UNCONFINED_REFUSED,
        kernel_exec_cap::WRAP_REFUSED,
        kernel_processes::exec::CLEANUP_UNCONFIRMED,
        kernel_processes::exec::INPUT_CLOSED,
        kernel_processes::exec::INPUT_FULL,
        kernel_processes::exec::NOT_CONFINED,
        kernel_processes::exec::NOT_TERMINAL,
        kernel_processes::exec::POSITION_INVALID,
        kernel_processes::exec::RUN_ENDED,
        kernel_processes::exec::RUN_UNKNOWN,
        kernel_processes::exec::RUNS_FULL,
        kernel_processes::exec::SPAWN_FAILED,
        kernel_processes::exec::WRITE_TOO_LARGE,
        kernel_sandbox::lines::MODEL_LOOPBACK_UNAVAILABLE_WINDOWS,
        kernel_sandbox::profile::consts::LINUX_HIDDEN_MOUNTED_AGAIN,
        kernel_sandbox::profile::consts::LINUX_HIDDEN_MOUNTS_NOT_PRIVATE,
        kernel_sandbox::profile::consts::LINUX_HIDDEN_NEEDS_NAMESPACES,
        kernel_sandbox::profile::consts::LINUX_NOT_FULL,
    ];
    let mut distinct = codes.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), codes.len());
    assert_eq!(codes.len(), super::REJECTED.len() + super::FAILED.len());
    for code in codes {
        let want = if super::REJECTED.contains(&code) {
            rejected(code)
        } else {
            failed(code)
        };
        assert_eq!(super::refusal(code), want, "{code}");
    }
}

/// The file names the finder is asked for a program name, as the engine searches: the name
/// alone off Windows; on Windows `<name>.exe` then `<name>.cmd`, and a name that already
/// has an extension alone.
#[test]
fn a_program_name_gives_the_file_names_the_finder_is_asked_for() {
    use super::program_names;
    assert_eq!(program_names("git", false), ["git"]);
    assert_eq!(program_names("git.exe", false), ["git.exe"]);
    assert_eq!(program_names("git", true), ["git.exe", "git.cmd"]);
    assert_eq!(program_names("cmd.exe", true), ["cmd.exe"]);
    assert_eq!(program_names("codex.cmd", true), ["codex.cmd"]);
}

/// The program the boundary starts: on Windows the plain drive spelling of the finder's
/// verbatim path, none for a verbatim UNC path or a name that is not UTF-8; elsewhere the
/// program as found.
#[test]
fn a_found_program_takes_the_plain_spelling_the_boundary_starts() {
    use super::plain_program;
    let verbatim = OsString::from(r"\\?\C:\Windows\System32\cmd.exe");
    let plain = OsString::from(r"C:\Windows\System32\cmd.exe");
    assert_eq!(plain_program(verbatim.clone(), true), Some(plain.clone()));
    assert_eq!(plain_program(plain.clone(), true), Some(plain));
    let unc = OsString::from(r"\\?\UNC\server\share\tool.exe");
    assert_eq!(plain_program(unc, true), None);
    assert_eq!(plain_program(verbatim.clone(), false), Some(verbatim));
    #[cfg(unix)]
    let unnamed = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![b'/', 0xff])
    };
    #[cfg(windows)]
    let unnamed = {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xd800])
    };
    assert_eq!(plain_program(unnamed, true), None);
}

/// A case whose places hold one git, a program of this user's own that is no real git, so a
/// row about git needs none installed. Output: the case.
#[cfg(windows)]
fn case_with_git() -> Case {
    let mut case = Case::new();
    let tools = case.project.with_file_name("tools");
    fs::create_dir(&tools).expect("the tools folder");
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    fs::copy(system.join("where.exe"), tools.join("git.exe")).expect("a stand-in git");
    let layout = case.caps.layout.clone();
    let places = Places::new(vec![tools], None, host_finding_seed(&layout));
    case.caps = ExecCaps::new(layout, places);
    case
}

/// On Windows a git launch is refused `exec_git_unavailable_windows` before any run key,
/// leaf or build, since git cannot start inside the Windows boundary; the row fails when the
/// case's places hold no git, naming the finder's miss.
#[cfg(windows)]
#[test]
fn a_windows_git_launch_is_refused_before_any_spawn() {
    let case = case_with_git();
    case.bind(A);
    assert!(
        case.caps.git.is_some(),
        "the case's places hold no git, so this row cannot reach the gate: miss {:?}",
        super::resolve_program("git", &case.caps.places).err()
    );
    let mut launch = pipe("", &["--version"], &case.worktree);
    launch.kind = LaunchKind::Git;
    assert_eq!(
        refusal_after_drain(&case, launch),
        Some(failed("exec_git_unavailable_windows"))
    );
    assert_eq!(case.leaves(), (0, 0));
}

/// On Windows a pipe launch whose found program is git is refused the same way, matched on
/// the found file name in any letter case, so a spelling the finder resolves to git's
/// program is refused too; no run key, leaf or build is left.
#[cfg(windows)]
#[test]
fn a_windows_pipe_of_git_is_refused_before_any_spawn() {
    let case = case_with_git();
    case.bind(A);
    assert!(case.caps.git.is_some(), "the case's places hold no git");
    for name in ["git", "git.exe", "GIT.EXE", "Git"] {
        let launch = pipe(name, &["--version"], &case.worktree);
        assert_eq!(
            refusal_after_drain(&case, launch),
            Some(failed("exec_git_unavailable_windows")),
            "{name}"
        );
        assert_eq!(case.leaves(), (0, 0), "{name}");
    }
}

/// Starts a launch as plugin A and, when it starts, reads it to its end so no run is left.
/// Inputs: the case and the launch. Output: the refusal, or none when it started.
#[cfg(windows)]
fn refusal_after_drain(case: &Case, launch: Launch) -> Option<Refusal> {
    let started = case.start(A, launch);
    let refused = started.as_ref().err().cloned();
    if let Ok(run) = started {
        case.output(A, run);
    }
    refused
}

/// A run key at the last sequence number panics instead of wrapping onto a used key.
#[test]
#[should_panic(expected = "the run key never wraps")]
fn a_run_key_at_the_last_sequence_panics() {
    super::run_key(1, u64::MAX);
}

/// A run key at sequence zero panics, since the sequence starts at 1.
#[test]
#[should_panic(expected = "the run key never wraps")]
fn a_run_key_at_sequence_zero_panics() {
    super::run_key(1, 0);
}

/// Holding a run id the table already holds panics instead of dropping the held run's files.
#[test]
#[should_panic(expected = "a run id is held once")]
fn a_run_id_held_twice_panics() {
    let mut table = std::collections::HashMap::new();
    super::held_once(&mut table, 1, ());
    super::held_once(&mut table, 1, ());
}

/// A prepared layout under its own temp root, with no provider, project or worktree, entered
/// for this row's thread so the removals the sweep runs read it.
struct Swept {
    layout: HostLayout,
    _scope: LayoutScope,
    _root: tempfile::TempDir,
}

impl Swept {
    /// A fixture whose state root, profiles folder and agents folder are made.
    /// Output: the fixture.
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(root.path()).expect("the temp folder resolves");
        let home = base.join("home");
        let data = base.join("data");
        for folder in [&home, &data] {
            fs::create_dir_all(folder).expect("a fixture folder");
        }
        let env = move |name: &str| -> Option<OsString> {
            match name {
                "HOME" => Some(home.clone().into_os_string()),
                "LOCALAPPDATA" => Some(data.clone().into_os_string()),
                _ => None,
            }
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout resolves");
        layout
            .prepare()
            .expect("the fixture layout folders are made");
        let scope = LayoutScope::enter(&layout);
        Self {
            layout,
            _scope: scope,
            _root: root,
        }
    }

    /// Plants a run's profile file and its run folder with a home and temp folder under a
    /// name, as a launch makes them. Input: the name. Output: the run folder.
    fn plant(&self, name: &str) -> PathBuf {
        let folder = self.layout.agents().join(name);
        for leaf in ["home", "tmp"] {
            fs::create_dir_all(folder.join(leaf)).expect("a planted run folder");
        }
        fs::write(self.layout.profiles().join(format!("exec-{name}.sb")), b"")
            .expect("a planted profile file");
        folder
    }

    /// How many profile files and run folders the layout's folders hold. Output: the counts.
    fn leaves(&self) -> (usize, usize) {
        let count = |folder: &Path| fs::read_dir(folder).expect("a layout folder").count();
        (count(self.layout.profiles()), count(self.layout.agents()))
    }
}

/// A folder of a row removed when the row ends, so a sweep that failed leaves nothing in the
/// shared temp parent.
#[cfg(unix)]
struct Made(PathBuf);

#[cfg(unix)]
impl Drop for Made {
    /// Removes the folder if it is still there.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A run that is still there keeps its profile file and its folder. One whose release failed loses
/// both and is told apart from one that left nothing.
#[test]
fn a_run_that_was_not_released_is_not_reported_as_removed() {
    let swept = Swept::new();
    let folder = swept.plant("1-7");
    let profile = swept.layout.profiles().join("exec-1-7.sb");
    assert!(!removed_after(Release::Running, &folder, &profile));
    assert_eq!(swept.leaves(), (1, 1));
    assert!(!removed_after(Release::Failed(None), &folder, &profile));
    assert_eq!(swept.leaves(), (0, 0));
    assert!(removed_after(Release::Done, &folder, &profile));
}

/// A file a release could not take back in the run's own folder is gone with the folder, so the run
/// counts as released; one anywhere else does not.
#[test]
fn what_stays_only_in_the_runs_own_folder_goes_with_it() {
    let swept = Swept::new();
    let kept = |first: PathBuf| {
        let first = first.to_str().expect("a path").to_owned();
        let (count, away) = (1, false);
        Release::Failed(Some(Kept {
            count,
            first,
            away,
            fullest: None,
        }))
    };
    let folder = swept.plant("1-7");
    let profile = swept.layout.profiles().join("exec-1-7.sb");
    fs::write(&profile, b"").expect("a run that never had a box");
    assert!(removed_after(kept(folder.join("home")), &folder, &profile));
    assert_eq!(swept.leaves(), (0, 0));
    let folder = swept.plant("1-8");
    let profile = swept.layout.profiles().join("exec-1-8.sb");
    let other = kept(swept.layout.agents().join("1-80"));
    assert!(!removed_after(other, &folder, &profile));
    assert_eq!(swept.leaves(), (0, 0));
}

/// The start sweep removes every run leftover of an earlier host, whatever process id its
/// name carries, this process's own included, and counts the keys it removed.
#[test]
fn the_start_sweep_removes_every_run_leftover_whatever_its_pid() {
    let swept = Swept::new();
    let planted = [
        swept.plant(&format!("{}-1", std::process::id())),
        swept.plant("1-7"),
    ];

    assert_eq!(sweep_leftovers(&swept.layout), 2);

    for folder in &planted {
        assert!(fs::symlink_metadata(folder).is_err(), "{folder:?}");
    }
    assert_eq!(swept.leaves(), (0, 0));
}

/// The start sweep keeps every name of another shape in both folders and counts no key.
#[test]
fn the_start_sweep_keeps_names_of_another_shape() {
    let swept = Swept::new();
    let folders = ["keep", "1-2-3", "+1-7", "01-7", "1-0"];
    for name in folders {
        fs::create_dir(swept.layout.agents().join(name)).expect("a kept folder");
    }
    let files = ["other.sb", "exec-1-x.sb", "exec-1-0.sb", "exec-+1-7.sb"];
    for name in files {
        fs::write(swept.layout.profiles().join(name), b"kept").expect("a kept file");
    }

    assert_eq!(sweep_leftovers(&swept.layout), 0);

    for name in folders {
        assert!(swept.layout.agents().join(name).is_dir(), "{name}");
    }
    for name in files {
        let kept = fs::read(swept.layout.profiles().join(name)).expect("the kept file");
        assert_eq!(kept, b"kept", "{name}");
    }
}

/// The start sweep removes a planted run's short temp folder with the run, which only the
/// order the removal runs in allows.
#[cfg(unix)]
#[test]
fn the_start_sweep_removes_a_runs_short_temp_folder() {
    let swept = Swept::new();
    let folder = swept.plant(&format!("{}-3", std::process::id()));
    let home = folder.join("home");
    let short = Made(make_tmp(HOST_HOOKS.toolchain, &home).expect("the short temp folder"));
    assert_eq!(short.0, tmp_path(&home));
    fs::write(short.0.join("kept"), b"x").expect("a file in the short temp folder");

    assert_eq!(sweep_leftovers(&swept.layout), 1);

    assert!(fs::symlink_metadata(&short.0).is_err(), "{:?}", short.0);
    assert!(fs::symlink_metadata(&folder).is_err(), "{folder:?}");
}

/// Makes a link to a folder, a symlink on Unix and a directory symlink on Windows.
/// Inputs: the target and the link path.
fn link(target: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).expect("the link to the folder");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, at).expect("the link to the folder");
}

/// The start sweep follows no link named like a run key: the folder the link names keeps its
/// file, the link and the key's profile file are left alone and counted out, and the run
/// leftovers of the same sweep still go.
#[test]
fn the_start_sweep_follows_no_link_named_like_a_run() {
    let swept = Swept::new();
    let planted = swept.plant(&format!("{}-5", std::process::id()));
    let target = swept.layout.agents().join("keep");
    fs::create_dir(&target).expect("the folder the link names");
    fs::write(target.join("kept"), b"kept").expect("a file in the folder the link names");
    let named = swept.layout.agents().join("1-7");
    link(&target, &named);
    let profile = swept.layout.profiles().join("exec-1-7.sb");
    fs::write(&profile, b"kept").expect("the profile file of the link's name");

    let count = sweep_leftovers(&swept.layout);

    assert_eq!(
        fs::read(target.join("kept")).expect("the kept file"),
        b"kept"
    );
    let metadata = fs::symlink_metadata(&named).expect("the link");
    assert!(metadata.file_type().is_symlink(), "{metadata:?}");
    assert_eq!(fs::read(&profile).expect("the kept profile file"), b"kept");
    assert!(fs::symlink_metadata(&planted).is_err(), "{planted:?}");
    assert_eq!(count, 1);
}

/// The start sweep removes a key the profiles folder alone carries, whose run folder a
/// crash never made or an earlier sweep already removed.
#[test]
fn the_start_sweep_removes_a_key_with_no_run_folder() {
    let swept = Swept::new();
    fs::write(swept.layout.profiles().join("exec-1-8.sb"), b"").expect("a planted profile file");

    assert_eq!(sweep_leftovers(&swept.layout), 1);

    assert_eq!(swept.leaves(), (0, 0));
}

/// The start sweep counts no key and removes nothing for a plain file named like a run key.
#[test]
fn the_start_sweep_counts_no_key_for_a_file_named_like_a_run() {
    let swept = Swept::new();
    let named = swept.layout.agents().join("1-7");
    fs::write(&named, b"kept").expect("the file named like a run key");
    let profile = swept.layout.profiles().join("exec-1-7.sb");
    fs::write(&profile, b"kept").expect("the profile file of that name");

    assert_eq!(sweep_leftovers(&swept.layout), 0);

    assert_eq!(fs::read(&named).expect("the kept file"), b"kept");
    assert_eq!(fs::read(&profile).expect("the kept profile file"), b"kept");
}

/// The start sweep counts no key whose removal failed, though the rest of that key's files
/// still go: a profile name a folder holds cannot be removed as a file.
#[test]
fn the_start_sweep_counts_no_key_whose_removal_failed() {
    let swept = Swept::new();
    let key = format!("{}-6", std::process::id());
    let planted = swept.plant(&key);
    let profile = swept.layout.profiles().join(format!("exec-{key}.sb"));
    fs::remove_file(&profile).expect("the planted profile file");
    fs::create_dir(&profile).expect("a folder under the profile name");
    fs::write(profile.join("kept"), b"kept").expect("a file in that folder");

    assert_eq!(sweep_leftovers(&swept.layout), 0);

    assert!(fs::symlink_metadata(&planted).is_err(), "{planted:?}");
    assert_eq!(
        fs::read(profile.join("kept")).expect("the kept file"),
        b"kept"
    );
}

/// The start sweep follows no link out of a run folder: the link goes as a link and what it
/// names keeps its file.
#[cfg(unix)]
#[test]
fn the_start_sweep_follows_no_link_out_of_a_run_folder() {
    let swept = Swept::new();
    let folder = swept.plant(&format!("{}-4", std::process::id()));
    let outside = swept.layout.state_root().join("outside");
    fs::create_dir(&outside).expect("the folder outside the run");
    fs::write(outside.join("kept"), b"kept").expect("a file outside the run");
    std::os::unix::fs::symlink(&outside, folder.join("home").join("out"))
        .expect("the link out of the run folder");

    assert_eq!(sweep_leftovers(&swept.layout), 1);

    assert!(fs::symlink_metadata(&folder).is_err(), "{folder:?}");
    assert_eq!(fs::read(outside.join("kept")).unwrap(), b"kept");
}

#[cfg(target_os = "macos")]
#[test]
fn a_step_that_ends_by_itself_ends_a_process_it_detached() {
    use crate::agents::tests::detached::{DETACH, Detached};
    let case = Case::new();
    case.bind(A);
    let script = format!("{DETACH}\nread -r go\n");
    let run = case
        .start(A, pipe("sh", &["-c", &script], &case.worktree))
        .expect("the step starts");
    let detached = Detached::written(&case.worktree);
    case.write(A, run, b"go\n").expect("the write lands");
    detached.assert_ends();
}

#[cfg(windows)]
mod access;

#[test]
fn a_name_with_a_folder_or_a_leading_dot_is_still_given_its_extensions() {
    use super::program_names;
    assert_eq!(program_names("t.d/rg", true), ["t.d/rg.exe", "t.d/rg.cmd"]);
    assert_eq!(program_names(".rg", true), [".rg.exe", ".rg.cmd"]);
    assert_eq!(program_names("rg.", true), ["rg."]);
    assert_eq!(program_names("", true), [".exe", ".cmd"]);
    assert_eq!(program_names("", false), [""]);
}
