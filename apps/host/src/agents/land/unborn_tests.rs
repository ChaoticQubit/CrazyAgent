use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::putback_tests::{accept, commit, put};
use super::settle_tests::activity;
use crate::agents::tests::{Case, PLUGIN, finished, git};

/// Longer than the git runs of one read take on a busy machine.
const BUSY: Duration = Duration::from_secs(60);

/// A case with a stopped agent whose copy has new files, the project one it ignores a folder of.
fn stopped() -> (Case, Agent, PathBuf) {
    let mut case = Case::new();
    case.caps.git_limits.copy_within = BUSY;
    put(&case.project, ".gitignore", "made/\n");
    put(&case.project, "old/o.txt", "old\n");
    commit(&case);
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    put(&copy, "new.txt", "new\n");
    put(&copy, "zoo.txt", "zoo\n");
    (case, agent, copy)
}

/// Makes a repository without a commit at a folder.
fn unborn(at: &Path) {
    fs::create_dir_all(at).expect("a folder");
    git(at, &["init", "-q"]);
}

#[test]
fn a_repository_whose_files_the_agent_staged_before_is_named_by_an_accept() {
    let (case, agent, copy) = stopped();
    put(&copy, "inner/a.txt", "a\n");
    git(&copy, &["add", "-A"]);
    unborn(&copy.join("inner"));
    accept(&case, &agent).expect("accepted");
    let rows = activity(&case);
    let named = rows
        .iter()
        .any(|(kind, text)| kind == "files_kept" && text.contains("inner/"));
    assert!(named, "{rows:?}");
}
