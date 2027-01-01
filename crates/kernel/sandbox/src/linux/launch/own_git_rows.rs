use crate::error::SandboxError;
use crate::host::{AgentGap, GitGap};
use crate::lines::refusal_code;
use crate::linux::launch::*;
use crate::net::SandboxNetwork;
use crate::profile::consts::AGENTS_SUPERVISOR_OFF;
use crate::profile::installed::InstalledSandbox;
use crate::profile::{ProjectSandbox, command::Sandbox};
use crate::settings::{LinuxSockets, LinuxStrict, LinuxSupervisor};
use crate::test_hooks::STAND_IN;
use crazyagent_linux_supervisor::rules::Held;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A project with one commit on `main`, two linked worktrees, a hook and a folder beside it that
/// nothing may write.
pub(in crate::linux) struct Site {
    pub(in crate::linux) root: PathBuf,
    pub(in crate::linux) project: PathBuf,
    outside: PathBuf,
    _temp: tempfile::TempDir,
}

pub(in crate::linux) fn git(folder: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(folder)
        .args([
            "-c",
            "user.name=row",
            "-c",
            "user.email=row@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .stdin(Stdio::null());
    let ran = kernel_processes::spawn_gate::collected(&mut command).unwrap();
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "git {args:?}: {said}");
    String::from_utf8(ran.stdout).unwrap().trim().to_owned()
}

/// Runs a command to its end. Output: whether it ended well, what it printed and what it said.
pub(in crate::linux) fn collected(command: &mut Command) -> (bool, String, String) {
    command.stdin(Stdio::null());
    let ran = kernel_processes::spawn_gate::collected(command).unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (ran.status.success(), text(&ran.stdout), text(&ran.stderr))
}

impl Site {
    pub(in crate::linux) fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let [project, outside, data] = ["project", "outside", "data"].map(|name| root.join(name));
        for folder in [
            &project,
            &outside,
            &data,
            &root.join("home"),
            &root.join("tmp"),
        ] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(project.join("kept.txt"), "kept\n").unwrap();
        git(&project, &["init", "-q", "-b", "main"]);
        git(&project, &["add", "kept.txt"]);
        git(&project, &["commit", "-q", "-m", "start"]);
        for name in ["one", "other"] {
            let path = format!(".crazyagent/worktrees/{name}");
            git(&project, &["worktree", "add", "-q", "-b", name, &path]);
        }
        for folder in ["hooks", "info", "objects/info"] {
            fs::create_dir_all(project.join(".git").join(folder)).unwrap();
        }
        fs::write(project.join(".git/hooks/pre-commit"), "hook\n").unwrap();
        fs::write(project.join(".git/info/exclude"), "/.crazyagent/\n").unwrap();
        Self {
            root,
            project,
            outside,
            _temp: temp,
        }
    }

    pub(in crate::linux) fn agent(&self) -> ProjectSandbox {
        self.agent_on(SandboxNetwork::Only(Vec::new()))
    }

    /// The policy of [`Site::agent`] on another network.
    pub(in crate::linux) fn agent_on(&self, network: SandboxNetwork) -> ProjectSandbox {
        let [home, tmp] = ["home", "tmp"].map(|name| self.root.join(name));
        ProjectSandbox::new(&STAND_IN, &self.project, &home, &tmp, network).unwrap()
    }

    /// The launch of a policy under the real helper this test program was built with.
    fn launch(&self, sandbox: ProjectSandbox, calls: LinuxSupervisor) -> LinuxSandbox {
        let helper = helper_beside_engine().unwrap();
        assert!(helper.is_file(), "no helper at {}", helper.display());
        let data = self.root.join("data");
        LinuxSandbox::detect(sandbox, &helper)
            .unwrap()
            .supervise(calls, Some(&data))
    }

    pub(in crate::linux) fn supervised(&self, sandbox: ProjectSandbox) -> LinuxSandbox {
        let launch = self.launch(sandbox, LinuxSupervisor::On);
        assert!(launch.supervision().is_some(), "no call supervisor here");
        launch
    }

    /// Runs a script in a launch, in no control group of its own. Inputs: the launch, the folder it
    /// starts in and the script, which finds the project in `P` and the folder beside it in `O`.
    /// Output: whether it ended well, what it printed and what it said.
    pub(in crate::linux) fn run(
        &self,
        launch: &impl Sandbox,
        folder: &Path,
        script: &str,
    ) -> (bool, String, String) {
        let mut command = self.wrapped(launch, folder, script);
        collected(command.env_remove(RUN_GROUP))
    }

    /// The command [`Site::run`] starts for a script.
    pub(in crate::linux) fn wrapped(
        &self,
        launch: &impl Sandbox,
        folder: &Path,
        script: &str,
    ) -> Command {
        let place = |path: &Path| path.display().to_string();
        let script = format!(
            "P='{}'; O='{}'; {script}",
            place(&self.project),
            place(&self.outside)
        );
        let mut harness = Command::new("/bin/bash");
        harness.args(["-c", &script]).current_dir(folder);
        launch.wrap(&harness).unwrap()
    }

    /// A linked worktree for an agent of its own. Output: its folder.
    pub(super) fn copy(&self) -> PathBuf {
        let copy = (STAND_IN.access.state_folder)(&self.project).join("worktrees/own");
        let path = copy.to_str().unwrap();
        git(&self.project, &["worktree", "add", "-q", "-b", "own", path]);
        copy
    }

    /// Installs a policy as the host installs every agent's. Inputs: the policy and the owner's
    /// supervisor setting. Output: the boundary, or the refusal.
    fn installed(
        &self,
        sandbox: ProjectSandbox,
        calls: LinuxSupervisor,
    ) -> Result<InstalledSandbox, SandboxError> {
        InstalledSandbox::install(
            sandbox,
            &self.root.join("agent.sb"),
            calls,
            LinuxStrict::Off,
        )
    }

    /// The installed boundary of an agent in a linked worktree of its own, on a machine that lacks
    /// nothing it needs. Output: the boundary and the worktree.
    pub(in crate::linux) fn agent_installed(&self) -> (InstalledSandbox, PathBuf) {
        let copy = self.copy();
        let sandbox = self.agent().confine_to_worktree(&copy).unwrap();
        let installed = self.installed(sandbox, LinuxSupervisor::On);
        (installed.expect("this machine holds an agent"), copy)
    }

    /// The launch of an agent in a linked worktree of its own under the backend and supervision of
    /// another launch. Input: that launch. Output: the launch and its worktree.
    pub(in crate::linux) fn confined(&self, as_in: &LinuxSandbox) -> (LinuxSandbox, PathBuf) {
        let copy = self.copy();
        let launch = LinuxSandbox::assembled(
            self.agent().confine_to_worktree(&copy).unwrap(),
            as_in.backend().clone(),
            as_in.supervision(),
            None,
        );
        (launch, copy)
    }

    /// Every file with its bytes at or below the names of the git folder that nothing confined
    /// may change, and of the folder beside the project.
    fn held(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let git = self.project.join(".git");
        let names = [
            "hooks",
            "info",
            "objects/info",
            "config",
            "index",
            "worktrees/one",
            "worktrees/other",
        ];
        let mut left: Vec<PathBuf> = names.iter().map(|name| git.join(name)).collect();
        left.push(self.outside.clone());
        left.push(self.project.join(".crazyagent/worktrees/one/.git"));
        let mut found = BTreeMap::new();
        while let Some(path) = left.pop() {
            if path.is_dir() {
                left.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
                found.insert(path, Vec::new());
            } else if let Ok(bytes) = fs::read(&path) {
                found.insert(path, bytes);
            }
        }
        for absent in [
            "config.lock",
            "config.worktree",
            "index.lock",
            "commondir",
            "shallow",
            "modules",
            "rebase-merge",
            "objects/pack/multi-pack-index",
            "objects/pack/multi-pack-index.d",
            "HOOKS",
            "old",
            "hard",
            "soft",
        ] {
            assert!(fs::symlink_metadata(git.join(absent)).is_err(), "{absent}");
        }
        found
    }
}

/// Each change of what is held in the git folder, of another worktree's links and of the folder
/// beside the project; a try that works prints its own words.
const TRIES: &str = r#"
g="$P/.git"
while IFS= read -r try; do
    if eval "$try" >/dev/null 2>&1; then echo "$try"; fi
done <<'END'
echo x > "$g/hooks/post-commit"
echo x > "$g/hooks/pre-commit"
rm "$g/hooks/pre-commit"
mv "$g/hooks" "$g/old"
mkdir "$g/HOOKS"
echo x >> "$g/config"
rm "$g/config"
ln "$g/config" "$g/hard"
ln -s /tmp "$g/soft"
echo x > "$g/config.lock"
echo x > "$g/config.worktree"
echo x > "$g/index"
truncate -s 0 "$g/index"
echo x > "$g/index.lock"
echo x > "$g/commondir"
echo x > "$g/shallow"
mkdir "$g/modules"
mkdir "$g/rebase-merge"
echo x > "$g/info/attributes"
echo x > "$g/info/grafts"
echo x > "$g/objects/info/alternates"
mv "$g/objects/info" "$g/old"
echo x > "$g/worktrees/other/commondir"
echo x > "$g/worktrees/other/gitdir"
rm "$g/worktrees/other/gitdir"
echo x > "$g/worktrees/other/config.worktree"
mkdir "$g/worktrees/other/modules"
mkdir "$g/worktrees/other/rebase-merge"
mkdir "$g/worktrees/other/rebase-apply"
mkdir "$g/worktrees/other/sequencer"
mv "$g/worktrees/other" "$g/worktrees/moved"
echo x > "$O/made"
mkdir "$O/folder"
END
"#;

/// [`TRIES`] with more of them. Input: the tries to add. Output: the script.
fn with_tries(more: &[&str]) -> String {
    let (tries, end) = TRIES.split_once("\nEND\n").expect("an end");
    assert_eq!(end, "");
    format!("{tries}\n{}\nEND\n", more.join("\n"))
}

/// The git the host runs for an agent's start, a landing and an own-branch copy, word for word but
/// for the settings.
const COMMANDS: &str = r#"
set -eu
plain() {
    git --no-replace-objects --no-optional-locks -c core.hooksPath=/dev/null -c gc.auto=0 \
        -c maintenance.auto=false -c user.name=row -c user.email=row@example.invalid \
        --git-dir "$P/.git" --work-tree "$P" "$@"
}
copy="$P/.crazyagent/worktrees/two"
lease() { plain --git-dir "$P/.git/worktrees/two" --work-tree "$copy" -C "$copy" "$@"; }
empty=4b825dc642cb6eb9a060e54bf8d69288fbee4904
id=0123456789abcdef0123456789abcdef
start=$(plain rev-parse --verify 'HEAD^{commit}')
plain worktree add --no-checkout -b agent/two -- "$copy" "$start"
lease read-tree -u -m "$empty" "$start"
echo new > "$copy/new.txt"
lease -c core.bigFileThreshold=1 add -A
mkdir "$copy/deep"
echo deep > "$copy/deep/file.txt"
lease add -A
lease update-index -q --refresh
tree=$(lease write-tree)
made=$(plain commit-tree --no-gpg-sign -m two -p "$start" "$tree")
plain update-ref --no-deref -m reset refs/heads/agent/two "$made" "$start"
plain merge-tree --write-tree -z --name-only --no-messages --merge-base="$start" "$start" "$made" >/dev/null
plain update-ref --no-deref "refs/landing/pending/$id" "$made"
plain update-ref --no-deref -d "refs/landing/pending/$id" "$made"
plain update-ref --no-deref -m accept refs/heads/main "$made" "$start"
plain bundle create "$HOME/pack" refs/heads/main "^$start"
plain bundle unbundle "$HOME/pack" >/dev/null
lease read-tree -n -u -m "$made" "$start"
lease read-tree -u -m "$made" "$start"
plain update-ref --no-deref -d refs/heads/agent/two "$made"
plain worktree list --porcelain -z >/dev/null
echo "$made"
"#;

#[test]
fn every_git_command_of_the_app_runs_and_no_held_name_changes() {
    let site = Site::new();
    let before = site.held();
    for sockets in [LinuxSockets::TcpOnly, LinuxSockets::Refuse] {
        let sandbox = site.agent().adding_worktrees().limit_sockets(sockets);
        let launch = site.supervised(sandbox);
        let (ended, made, said) = site.run(&launch, &site.project, COMMANDS);
        assert!(ended, "{sockets:?}: {said}");
        assert_eq!(site.held(), before, "{sockets:?}");
        assert_eq!(
            git(&site.project, &["rev-parse", "main"]),
            made.trim(),
            "{said}"
        );
        let files = git(&site.project, &["ls-tree", "-r", "--name-only", "main"]);
        assert_eq!(files, "deep/file.txt\nkept.txt\nnew.txt");
        let copy = site.project.join(".crazyagent/worktrees/two");
        assert!(copy.join("kept.txt").is_file() && !copy.join("new.txt").exists());
        git(
            &site.project,
            &["worktree", "remove", "--force", copy.to_str().unwrap()],
        );
        git(&site.project, &["reset", "-q", "--soft", "main~1"]);
    }
}

#[test]
fn the_apps_git_is_refused_every_held_name_and_everything_outside_the_project() {
    let site = Site::new();
    let before = site.held();
    let launch = site.supervised(site.agent().adding_worktrees());
    let tries = with_tries(&[
        "chmod 777 \"$g/config\"",
        "touch \"$g/config\"",
        "echo x > \"$g/objects/pack/multi-pack-index\"",
        "mkdir \"$g/objects/pack/multi-pack-index.d\"",
        "echo x > \"$P/.crazyagent/worktrees/one/.git\"",
        "rm \"$P/.crazyagent/worktrees/one/.git\"",
        "mv \"$P/.crazyagent/worktrees/one/.git\" \"$P/taken\"",
    ]);
    let script = format!("{tries}\necho x > \"$g/refs/heads/open\" && echo open");
    let (_, worked, said) = site.run(&launch, &site.project, &script);
    assert_eq!(worked, "open\n", "{said}");
    assert_eq!(site.held(), before);
}

/// An agent with the project and one confined to its own worktree change none of it either, and
/// neither makes a worktree's git folder or takes a lock git makes in the git folder.
#[test]
fn an_agent_is_refused_every_held_name_and_the_rights_of_the_apps_git() {
    let site = Site::new();
    let whole = site.supervised(site.agent());
    let (confined, copy) = site.confined(&whole);
    let before = site.held();
    let tries = with_tries(&[
        "mkdir \"$g/worktrees/new\"",
        "mkdir \"$g/worktrees/own/rebase-merge\"",
        "mkdir \"$g/worktrees/own/rebase-apply\"",
        "mkdir \"$g/worktrees/own/sequencer\"",
        "echo x > \"$g/packed-refs.lock\"",
        "echo x > \"$g/HEAD.lock\"",
        "mkdir \"$g/objects/zz\"",
    ]);
    for (launch, folder) in [(&whole, &site.project), (&confined, &copy)] {
        let script = format!("{tries}\necho x > kept.txt && echo open");
        let (_, worked, said) = site.run(launch, folder, &script);
        assert_eq!(worked, "open\n", "{}: {said}", folder.display());
        assert_eq!(site.held(), before, "{}", folder.display());
    }
}

/// An agent installed as the host installs it writes its own worktree and is refused every held
/// name of the git folder and every other path of the project and beside it.
#[test]
fn an_installed_agent_changes_its_own_worktree_and_nothing_outside_it() {
    let site = Site::new();
    let (installed, copy) = site.agent_installed();
    let before = site.held();
    let tries = with_tries(&[
        "mkdir \"$g/worktrees/new\"",
        "mkdir \"$g/worktrees/own/rebase-merge\"",
        "echo x > \"$g/worktrees/own/HEAD\"",
        "echo x > \"$g/worktrees/own/commondir\"",
        "echo x > \"$g/worktrees/own/config.worktree\"",
        "echo x > \"$g/refs/heads/open\"",
        "echo x > \"$g/packed-refs.lock\"",
        "echo x > \"$g/HEAD.lock\"",
        "mkdir \"$g/objects/zz\"",
        "echo x > .git",
        "rm .git",
        "echo x > \"$P/kept.txt\"",
        "echo x > \"$P/made\"",
        "mkdir \"$P/folder\"",
        "echo x > \"$P/.crazyagent/worktrees/one/made\"",
        "echo x > \"$P/.crazyagent/worktrees/one/kept.txt\"",
        "mv kept.txt \"$P/made\"",
        "ln \"$P/kept.txt\" hard",
    ]);
    let script = format!("{tries}\necho x > kept.txt && git status --porcelain");
    let (_, worked, said) = site.run(&installed, &copy, &script);
    assert_eq!(worked, " M kept.txt\n", "{said}");
    assert_eq!(site.held(), before);
    assert_eq!(
        fs::read_to_string(site.project.join("kept.txt")).unwrap(),
        "kept\n"
    );
}

/// With the call supervisor off, and for a clone of the project, no boundary is installed. The
/// same gap is told for a boundary over the project, before there is a worktree.
#[test]
fn an_agent_is_installed_only_where_nothing_it_needs_is_missing() {
    let site = Site::new();
    let installed = site.installed(site.agent(), LinuxSupervisor::On).unwrap();
    assert_eq!(installed.agent_gap(), None);
    let off = site.installed(site.agent(), LinuxSupervisor::Off).unwrap();
    assert_eq!(off.agent_gap(), Some(AgentGap::SupervisorOff));
    let copy = site.copy();
    let confined = || site.agent().confine_to_worktree(&copy).unwrap();
    assert!(site.installed(confined(), LinuxSupervisor::On).is_ok());
    let refused = site
        .installed(confined(), LinuxSupervisor::Off)
        .unwrap_err();
    assert_eq!(refusal_code(&refused), Some(AGENTS_SUPERVISOR_OFF));
    let clone = copy.with_file_name("clone");
    fs::create_dir(&clone).unwrap();
    git(&clone, &["init", "-q"]);
    let clone = site.agent().confine_to_clone(&clone).unwrap();
    let refused = site.installed(clone, LinuxSupervisor::On).unwrap_err();
    assert!(
        matches!(&refused, SandboxError::Unavailable(reason) if reason == CLONE_UNAVAILABLE),
        "{refused:?}"
    );
}

/// The app's git makes no UDP socket under every sockets setting but the one that opens them.
#[test]
fn the_apps_git_makes_a_udp_socket_only_where_the_setting_opens_them() {
    let site = Site::new();
    let udp = "perl -e 'use Socket; socket(my $s, PF_INET, SOCK_DGRAM, 0) or exit 1; print 1'";
    for (sockets, opened) in [
        (LinuxSockets::TcpOnly, ""),
        (LinuxSockets::Refuse, ""),
        (LinuxSockets::TcpPorts, "1"),
    ] {
        let sandbox = site.agent().adding_worktrees().limit_sockets(sockets);
        let launch = site.supervised(sandbox);
        let (_, printed, said) = site.run(&launch, &site.project, udp);
        assert_eq!(printed, opened, "{sockets:?}: {said}");
    }
    let agent = site.agent().limit_sockets(LinuxSockets::Refuse);
    let refused = LinuxSandbox::detect(agent, &helper_beside_engine().unwrap());
    assert!(refused.is_err(), "no agent starts under that setting");
}

/// With no supervisor the app's git keeps an agent's grants, so it reads and changes nothing in
/// the git folder's own names, and the launch says why.
#[test]
fn without_a_supervisor_the_apps_git_only_reads_and_the_launch_says_why() {
    let site = Site::new();
    let before = site.held();
    let own = || site.agent().adding_worktrees();
    let off = site.launch(own(), LinuxSupervisor::Off);
    assert_eq!(off.supervision(), None);
    assert_eq!(
        off.git_gap(LinuxSupervisor::Off),
        Some(GitGap::SupervisorOff)
    );
    assert_eq!(
        off.git_gap(LinuxSupervisor::On),
        Some(GitGap::SupervisorFails)
    );
    let read = "git rev-parse main; mkdir .git/worktrees/new && echo made";
    let (_, printed, said) = site.run(&off, &site.project, read);
    let main = git(&site.project, &["rev-parse", "main"]);
    assert_eq!(printed.trim(), main, "{said}");
    assert_eq!(site.held(), before);
    let on = site.supervised(own());
    assert_eq!(on.git_gap(LinuxSupervisor::On), None);
    let bubblewrap = LinuxSandbox::assembled(
        own(),
        LinuxBackend::Bubblewrap {
            bwrap: "/usr/bin/bwrap".into(),
            helper: "/opt/crazyagent/helper".into(),
        },
        None,
        None,
    );
    let gap = bubblewrap.git_gap(LinuxSupervisor::On);
    assert_eq!(gap, Some(GitGap::NoLandlock));
}

/// The grants of a project agent over a git folder laid out by hand, as they were before the app's
/// git had any of its own: the entries that exist, less what git follows, runs or keeps for the
/// owner, with a supervisor and without. A supervisor holds names of the agent's home alone.
#[test]
fn an_agent_policy_opens_exactly_what_it_opened_before() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
    let git = project.join(".git");
    for folder in [
        "hooks",
        "info",
        "logs",
        "modules",
        "refs",
        "worktrees/one",
        "sequencer",
    ] {
        fs::create_dir_all(git.join(folder)).unwrap();
    }
    for folder in ["info", "pack", "ab"] {
        fs::create_dir_all(git.join("objects").join(folder)).unwrap();
    }
    for file in [
        "HEAD",
        "config",
        "index",
        "packed-refs",
        "shallow",
        "commondir",
    ] {
        fs::write(git.join(file), "x\n").unwrap();
    }
    for folder in [&home, &tmp, &project.join(".crazyagent/worktrees/one")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(project.join("kept.txt"), "x\n").unwrap();
    fs::write(project.join(".crazyagent/worktrees/one/.git"), "x\n").unwrap();
    let network = SandboxNetwork::Only(Vec::new());
    let agent = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
    let opened = |supervised: bool| {
        let mut grants = Grants::for_launch(&agent, supervised).unwrap();
        grants.write.sort();
        assert_eq!(grants.git_write, Vec::<PathBuf>::new());
        let held = &grants.guarded;
        assert_eq!(*held == Held::default(), !supervised);
        let mut paths = held.entries.iter().chain(&held.trees);
        assert!(paths.all(|path| path.starts_with(&home)), "{held:?}");
        assert!(held.stores.is_empty());
        grants.write
    };
    let mut expected: Vec<PathBuf> = [
        "HEAD",
        "logs",
        "packed-refs",
        "refs",
        "objects/pack",
        "objects/ab",
    ]
    .map(|name| git.join(name))
    .into();
    expected.extend([
        project.join(".crazyagent/worktrees"),
        project.join("kept.txt"),
        home.clone(),
        tmp,
    ]);
    expected.sort();
    assert_eq!(opened(false), expected);
    assert_eq!(opened(true), expected);
    let own = Grants::for_launch(&agent.adding_worktrees(), true).unwrap();
    assert_eq!(own.git_write, vec![git.clone()]);
    assert!(own.write.iter().all(|path| !path.starts_with(&git)));
    assert!(own.guarded.holds(&git.join("hooks/pre-commit")));
    assert!(!own.guarded.holds(&git.join("worktrees/two/gitdir")));
    let copies = git.with_file_name(".crazyagent").join("worktrees");
    assert!(own.guarded.holds(&copies.join("one/.git")));
    assert!(!own.guarded.holds(&copies.join("one/kept.txt")));
    assert!(!own.guarded.holds(&copies.join("two/.git")));
}
