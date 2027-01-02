use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::Provide;

#[cfg(target_os = "macos")]
use super::git;
use super::{Case, PLUGIN};
use crate::agents::Projects;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::project_policy::launch_paths;
use crate::project_policy::{LaunchPaths, new_project_policy};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::projects_ns_tests::TestStorage;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use sdk::generated::storage::Provide as _;

#[cfg(target_os = "macos")]
/// A fake harness that says what proxy it has, commits one file, and tries a listener on
/// this computer directly and through the proxy.
fn harness(port: u16) -> String {
    format!(
        "#!/bin/sh\n\
         read -r task\n\
         echo \"proxy=$HTTPS_PROXY\"\n\
         echo mine > made.txt\n\
         git add made.txt && git commit -qm mine && echo committed-$((1+1))\n\
         curl -q -sS -m 5 --noproxy '*' http://127.0.0.1:{port}/ && echo reached-$((1+1))\n\
         curl -q -sS -m 5 -f -p -x \"$HTTPS_PROXY\" http://localhost:{port}/ && echo reached-$((1+1))\n\
         echo tried-$((1+1))\n\
         while read -r line; do :; done\n"
    )
}

struct Saved(PathBuf, Arc<Mutex<AgentPolicy>>);

impl Projects for Saved {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::under(self.1.lock().expect("policy").clone()))
    }
}

#[cfg(target_os = "macos")]
/// A project whose hidden folder is the whole disk, which no sandbox can be built for.
struct Unbuildable(PathBuf, AgentPolicy);

#[cfg(target_os = "macos")]
impl Projects for Unbuildable {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::under_hiding(self.1.clone(), "/"))
    }
}

/// A case whose project has a saved policy, and the policy to change.
pub(in crate::agents) fn under(policy: AgentPolicy) -> (Case, Arc<Mutex<AgentPolicy>>) {
    let mut case = Case::new();
    let saved = Arc::new(Mutex::new(policy));
    case.caps.projects = Box::new(Saved(case.project.clone(), saved.clone()));
    (case, saved)
}

/// Whether an agent of a new project has a git folder of its own on this system, and so does not
/// share the project's.
pub(in crate::agents) fn new_has_own_git() -> bool {
    new_project_policy().access == AgentAccess::OwnBranch
}

/// The projects of [`under`] for another provider of the same case.
#[cfg(target_os = "macos")]
pub(super) fn saved_for(case: &Case, saved: &Arc<Mutex<AgentPolicy>>) -> Box<dyn Projects> {
    Box::new(Saved(case.project.clone(), saved.clone()))
}

#[cfg(target_os = "macos")]
fn ran(policy: AgentPolicy) -> String {
    let (case, _) = under(policy);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
    let port = listener.local_addr().expect("an address").port();
    case.fake("claude", &harness(port));
    let base = git(&case.project, &["rev-parse", "main"]);
    let agent = case.start().expect("started");
    case.printed(&agent, "tried-2");
    let printed = case.caps.output(PLUGIN, agent.id, 0).expect("output");
    assert_eq!(git(&case.project, &["rev-parse", "main"]), base);
    String::from_utf8_lossy(&printed.data).into_owned()
}

#[cfg(target_os = "macos")]
#[test]
fn a_new_project_agent_has_its_own_git_and_reaches_nothing_on_this_computer() {
    let printed = ran(new_project_policy());
    assert!(printed.contains("committed-2"), "{printed}");
    assert!(printed.contains("proxy=http://127.0.0.1:"), "{printed}");
    assert!(!printed.contains("reached-2"), "{printed}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_agent_under_no_network_cannot_commit_and_reaches_only_its_proxy() {
    let printed = ran(AgentPolicy {
        network: AgentNetwork::None,
        ..AgentPolicy::default()
    });
    assert!(!printed.contains("committed-2"), "{printed}");
    assert!(printed.contains("proxy=http://127.0.0.1:"), "{printed}");
    assert!(!printed.contains("reached-2"), "{printed}");
}

#[test]
fn an_agent_with_its_own_branch_does_not_restart_once_the_project_is_sandboxed() {
    let (case, saved) = under(new_project_policy());
    if saved.lock().expect("policy").access != AgentAccess::OwnBranch {
        return;
    }
    let agent = case.start().expect("started");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    saved.lock().expect("policy").access = AgentAccess::Sandboxed;
    let refused = case.caps.restart(PLUGIN, agent.id).expect_err("refused");
    let code = "agent_access_lowered".into();
    assert_eq!(refused, Refusal::Failed { code });
}

#[cfg(target_os = "macos")]
#[test]
fn a_full_access_agent_has_no_sandbox_and_stops_once_the_level_is_lowered() {
    let (case, saved) = under(AgentPolicy {
        access: AgentAccess::Full,
        network: AgentNetwork::None,
        ..AgentPolicy::default()
    });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let outside = case.project.parent().expect("a folder").join("outside.txt");
    let script = harness(port).replace(
        "echo tried-",
        &format!("echo x > '{}'\necho tried-", outside.display()),
    );
    case.fake("claude", &script);
    let agent = case.start().expect("started");
    case.printed(&agent, "tried-2");
    let printed = case
        .caps
        .output(PLUGIN, agent.id.clone(), 0)
        .expect("output");
    let printed = String::from_utf8_lossy(&printed.data).into_owned();
    assert!(printed.contains("reached-2"), "{printed}");
    assert!(printed.contains("committed-2"), "{printed}");
    assert!(printed.contains("proxy=\n"), "{printed}");
    assert!(outside.exists(), "nothing bounds its writes");
    let state = |case: &Case| {
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        listed.items[0].state.clone()
    };
    case.caps.enforce_access();
    assert_eq!(state(&case), "running", "nothing was lowered");
    saved.lock().expect("policy").access = AgentAccess::OwnBranch;
    case.caps.enforce_access();
    assert_eq!(state(&case), "stopped");
}

#[cfg(target_os = "macos")]
#[test]
fn lowering_the_level_ends_the_process_of_an_agent_started_above_it() {
    let (case, saved) = under(new_project_policy());
    case.fake(
        "claude",
        "#!/bin/sh\nread -r task\necho \"pid=$$.\"\nwhile read -r line; do :; done\n",
    );
    let agent = case.start().expect("started");
    case.printed(&agent, "pid=");
    let printed = case
        .caps
        .output(PLUGIN, agent.id.clone(), 0)
        .expect("output");
    let printed = String::from_utf8_lossy(&printed.data).into_owned();
    let pid = printed
        .split_once("pid=")
        .and_then(|(_, rest)| rest.split_once('.'))
        .map(|(pid, _)| pid.to_owned())
        .expect("a process id");
    let alive = || {
        std::process::Command::new("/bin/kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .expect("kill runs")
            .success()
    };
    let state = || {
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        listed.items[0].state.clone()
    };
    case.caps.enforce_access();
    assert_eq!(state(), "running", "nothing was lowered");
    assert!(alive());
    saved.lock().expect("policy").access = AgentAccess::Sandboxed;
    case.caps.enforce_access();
    assert_eq!(state(), "stopped");
    assert!(crate::poll_support::poll_until(
        std::time::Instant::now() + std::time::Duration::from_secs(30),
        || !alive()
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandbox_that_cannot_be_built_starts_nothing() {
    for access in [AgentAccess::Sandboxed, AgentAccess::OwnBranch] {
        let mut case = Case::new();
        let policy = AgentPolicy {
            access,
            ..AgentPolicy::default()
        };
        case.caps.projects = Box::new(Unbuildable(case.project.clone(), policy));
        case.fake("claude", "#!/bin/sh\necho ran > ran.txt\n");
        let refused = case.start().expect_err("no sandbox");
        assert!(!case.project.join("ran.txt").exists(), "{refused:?}");
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        assert!(listed.items.is_empty(), "{:?}", listed.items.len());
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
/// A project whose saved policy record is the given bytes, read as the host reads it.
struct Recorded(PathBuf, Arc<Mutex<TestStorage>>);

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Projects for Recorded {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal> {
        launch_paths(&*self.1.lock().expect("storage"), project)
    }
}

/// A case whose project has this saved record, and a fake harness that leaves a file.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn recorded(bytes: &[u8]) -> Case {
    let storage = TestStorage::new();
    storage.writable.set(true);
    storage
        .put("host_policy", "p1".to_owned(), bytes.to_vec())
        .expect("saved");
    let mut case = Case::new();
    let storage = Arc::new(Mutex::new(storage));
    case.caps.projects = Box::new(Recorded(case.project.clone(), storage));
    case.fake("claude", "#!/bin/sh\necho ran > ran.txt\n");
    case
}

#[cfg(target_os = "macos")]
#[test]
fn a_record_that_does_not_read_starts_nothing() {
    recorded(br#"{"policy":null,"read_paths":[],"hidden_paths":[],"version":1}"#)
        .start()
        .expect("a record that reads");
    for bytes in [
        &b"{"[..],
        br#"{"policy":"{","read_paths":[],"hidden_paths":[],"version":1}"#,
        br#"{"policy":"{\"access\":\"root\",\"toolchains\":[]}","read_paths":[],"hidden_paths":[],"version":1}"#,
    ] {
        let case = recorded(bytes);
        case.start().expect_err("an unreadable record");
        assert!(!case.project.join("ran.txt").exists());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn narrowing_the_shared_folders_stops_a_running_agent_and_keeps_the_project_shell() {
    use kernel_sandbox::shared_folders::SharedScope;

    let (case, saved) = under(new_project_policy());
    case.fake(
        "claude",
        "#!/bin/sh\nread -r task\necho ready\nwhile read -r line; do :; done\n",
    );
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let shell = crate::agents::terminal::Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    case.caps.terminal(shell).expect("a shell");
    let state = || {
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        listed.items[0].state.clone()
    };
    saved.lock().expect("policy").shared_folders.scope = SharedScope::None;
    case.caps.enforce_access();
    assert_eq!(state(), "stopped");
    assert_eq!(case.caps.held().shells.len(), 1);
}

const WAITS: &str = "#!/bin/sh\nread -r task\necho ready\n\
    while read -r line; do case \"$line\" in *quit*) exit 0;; esac; done\n";

#[cfg(target_os = "macos")]
#[test]
fn hiding_a_folder_or_removing_a_read_folder_stops_the_agent_and_the_shell() {
    let outside = tempfile::tempdir().expect("a folder");
    let outside = kernel_sandbox::paths::canonical(outside.path()).expect("resolves");
    let extra = outside.join("extra/inner");
    std::fs::create_dir_all(&extra).expect("a folder");
    let extra = extra.display().to_string();
    let above = outside.join("extra").display().to_string();
    type Saved<'a> = (&'a [&'a str], &'a [&'a str]);
    let steps: [(&str, Saved<'_>, Saved<'_>, bool); 7] = [
        ("hidden added", (&[], &[]), (&["private"], &[]), true),
        (
            "hidden widened",
            (&["private/inner"], &[]),
            (&["private"], &[]),
            true,
        ),
        (
            "hidden narrowed",
            (&["private"], &[]),
            (&["private/inner"], &[]),
            false,
        ),
        ("hidden removed", (&["private"], &[]), (&[], &[]), false),
        ("read removed", (&[], &[&extra]), (&[], &[]), true),
        ("read widened", (&[], &[&extra]), (&[], &[&above]), false),
        ("read added", (&[], &[]), (&[], &[&extra]), false),
    ];
    for (name, before, after, stops) in steps {
        let mut case = Case::new();
        let inner = case.project.join("private/inner");
        std::fs::create_dir_all(&inner).expect("a folder");
        let record = |(hidden, reads): Saved<'_>| {
            let hidden: Vec<PathBuf> = hidden.iter().map(|path| case.project.join(path)).collect();
            serde_json::to_vec(&serde_json::json!({
                "policy": null, "read_paths": reads, "hidden_paths": hidden, "version": 1,
            }))
            .expect("a record")
        };
        let (first, second) = (record(before), record(after));
        let storage = Arc::new(Mutex::new(TestStorage::new()));
        let save = |bytes: Vec<u8>| {
            let storage = storage.lock().expect("storage");
            storage.writable.set(true);
            storage
                .put("host_policy", "p1".to_owned(), bytes)
                .expect("saved");
        };
        save(first);
        case.caps.projects = Box::new(Recorded(case.project.clone(), storage.clone()));
        case.fake("claude", WAITS);
        let agent = case.start().expect("started");
        case.printed(&agent, "ready");
        let shell = crate::agents::terminal::Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        };
        case.caps.terminal(shell).expect("a shell");
        case.caps.enforce_access();
        assert_eq!(case.caps.held().shells.len(), 1, "{name}: unchanged");
        save(second);
        case.caps.enforce_access();
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        let state = if stops { "stopped" } else { "running" };
        assert_eq!(listed.items[0].state, state, "{name}");
        let shells = usize::from(!stops);
        assert_eq!(case.caps.held().shells.len(), shells, "{name}");
    }
}

#[test]
fn an_agent_stops_though_another_ended_agents_record_cannot_be_written() {
    let (case, saved) = under(AgentPolicy {
        network: AgentNetwork::None,
        ..AgentPolicy::default()
    });
    case.fake("claude", WAITS);
    let ending = case.start().expect("started");
    case.printed(&ending, "ready");
    saved.lock().expect("policy").network = AgentNetwork::default();
    let losing = case.start().expect("started");
    case.printed(&losing, "ready");
    case.caps
        .send(PLUGIN, ending.id.clone(), "quit".into())
        .expect("sent");
    let ended = || {
        let out = case.caps.output(PLUGIN, ending.id.clone(), 0);
        out.expect("output").ended
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    assert!(crate::poll_support::poll_until(deadline, ended));
    let record = case.records_folder().join(format!("{}.json", ending.id));
    std::fs::remove_file(&record).expect("removed");
    std::fs::create_dir(&record).expect("in the way");
    saved.lock().expect("policy").network = AgentNetwork::None;
    case.caps.enforce_access();
    let held = case.caps.held();
    assert!(!held.live.contains_key(&losing.id), "it still runs");
}

/// A project whose first policy read after `armed` waits for a save that comes meanwhile.
struct Racing {
    root: PathBuf,
    saved: Arc<Mutex<AgentPolicy>>,
    armed: Mutex<Option<(Sender<()>, Receiver<()>)>>,
}

impl Projects for Racing {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.root.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        let paths = LaunchPaths::under(self.saved.lock().expect("policy").clone());
        let armed = self.armed.lock().expect("armed").take();
        if let Some((reading, enforced)) = armed {
            reading.send(()).expect("the save waits");
            let _ = enforced.recv_timeout(std::time::Duration::from_secs(2));
        }
        Ok(paths)
    }
}

#[test]
fn a_project_shell_opened_during_a_save_gets_the_saved_access() {
    let mut case = Case::new();
    let saved = Arc::new(Mutex::new(AgentPolicy::default()));
    let (reading, read) = channel();
    let (done, enforced) = channel();
    case.caps.projects = Box::new(Racing {
        root: case.project.clone(),
        saved: saved.clone(),
        armed: Mutex::new(Some((reading, enforced))),
    });
    std::thread::scope(|scope| {
        let caps = &case.caps;
        scope.spawn(move || {
            let _scope = crate::layout::LayoutScope::enter(&caps.layout);
            let shell = crate::agents::terminal::Action::Shell {
                project: "p1".into(),
                rows: 24,
                cols: 80,
            };
            caps.terminal(shell).expect("a shell");
        });
        read.recv().expect("the shell reads");
        saved.lock().expect("policy").network = AgentNetwork::None;
        caps.enforce_access();
        let _ = done.send(());
    });
    assert_eq!(case.caps.held().shells.len(), 0, "it kept the old network");
}

#[cfg(target_os = "macos")]
#[test]
fn read_only_stops_only_an_agent_that_could_write_a_shared_folder() {
    use kernel_sandbox::shared_folders::SharedAccess;

    for (untracked, state) in [(false, "running"), (true, "stopped")] {
        let mut policy = AgentPolicy::default();
        policy.shared_folders.access = SharedAccess::ReadWrite;
        let (case, saved) = under(policy);
        if untracked {
            std::fs::create_dir(case.project.join("data")).expect("a folder");
            std::fs::write(case.project.join("data/x"), "x").expect("a file");
        }
        case.fake("claude", WAITS);
        let agent = case.start().expect("started");
        case.printed(&agent, "ready");
        saved.lock().expect("policy").shared_folders.access = SharedAccess::ReadOnly;
        case.caps.enforce_access();
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        assert_eq!(
            listed.items[0].state, state,
            "untracked folder: {untracked}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn one_cache_per_agent_stops_only_an_agent_that_shares_one() {
    use kernel_sandbox::policy::ToolCacheScope;

    const TELLS: &str = "#!/bin/sh\nread -r task\n\
        case \"$pnpm_config_store_dir\" in */tool-cache/*/pnpm-store) echo cached;; \
        *) echo bare;; esac\nwhile read -r line; do :; done\n";
    for (before, after, state) in [
        (ToolCacheScope::Shared, ToolCacheScope::PerAgent, "stopped"),
        (ToolCacheScope::PerAgent, ToolCacheScope::Shared, "running"),
    ] {
        let mut policy = new_project_policy();
        policy.tool_cache = before;
        let (case, saved) = under(policy);
        case.fake("claude", TELLS);
        let agent = case.start().expect("started");
        case.printed(&agent, "cached");
        saved.lock().expect("policy").tool_cache = after;
        case.caps.enforce_access();
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        assert_eq!(listed.items[0].state, state, "{before:?} to {after:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_start_and_a_shell_say_what_is_wrong_with_a_hidden_folder() {
    for (folder, code) in [
        ("gone", "hidden_path_missing"),
        ("kept.txt", "hidden_path_not_folder"),
        ("tracked", "hidden_path_tracked"),
    ] {
        let mut case = Case::new();
        std::fs::create_dir(case.project.join("tracked")).expect("a folder");
        std::fs::write(case.project.join("tracked/file"), "a\n").expect("a file");
        git(&case.project, &["add", "-A"]);
        let record = serde_json::json!({
            "policy": null, "read_paths": [], "hidden_paths": [case.project.join(folder)],
            "version": 1,
        });
        let storage = Arc::new(Mutex::new(TestStorage::new()));
        {
            let storage = storage.lock().expect("storage");
            storage.writable.set(true);
            let record = serde_json::to_vec(&record).expect("a record");
            storage
                .put("host_policy", "p1".to_owned(), record)
                .expect("saved");
        }
        case.caps.projects = Box::new(Recorded(case.project.clone(), storage));
        case.fake("claude", WAITS);
        let failed = Refusal::Failed { code: code.into() };
        assert_eq!(case.start().map(|agent| agent.state), Err(failed.clone()));
        let shell = crate::agents::terminal::Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        };
        assert_eq!(case.caps.terminal(shell).map(|_| ()), Err(failed));
    }
}
