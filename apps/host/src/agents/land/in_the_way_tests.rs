use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use crate::agents::tests::{Case, PLUGIN, git};

const IN_THE_WAY: &str = "agents_your_files_in_the_way";

fn finished(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn accept(case: &Case, agent: &Agent) -> Result<(), Refusal> {
    let tree = case
        .caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree;
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into())
        .map(|_| ())
}

fn head(case: &Case) -> String {
    git(&case.project, &["rev-parse", "HEAD"])
}

fn put(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
    fs::write(path, text).expect("a file");
}

fn read(folder: &Path, name: &str) -> String {
    fs::read_to_string(folder.join(name)).expect("a file")
}

fn commit(case: &Case, name: &str, text: &str) {
    put(&case.project, name, text);
    git(&case.project, &["add", "-f", name]);
    git(&case.project, &["commit", "-qm", name]);
}

/// Ignores a rule in the project only, after the agent's copy was made without it.
fn ignore(case: &Case, rule: &str) {
    put(&case.project, ".gitignore", &format!("{rule}\n"));
}

fn assert_refused(case: &Case, result: Result<(), Refusal>, before: &str) {
    assert_eq!(
        result,
        Err(Refusal::Failed {
            code: IN_THE_WAY.into()
        })
    );
    assert_eq!(head(case), before);
    assert!(!case.project.join("added.txt").exists());
    assert_eq!(read(&case.project, "kept.txt"), "first\n");
    assert!(!case.project.join(".git/index.lock").exists());
}

#[test]
fn accept_keeps_a_file_ignored_after_the_agent_started() {
    let case = Case::new();
    let agent = finished(&case);
    put(&case.worktree(&agent), "config.local", "agent\n");
    put(&case.project, "config.local", "owner\n");
    ignore(&case, "config.local");
    let before = head(&case);
    assert_refused(&case, accept(&case, &agent), &before);
    assert_eq!(read(&case.project, "config.local"), "owner\n");
    fs::remove_file(case.project.join("config.local")).expect("moved aside");
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project, "config.local"), "agent\n");
}

#[test]
fn accept_keeps_a_file_whose_ignore_line_the_agent_removed() {
    let case = Case::new();
    commit(&case, ".gitignore", "config.local\n");
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    put(&copy, ".gitignore", "");
    put(&copy, "config.local", "agent\n");
    put(&case.project, "config.local", "owner\n");
    let before = head(&case);
    assert_refused(&case, accept(&case, &agent), &before);
    assert_eq!(read(&case.project, "config.local"), "owner\n");
}

#[test]
fn accept_keeps_an_ignored_folder_the_change_would_make_a_file() {
    let case = Case::new();
    let agent = finished(&case);
    put(&case.worktree(&agent), "data", "agent\n");
    put(&case.project, "data/keep.txt", "owner\n");
    ignore(&case, "data");
    let before = head(&case);
    assert_refused(&case, accept(&case, &agent), &before);
    assert_eq!(read(&case.project, "data/keep.txt"), "owner\n");
}

#[test]
fn accept_keeps_an_ignored_file_where_the_change_needs_a_folder() {
    let case = Case::new();
    let agent = finished(&case);
    put(&case.worktree(&agent), "data/new.txt", "agent\n");
    put(&case.project, "data", "owner\n");
    ignore(&case, "data");
    let before = head(&case);
    assert_refused(&case, accept(&case, &agent), &before);
    assert_eq!(read(&case.project, "data"), "owner\n");
}

#[test]
fn accept_keeps_an_ignored_link_where_the_change_needs_a_folder() {
    let case = Case::new();
    let agent = finished(&case);
    put(&case.worktree(&agent), "data/new.txt", "agent\n");
    let outside = tempfile::tempdir().expect("a folder");
    symlink(outside.path(), case.project.join("data")).expect("a link");
    ignore(&case, "data");
    let before = head(&case);
    assert_refused(&case, accept(&case, &agent), &before);
    let link = fs::read_link(case.project.join("data")).expect("still a link");
    assert_eq!(link, outside.path());
    assert!(!outside.path().join("new.txt").exists());
}

#[test]
fn accept_keeps_an_ignored_file_that_differs_only_in_letter_case() {
    let case = Case::new();
    let agent = finished(&case);
    put(&case.worktree(&agent), "config.local", "agent\n");
    put(&case.project, "Config.local", "owner\n");
    ignore(&case, "Config.local");
    let before = head(&case);
    if case.project.join("config.local").exists() {
        assert_refused(&case, accept(&case, &agent), &before);
    } else {
        accept(&case, &agent).expect("another file on this disk");
    }
    assert_eq!(read(&case.project, "Config.local"), "owner\n");
}

#[test]
fn accept_still_lands_a_rename_of_letter_case_only() {
    let case = Case::new();
    commit(&case, "Notes.md", "one\ntwo\nthree\n");
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    fs::rename(copy.join("Notes.md"), copy.join("moved")).expect("aside");
    fs::rename(copy.join("moved"), copy.join("notes.md")).expect("renamed");
    git(&copy, &["rm", "-q", "--cached", "Notes.md"]);
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project, "notes.md"), "one\ntwo\nthree\n");
}

#[test]
fn accept_still_lands_a_tracked_folder_made_a_file() {
    let case = Case::new();
    commit(&case, "data/one.txt", "one\n");
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    fs::remove_dir_all(copy.join("data")).expect("removed");
    put(&copy, "data", "file\n");
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project, "data"), "file\n");
}

#[test]
fn undo_keeps_an_ignored_file_where_the_accept_removed_one() {
    let case = Case::new();
    commit(&case, "gone.txt", "base\n");
    let agent = finished(&case);
    fs::remove_file(case.worktree(&agent).join("gone.txt")).expect("removed");
    accept(&case, &agent).expect("accepted");
    put(&case.project, "gone.txt", "owner\n");
    ignore(&case, "gone.txt");
    let before = head(&case);
    assert_eq!(
        case.caps.undo(PLUGIN, agent.id.clone()),
        Err(Refusal::Failed {
            code: IN_THE_WAY.into()
        })
    );
    assert_eq!(head(&case), before);
    assert_eq!(read(&case.project, "gone.txt"), "owner\n");
    assert_eq!(read(&case.project, "added.txt"), "new\n");
}

#[test]
fn update_keeps_an_ignored_file_of_the_agents_copy() {
    let case = Case::new();
    let agent = finished(&case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let copy = case.worktree(&agent);
    put(&copy, ".gitignore", "cache.bin\n");
    put(&copy, "cache.bin", "agent\n");
    commit(&case, "cache.bin", "owner\n");
    assert_eq!(
        case.caps.update(PLUGIN, agent.id.clone()),
        Err(Refusal::Failed {
            code: IN_THE_WAY.into()
        })
    );
    assert_eq!(read(&copy, "cache.bin"), "agent\n");
}
