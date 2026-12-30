use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sdk::Refusal;
use sdk::generated::agents::{Agent, GraphState, Provide as _};
use sdk::generated::storage::Provide as _;

use super::store::Store;
use super::tests::{LISTS, install};
use crate::agents::Projects;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::project_policy::{LaunchPaths, launch_paths};
use crate::projects_ns_tests::TestStorage;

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
            Ok(_) => Ok(LaunchPaths::default()),
            Err(_) => launch_paths(&*self.storage.lock().expect("storage"), project),
        }
    }

    fn all(&self) -> Option<Vec<String>> {
        Some(vec!["p1".to_owned()])
    }
}

/// A case with a committed `private` folder and a built graph, nothing hidden yet.
fn graphed() -> (Case, Arc<AtomicUsize>) {
    let mut case = Case::new();
    fs::create_dir(case.project.join("private")).expect("a folder");
    fs::write(case.project.join("private/password_reset.rs"), "x").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "private"]);
    let storage = TestStorage::new();
    storage.writable.set(true);
    let saved = serde_json::json!({
        "policy": null, "read_paths": [], "version": 1,
        "hidden_paths": [case.project.join("private")],
    });
    storage
        .put(
            "host_policy",
            "p1".to_owned(),
            saved.to_string().into_bytes(),
        )
        .expect("saved");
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
fn untrack(case: &Case) {
    git(&case.project, &["rm", "-qr", "--cached", "private"]);
    git(&case.project, &["commit", "-qm", "untrack"]);
}

fn rebuild(case: &Case) {
    case.caps.graphs.known().rests.clear();
    case.caps.refresh_graphs(&|| false);
}

fn started(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn again(case: &Case, agent: &Agent) {
    case.caps.restart(PLUGIN, agent.id.clone()).expect("again");
}

/// The names the agent's copy of the graph lists, none when it has no copy.
fn listed(case: &Case, agent: &Agent) -> Option<String> {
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

fn refusal(case: &Case, agent: &Agent) -> String {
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
