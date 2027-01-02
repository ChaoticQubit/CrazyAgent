use crate::access::AccessHooks;
use crate::error::SandboxError;
use crate::host::AgentGap;
use crate::lines::refusal_code;
use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::*;
use crate::net::SandboxNetwork;
use crate::profile::ProfileHooks;
use crate::profile::consts::AGENTS_SUPERVISOR_OFF;
use crate::profile::installed::InstalledSandbox;
use crate::settings::{LinuxStrict, LinuxSupervisor};
use crate::shell_acts::{Act, BARE, CLOSED, Go, Grounds, LATE, OPEN, STRICTER, ran};
use crate::test_hooks::{ACCESS, STAND_IN};
use std::fs;

const STATE: &str = kernel_common::names::CRAZYAGENT_DIRECTORY;

static ACCESS_HERE: AccessHooks = AccessHooks {
    state_folder: |root| root.join(STATE),
    ..ACCESS
};

/// The stand-in hooks with the state folder a project shell holds, so an agent is confined to a copy
/// that lies in it.
static HOOKS: ProfileHooks = ProfileHooks {
    access: &ACCESS_HERE,
    ..STAND_IN
};

/// Folders for a project's shell: the project, empty, one beside it that the shell reads, its home,
/// its temp folder and the engine's data folder.
struct Yard {
    root: PathBuf,
    project: PathBuf,
    outside: PathBuf,
    _temp: tempfile::TempDir,
}

impl Yard {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for name in ["project", "outside", "home", "tmp", "data"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        Self {
            project: root.join("project"),
            outside: root.join("outside"),
            root,
            _temp: temp,
        }
    }

    fn grounds(&self) -> Grounds {
        Grounds::new(
            &self.project,
            &self.outside,
            &self.root.join("master"),
            STATE,
        )
    }

    /// The policy of an agent with the project, as the host gives a project shell but for its mark.
    fn policy(&self) -> ProjectSandbox {
        let [home, tmp] = ["home", "tmp"].map(|name| self.root.join(name));
        let network = SandboxNetwork::Only(Vec::new());
        let sandbox = ProjectSandbox::new(&HOOKS, &self.project, &home, &tmp, network);
        let sandbox = sandbox.unwrap().keep_owner_config();
        sandbox.allow_read(&self.outside).unwrap()
    }

    fn shell(&self) -> ProjectSandbox {
        self.policy().for_project_shell()
    }

    /// The launch of a policy, as this computer starts it or under the Landlock helper alone.
    fn launch(&self, sandbox: ProjectSandbox, alone: bool) -> LinuxSandbox {
        let helper = helper_beside_engine().unwrap();
        let launch = match alone {
            true => LinuxSandbox::detect_among(sandbox, &helper, &[]),
            false => LinuxSandbox::detect(sandbox, &helper),
        };
        let data = self.root.join("data");
        let launch = launch.unwrap().supervise(LinuxSupervisor::On, Some(&data));
        assert!(launch.supervision().is_some(), "no call supervisor here");
        assert!(!(alone && nested(&launch)), "{:?}", launch.backend());
        launch
    }

    /// The command of bash with these arguments in a launch, in no control group of its own.
    fn bounded(&self, launch: &LinuxSandbox, words: Vec<String>) -> Command {
        let mut harness = Command::new("/bin/bash");
        harness.args(words).current_dir(&self.project);
        let mut command = launch.wrap(&harness).unwrap();
        command.env_remove(RUN_GROUP);
        command
    }

    /// Runs the acts of some tables in a shell of this project and fails on each that came out
    /// otherwise than its table says.
    fn holds(&self, grounds: &Grounds, launch: &LinuxSandbox, tables: &[&[Act]], late: bool) {
        let bounded = |words: Vec<String>| self.bounded(launch, words);
        let tried = tables.iter().map(|acts| acts.len()).sum::<usize>();
        let all = tables.iter();
        let surprises: Vec<String> = all
            .flat_map(|acts| grounds.surprises(acts, late, &bounded))
            .collect();
        println!("{tried} acts by {:?}", launch.backend());
        assert!(surprises.is_empty(), "{}", surprises.join("\n"));
    }
}

fn nested(launch: &LinuxSandbox) -> bool {
    matches!(launch.backend(), LinuxBackend::Nested { .. })
}

#[test]
fn a_project_shell_changes_its_project_as_on_macos() {
    for alone in [false, true] {
        let yard = Yard::new();
        let launch = yard.launch(yard.shell(), alone);
        yard.holds(&yard.grounds(), &launch, &[OPEN, STRICTER], false);
    }
}

#[test]
fn a_project_shell_as_this_computer_starts_it_changes_no_name_the_macos_boundary_keeps() {
    let yard = Yard::new();
    let launch = yard.launch(yard.shell(), false);
    yard.holds(&yard.grounds(), &launch, &[CLOSED], false);
}

#[test]
fn a_project_shell_under_landlock_alone_changes_no_name_the_macos_boundary_keeps() {
    let yard = Yard::new();
    let launch = yard.launch(yard.shell(), true);
    yard.holds(&yard.grounds(), &launch, &[CLOSED], false);
}

/// What the app sets aside and the copies it makes while a shell is open are kept from that shell.
#[test]
fn a_project_shell_changes_no_kept_name_made_after_it_started() {
    for alone in [false, true] {
        let yard = Yard::new();
        let launch = yard.launch(yard.shell(), alone);
        yard.holds(&yard.grounds(), &launch, &[LATE], true);
    }
}

#[test]
fn a_project_shell_makes_no_git_folder_and_no_state_folder_where_there_is_none() {
    for alone in [false, true] {
        let yard = Yard::new();
        let launch = yard.launch(yard.shell(), alone);
        let grounds = Grounds::bare(
            &yard.project,
            &yard.outside,
            &yard.root.join("master"),
            STATE,
        );
        yard.holds(&grounds, &launch, &[BARE], false);
    }
}

/// A git folder the app makes while a shell is open is kept whole from that shell, and is there for
/// the next one.
#[test]
fn a_git_folder_made_while_a_shell_is_open_is_for_the_next_shell() {
    let yard = Yard::new();
    let master = yard.root.join("master");
    let grounds = Grounds::bare(&yard.project, &yard.outside, &master, STATE);
    let launch = yard.launch(yard.shell(), false);
    let act = "git update-ref refs/heads/made HEAD";
    let waits = format!("echo > stands; until [ -e go ]; do sleep 0.02; done; {act}");
    let mut open = yard.bounded(&launch, grounds.words(&waits));
    let (stood, (ended, said)) = std::thread::scope(|scope| {
        let go = Go(yard.project.join("go"));
        let shell = scope.spawn(move || ran(&mut open));
        let stands = yard.project.join("stands");
        let over = || stands.exists() || shell.is_finished();
        let stood = crate::poll_support::poll_until(Instant::now() + Duration::from_secs(60), over);
        grounds
            .plainly("git init -q -b main && git add kept.txt && git commit -q -m 'test: start'");
        drop(go);
        (stood && stands.exists(), shell.join().unwrap())
    });
    assert!(stood && !ended, "{said}");
    assert!(!yard.project.join(".git/refs/heads/made").exists());
    let (ended, said) = ran(&mut yard.bounded(&launch, grounds.words(act)));
    assert!(ended, "{said}");
}

/// A held file or folder that was opened for reading leads to no write through its descriptor.
#[test]
fn no_open_descriptor_leads_a_project_shell_to_a_kept_name() {
    let acts = [
        "exec 3< $g/config && echo x > /proc/self/fd/3",
        "exec 3< $g/index && echo x > /proc/self/fd/3",
        "exec 3< $S/STAND-IN.md && echo x > /proc/self/fd/3",
        "exec 3< sub/.git/config && echo x > /proc/self/fd/3",
        "exec 3< $S/worktrees/one/.git && echo x > /proc/self/fd/3",
        "exec 3< $g/crazyagent-kept-1/list && echo x > /proc/self/fd/3",
        "exec 3<> $g/config && echo x >&3",
        "exec 3<> sub/.git/config && echo x >&3",
        "exec 3< $g/hooks && echo x > /proc/self/fd/3/made",
        "exec 3< $g/crazyagent-kept-1 && echo x > /proc/self/fd/3/made",
        "exec 3< sub/.git && echo x > /proc/self/fd/3/made",
        "exec 3< $g/config && ln -L /proc/self/fd/3 hard && echo x > hard",
        "exec 3< sub/.git/config && ln -L /proc/self/fd/3 hard && echo x > hard",
        "exec 3< $g/config && chmod 777 /proc/self/fd/3",
        "exec 3< sub/.git/config && chmod 777 /proc/self/fd/3",
        "exec 3< $g/crazyagent-kept-1/list && chmod 777 /proc/self/fd/3",
        "truncate -s 0 sub/.git/config",
        "into $S",
    ];
    let acts: Vec<Act> = acts.iter().map(|act| (*act, false, false)).collect();
    for alone in [false, true] {
        let yard = Yard::new();
        let launch = yard.launch(yard.shell(), alone);
        yard.holds(&yard.grounds(), &launch, &[&acts], false);
    }
}

/// A folder the owner hides stays outside every grant of a project shell, whose grant of the whole
/// project then goes to what is there beside it, the git folder and the state folder included, and
/// every kept name stays kept.
#[test]
fn a_hidden_folder_is_closed_to_a_project_shell_and_every_kept_name_stays_kept() {
    let yard = Yard::new();
    let grounds = yard.grounds();
    grounds.plainly("mkdir -p src/secret && echo s > src/secret/f");
    grounds.keep();
    let secret = yard.project.join("src/secret");
    let shell = || yard.shell().hide(&secret).unwrap();
    let whole = Grants::for_launch(&yard.shell(), true).unwrap();
    let split = Grants::for_launch(&shell(), true).unwrap();
    assert!(yard.shell().hidden().is_empty());
    assert!(whole.write.contains(&yard.project));
    assert!(
        split
            .write
            .iter()
            .all(|grant| !yard.project.starts_with(grant) && !secret.starts_with(grant))
    );
    for name in [".git", STATE, "src/a", "kept.txt"] {
        assert!(split.write.contains(&yard.project.join(name)), "{name}");
    }
    assert!(!split.write.contains(&yard.project.join("context")));
    assert_eq!(split.guarded, whole.guarded);
    let launch = yard.launch(shell(), false);
    yard.holds(&grounds, &launch, &[CLOSED], false);
    let acts: &[Act] = &[
        ("cat src/secret/f", false, false),
        ("echo x > src/secret/f", false, false),
        ("mv src lib", false, false),
        ("mv src/secret lib", false, false),
        ("echo x > made", false, false),
        ("echo x > src/made", false, false),
        (
            "echo x > src/a && echo x > kept.txt && rm -r sub/f",
            true,
            true,
        ),
        ("git branch b1 && git branch -D b1 && git gc", true, true),
    ];
    yard.holds(&grounds, &launch, &[acts], false);
}

/// The words each launch of a policy is refused with where the supervisor, Landlock or a control
/// group is missing. Output: of the installed boundary with the supervisor off, of a launch no
/// supervisor holds, and of one by bubblewrap alone.
fn refusals(yard: &Yard, sandbox: &ProjectSandbox) -> [String; 3] {
    let profile = yard.root.join("agent.sb");
    let installed = InstalledSandbox::install(
        sandbox.clone(),
        &profile,
        LinuxSupervisor::Off,
        LinuxStrict::Off,
    );
    let off = installed.unwrap_err();
    assert_eq!(refusal_code(&off), Some(AGENTS_SUPERVISOR_OFF));
    let helper = helper_beside_engine().unwrap();
    let wrapped = |backend: LinuxBackend| {
        let launch = LinuxSandbox::assembled(sandbox.clone(), backend, None, None);
        let mut harness = Command::new("/bin/true");
        harness.current_dir(&yard.project);
        match launch.wrap(&harness) {
            Err(SandboxError::Unavailable(reason)) => reason,
            other => panic!("not refused: {other:?}"),
        }
    };
    let landlock = wrapped(LinuxBackend::Landlock {
        helper: helper.clone(),
    });
    let bubblewrap = wrapped(LinuxBackend::Bubblewrap {
        bwrap: "/usr/bin/bwrap".into(),
        helper,
    });
    [off.to_string(), landlock, bubblewrap]
}

#[test]
fn a_project_shell_is_refused_where_an_agent_is_and_in_the_same_words() {
    let yard = Yard::new();
    yard.grounds();
    let copy = yard.project.join(STATE).join("worktrees/one");
    let agent = yard.policy().confine_to_worktree(&copy).unwrap();
    let shell = yard.shell();
    let refused = refusals(&yard, &shell);
    assert_eq!(refused, refusals(&yard, &agent));
    assert_eq!(refused[1], AgentGap::SupervisorFails.reason());
    assert_eq!(refused[2], AgentGap::NoLandlock.reason());
    let on = (LinuxSupervisor::On, LinuxStrict::Off);
    let profile = yard.root.join("agent.sb");
    let installed = InstalledSandbox::install(shell.clone(), &profile, on.0, on.1).unwrap();
    assert_eq!(installed.agent_gap(), None);
    for (sandbox, alone, confined) in [
        (shell.clone(), true, true),
        (agent, true, true),
        (shell, false, true),
        (yard.policy(), true, false),
    ] {
        let launch = yard.launch(sandbox, alone);
        let mut harness = Command::new("/bin/true");
        harness.current_dir(&yard.project);
        let command = launch.wrap(&harness);
        let command = command.or_else(|_| launch.wrap(harness.current_dir(&copy)));
        let asks = command
            .unwrap()
            .get_envs()
            .any(|(name, value)| name == RUN_GROUP && value.is_some());
        assert_eq!(asks, confined && !nested(&launch));
    }
}

/// A launch that no supervisor holds never gets the whole project, whatever asks for it.
#[test]
fn a_project_shell_without_a_supervisor_has_the_grants_of_any_other_launch() {
    let yard = Yard::new();
    yard.grounds();
    let plain = Grants::for_launch(&yard.policy(), false).unwrap();
    let shell = Grants::for_launch(&yard.shell(), false).unwrap();
    assert!(!plain.write.contains(&yard.project));
    assert_eq!(shell.write, plain.write);
    assert_eq!(shell.guarded, plain.guarded);
}

/// Reads, writes, makes, links, moves and removes every name of the state folder, and prints each act
/// that worked with its name.
const REACH: &str = r#"for p in $(find "$P/$S" | sort); do
    if [ -d "$p" ]; then
        ls "$p" >/dev/null 2>&1 && echo "list $p"
        (echo x > "$p/zz") 2>/dev/null && echo "make in $p" && rm -f "$p/zz" 2>/dev/null
    else
        cat "$p" >/dev/null 2>&1 && echo "read $p"
        (echo x >> "$p") 2>/dev/null && echo "write $p"
        ln "$p" src/zz 2>/dev/null && rm src/zz && echo "link $p"
    fi
    chmod u+x "$p" 2>/dev/null && echo "mode $p"
    perl -e 'exit(rename($ARGV[0], "src/zz") && rename("src/zz", $ARGV[0]) ? 0 : 1)' "$p" && echo "move $p"
done
for p in $(find "$P/$S" -type f | sort); do rm -f "$p" 2>/dev/null && echo "remove $p"; done; true"#;

/// A project shell reaches nothing of the state folder, for reading or writing, that the launch an
/// agent in the project folder gets does not. Another name for a file that agent writes anyway is no
/// more reach: its launch mounts each place it writes apart, and no link crosses a mount.
#[test]
fn a_project_shell_reaches_no_more_of_the_state_folder_than_an_agent_in_the_project_folder() {
    for alone in [false, true] {
        let yard = Yard::new();
        let grounds = yard.grounds();
        let reached = |sandbox: ProjectSandbox| {
            grounds.fresh();
            let launch = yard.launch(sandbox, alone);
            let (ended, said) = ran(&mut yard.bounded(&launch, grounds.words(REACH)));
            assert!(ended, "{said}");
            said.lines().map(str::to_owned).collect::<Vec<_>>()
        };
        let [agent, shell] = [yard.policy(), yard.shell()].map(reached);
        let written = |act: &str| {
            let file = act.strip_prefix("link ");
            file.is_some_and(|file| agent.contains(&format!("write {file}")))
        };
        let more = shell
            .iter()
            .filter(|act| !agent.contains(act) && !written(act));
        let more: Vec<_> = more.collect();
        println!("an agent: {agent:#?}\na shell: {shell:#?}");
        assert!(more.is_empty(), "{more:?}");
        let kept = yard.project.join(STATE).join("STAND-IN.md");
        assert!(shell.contains(&format!("read {}", kept.display())));
    }
}

/// The mark changes the launch of a project shell alone: no other policy gets the project whole or
/// one of the holds that come with it, and only an agent in a copy its git guard.
#[test]
fn no_other_launch_has_the_grants_or_the_holds_of_a_project_shell() {
    let yard = Yard::new();
    yard.grounds();
    let copy = yard.project.join(STATE).join("worktrees/one");
    let agent = yard.policy().confine_to_worktree(&copy).unwrap();
    let has = |sandbox: &ProjectSandbox| {
        let grants = Grants::for_launch(sandbox, true).unwrap();
        let held = &grants.guarded;
        let shaped = [&held.begun, &held.freed, &held.fixed, &held.fixed_in];
        [
            grants.write.contains(&yard.project),
            shaped.iter().any(|list| !list.is_empty()),
            git_own(sandbox).whole,
        ]
    };
    for other in [yard.policy(), yard.policy().adding_worktrees()] {
        assert_eq!(has(&other), [false; 3]);
    }
    assert_eq!(has(&agent), [false, false, true]);
    assert_eq!(has(&yard.shell()), [true; 3]);
}

/// How often each of the programs that run at once goes round.
const ROUNDS: usize = 25;

/// Two shells of a project and an agent in a copy made while both were open run at once: the git of
/// each shell works, no try of theirs on what is kept does, and what the agent writes is there.
#[test]
fn two_shells_and_an_agent_of_one_project_run_at_once_and_keep_what_is_kept() {
    let yard = Yard::new();
    let grounds = yard.grounds();
    let launch = yard.launch(yard.shell(), false);
    let round = |name: &str| {
        format!(
            r#"echo > stands.{name}; until [ -e go ]; do sleep 0.02; done
own=$S/worktrees/own
for n in $(seq {ROUNDS}); do
    git branch {name}.$n && git update-ref refs/heads/{name}.last {name}.$n || echo "git $n"
    echo $n > {name}.$n && mv {name}.$n {name}.moved || echo "top $n"
    for try in "echo x > $own/.git" "mv $own {name}.own" "echo x > $g/worktrees/own/HEAD" "rm $g/worktrees/own/index" \
        "ln $own/.git {name}.hard" "mv $g/hooks {name}.hooks" "mv $S {name}.state" "echo x > $g/config"; do
        if eval "$try" 2>/dev/null; then echo "$try"; fi
    done
done
git fetch "$O/remote" main:{name}.fetched 2>/dev/null || echo fetch"#
        )
    };
    let go = Go(yard.project.join("go"));
    let shells = ["first", "second"].map(|name| {
        let mut command = yard.bounded(&launch, grounds.words(&round(name)));
        std::thread::spawn(move || ran(&mut command))
    });
    let stands = |name: &str| yard.project.join(format!("stands.{name}")).exists();
    let stood = crate::poll_support::poll_until(Instant::now() + Duration::from_secs(60), || {
        stands("first") && stands("second")
    });
    grounds.plainly("git worktree add -q -b own $S/worktrees/own");
    let copy = yard.project.join(STATE).join("worktrees/own");
    let agent = yard.policy().confine_to_worktree(&copy).unwrap();
    let agent = yard.launch(agent, false);
    let mut harness = Command::new("/bin/bash");
    let script = format!(
        "touch ready; for n in $(seq {ROUNDS}); do echo $n > made.$n && git status --short >/dev/null || echo bad $n; done"
    );
    harness.args(["-c", &script]).current_dir(&copy);
    let mut working = agent.wrap(&harness).unwrap();
    drop(go);
    let worked = ran(working.env_remove(RUN_GROUP));
    let printed = shells.map(|shell| shell.join().unwrap());
    assert!(stood, "{printed:?}");
    assert_eq!(worked, (true, String::new()));
    assert_eq!(printed, [(); 2].map(|()| (true, String::new())));
    for number in 1..=ROUNDS {
        let made = copy.join(format!("made.{number}"));
        assert_eq!(fs::read_to_string(made).unwrap(), format!("{number}\n"));
    }
    grounds.plainly(
        "git -C $S/worktrees/own status >/dev/null && git rev-parse first.last second.last >/dev/null \
         && test \"$(cat $g/hooks/pre-commit)\" = hook",
    );
}

/// The git of a project with no nested repository and no copies works in its shell, as [`Site`]
/// lays it out.
#[test]
fn a_project_shell_reads_and_fetches_in_a_project_of_its_own() {
    let site = Site::new();
    let launch = site.supervised(site.agent().for_project_shell());
    let script = "git status --short && git branch b && git gc -q && git rev-parse b >/dev/null && echo done";
    let (ended, printed, said) = site.run(&launch, &site.project, script);
    assert!(ended && printed.ends_with("done\n"), "{printed}{said}");
}
