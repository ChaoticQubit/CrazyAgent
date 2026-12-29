use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::{Case, PLUGIN, git};
use crate::agents::Projects;
use crate::project_policy::{LaunchPaths, launch_paths, new_project_policy};
use crate::projects_ns_tests::TestStorage;
use sdk::generated::storage::Provide as _;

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

/// A project whose hidden folder is the whole disk, which no sandbox can be built for.
struct Unbuildable(PathBuf, AgentPolicy);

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

/// A project whose saved policy record is the given bytes, read as the host reads it.
struct Recorded(PathBuf, Mutex<TestStorage>);

impl Projects for Recorded {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal> {
        launch_paths(&*self.1.lock().expect("storage"), project)
    }
}

fn recorded(bytes: &[u8]) -> Case {
    let storage = TestStorage::new();
    storage.writable.set(true);
    storage
        .put("host_policy", "p1".to_owned(), bytes.to_vec())
        .expect("saved");
    let mut case = Case::new();
    case.caps.projects = Box::new(Recorded(case.project.clone(), Mutex::new(storage)));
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
