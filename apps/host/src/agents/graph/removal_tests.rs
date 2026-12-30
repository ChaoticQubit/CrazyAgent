use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::AgentAccess;

use super::hidden_tests::{
    again, committed, graphed_at, hidden_since, listed, rebuild, refusal, started, untrack,
};
use super::{LOOKED, store};
use crate::agents::land::below::Below;
use crate::agents::land::steps::acting;
use crate::agents::tests::{Case, git};

/// The refusal of a start whose old graph could not be removed.
const STAYS: &str = "agents_graph_copy_stays";

/// Longer than a start takes and far shorter than a git run may.
const SOON: Duration = Duration::from_secs(45);

#[test]
fn a_graph_folder_that_becomes_a_link_while_it_is_emptied_has_nothing_removed_behind_it() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    committed(&case, &agent, "notes.md");
    hidden_since(&case, &plain);
    let outside = case.project.parent().expect("a folder").join("outside");
    fs::create_dir_all(outside.join("GRAPH_REPORT.md")).expect("a folder");
    fs::write(outside.join("GRAPH_REPORT.md/own"), "own").expect("a file");
    fs::write(outside.join("graph.json"), "own").expect("a file");
    let folder = case.worktree(&agent).join("graphify-out");
    let away = case.worktree(&agent).join("away");
    let swapped = {
        let outside = outside.clone();
        move |point: &str| {
            if point == LOOKED {
                fs::rename(&folder, &away).expect("moved");
                symlink(&outside, &folder).expect("a link");
            }
        }
    };
    let refused = acting(swapped, || refusal(&case, &agent));
    assert_eq!(refused, STAYS);
    for own in ["graph.json", "GRAPH_REPORT.md/own"] {
        let text = fs::read_to_string(outside.join(own)).expect(own);
        assert_eq!(text, "own", "{own}");
    }
    assert!(!case.worktree(&agent).join("away/graph.json").exists());
}

#[test]
fn an_old_graph_moved_in_while_the_folder_is_emptied_refuses_the_start() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    hidden_since(&case, &plain);
    let folder = case.worktree(&agent).join("graphify-out");
    let away = case.worktree(&agent).join("away");
    let swapped = move |point: &str| {
        if point == LOOKED {
            fs::rename(&folder, &away).expect("moved");
            fs::create_dir(&folder).expect("a folder");
            fs::copy(away.join("graph.json"), folder.join("graph.json")).expect("a copy");
        }
    };
    assert_eq!(acting(swapped, || refusal(&case, &agent)), STAYS);
}

#[test]
fn a_link_in_place_of_the_graph_folder_refuses_the_start_and_what_it_names_stays() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    hidden_since(&case, &plain);
    let folder = case.worktree(&agent).join("graphify-out");
    let away = case.worktree(&agent).join("away");
    fs::rename(&folder, &away).expect("moved");
    symlink(&away, &folder).expect("a link");
    assert_eq!(refusal(&case, &agent), STAYS);
    assert!(away.join("graph.json").exists() && folder.is_symlink());
}

#[test]
fn a_folder_by_the_name_of_a_graph_file_refuses_the_start_and_keeps_what_is_in_it() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    committed(&case, &agent, "notes.md");
    hidden_since(&case, &plain);
    let graph = case.worktree(&agent).join("graphify-out/graph.json");
    fs::remove_file(&graph).expect("removed");
    fs::create_dir(&graph).expect("a folder");
    fs::write(graph.join("own"), "own").expect("a file");
    assert_eq!(refusal(&case, &agent), STAYS);
    assert_eq!(fs::read_to_string(graph.join("own")).expect("own"), "own");
}

#[test]
fn an_agent_on_its_own_branch_keeps_what_else_it_put_in_the_graph_folder() {
    let (case, plain) = graphed_at(AgentAccess::OwnBranch);
    let agent = started(&case);
    committed(&case, &agent, "notes.md");
    let folder = case.worktree(&agent).join("graphify-out");
    fs::write(folder.join("draft.md"), "the agent's").expect("a file");
    hidden_since(&case, &plain);
    again(&case, &agent);
    for own in ["notes.md", "draft.md"] {
        let text = fs::read_to_string(folder.join(own)).expect(own);
        assert_eq!(text, "the agent's", "{own}");
    }
    let graph = listed(&case, &agent).expect("the new graph");
    assert!(!graph.contains("password_reset"), "{graph}");
}

#[test]
fn an_old_graph_goes_whatever_the_letter_case_of_its_folder_or_the_agents_ignore_file_says() {
    let renamed = |copy: &Path| {
        fs::rename(copy.join("graphify-out"), copy.join("Graphify-Out")).expect("renamed");
    };
    let unignored = |copy: &Path| {
        fs::write(copy.join(".gitignore"), "!/graphify-out/\n").expect("a file");
    };
    for access in [AgentAccess::Sandboxed, AgentAccess::OwnBranch] {
        for (case_of, change) in [
            ("renamed", &renamed as &dyn Fn(&Path)),
            ("shown", &unignored),
        ] {
            let (case, plain) = graphed_at(access);
            let agent = started(&case);
            change(&case.worktree(&agent));
            hidden_since(&case, &plain);
            again(&case, &agent);
            let graph = listed(&case, &agent).expect("the new graph");
            assert!(
                graph.contains("kept.txt") && !graph.contains("password_reset"),
                "{access:?} {case_of}: {graph}"
            );
        }
    }
}

#[test]
fn a_graph_file_the_agent_committed_is_told_in_any_letter_case_of_its_folder() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    let copy = case.worktree(&agent);
    fs::rename(copy.join("graphify-out"), copy.join("Graphify-Out")).expect("renamed");
    fs::write(copy.join("Graphify-Out/graph.json"), "the agent's").expect("a file");
    git(&copy, &["add", "-f", "Graphify-Out/graph.json"]);
    git(&copy, &["commit", "-qm", "kept"]);
    assert_eq!(
        git(&copy, &["ls-files", "Graphify-Out"]),
        "Graphify-Out/graph.json"
    );
    hidden_since(&case, &plain);
    again(&case, &agent);
    assert_eq!(listed(&case, &agent).as_deref(), Some("the agent's"));
    assert!(!copy.join("graphify-out/GRAPH_REPORT.md").exists());
}

fn pipe(at: &Path) {
    let made = Command::new("/usr/bin/mkfifo").arg(at).status();
    assert!(made.expect("mkfifo runs").success(), "{at:?}");
}

#[test]
fn a_pipe_named_as_an_ignore_file_does_not_hold_a_start_up() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    hidden_since(&case, &plain);
    fs::create_dir(case.worktree(&agent).join("sub")).expect("a folder");
    pipe(&case.worktree(&agent).join("sub/.gitignore"));
    let since = Instant::now();
    again(&case, &agent);
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    let graph = listed(&case, &agent).expect("the new graph");
    assert!(!graph.contains("password_reset"), "{graph}");
}

#[test]
fn a_git_that_does_not_answer_soon_refuses_the_start_and_leaves_the_graph() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    hidden_since(&case, &plain);
    let index = case.project.join(".git/worktrees").join(&agent.id);
    fs::remove_file(index.join("index")).expect("removed");
    pipe(&index.join("index"));
    let since = Instant::now();
    assert_eq!(refusal(&case, &agent), STAYS);
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    assert!(listed(&case, &agent).is_some());
}

/// Puts beside an agent's graph what the tool leaves there when the agent runs it, with a link
/// in it that leads out of the copy. Output: the folder the link leads to.
fn tool_ran(case: &Case, copy: &Path) -> PathBuf {
    let folder = copy.join("graphify-out");
    for made in ["cache/ast/v1", "2026-12-30"] {
        fs::create_dir_all(folder.join(made)).expect("a folder");
    }
    for name in [
        "cache/last_query_stamp",
        "cache/ast/v1/password_reset.json",
        "graph.html",
        "manifest.json",
        "cost.json",
        "needs_update",
        ".graph.tmp.json",
        ".graphify_root",
        ".pending_changes",
        ".rebuild.lock",
        "2026-12-30/graph.json",
        "2026-12-30/.graphify_labels.json",
    ] {
        fs::write(folder.join(name), "password_reset").expect(name);
    }
    let outside = case.project.parent().expect("a folder").join("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("own"), "own").expect("a file");
    symlink(&outside, folder.join("cache/away")).expect("a link");
    outside
}

fn names(folder: &Path) -> Vec<String> {
    let found = fs::read_dir(folder).expect("the folder");
    let name = |entry: std::io::Result<fs::DirEntry>| entry.expect("an entry").file_name();
    let mut names: Vec<_> = found
        .map(|entry| name(entry).into_string().expect("a name"))
        .collect();
    names.sort();
    names
}

#[test]
fn an_agent_that_used_its_graph_gets_the_new_one_and_keeps_nothing_of_the_old() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    let outside = tool_ran(&case, &case.worktree(&agent));
    hidden_since(&case, &plain);
    again(&case, &agent);
    let graph = listed(&case, &agent).expect("the new graph");
    assert!(!graph.contains("password_reset"), "{graph}");
    let folder = case.worktree(&agent).join("graphify-out");
    assert_eq!(names(&folder), ["GRAPH_REPORT.md", "graph.json"]);
    let own = fs::read_to_string(outside.join("own"));
    assert_eq!(own.expect("what the link leads to"), "own");
}

#[test]
fn the_new_graph_goes_beside_what_the_agent_committed_or_made_in_the_folder() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    let copy = case.worktree(&agent);
    tool_ran(&case, &copy);
    committed(&case, &agent, "cache/kept.json");
    for own in ["draft.md", "2026-12-30/own.md"] {
        fs::write(copy.join("graphify-out").join(own), "the agent's").expect("a file");
    }
    untrack(&case);
    plain.store(0, Ordering::SeqCst);
    again(&case, &agent);
    let folder = copy.join("graphify-out");
    assert_eq!(names(&folder), ["2026-12-30", "cache", "draft.md"]);
    assert_eq!(names(&folder.join("2026-12-30")), ["own.md"]);
    assert_eq!(names(&folder.join("cache")), ["kept.json"]);
    rebuild(&case);
    again(&case, &agent);
    let all = [
        "2026-12-30",
        "GRAPH_REPORT.md",
        "cache",
        "draft.md",
        "graph.json",
    ];
    assert_eq!(names(&folder), all);
    let graph = listed(&case, &agent).expect("the new graph");
    assert!(!graph.contains("password_reset"), "{graph}");
}

#[test]
fn leftovers_deeper_than_the_tool_makes_refuse_the_start() {
    let (case, plain) = graphed_at(AgentAccess::Sandboxed);
    let agent = started(&case);
    let cache = case.worktree(&agent).join("graphify-out/cache");
    fs::create_dir_all(cache.join("a/".repeat(40))).expect("folders");
    hidden_since(&case, &plain);
    assert_eq!(refusal(&case, &agent), STAYS);
    fs::remove_dir_all(cache).expect("removed");
    again(&case, &agent);
    assert!(listed(&case, &agent).is_some());
}

/// The files a start may look at in a graph's folder.
const LOOKED_AT_MAX: usize = 20_000;

#[test]
fn a_graph_folder_with_more_entries_than_one_start_looks_at_is_refused_whatever_they_are() {
    for place in ["", "2026-12-30"] {
        let held = tempfile::tempdir().expect("a folder");
        let folder = held.path().join("graphify-out");
        fs::create_dir_all(folder.join(place)).expect("folders");
        for at in 0..=LOOKED_AT_MAX {
            fs::File::create(folder.join(place).join(format!("own-{at}"))).expect("a file");
        }
        let open = |at: &Path| Below::open(at).expect("a folder");
        let emptied = || store::emptied(&open(held.path()), &open(&folder), &|_| false);
        let refused = emptied().expect_err("too many").kind();
        assert_eq!(refused, std::io::ErrorKind::QuotaExceeded, "{place}");
        for at in 0..2 {
            fs::remove_file(folder.join(place).join(format!("own-{at}"))).expect("removed");
        }
        emptied().expect("as many as may be looked at");
        let own = fs::read_dir(folder.join(place)).expect("a folder").count();
        assert_eq!(own, LOOKED_AT_MAX - 1, "{place}");
    }
}

#[test]
fn more_leftovers_than_one_start_removes_go_over_two_starts() {
    let held = tempfile::tempdir().expect("a folder");
    let folder = held.path().join("graphify-out");
    fs::create_dir_all(folder.join("cache")).expect("folders");
    for at in 0..LOOKED_AT_MAX + 10 {
        fs::File::create(folder.join(format!("cache/{at}"))).expect("a file");
    }
    let open = |at: &Path| Below::open(at).expect("a folder");
    let emptied = || store::emptied(&open(held.path()), &open(&folder), &|_| false);
    let refused = emptied().expect_err("too many").kind();
    assert_eq!(refused, std::io::ErrorKind::QuotaExceeded);
    let left = fs::read_dir(folder.join("cache")).expect("a folder");
    assert_eq!(left.count(), 11);
    emptied().expect("the rest");
    assert!(!folder.exists());
}
