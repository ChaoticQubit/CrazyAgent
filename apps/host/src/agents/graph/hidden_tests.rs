use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::{Agent, GraphState, Provide as _};
use sdk::generated::storage::Provide as _;

use super::store::Store;
use super::tests::{LISTS, install};
use crate::agents::Projects;
use crate::agents::land::steps::while_others_wait;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::project_policy::{LaunchPaths, launch_paths};
use crate::projects_ns_tests::TestStorage;

/// The project id the choices without a hidden folder are saved under.
const PLAIN: &str = "plain";

/// A project whose `private` folder is hidden once its plain answers are used up.
struct Hiding {
    root: PathBuf,
    storage: Arc<Mutex<TestStorage>>,
    plain: Arc<AtomicUsize>,
}

impl Projects for Hiding {
    fn root(&self, project: &str) -> Option<PathBuf> {
        (project == "p1").then(|| self.root.clone())
    }

    fn launch_paths(&self, project: &str) -> Result<LaunchPaths, Refusal> {
        let less = |left: usize| left.checked_sub(1);
        match self
            .plain
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, less)
        {
            Ok(_) => launch_paths(&*self.storage.lock().expect("storage"), PLAIN),
            Err(_) => launch_paths(&*self.storage.lock().expect("storage"), project),
        }
    }

    fn all(&self) -> Option<Vec<String>> {
        Some(vec!["p1".to_owned()])
    }
}

/// A case with a committed `private` folder and a built graph, nothing hidden yet.
fn graphed() -> (Case, Arc<AtomicUsize>) {
    graphed_at(AgentAccess::Sandboxed)
}

/// A case as [`graphed`] makes it whose agents start at a level.
pub(super) fn graphed_at(access: AgentAccess) -> (Case, Arc<AtomicUsize>) {
    let mut case = Case::new();
    fs::create_dir(case.project.join("private")).expect("a folder");
    fs::write(case.project.join("private/password_reset.rs"), "x").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "private"]);
    let storage = TestStorage::new();
    storage.writable.set(true);
    let policy = AgentPolicy {
        access,
        ..AgentPolicy::default()
    };
    let policy = serde_json::to_string(&policy).expect("a policy");
    for (project, hidden) in [(PLAIN, vec![]), ("p1", vec![case.project.join("private")])] {
        let saved = serde_json::json!({
            "policy": policy, "read_paths": [], "version": 1, "hidden_paths": hidden,
        });
        storage
            .put(
                "host_policy",
                project.to_owned(),
                saved.to_string().into_bytes(),
            )
            .expect("saved");
    }
    let plain = Arc::new(AtomicUsize::new(usize::MAX));
    case.caps.projects = Box::new(Hiding {
        root: case.project.clone(),
        storage: Arc::new(Mutex::new(storage)),
        plain: Arc::clone(&plain),
    });
    install(&case.state_root(), LISTS);
    rebuild(&case);
    (case, plain)
}

/// Takes the folder out of git, which a folder has to be before agents start with it hidden.
pub(super) fn untrack(case: &Case) {
    git(&case.project, &["rm", "-qr", "--cached", "private"]);
    git(&case.project, &["commit", "-qm", "untrack"]);
}

pub(super) fn rebuild(case: &Case) {
    case.caps.graphs.known().rests.clear();
    case.caps.refresh_graphs(&|| false);
}

pub(super) fn started(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

pub(super) fn again(case: &Case, agent: &Agent) {
    case.caps.restart(PLUGIN, agent.id.clone()).expect("again");
}

/// The names the agent's copy of the graph lists, none when it has no copy.
pub(super) fn listed(case: &Case, agent: &Agent) -> Option<String> {
    fs::read_to_string(case.worktree(agent).join("graphify-out/graph.json")).ok()
}

#[test]
fn an_agent_started_again_after_a_folder_was_hidden_gets_a_copy_without_it() {
    let (case, plain) = graphed();
    let agent = started(&case);
    assert!(
        listed(&case, &agent)
            .expect("a copy")
            .contains("password_reset")
    );
    untrack(&case);
    plain.store(0, Ordering::SeqCst);
    rebuild(&case);
    again(&case, &agent);
    let copy = listed(&case, &agent).expect("a copy");
    assert!(
        copy.contains("kept.txt") && !copy.contains("password_reset"),
        "{copy}"
    );
}

#[test]
fn an_agent_started_again_before_the_new_graph_is_built_gets_none_and_the_page_says_why() {
    let (case, plain) = graphed();
    let agent = started(&case);
    untrack(&case);
    plain.store(0, Ordering::SeqCst);
    again(&case, &agent);
    assert!(!case.worktree(&agent).join("graphify-out").exists());
    let told = case.caps.graph(PLUGIN, "p1".into()).expect("a state");
    assert_eq!(
        (
            told.state,
            told.reason.as_deref(),
            told.built_ms,
            told.commit
        ),
        (GraphState::Waiting, Some(super::HIDDEN_CHANGED), None, None)
    );
    rebuild(&case);
    assert_eq!(
        case.caps.graph(PLUGIN, "p1".into()).expect("a state").state,
        GraphState::Ready
    );
    again(&case, &agent);
    let copy = listed(&case, &agent).expect("a copy");
    assert!(!copy.contains("password_reset"), "{copy}");
    let changes = git(&case.worktree(&agent), &["status", "--porcelain"]);
    assert!(!changes.contains("graphify-out"), "{changes}");
}

#[test]
fn a_folder_hidden_while_the_first_launch_is_under_way_is_not_in_the_agents_graph() {
    let (case, plain) = graphed();
    untrack(&case);
    plain.store(2, Ordering::SeqCst);
    let agent = started(&case);
    assert_eq!(listed(&case, &agent), None);
    assert!(
        Store::of(&case.state_root(), "p1")
            .expect("a store")
            .built()
            .is_some()
    );
}

pub(super) fn refusal(case: &Case, agent: &Agent) -> String {
    match case.caps.restart(PLUGIN, agent.id.clone()) {
        Err(Refusal::Failed { code }) => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_agent_whose_graph_note_cannot_be_read_does_not_start() {
    let (case, plain) = graphed();
    let agent = started(&case);
    let note = case.records_folder().join(format!("{}.graph", agent.id));
    fs::remove_file(&note).expect("the note");
    fs::create_dir(&note).expect("a folder in its place");
    untrack(&case);
    plain.store(0, Ordering::SeqCst);
    assert_eq!(refusal(&case, &agent), "agents_record_unreadable");
}

#[test]
fn a_start_removes_and_copies_a_graph_while_other_agents_can_be_looked_at() {
    let (case, plain) = graphed();
    let agent = started(&case);
    hidden_since(&case, &plain);
    let ((), calls) = while_others_wait(|| again(&case, &agent));
    for kind in ["open", "entry", "remove", "move"] {
        assert_eq!(calls.get(kind), None, "{calls:?}");
    }
    let copy = listed(&case, &agent).expect("a copy");
    assert!(!copy.contains("password_reset"), "{copy}");
}

/// Hides `private` from an agent already started and builds the graph made without it.
pub(super) fn hidden_since(case: &Case, plain: &AtomicUsize) {
    untrack(case);
    plain.store(0, Ordering::SeqCst);
    rebuild(case);
}

fn kept(case: &Case, name: &str) -> PathBuf {
    case.state_root().join("graphs/p1").join(name)
}

fn mode(file: &Path, bits: u32) {
    fs::set_permissions(file, fs::Permissions::from_mode(bits)).expect("a mode");
}

#[test]
fn a_copy_cut_short_by_a_disk_error_is_removed_and_made_again_later() {
    let (case, plain) = graphed();
    let agent = started(&case);
    hidden_since(&case, &plain);
    mode(&kept(&case, "GRAPH_REPORT.md"), 0o000);
    again(&case, &agent);
    assert!(!case.worktree(&agent).join("graphify-out").exists());
    mode(&kept(&case, "GRAPH_REPORT.md"), 0o600);
    again(&case, &agent);
    let copy = listed(&case, &agent).expect("a copy");
    assert!(!copy.contains("password_reset"), "{copy}");
}

#[cfg(target_os = "macos")]
fn flag(file: &Path, flag: &str) {
    let done = std::process::Command::new("/usr/bin/chflags")
        .arg(flag)
        .arg(file)
        .status()
        .expect("chflags runs");
    assert!(done.success(), "{file:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_cut_short_copy_that_cannot_be_removed_refuses_the_start_until_it_can() {
    let (case, plain) = graphed();
    let agent = started(&case);
    hidden_since(&case, &plain);
    flag(&kept(&case, "graph.json"), "uchg");
    mode(&kept(&case, "GRAPH_REPORT.md"), 0o000);
    let refused = [refusal(&case, &agent), refusal(&case, &agent)];
    let copy = case.worktree(&agent).join("graphify-out/graph.json");
    flag(&copy, "nouchg");
    flag(&kept(&case, "graph.json"), "nouchg");
    assert_eq!(refused, ["agents_graph_copy_stays"; 2]);
    mode(&kept(&case, "GRAPH_REPORT.md"), 0o600);
    again(&case, &agent);
    assert!(listed(&case, &agent).is_some());
}

/// Commits a file of the agent's own under its graph folder.
pub(super) fn committed(case: &Case, agent: &Agent, name: &str) {
    let worktree = case.worktree(agent);
    fs::write(worktree.join("graphify-out").join(name), "the agent's").expect("a file");
    git(&worktree, &["add", "-f", &format!("graphify-out/{name}")]);
    git(&worktree, &["commit", "-qm", "kept"]);
}

#[test]
fn a_graph_folder_git_tracks_keeps_its_tracked_files_and_loses_the_hosts() {
    for name in ["notes.md", "graph.json"] {
        let (case, plain) = graphed();
        let agent = started(&case);
        committed(&case, &agent, name);
        hidden_since(&case, &plain);
        again(&case, &agent);
        let folder = case.worktree(&agent).join("graphify-out");
        let own = fs::read_to_string(folder.join(name)).expect("the agent's file");
        assert_eq!(own, "the agent's", "{name}");
        let placed = folder.join("GRAPH_REPORT.md").exists();
        assert_eq!(placed, name != "graph.json", "{name}");
        let graph = listed(&case, &agent).expect("a graph");
        assert!(!graph.contains("password_reset"), "{name}: {graph}");
        let changes = git(&case.worktree(&agent), &["status", "--porcelain"]);
        assert!(!changes.contains("graphify-out"), "{name}: {changes}");
    }
}
