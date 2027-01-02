use super::*;
use kernel_processes::exec::{NOT_CONFINED, Owner, Runs};
use std::process::Command;

#[cfg(windows)]
mod windows;

/// Names the mode a re-entered test binary runs as the host of row 4.
const HOST: &str = "CRAZYAGENT_EXEC_CAP_HOST";

/// The full name of the ignored row the host runs as.
#[cfg(target_os = "macos")]
const HOST_ROW: &str = "tests::host_process";

/// The variable the host holds and its confined child must never see.
#[cfg(target_os = "macos")]
const SECRET: &str = "CRAZYAGENT_EXEC_CAP_HOST_SECRET";

/// What the host writes before its own lines, after the test harness's header.
#[cfg(target_os = "macos")]
const MARK: &str = "<exec-cap-host>";

/// A launch whose program is not its launcher is refused by `start` as not confined, so the
/// one start path always asks the run table to require confinement.
#[test]
fn a_command_not_started_by_the_launcher_is_refused_as_not_confined() {
    let me = std::env::current_exe().unwrap();
    let launcher = me.parent().unwrap().join("not-the-program");
    assert!(launcher.is_absolute());
    let launch = ConfinedLaunch::unchecked(Command::new(&me), launcher);
    let runs = Runs::default();
    assert_eq!(start(&runs, Owner(1), launch).unwrap_err(), NOT_CONFINED);
}

/// A boundary that refuses a command for a reason with a plain line of its own is answered by
/// that reason's code, and any other refusal by the code of a command it could not wrap.
#[test]
fn a_refused_wrap_keeps_the_boundarys_own_code() {
    let refused = |reason: &str| wrap_refusal(&SandboxError::Unavailable(reason.to_owned()));
    let strict = kernel_sandbox::lines::LINUX_NOT_FULL_LINE;
    assert_eq!(refused(strict), "linux_sandbox_not_full");
    assert_eq!(refused("no reason of its own"), WRAP_REFUSED);
}

/// The host of row 4: re-entered from this test binary with the secret in its own
/// environment, it starts `/usr/bin/env` through the builder in a real boundary and writes
/// the agent home and the child's output after the mark.
#[test]
#[ignore = "run only by row 4 as its host process"]
fn host_process() {
    if std::env::var_os(HOST).is_some() {
        #[cfg(target_os = "macos")]
        macos::host();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::poll_support::poll_until;
    use kernel_sandbox::access::AccessHooks;
    use kernel_sandbox::net::SandboxNetwork;
    use kernel_sandbox::profile::installed::InstalledSandbox;
    use kernel_sandbox::profile::{ProfileHooks, ProjectSandbox};
    use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
    use kernel_sandbox::toolchains::ToolchainHooks;
    use std::os::fd::BorrowedFd;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// The longest a row waits for a confined child to end.
    pub(super) const WAIT: Duration = Duration::from_secs(60);

    /// The harness owner folders, kept out of the boundary as owner secrets.
    fn harness_folders() -> Vec<&'static str> {
        vec![".claude", ".claude.json", ".codex"]
    }

    /// The project state folder of a test project: one name under its root. Input: the
    /// root. Output: the folder.
    fn state_folder(root: &Path) -> PathBuf {
        root.join(".test-state")
    }

    /// No owner git. Input: the root. Output: none.
    fn no_owner_git(_root: &Path) -> Result<Option<Command>, ()> {
        Ok(None)
    }

    /// No untracked files. Input: the root. Output: an empty list.
    fn nothing_untracked(_root: &Path) -> Option<Vec<String>> {
        Some(Vec::new())
    }

    /// No paths repositories lead into. Input: the root. Output: an empty list.
    fn nothing_led(_root: &Path) -> Option<Vec<PathBuf>> {
        Some(Vec::new())
    }

    /// A home entry removal that removes nothing. Inputs: the folder, name and code.
    /// Output: done.
    fn removed(
        _folder: BorrowedFd<'_>,
        _name: &str,
        _code: &'static str,
    ) -> Result<(), &'static str> {
        Ok(())
    }

    /// The system git. Output: its path.
    fn system_git() -> &'static Path {
        Path::new("/usr/bin/git")
    }

    /// A shell startup removal that removes nothing. Inputs: the home and the root.
    /// Output: done.
    fn startup_removed(_home: &Path, _root: &Path) -> Result<(), &'static str> {
        Ok(())
    }

    /// The teammates' home of a test home. Input: the home. Output: the folder.
    fn mates_home(home: &Path) -> PathBuf {
        home.join("test-mates")
    }

    /// An agent tree removal that removes nothing. Input: the folder. Output: done.
    fn tree_removed(_folder: &Path) -> std::io::Result<()> {
        Ok(())
    }

    /// Every name check answers no. Input: the name. Output: false.
    fn never(_name: &str) -> bool {
        false
    }

    /// Every path check answers no. Input: the path. Output: false.
    fn never_at(_path: &Path) -> bool {
        false
    }

    /// No node prefix. Input: the program. Output: none.
    fn no_node(_program: &Path) -> Option<PathBuf> {
        None
    }

    /// The account as its own slot key. Input: the account. Output: the key.
    fn slot_key(account: &str) -> String {
        account.to_owned()
    }

    /// The caller binding of a test home. Input: the home. Output: the path.
    fn binding(home: &Path) -> PathBuf {
        home.join("test-binding")
    }

    /// The home entries a launch pins, each folder ahead of what it holds. Output: the
    /// paths below the home.
    fn pinned() -> Vec<String> {
        ["Library", ".cargo", ".cargo/registry", ".config"]
            .map(str::to_owned)
            .to_vec()
    }

    /// The home entries a launch keeps whole. Output: the paths below the home.
    fn kept() -> Vec<String> {
        ["test-state", "test.lock"].map(str::to_owned).to_vec()
    }

    static ACCESS: AccessHooks = AccessHooks {
        owner_git: no_owner_git,
        harness_folders,
        state_folder,
        untracked: nothing_untracked,
        tracked: nothing_untracked,
        led_to: nothing_led,
    };

    static TOOLCHAIN: ToolchainHooks = ToolchainHooks {
        remove_home_entry: removed,
        sandboxed_git: system_git,
        remove_shell_startup: startup_removed,
        mates_home,
        launch_state: "test-state",
        remove_agent_tree: tree_removed,
    };

    /// The rows' layout: test names for every folder and file, and the real harness owner
    /// folders.
    static HOOKS: ProfileHooks = ProfileHooks {
        access: &ACCESS,
        toolchain: &TOOLCHAIN,
        linked_prefix: "test/",
        teammates_folder: ".test-teammates",
        is_agent_branch: never,
        claude_bash_preludes: &["shell-snapshots"],
        project_file: "TEST.md",
        claude_instruction_file: "CLAUDE.md",
        codex_instruction_file: "AGENTS.md",
        zsh_startup: &[".zshrc"],
        zsh_compiled: ".zwc",
        sh_startup: &[".profile"],
        pinned_entries: pinned,
        kept_entries: kept,
        relay_lead_part: "test-lead",
        relay_plugin_folder: "test-relay",
        relay_roster_file: "test-roster",
        configured_sdk_homes_folder: "test-sdk-homes",
        native_profiles_folder: "test-profiles",
        listed_slot_key: slot_key,
        holds_no_sign_in: never_at,
        in_crazyagent_folder: never_at,
        node_prefix: no_node,
        launch_state: "test-state",
        launch_lock: "test.lock",
        codex_system_skills: ".system",
        crazyagent_directory: ".test-project",
        binding_path: binding,
        mailbox_folder: "test-mailbox",
        reply_suffix: ".test-reply",
        answer_part_suffix: ".test-part",
        key_folders: &["test-keys"],
        engine_secret_folders: &["test-secrets"],
        plain_record_folders: &["test-records"],
    };

    /// One real boundary under a private /tmp root: the project, the agent home and tmp, and
    /// the installed Seatbelt profile.
    pub(super) struct Boundary {
        _temp: tempfile::TempDir,
        pub(super) project: PathBuf,
        pub(super) home: PathBuf,
        pub(super) installed: InstalledSandbox,
    }

    impl Boundary {
        /// Makes the 0700 folders and installs the profile. Output: the boundary.
        pub(super) fn new() -> Self {
            let temp = tempfile::tempdir_in("/tmp").unwrap();
            let root = temp.path().canonicalize().unwrap();
            let project = root.join("project");
            let home = root.join("agent").join("home");
            let tmp = root.join("agent").join("tmp");
            let profiles = root.join("profiles");
            for folder in [&project, &home, &tmp, &profiles] {
                std::fs::create_dir_all(folder).unwrap();
                std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let sandbox = ProjectSandbox::new(
                &HOOKS,
                &project,
                &home,
                &tmp,
                SandboxNetwork::Only(Vec::new()),
            )
            .unwrap();
            let installed = InstalledSandbox::install(
                sandbox,
                &profiles.join("agent.sb"),
                LinuxSupervisor::On,
                LinuxStrict::Off,
            )
            .unwrap();
            Self {
                _temp: temp,
                project,
                home,
                installed,
            }
        }
    }

    /// A harness command for `/usr/bin/true` started in `folder`. Input: the folder.
    /// Output: the command.
    pub(super) fn harness_in(folder: &Path) -> Command {
        let mut command = Command::new("/usr/bin/true");
        command.current_dir(folder);
        command
    }

    /// Runs as the host of row 4: checks it holds the secret, starts `/usr/bin/env` confined,
    /// and writes the mark, the agent home and the child's output once the run ends.
    pub(super) fn host() {
        assert!(
            std::env::var_os(SECRET).is_some_and(|value| !value.is_empty()),
            "the host does not hold the secret"
        );
        let boundary = Boundary::new();
        let mut harness = Command::new("/usr/bin/env");
        harness.current_dir(&boundary.project);
        let launch = confined(&boundary.installed, &boundary.project, &harness).unwrap();
        let runs = Runs::default();
        let owner = Owner(1);
        let run = start(&runs, owner, launch).unwrap();
        let mut all = Vec::new();
        let mut from = 0;
        let ended = poll_until(Instant::now() + WAIT, || {
            let read = runs.read(owner, run, from).unwrap();
            from = read.next;
            all.extend_from_slice(&read.data);
            read.ended
        });
        assert!(ended, "the confined child did not end within {WAIT:?}");
        println!("{MARK}");
        println!("home {}", boundary.home.display());
        println!("{}", String::from_utf8_lossy(&all));
    }

    /// A process killed by its number when the row ends, so a failed assert never leaves
    /// it behind.
    pub(super) struct Killed(pub(super) String);

    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = Command::new("/bin/kill").args(["-KILL", &self.0]).status();
        }
    }

    /// Whether no process has the number `pid` by `until`, probed with `kill -0`. Inputs:
    /// the number and the deadline. Output: true once it is gone.
    pub(super) fn gone_by(pid: &str, until: Instant) -> bool {
        poll_until(until, || {
            Command::new("/bin/kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| !status.success())
        })
    }

    /// Starts a launch in a new run table and waits for its child to end. Input: the
    /// launch. Output: the child's output as text.
    pub(super) fn child_output(launch: ConfinedLaunch) -> String {
        let runs = Runs::default();
        let owner = Owner(1);
        let run = start(&runs, owner, launch).unwrap();
        let mut all = Vec::new();
        let mut from = 0;
        let ended = poll_until(Instant::now() + WAIT, || {
            let read = runs.read(owner, run, from).unwrap();
            from = read.next;
            all.extend_from_slice(&read.data);
            read.ended
        });
        assert!(ended, "the confined child did not end within {WAIT:?}");
        String::from_utf8_lossy(&all).into_owned()
    }
}

/// An unconfined boundary is refused before anything is wrapped, though its wrapped
/// program would equal its launcher and pass the run table's check.
#[cfg(target_os = "macos")]
#[test]
fn an_unconfined_boundary_is_refused_before_any_launch() {
    let boundary = macos::Boundary::new();
    let harness = macos::harness_in(&boundary.project);
    assert!(confined(&boundary.installed, &boundary.project, &harness).is_ok());
    let unconfined = boundary.installed.unconfined();
    assert!(unconfined.is_unconfined());
    assert_eq!(
        confined(&unconfined, &boundary.project, &harness).unwrap_err(),
        UNCONFINED_REFUSED
    );
    assert_eq!(UNCONFINED_REFUSED, "exec_unconfined_refused");
}

/// A project's shell is launched as an agent is, with its own language and its proxy's variables, and is refused with a
/// proxy of the caller's own, outside the project and with no boundary.
#[cfg(target_os = "macos")]
#[test]
fn a_project_shell_has_its_proxy_and_is_refused_as_any_launch_is() {
    let boundary = macos::Boundary::new();
    let (installed, project) = (&boundary.installed, &boundary.project);
    let mut shell = Command::new("/usr/bin/env");
    shell.current_dir(project);
    let text = macos::child_output(
        confined_shell(installed, project, &shell, "C.UTF-8", Some(4711)).unwrap(),
    );
    for (name, value) in kernel_sandbox::model_proxy::variables(4711) {
        let set = format!("{name}={value}");
        assert!(text.lines().any(|line| line == set), "{set} in {text}");
    }
    for lang in ["C.UTF-8", "de_DE.UTF-8", "ca_ES.UTF-8@valencia"] {
        let text =
            macos::child_output(confined_shell(installed, project, &shell, lang, None).unwrap());
        let set = format!("LANG={lang}");
        assert!(text.lines().any(|line| line == set), "{set} in {text}");
        assert!(!text.contains("LC_ALL="), "{text}");
    }
    let mut other = Command::new("/usr/bin/env");
    other
        .current_dir(project)
        .env("HTTPS_PROXY", "http://other.invalid");
    let other = confined_shell(installed, project, &other, "C.UTF-8", Some(4711));
    assert_eq!(other.unwrap_err(), ENV_REFUSED);
    let home = &macos::harness_in(&boundary.home);
    let outside = confined_shell(installed, project, home, "C.UTF-8", None);
    assert_eq!(outside.unwrap_err(), OUTSIDE_GRANT);
    let bare = confined_shell(
        &boundary.installed.unconfined(),
        project,
        &shell,
        "C.UTF-8",
        None,
    );
    assert_eq!(bare.unwrap_err(), UNCONFINED_REFUSED);
}

/// A working folder outside the granted folder, or a granted folder outside the project, is
/// refused.
#[cfg(target_os = "macos")]
#[test]
fn a_launch_outside_the_granted_folder_is_refused() {
    let boundary = macos::Boundary::new();
    let granted = boundary.project.join("granted");
    let other = boundary.project.join("other");
    std::fs::create_dir_all(&granted).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    assert!(confined(&boundary.installed, &granted, &macos::harness_in(&granted)).is_ok());
    assert_eq!(
        confined(&boundary.installed, &granted, &macos::harness_in(&other)).unwrap_err(),
        OUTSIDE_GRANT
    );
    assert_eq!(
        confined(
            &boundary.installed,
            &granted,
            &Command::new("/usr/bin/true")
        )
        .unwrap_err(),
        OUTSIDE_GRANT
    );
    assert_eq!(
        confined(
            &boundary.installed,
            &boundary.home,
            &macos::harness_in(&boundary.home)
        )
        .unwrap_err(),
        OUTSIDE_GRANT
    );
    assert_eq!(OUTSIDE_GRANT, "exec_outside_grant");
}

/// A working folder inside the grant that links out of it is refused, since the check reads
/// the folder the link names.
#[cfg(target_os = "macos")]
#[test]
fn a_working_folder_that_links_out_of_the_grant_is_refused() {
    let boundary = macos::Boundary::new();
    let granted = boundary.project.join("granted");
    let other = boundary.project.join("other");
    std::fs::create_dir_all(&granted).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let link = granted.join("out");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert_eq!(
        confined(&boundary.installed, &granted, &macos::harness_in(&link)).unwrap_err(),
        OUTSIDE_GRANT
    );
}

/// A working folder renamed and replaced by a link after the check is still the folder the
/// run starts in: the child enters the folder that was checked, not the link the swap left
/// at its path.
#[cfg(target_os = "macos")]
#[test]
fn a_folder_swapped_for_a_link_after_the_check_does_not_move_the_run() {
    let boundary = macos::Boundary::new();
    let granted = boundary.project.join("granted");
    let sub = granted.join("sub");
    let held = granted.join("held");
    let other = boundary.project.join("other");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let mut pwd = Command::new("/bin/pwd");
    pwd.arg("-P").current_dir(&sub);
    let launch = confined(&boundary.installed, &granted, &pwd).unwrap();
    std::fs::rename(&sub, &held).unwrap();
    std::os::unix::fs::symlink(&other, &sub).unwrap();
    let output = macos::child_output(launch);
    let want = std::fs::canonicalize(&held).unwrap();
    assert_eq!(
        output.trim(),
        want.to_str().unwrap(),
        "the run starts in the checked folder"
    );
}

/// A confined child that forks a grandchild into a session of its own, then exits: once
/// the run reads ended, the grandchild has ended too, though it left the run's group under
/// the real boundary.
#[cfg(target_os = "macos")]
#[test]
fn a_confined_descendant_in_a_new_session_ends_when_the_run_ends() {
    let boundary = macos::Boundary::new();
    let mut perl = Command::new("/usr/bin/perl");
    perl.args([
        "-MPOSIX",
        "-e",
        "my $p = fork(); if ($p == 0) { POSIX::setsid(); sleep 300; exit 0 } print \"pids $$ $p\\n\"; exit 0",
    ])
    .current_dir(&boundary.project);
    let launch = confined(&boundary.installed, &boundary.project, &perl).unwrap();
    let output = macos::child_output(launch);
    let pid = output
        .lines()
        .find_map(|line| line.strip_prefix("pids "))
        .and_then(|pids| pids.split(' ').nth(1))
        .unwrap_or_else(|| panic!("the confined child named no grandchild: {output}"))
        .to_owned();
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1), "pid {pid}");
    let _guard = macos::Killed(pid.clone());
    assert!(
        macos::gone_by(&pid, std::time::Instant::now() + macos::WAIT),
        "the grandchild {pid} in its own session outlived the run"
    );
}

/// A variable off the allowlist is refused; one on it is passed, and a removal always is.
#[cfg(target_os = "macos")]
#[test]
fn a_variable_off_the_allowlist_is_refused() {
    let boundary = macos::Boundary::new();
    let mut allowed = macos::harness_in(&boundary.project);
    allowed
        .env("TERM", "xterm-256color")
        .env_remove("HOST_ONLY");
    assert!(confined(&boundary.installed, &boundary.project, &allowed).is_ok());
    for name in [
        "HOST_ONLY",
        "ANTHROPIC_BASE_URL",
        "OPENAI_API_KEY",
        "CODEX_HOME",
    ] {
        let mut refused = macos::harness_in(&boundary.project);
        refused.env(name, "x");
        assert_eq!(
            confined(&boundary.installed, &boundary.project, &refused).unwrap_err(),
            ENV_REFUSED,
            "{name}"
        );
    }
    assert_eq!(ENV_ALLOWED, ["TERM", "COLORTERM", "NO_COLOR"]);
    assert_eq!(ENV_REFUSED, "exec_env_refused");
    assert_eq!(WRAP_REFUSED, "exec_wrap_refused");
}

/// A host holding a secret variable starts a confined child that prints its environment:
/// neither the secret's name nor its value reaches the child, which runs with the agent home.
#[cfg(target_os = "macos")]
#[test]
fn a_host_secret_variable_is_absent_in_the_confined_child() {
    let value = format!(
        "exec-cap-secret-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let mut host = Command::new(std::env::current_exe().unwrap());
    host.args([
        "--exact",
        HOST_ROW,
        "--ignored",
        "--test-threads",
        "1",
        "--nocapture",
    ])
    .env(HOST, "1")
    .env(SECRET, &value);
    let output = kernel_processes::spawn_gate::collected(&mut host).unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (_, after) = text.split_once(MARK).expect("the host wrote its mark");
    let home = after
        .lines()
        .find_map(|line| line.strip_prefix("home "))
        .expect("the host named the agent home");
    assert!(after.contains(&format!("HOME={home}")), "{after}");
    assert!(!after.contains(SECRET), "{after}");
    assert!(!after.contains(&value), "{after}");
}

/// The git settings a confined git child holds: the kind's own pairs and the ones every agent
/// process already gets.
const GIT_PAIRS: [(&str, &str); 6] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_GRAFT_FILE", "/dev/null"),
    ("GIT_ALLOW_PROTOCOL", ""),
];

/// A git launch's child holds each fixed git setting and the caller's allowed variable; a plain
/// launch of the same command holds neither of the kind's own pairs.
#[cfg(target_os = "macos")]
#[test]
fn a_confined_git_child_sees_each_fixed_git_pair() {
    let boundary = macos::Boundary::new();
    let mut harness = Command::new("/usr/bin/env");
    harness
        .current_dir(&boundary.project)
        .env("TERM", "xterm-256color");
    let launch = confined_git(&boundary.installed, &boundary.project, &harness).unwrap();
    let text = macos::child_output(launch);
    for (name, value) in GIT_PAIRS {
        let line = format!("{name}={value}");
        assert!(text.lines().any(|seen| seen == line), "{line}: {text}");
    }
    assert!(
        text.lines().any(|seen| seen == "TERM=xterm-256color"),
        "{text}"
    );
    let plain = confined(&boundary.installed, &boundary.project, &harness).unwrap();
    let text = macos::child_output(plain);
    assert!(
        text.lines().any(|seen| seen == "TERM=xterm-256color"),
        "{text}"
    );
    for (name, _) in GIT_KIND_ENV {
        let start = format!("{name}=");
        assert!(
            !text.lines().any(|seen| seen.starts_with(&start)),
            "{name}: {text}"
        );
    }
}

/// A git launch refuses a git variable the caller sets, so no caller value replaces a fixed
/// pair or points git at another index or repository; an allowed variable and a removal pass.
#[cfg(target_os = "macos")]
#[test]
fn a_caller_set_git_variable_is_refused_for_the_git_kind() {
    let boundary = macos::Boundary::new();
    let mut allowed = macos::harness_in(&boundary.project);
    allowed
        .env("TERM", "xterm-256color")
        .env_remove("HOST_ONLY");
    assert!(confined_git(&boundary.installed, &boundary.project, &allowed).is_ok());
    let inside = |name: &str| boundary.project.join(name).into_os_string();
    for (name, value) in [
        ("GIT_ATTR_NOSYSTEM", std::ffi::OsString::from("0")),
        ("GIT_GRAFT_FILE", inside("grafts")),
        ("GIT_INDEX_FILE", inside("index")),
        ("GIT_DIR", boundary.project.clone().into_os_string()),
    ] {
        let mut refused = macos::harness_in(&boundary.project);
        refused.env(name, value);
        assert_eq!(
            confined_git(&boundary.installed, &boundary.project, &refused).unwrap_err(),
            ENV_REFUSED,
            "{name}"
        );
    }
}

/// The git kind's table is exactly its three pairs, which with the settings every agent process
/// gets make all six git settings, and no caller may set either name.
#[test]
fn the_git_kind_table_is_exact() {
    assert_eq!(
        GIT_KIND_ENV,
        [
            ("GIT_ATTR_NOSYSTEM", "1"),
            ("GIT_GRAFT_FILE", "/dev/null"),
            ("GIT_ALLOW_PROTOCOL", "")
        ]
    );
    let all: Vec<(&str, &str)> = GIT_KIND_ENV
        .into_iter()
        .chain(kernel_sandbox::profile::consts::AGENT_GIT_ENV)
        .chain(kernel_sandbox::profile::consts::AGENT_HOME_ENV)
        .collect();
    for pair in GIT_PAIRS {
        assert!(all.contains(&pair), "{pair:?}");
    }
    for (name, _) in GIT_KIND_ENV {
        assert!(!ENV_ALLOWED.contains(&name), "{name}");
    }
}

/// Git reads the kind's graft value as an empty graft file on this system: a repository whose
/// graft file cuts its newest commit off from its parent counts one commit, and two once the
/// kind's pairs are set. The runner's own git variables are removed from every call.
#[test]
fn the_git_kind_graft_value_reads_no_graft_file() {
    const INHERITED: [&str; 9] = [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_GRAFT_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
    ];
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let global = temp.path().join("global-config");
    std::fs::write(&global, "").unwrap();
    let run = |args: &[&str], kind: bool| {
        let mut command = Command::new("git");
        command
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "advice.graftFileDeprecated=false"])
            .args(["-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &global);
        for name in INHERITED {
            command.env_remove(name);
        }
        if kind {
            command.envs(GIT_KIND_ENV);
        }
        kernel_processes::spawn_gate::collected(&mut command).unwrap()
    };
    let version = run(&["--version"], false);
    assert!(
        version.status.success(),
        "git --version: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    let git = |args: &[&str], kind: bool| {
        let output = run(args, kind);
        assert!(
            output.status.success(),
            "{version}: git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"], false);
    git(&["commit", "-q", "--allow-empty", "-m", "one"], false);
    git(&["commit", "-q", "--allow-empty", "-m", "two"], false);
    let head = git(&["rev-parse", "HEAD"], false);
    assert_eq!(head.len(), 40, "{version}: {head}");
    let info = repo.join(".git").join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("grafts"), format!("{head}\n")).unwrap();
    let count = ["rev-list", "--count", "HEAD"];
    assert_eq!(
        git(&count, false),
        "1",
        "{version}: the graft file was not read"
    );
    assert_eq!(
        git(&count, true),
        "2",
        "{version}: the kind's graft value did not empty the graft file"
    );
}

/// The 36 variable names a harness launch may hold, in the order the harness launch builder
/// sets them.
const HARNESS_NAMES: [&str; 36] = [
    "HOME",
    "TMPDIR",
    "PATH",
    "LANG",
    "LC_ALL",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_AUTO_INSTALL",
    "UV_PYTHON_DOWNLOADS",
    "COREPACK_ENABLE_NETWORK",
    "HOMEBREW_NO_AUTO_UPDATE",
    "SDKROOT",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "TERM",
    "DISABLE_TELEMETRY",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "SHELL",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
    "MCP_TIMEOUT",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "CODEX_HOME",
];

/// The system shell a harness with tools gets on this system, if any.
const HARNESS_SHELL: Option<&str> = if cfg!(target_os = "macos") {
    Some("/bin/zsh")
} else if cfg!(target_os = "linux") {
    Some("/bin/sh")
} else {
    None
};

/// A Claude launch with tools, an endpoint on loopback, a model and no key file: every
/// kind-owned Claude name. Output: the values.
fn claude_full() -> HarnessValues<'static> {
    HarnessValues {
        harness: Harness::Claude(ClaudeAccount::Keyed {
            key_file: false,
            base_url: Some("http://127.0.0.1:8080"),
            model: Some("claude-haiku-5-5"),
        }),
        tools: true,
        identity_name: "Agent One",
        identity_email: "agent@example.com",
        proxy: None,
    }
}

/// A Codex launch with tools. Output: the values.
fn codex() -> HarnessValues<'static> {
    HarnessValues {
        harness: Harness::Codex,
        tools: true,
        identity_name: "Agent One",
        identity_email: "agent@example.com",
        proxy: None,
    }
}

/// The pairs a launch's values make, each as `NAME=value` text. Inputs: the values and the
/// agent home. Output: the lines, or the refusal code.
fn pair_lines(
    values: &HarnessValues<'_>,
    home: &std::path::Path,
) -> Result<Vec<String>, &'static str> {
    Ok(harness_pairs(values, home)?
        .into_iter()
        .map(|(name, value)| format!("{name}={}", value.to_string_lossy()))
        .collect())
}

/// The `NAME=value` lines a full Claude launch must make for an agent home, in launch order.
/// Input: the home. Output: the lines.
fn claude_full_lines(home: &std::path::Path) -> Vec<String> {
    let home = home.display();
    let mut lines = vec![
        "GIT_AUTHOR_NAME=Agent One".to_owned(),
        "GIT_AUTHOR_EMAIL=agent@example.com".to_owned(),
        "GIT_COMMITTER_NAME=Agent One".to_owned(),
        "GIT_COMMITTER_EMAIL=agent@example.com".to_owned(),
        format!("CLAUDE_CONFIG_DIR={home}"),
        format!("CLAUDE_SECURESTORAGE_CONFIG_DIR={home}"),
        format!("CLAUDE_CODE_TMPDIR={home}"),
        "TERM=dumb".to_owned(),
        "DISABLE_TELEMETRY=1".to_owned(),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_owned(),
        "CLAUDE_CODE_DISABLE_AUTO_MEMORY=1".to_owned(),
    ];
    lines.extend(HARNESS_SHELL.map(|shell| format!("SHELL={shell}")));
    lines.extend([
        "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1".to_owned(),
        "MCP_TIMEOUT=60000".to_owned(),
        "ANTHROPIC_API_KEY=crazyagent-local".to_owned(),
        "ANTHROPIC_BASE_URL=http://127.0.0.1:8080".to_owned(),
        "ANTHROPIC_SMALL_FAST_MODEL=claude-haiku-5-5".to_owned(),
    ]);
    lines
}

/// A harness launch's child holds each kind-owned pair with its exact value: a full Claude
/// launch its 17, a Codex launch its home and identity and none of the Claude names.
#[cfg(target_os = "macos")]
#[test]
fn a_confined_harness_child_sees_each_kind_pair() {
    let boundary = macos::Boundary::new();
    let mut harness = Command::new("/usr/bin/env");
    harness.current_dir(&boundary.project);
    let launch = confined_harness(
        &boundary.installed,
        &boundary.project,
        &harness,
        &claude_full(),
    )
    .unwrap();
    let text = macos::child_output(launch);
    let expected = claude_full_lines(&boundary.home);
    assert_eq!(expected.len(), 17);
    for line in &expected {
        assert!(text.lines().any(|seen| seen == line), "{line}: {text}");
    }
    let launch =
        confined_harness(&boundary.installed, &boundary.project, &harness, &codex()).unwrap();
    let text = macos::child_output(launch);
    let home = boundary.home.display();
    for line in [
        format!("CODEX_HOME={home}"),
        "GIT_AUTHOR_NAME=Agent One".to_owned(),
        "GIT_AUTHOR_EMAIL=agent@example.com".to_owned(),
        "GIT_COMMITTER_NAME=Agent One".to_owned(),
        "GIT_COMMITTER_EMAIL=agent@example.com".to_owned(),
    ] {
        assert!(text.lines().any(|seen| seen == line), "{line}: {text}");
    }
    for name in &HARNESS_NAMES[16..29] {
        let start = format!("{name}=");
        assert!(
            !text.lines().any(|seen| seen.starts_with(&start)),
            "{name}: {text}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_asking_launch_takes_only_a_run_token_and_sets_it_once() {
    let boundary = macos::Boundary::new();
    let mut harness = Command::new("/usr/bin/env");
    harness.current_dir(&boundary.project);
    let asking = |token: &str| {
        confined_harness_asking(
            &boundary.installed,
            &boundary.project,
            &harness,
            &claude_full(),
            token,
        )
    };
    assert_eq!(asking("short").err(), Some(ENV_REFUSED));
    let unmarked = full_access_harness_asking(
        &boundary.installed,
        &boundary.project,
        &harness,
        &claude_full(),
        &"0a".repeat(32),
    );
    assert_eq!(unmarked.err(), Some(UNCONFINED_REFUSED));
    let token = "0a".repeat(32);
    let text = macos::child_output(asking(&token).expect("launched"));
    let set = format!("{ASK_TOKEN_ENV}={token}");
    assert_eq!(text.lines().filter(|line| *line == set).count(), 1);
    let unconfined = confined_harness_asking(
        &boundary.installed.unconfined(),
        &boundary.project,
        &harness,
        &claude_full(),
        &"0a".repeat(32),
    );
    assert_eq!(unconfined.err(), Some(UNCONFINED_REFUSED));
}

/// A harness launch leaves each base-owned name as the boundary set it: every such line a
/// plain launch's child holds is byte-equal in the harness launch's child.
#[cfg(target_os = "macos")]
#[test]
fn a_harness_child_keeps_the_base_owned_names() {
    let boundary = macos::Boundary::new();
    let mut harness = Command::new("/usr/bin/env");
    harness.current_dir(&boundary.project);
    let plain =
        macos::child_output(confined(&boundary.installed, &boundary.project, &harness).unwrap());
    let kind = macos::child_output(
        confined_harness(
            &boundary.installed,
            &boundary.project,
            &harness,
            &claude_full(),
        )
        .unwrap(),
    );
    let line = |text: &str, name: &str| {
        let start = format!("{name}=");
        text.lines()
            .find(|seen| seen.starts_with(&start))
            .map(str::to_owned)
    };
    assert_eq!(
        line(&plain, "HOME"),
        Some(format!("HOME={}", boundary.home.display()))
    );
    assert!(line(&plain, "TMPDIR").is_some(), "{plain}");
    for name in HARNESS_BASE_OWNED {
        assert_eq!(line(&plain, name), line(&kind, name), "{name}");
    }
}

/// A harness launch refuses each of its 36 names set by the caller, the terminal type and
/// the key placeholder included; the colour variables and a removal pass.
#[cfg(target_os = "macos")]
#[test]
fn each_harness_name_set_by_the_caller_is_refused() {
    let boundary = macos::Boundary::new();
    let mut allowed = macos::harness_in(&boundary.project);
    allowed
        .env("COLORTERM", "truecolor")
        .env("NO_COLOR", "1")
        .env_remove("HOST_ONLY");
    assert!(
        confined_harness(
            &boundary.installed,
            &boundary.project,
            &allowed,
            &claude_full()
        )
        .is_ok()
    );
    for name in HARNESS_NAMES {
        let value = if name == "ANTHROPIC_API_KEY" {
            KEY_PLACEHOLDER
        } else {
            "x"
        };
        let mut refused = macos::harness_in(&boundary.project);
        refused.env(name, value);
        assert_eq!(
            confined_harness(
                &boundary.installed,
                &boundary.project,
                &refused,
                &claude_full()
            )
            .unwrap_err(),
            ENV_REFUSED,
            "{name}"
        );
    }
}

/// The only key a harness child holds is the placeholder, set for a keyed Claude launch with
/// no key file; a key file or a subscription sets none, and no other key name reaches it.
#[cfg(target_os = "macos")]
#[test]
fn the_harness_key_is_only_the_placeholder() {
    let boundary = macos::Boundary::new();
    let mut harness = Command::new("/usr/bin/env");
    harness.current_dir(&boundary.project);
    let keyed = macos::child_output(
        confined_harness(
            &boundary.installed,
            &boundary.project,
            &harness,
            &claude_full(),
        )
        .unwrap(),
    );
    let keys: Vec<&str> = keyed
        .lines()
        .filter(|line| {
            line.split_once('=')
                .is_some_and(|(name, _)| name.ends_with("_API_KEY"))
        })
        .collect();
    assert_eq!(keys, ["ANTHROPIC_API_KEY=crazyagent-local"], "{keyed}");
    for account in [
        ClaudeAccount::Keyed {
            key_file: true,
            base_url: None,
            model: None,
        },
        ClaudeAccount::Subscription,
    ] {
        let values = HarnessValues {
            harness: Harness::Claude(account),
            ..claude_full()
        };
        let text = macos::child_output(
            confined_harness(&boundary.installed, &boundary.project, &harness, &values).unwrap(),
        );
        assert!(
            !text.lines().any(|line| line
                .split_once('=')
                .is_some_and(|(name, _)| name.ends_with("_API_KEY"))),
            "{text}"
        );
    }
}

/// Each caller value a harness launch takes is checked: the endpoint is https, or http only to
/// a listed loopback host, and passes the boundary's own endpoint parse; the identity and the
/// model keep their bounds and shapes; the shell is this system's own.
#[test]
fn the_harness_values_are_checked() {
    let home = std::env::temp_dir();
    let with_url = |url: &'static str| HarnessValues {
        harness: Harness::Claude(ClaudeAccount::Keyed {
            key_file: false,
            base_url: Some(url),
            model: None,
        }),
        ..claude_full()
    };
    for url in [
        "https://api.example.com",
        "https://api.example.com/v1",
        "http://127.0.0.1:8080",
        "http://[::1]:1234/v1",
        "http://localhost:11434",
    ] {
        let lines = pair_lines(&with_url(url), &home).unwrap();
        assert!(
            lines.contains(&format!("ANTHROPIC_BASE_URL={url}")),
            "{url}"
        );
    }
    let long = format!("https://{}", "a".repeat(2041));
    assert_eq!(long.len(), 2049);
    let long: &'static str = Box::leak(long.into_boxed_str());
    for url in [
        "http://example.com",
        "http://127.0.0.2:8080",
        "http://LOCALHOST:1",
        "ftp://x",
        "https://",
        "https://u@h",
        "https://h?x",
        "https://h#x",
        "https://h x",
        "https://h:0",
        "https://h:123456",
        long,
    ] {
        assert_eq!(
            harness_pairs(&with_url(url), &home).unwrap_err(),
            BASE_URL_REFUSED,
            "{url}"
        );
    }
    let long_name = "a".repeat(257);
    let edge_name = "a".repeat(256);
    let with_identity = |name: &str| {
        harness_pairs(
            &HarnessValues {
                identity_name: name,
                ..claude_full()
            },
            &home,
        )
        .map(|_| ())
    };
    assert_eq!(with_identity(&edge_name), Ok(()));
    for name in ["", "   ", long_name.as_str(), "a\nb", "a<b", "a>b"] {
        assert_eq!(with_identity(name), Err(IDENTITY_REFUSED), "{name:?}");
    }
    let email = harness_pairs(
        &HarnessValues {
            identity_email: "a<b@example.com",
            ..claude_full()
        },
        &home,
    );
    assert_eq!(email.unwrap_err(), IDENTITY_REFUSED);
    let edge_model = "a".repeat(256);
    let long_model = "a".repeat(257);
    let relay = format!("crazyagent-relay-{}", "0".repeat(64));
    let with_model = |model: &str| {
        harness_pairs(
            &HarnessValues {
                harness: Harness::Claude(ClaudeAccount::Keyed {
                    key_file: false,
                    base_url: None,
                    model: Some(model),
                }),
                ..claude_full()
            },
            &home,
        )
        .map(|_| ())
    };
    assert_eq!(with_model(&edge_model), Ok(()));
    assert_eq!(with_model(&relay), Ok(()));
    for model in ["", long_model.as_str(), "-x", "a b"] {
        assert_eq!(with_model(model), Err(MODEL_REFUSED), "{model:?}");
    }
    assert!(!kernel_sandbox::profile::env::agent_variable_allowed(
        std::ffi::OsStr::new("ANTHROPIC_SMALL_FAST_MODEL"),
        std::ffi::OsStr::new(&relay)
    ));
    let lines = pair_lines(&claude_full(), &home).unwrap();
    let shells: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("SHELL="))
        .collect();
    match HARNESS_SHELL {
        Some(shell) => assert_eq!(shells, [&format!("SHELL={shell}")]),
        None => assert!(shells.is_empty(), "{shells:?}"),
    }
    assert_eq!(IDENTITY_REFUSED, "exec_identity_refused");
    assert_eq!(BASE_URL_REFUSED, "exec_base_url_refused");
    assert_eq!(MODEL_REFUSED, "exec_model_refused");
    assert_eq!(SHELL_MISSING, "exec_shell_missing");
}

/// Each launch's values make exactly their kind-owned pairs, in launch order: a full Claude
/// launch 17 (16 with no system shell), a subscription without tools 11, a key file without
/// tools 11, Codex 5.
#[test]
fn the_harness_sets_are_exact() {
    let home = std::env::temp_dir();
    assert_eq!(
        pair_lines(&claude_full(), &home).unwrap(),
        claude_full_lines(&home)
    );
    let quiet = claude_full_lines(&home)[..11].to_vec();
    let subscription = HarnessValues {
        harness: Harness::Claude(ClaudeAccount::Subscription),
        tools: false,
        ..claude_full()
    };
    assert_eq!(pair_lines(&subscription, &home).unwrap(), quiet);
    let key_file = HarnessValues {
        harness: Harness::Claude(ClaudeAccount::Keyed {
            key_file: true,
            base_url: None,
            model: None,
        }),
        tools: false,
        ..claude_full()
    };
    assert_eq!(pair_lines(&key_file, &home).unwrap(), quiet);
    let codex_lines = pair_lines(&codex(), &home).unwrap();
    assert_eq!(
        codex_lines,
        [
            "GIT_AUTHOR_NAME=Agent One".to_owned(),
            "GIT_AUTHOR_EMAIL=agent@example.com".to_owned(),
            "GIT_COMMITTER_NAME=Agent One".to_owned(),
            "GIT_COMMITTER_EMAIL=agent@example.com".to_owned(),
            format!("CODEX_HOME={}", home.display()),
        ]
    );
    let order = |lines: &[String]| -> Vec<usize> {
        lines
            .iter()
            .map(|line| {
                let name = line.split_once('=').unwrap().0;
                HARNESS_NAMES.iter().position(|each| *each == name).unwrap()
            })
            .collect()
    };
    for lines in [claude_full_lines(&home), codex_lines] {
        assert!(order(&lines).windows(2).all(|pair| pair[0] < pair[1]));
    }
}

/// The harness kind's table holds the builder's 36 names in order: the first 12 owned by the
/// boundary's base, the other 24 by the kind, with no name in both.
#[test]
fn the_harness_table_is_exact() {
    assert_eq!(HARNESS_BASE_OWNED.len(), 12);
    assert_eq!(HARNESS_KIND_OWNED.len(), 24);
    let all: Vec<&str> = HARNESS_BASE_OWNED
        .into_iter()
        .chain(HARNESS_KIND_OWNED)
        .collect();
    assert_eq!(all, HARNESS_NAMES);
    assert!(
        HARNESS_BASE_OWNED
            .iter()
            .all(|name| !HARNESS_KIND_OWNED.contains(name))
    );
}

/// The kind's key placeholder is the one value the boundary's own key guard lets the key name
/// hold: a key-shaped value, a relay token and another key name with the placeholder are
/// refused.
#[test]
fn the_key_placeholder_passes_the_sandbox_key_guard() {
    use kernel_sandbox::profile::env::agent_variable_allowed;
    use std::ffi::OsStr;
    assert_eq!(KEY_PLACEHOLDER, "crazyagent-local");
    let key = OsStr::new("ANTHROPIC_API_KEY");
    assert!(agent_variable_allowed(key, OsStr::new(KEY_PLACEHOLDER)));
    assert!(!agent_variable_allowed(key, OsStr::new("sk-ant-api03-x")));
    let relay = format!("crazyagent-relay-{}", "0".repeat(64));
    assert!(!agent_variable_allowed(key, OsStr::new(&relay)));
    assert!(!agent_variable_allowed(
        OsStr::new("OPENAI_API_KEY"),
        OsStr::new(KEY_PLACEHOLDER)
    ));
}
