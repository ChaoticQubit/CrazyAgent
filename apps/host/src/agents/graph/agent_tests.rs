use std::fs;
use std::os::unix::fs::symlink;

use sdk::generated::agents::{Agent, GraphState, Provide as _};

use super::store::Store;
use super::tests::{LISTS, install};
use crate::agents::tests::{Case, PLUGIN, git};

/// A stand-in for graphify that builds a graph and answers a question from the one beside it.
const ANSWERS: &str = "case $1 in update) mkdir graphify-out && echo parts > graphify-out/graph.json;;\n\
    query) read -r first < graphify-out/graph.json; echo \"answer $first\";; esac\n";

fn refreshed(case: &Case) -> Store {
    case.caps.graphs.known().rests.clear();
    case.caps.refresh_graphs(&|| false);
    Store::of(&case.state_root(), "p1").expect("a store")
}

fn changed(case: &Case, agent: &Agent) -> Vec<String> {
    let list = case
        .caps
        .changes(PLUGIN, agent.id.clone(), 0)
        .expect("changes");
    list.files.into_iter().map(|file| file.path).collect()
}

fn commit(case: &Case, name: &str) {
    fs::write(case.project.join(name), "x").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", name]);
}

#[test]
fn a_graph_is_built_again_only_when_the_branch_moves_and_no_sooner_than_its_rest() {
    let case = Case::new();
    let store = refreshed(&case);
    assert!(store.built().is_none() && case.caps.graphs.changes() == 0);
    install(&case.state_root(), LISTS);
    let store = refreshed(&case);
    let first = store.built().expect("a graph");
    assert_eq!(first.basis.tip, git(&case.project, &["rev-parse", "HEAD"]));
    let changes = case.caps.graphs.changes();
    assert!(changes > 0);
    refreshed(&case);
    assert_eq!(
        (store.built(), case.caps.graphs.changes()),
        (Some(first.clone()), changes)
    );
    commit(&case, "more.rs");
    case.caps
        .graphs
        .known()
        .rests
        .insert("p1".into(), std::time::Instant::now() + super::RETRY_AFTER);
    case.caps.refresh_graphs(&|| false);
    assert_eq!(store.built(), Some(first));
    refreshed(&case);
    let second = store.built().expect("a graph");
    assert_eq!(second.basis.tip, git(&case.project, &["rev-parse", "HEAD"]));
}

#[test]
fn a_failed_build_waits_for_the_next_commit_and_a_project_switched_off_is_not_built() {
    let case = Case::new();
    install(&case.state_root(), "exit 1\n");
    let store = refreshed(&case);
    let failed = store.failed().expect("a failure");
    assert_eq!(failed.code.as_deref(), Some(super::build::FAILED));
    install(&case.state_root(), LISTS);
    refreshed(&case);
    assert_eq!((store.failed(), store.built()), (Some(failed), None));
    store.turn(false).expect("off");
    commit(&case, "more.rs");
    refreshed(&case);
    assert!(store.built().is_none());
    store.turn(true).expect("on");
    refreshed(&case);
    assert!(store.built().is_some() && store.failed().is_none());
}

#[test]
fn an_agent_gets_a_copy_and_the_apps_graphify_and_changes_neither_the_kept_graph_nor_the_tool() {
    let case = Case::new();
    let state = case.state_root();
    let environment = install(&state, ANSWERS);
    let store = refreshed(&case);
    assert!(store.built().is_some());
    let script = format!(
        "#!/bin/sh\n{{\n\
         graphify query what; command -v graphify\n\
         (cat '{graphs}/p1/graph.json') && echo read-the-kept-one\n\
         (echo x > '{graphs}/p1/graph.json') && echo wrote-the-kept-one\n\
         (echo x > '{environment}/bin/graphify') && echo wrote-the-tool\n\
         (echo x > '{environment}/lib.py') && echo wrote-beside-the-tool\n\
         (echo x > '{state}/setup/bin/graphify') && echo wrote-the-link\n\
         (echo x > graphify-out/graph.json) && echo wrote-its-copy\n\
         }} > found.part 2>/dev/null\n\
         mv found.part found; read -r line\n",
        graphs = state.join("graphs").display(),
        environment = environment.display(),
        state = state.display(),
    );
    case.fake("claude", &script);
    let agent = case.start().expect("started");
    let found = case.made(&agent, "found");
    let program = environment.join("bin/graphify");
    let expected = format!("answer parts\n{}\nwrote-its-copy\n", program.display());
    assert_eq!(found, expected);
    assert_eq!(changed(&case, &agent), ["found"]);
    let landing = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree;
    let landing = git(&case.project, &["ls-tree", "-r", "--name-only", &landing]);
    assert_eq!(landing, "found\nkept.txt");
    let kept = fs::read_to_string(state.join("graphs/p1/graph.json")).expect("the kept graph");
    assert_eq!(kept, "parts\n");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    store.turn(false).expect("off");
    case.fake(
        "claude",
        "#!/bin/sh\n{ command -v graphify; ls graphify-out; echo done; } > part 2>/dev/null\n\
         mv part found; read -r line\n",
    );
    let agent = case.start().expect("started");
    assert_eq!(case.made(&agent, "found"), "done\n");
}

#[test]
fn a_restarted_agent_keeps_its_own_copy_and_a_tracked_link_is_left_alone() {
    let case = Case::new();
    install(&case.state_root(), LISTS);
    refreshed(&case);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let copy = case.worktree(&agent).join("graphify-out");
    assert!(copy.join("graph.json").is_file());
    fs::remove_dir_all(&copy).expect("removed");
    case.caps.restart(PLUGIN, agent.id.clone()).expect("again");
    assert!(!copy.exists());
    let outside = case.state_root().join("outside");
    fs::create_dir(&outside).expect("a folder");
    symlink(&outside, case.project.join("graphify-out")).expect("a link");
    git(&case.project, &["add", "-A", "-f"]);
    git(&case.project, &["commit", "-qm", "link"]);
    refreshed(&case);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    assert!(case.worktree(&agent).join("graphify-out").is_symlink());
    assert_eq!(fs::read_dir(&outside).expect("read").count(), 0);
}

#[test]
fn the_owner_is_told_whether_there_is_a_graph_from_when_and_why_not() {
    let case = Case::new();
    let state = || case.caps.graph(PLUGIN, "p1".into()).expect("a state");
    let tip = || git(&case.project, &["rev-parse", "HEAD"]);
    refreshed(&case);
    assert_eq!(state().state, GraphState::NotInstalled);
    let environment = install(&case.state_root(), LISTS);
    assert_eq!(state().state, GraphState::Waiting);
    refreshed(&case);
    let first = state();
    assert_eq!(
        (first.state, first.commit),
        (GraphState::Ready, Some(tip()))
    );
    assert!(first.built_ms.is_some() && first.reason.is_none());
    fs::write(environment.join("bin/graphify"), "#!/bin/sh\nexit 1\n").expect("broken");
    commit(&case, "more.rs");
    refreshed(&case);
    let second = state();
    assert_eq!(second.state, GraphState::Failed);
    assert_eq!(second.reason.as_deref(), Some(super::build::FAILED));
    assert_eq!(second.built_ms, first.built_ms);
    let changes = case.caps.graphs.changes();
    case.caps
        .save_graph(PLUGIN, "p1".into(), false)
        .expect("off");
    let off = state();
    assert_eq!(
        (off.state, off.built_ms, off.reason),
        (GraphState::Off, None, None)
    );
    assert!(case.caps.graphs.changes() > changes);
    case.caps.save_graph(PLUGIN, "p1".into(), true).expect("on");
    assert_eq!(state().state, GraphState::Waiting);
    assert!(case.caps.graph(PLUGIN, "p2".into()).is_err());
    assert!(case.caps.save_graph(PLUGIN, "p2".into(), false).is_err());
    assert!(!case.state_root().join("graphs/p2").exists());
}

#[test]
fn a_graph_that_failed_is_shown_as_failed_until_it_is_built_again_and_not_after() {
    let case = Case::new();
    let state = || case.caps.graph(PLUGIN, "p1".into()).expect("a state").state;
    install(&case.state_root(), LISTS);
    refreshed(&case);
    install(&case.state_root(), "exit 1\n");
    commit(&case, "more.rs");
    refreshed(&case);
    refreshed(&case);
    assert_eq!(state(), GraphState::Failed);
    install(&case.state_root(), LISTS);
    git(&case.project, &["reset", "-q", "--hard", "HEAD~1"]);
    let changes = case.caps.graphs.changes();
    refreshed(&case);
    assert_eq!(state(), GraphState::Ready);
    assert!(case.caps.graphs.changes() > changes);
}

#[test]
fn a_project_with_no_commit_says_so_and_a_removed_projects_graph_is_removed() {
    let case = Case::new();
    install(&case.state_root(), LISTS);
    git(&case.project, &["checkout", "-q", "--orphan", "empty"]);
    refreshed(&case);
    let state = case.caps.graph(PLUGIN, "p1".into()).expect("a state");
    assert_eq!(state.state, GraphState::Failed);
    assert_eq!(state.reason.as_deref(), Some(super::NO_COMMIT));
    git(&case.project, &["checkout", "-qf", "main"]);
    let gone = Store::of(&case.state_root(), "gone").expect("a store");
    gone.turn(false).expect("a folder");
    let others = ["My notes", "notes"].map(|name| case.state_root().join("graphs").join(name));
    for other in &others {
        fs::create_dir(other).expect("a folder of the owner's");
        fs::write(other.join("list.txt"), "").expect("a file");
    }
    let store = refreshed(&case);
    assert!(store.built().is_some() && gone.is_on());
    assert!(others.iter().all(|other| other.join("list.txt").exists()));
}
