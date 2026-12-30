use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use sdk::generated::agents::{Agent, Provide};
use serde_json::Value;

use super::only_copy_tests::once;
use super::putback_tests::{accept, finished, on_disk, put};
use super::settle_tests::{activity, leftovers, stopped_at};
use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::editor::git_shim::OwnGit as _;
use crate::git_publish::editor::EditorGit;

#[test]
fn a_new_file_swapped_before_it_is_moved_in_stops_the_change() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    put(&copy, "new.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let own = case.project.join(".crazyagent");
    let (swap, swapped) = once("listed", move || {
        for entry in fs::read_dir(&own).expect("the folder") {
            let folder = entry.expect("an entry").path();
            if folder.join("new.txt").exists() && folder.join("kept.txt").exists() {
                put(&folder, "other", "not what was read\n");
                fs::rename(folder.join("other"), folder.join("new.txt")).expect("swapped");
            }
        }
    });
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    let refused = acting(swap, || accept(&case, &agent));
    assert!(swapped.get());
    assert_eq!(refused, Err("agents_new_files_changed".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
    accept(&case, &agent).expect("accepted the next time");
}

#[test]
fn a_lock_taken_away_before_the_branch_moves_stops_the_change() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let lock = case.project.join(".git/index.lock");
    let (take, taken) = once("indexed", move || {
        fs::remove_file(&lock).expect("taken away")
    });
    let refused = acting(take, || accept(&case, &agent));
    assert!(taken.get());
    assert_eq!(refused, Err("agents_index_lock_taken".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    accept(&case, &agent).expect("accepted the next time");
}

#[test]
fn an_index_that_could_not_be_written_is_said_and_told() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let git_folder = case.project.join(".git");
    let (take, taken) = once("moved", move || {
        fs::remove_file(git_folder.join("index.lock")).expect("taken away");
        fs::write(git_folder.join("index.lock"), "theirs").expect("another git's");
    });
    let answer = acting(take, || accept(&case, &agent));
    assert!(taken.get());
    assert_eq!(answer, Err("agents_index_left_old".into()));
    let lock = case.project.join(".git/index.lock");
    assert_eq!(fs::read_to_string(&lock).expect("still there"), "theirs");
    fs::remove_file(lock).expect("released");
    let rows: BTreeMap<_, _> = activity(&case).into_iter().collect();
    assert!(rows.contains_key("accepted"), "{rows:?}");
    assert!(
        rows["index_left"].contains("git reset -- followed by"),
        "{rows:?}"
    );
    git(&case.project, &["reset", "-q"]);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

#[test]
fn a_lock_of_another_git_is_not_taken_by_the_owners_commit() {
    let case = Case::new();
    put(&case.project, "mine.txt", "mine\n");
    let git_folder = case.project.join(".git");
    let (take, taken) = once("moved", move || {
        fs::remove_file(git_folder.join("index.lock")).expect("taken away");
        fs::write(git_folder.join("index.lock"), "theirs").expect("another git's");
    });
    let commit = || {
        case.caps
            .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
    };
    let answer = acting(take, commit);
    assert!(taken.get());
    assert!(
        format!("{answer:?}").contains("agents_index_left_old"),
        "{answer:?}"
    );
    let lock = case.project.join(".git/index.lock");
    assert_eq!(fs::read_to_string(lock).expect("still there"), "theirs");
}

#[test]
fn a_file_changed_in_the_second_it_was_staged_in_goes_into_the_owners_commit() {
    let case = Case::new();
    git(&case.project, &["config", "core.checkStat", "minimal"]);
    git(&case.project, &["config", "core.trustctime", "false"]);
    let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let dated = |path: &str| {
        let file = fs::File::options()
            .write(true)
            .open(case.project.join(path));
        file.expect("open").set_modified(then).expect("its time");
    };
    put(&case.project, "mine.txt", "1\n");
    dated("mine.txt");
    git(&case.project, &["add", "mine.txt"]);
    git(&case.project, &["commit", "-q", "-m", "one"]);
    put(&case.project, "mine.txt", "2\n");
    dated("mine.txt");
    dated(".git/index");
    let done = case
        .caps
        .commit_owner_files(PLUGIN, "p1".into(), "mine".into());
    done.expect("committed");
    let kept = git(&case.project, &["show", "HEAD:mine.txt"]);
    assert_eq!(kept.trim(), "2");
}

/// Leaves what git leaves when it is ended while it moves a branch, at a point of a landing
/// that then stops as a killed host does. Inputs: the point, what the lock on HEAD holds and
/// how long before it was made. Output: the case, its agent and the lock on HEAD.
fn with_head_lock(moment: &str, holds: &str, age: Duration) -> (Case, Agent, PathBuf) {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let (points, _) = stopped_at(usize::MAX, || accept(&case, &agent));
    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    let number = points.iter().position(|point| *point == moment);
    let number = number.expect("a point") + 1;
    stopped_at(number, || accept(&case, &agent));
    let git_folder = case.project.join(".git");
    let lists = fs::read_dir(case.state_root().join("landings")).expect("lists");
    let lists = lists.map(|entry| entry.expect("an entry").path());
    let list = lists.last().expect("a list");
    let list: Value = serde_json::from_slice(&fs::read(list).expect("read")).expect("a list");
    let new = list["new"].as_str().expect("a commit");
    if moment == "indexed" {
        let branch = git_folder.join("refs/heads/main.lock");
        fs::write(branch, format!("{new}\n")).expect("the branch's lock");
    }
    let lock = git_folder.join("HEAD.lock");
    fs::write(&lock, holds).expect("the lock on HEAD");
    let made = SystemTime::now() - age;
    let file = fs::File::options().write(true).open(&lock).expect("open");
    file.set_modified(made).expect("its time");
    (case, agent, lock)
}

#[test]
fn a_lock_on_head_our_own_git_left_when_it_was_ended_goes_at_the_next_start() {
    for moment in ["indexed", "moved"] {
        let (mut case, agent, lock) = with_head_lock(moment, "", Duration::ZERO);
        case.caps = case.restarted();
        assert!(!lock.exists(), "{moment}");
        assert_eq!(accept(&case, &agent).is_ok(), moment == "indexed");
        case.caps.undo(PLUGIN, agent.id).expect("undone");
    }
}

#[test]
fn a_lock_on_head_that_cannot_be_read_at_a_start_goes_at_the_next_try() {
    let (mut case, agent, lock) = with_head_lock("moved", "", Duration::ZERO);
    let rights = |mode| fs::set_permissions(&lock, fs::Permissions::from_mode(mode));
    rights(0).expect("shut");
    case.caps = case.restarted();
    assert!(lock.exists());
    rights(0o644).expect("open");
    case.caps.undo(PLUGIN, agent.id).expect("undone");
    assert!(!lock.exists());
}

#[test]
fn a_lock_on_head_of_another_git_stays() {
    let (mut case, _, lock) = with_head_lock("moved", "ref: refs/heads/x\n", Duration::ZERO);
    case.caps = case.restarted();
    assert!(lock.exists());
}

#[test]
fn a_lock_on_head_stays_while_the_host_runs() {
    let (case, agent, lock) = with_head_lock("moved", "", Duration::ZERO);
    let _ = accept(&case, &agent);
    let left = leftovers(&case)
        .into_iter()
        .map(|path| path.file_name().map(ToOwned::to_owned));
    assert_eq!(left.collect::<Vec<_>>(), [Some("HEAD.lock".into())]);
    assert!(lock.exists());
}

/// Only there does an older time of change also move the time a file was made.
#[cfg(target_os = "macos")]
#[test]
fn an_older_lock_on_head_stays() {
    let hour = Duration::from_secs(3600);
    let (mut case, _, lock) = with_head_lock("moved", "", hour);
    case.caps = case.restarted();
    assert!(lock.exists());
}

#[test]
fn an_accept_and_a_commit_from_the_editor_wait_for_each_other() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let root = case.project.clone();
    let editor = EditorGit::over(Box::new(move |_| Some(root.clone())));

    let commit = editor.hold("p1").expect("held for the editor's commit");
    let before = on_disk(&case.project);
    assert_eq!(accept(&case, &agent), Err("agents_index_locked".into()));
    assert_eq!(on_disk(&case.project), before);
    drop(commit);

    let during = EditorGit::over({
        let root = case.project.clone();
        Box::new(move |_| Some(root.clone()))
    });
    let (during, tried) = once("indexed", move || {
        let busy = during
            .hold("p1")
            .map(|_| ())
            .expect_err("the accept holds it");
        assert!(busy.contains("Another git process seems to be running"));
    });
    acting(during, || accept(&case, &agent)).expect("accepted");
    assert!(tried.get());
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    drop(editor.hold("p1").expect("free again"));
    assert!(!case.project.join(".git/index.lock").exists());
}
