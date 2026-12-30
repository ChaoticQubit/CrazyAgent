use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use sdk::generated::agents::{Agent, Provide};

use super::ENTRIES_MAX;
use crate::agents::land::putback_tests::{accept, code, finished};
use crate::agents::land::settle_tests::stopped_at;
use crate::agents::tests::policy::under;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::project_policy::new_project_policy;

fn entry(case: &Case, name: &str) -> PathBuf {
    case.project.join(".git/worktrees").join(name)
}

fn done(case: &Case) -> (Agent, PathBuf) {
    let (agent, copy) = finished(case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    (agent, copy)
}

fn discard(case: &Case, agent: &Agent) {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = shown.expect("a diff").tree;
    let gone = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    gone.expect("discarded");
}

/// Adds a working copy of the owner's own. Output: its entry.
fn owners(case: &Case, place: &Path) -> PathBuf {
    let place = place.to_str().expect("text");
    git(&case.project, &["worktree", "add", "-q", "--detach", place]);
    entry(case, place.rsplit('/').next().expect("a name"))
}

/// Runs a row on a project whose agents share its git folder and on one whose agents have
/// their own.
fn each_kind(row: impl Fn(Case)) {
    row(Case::new());
    row(under(new_project_policy()).0);
}

#[test]
fn an_agents_entry_goes_with_its_copy() {
    each_kind(|case| entry_goes(&case));
}

fn entry_goes(case: &Case) {
    let (agent, copy) = done(case);
    assert!(entry(case, &agent.id).exists());
    discard(case, &agent);
    assert!(!copy.exists() && !entry(case, &agent.id).exists());
}

#[test]
fn the_next_start_removes_the_entries_of_copies_that_are_gone() {
    each_kind(next_start_removes);
}

fn next_start_removes(mut case: Case) {
    let [(accepted, first), (discarded, _), (lost, last)] = [(); 3].map(|()| done(&case));
    accept(&case, &accepted).expect("accepted");
    fs::remove_dir_all(&first).expect("deleted by hand");
    let record = case.records_folder().join(format!("{}.json", lost.id));
    fs::remove_file(record).expect("no record");
    fs::remove_dir_all(&last).expect("deleted by hand");
    let (passed, _) = stopped_at(1, || discard(&case, &discarded));
    assert_eq!(passed, ["copy removed"]);
    case.caps = case.restarted();

    let left = [&accepted, &discarded, &lost].map(|agent| entry(&case, &agent.id));
    assert!(left.iter().all(|entry| entry.exists()));
    let (next, _) = done(&case);
    assert!(left.iter().all(|entry| !entry.exists()), "{left:?}");
    assert!(entry(&case, &next.id).exists());
    let branch = git(&case.project, &["branch", "--list", &lost.branch]);
    assert!(!branch.is_empty(), "the branch stays");
}

#[test]
fn a_new_host_removes_what_is_left_in_a_project_with_open_work() {
    let mut case = Case::new();
    let (gone, copy) = done(&case);
    let (open, _) = done(&case);
    accept(&case, &gone).expect("accepted");
    fs::remove_dir_all(&copy).expect("deleted by hand");
    case.caps = case.restarted();
    assert!(!entry(&case, &gone.id).exists());
    assert!(entry(&case, &open.id).exists());
}

#[test]
fn an_entry_that_may_be_anybodys_is_never_removed() {
    let mut case = Case::new();
    let away = case.project.with_file_name("not-mounted");
    fs::create_dir(&away).expect("a disk");
    let mut kept = vec![
        owners(&case, &away.join("mine")),
        owners(&case, &away.join("ag-1-1")),
        owners(&case, &case.project.join(".crazyagent/worktrees/mine-too")),
        owners(&case, &case.project.join(".crazyagent/worktrees/ag-2-2")),
    ];
    fs::remove_dir_all(&away).expect("gone");
    for name in ["mine-too", "ag-2-2"] {
        let copy = case.project.join(".crazyagent/worktrees").join(name);
        fs::remove_dir_all(copy).expect("gone");
    }
    let (open, copy) = done(&case);
    fs::remove_dir_all(&copy).expect("deleted by hand");
    kept.push(entry(&case, &open.id));

    let (locked, copy) = done(&case);
    accept(&case, &locked).expect("accepted");
    git(
        &case.project,
        &["worktree", "lock", copy.to_str().expect("text")],
    );
    fs::remove_dir_all(&copy).expect("deleted by hand");
    kept.push(entry(&case, &locked.id));

    let (unread, copy) = done(&case);
    let record = case.records_folder().join(format!("{}.json", unread.id));
    fs::write(record, "{").expect("a record that cannot be read");
    fs::remove_dir_all(&copy).expect("deleted by hand");
    kept.push(entry(&case, &unread.id));

    case.caps = case.restarted();
    done(&case);
    for entry in kept {
        assert!(entry.exists(), "{entry:?}");
    }
}

#[test]
fn an_entry_whose_copy_cannot_be_looked_for_is_never_removed() {
    let mut case = Case::new();
    let (agent, _) = done(&case);
    let (_open, _) = done(&case);
    accept(&case, &agent).expect("accepted");
    let copies = case.project.join(".crazyagent/worktrees");
    let aside = case.project.with_file_name("aside");
    fs::rename(&copies, &aside).expect("moved");
    symlink("/nowhere/at/all", &copies).expect("a link");
    case.caps = case.restarted();
    assert!(entry(&case, &agent.id).exists());
}

#[test]
fn one_copy_more_than_git_can_work_with_is_refused_before_anything_is_made() {
    let case = Case::new();
    let (first, copy) = done(&case);
    let have = fs::read_dir(case.project.join(".git/worktrees")).expect("entries");
    for number in have.count()..ENTRIES_MAX {
        fs::create_dir(entry(&case, &format!("mine-{number}"))).expect("an entry");
    }
    let state = || {
        let records = fs::read_dir(case.records_folder())
            .expect("records")
            .count();
        let copies = copy.parent().expect("the copies");
        let copies = fs::read_dir(copies).expect("copies").count();
        (records, copies, git(&case.project, &["for-each-ref"]))
    };
    let before = state();
    let refused = case.start().map(drop).map_err(code);
    assert_eq!(refused, Err("agents_too_many_copies".to_owned()));
    assert_eq!(state(), before);
    accept(&case, &first).expect("work that is there still lands");

    fs::remove_dir_all(&copy).expect("deleted by hand");
    case.start().expect("room again");
}
