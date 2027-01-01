use std::cell::RefCell;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sdk::generated::agents::Provide;

use super::moved_tests::stopped;
use super::putback_tests::{accept, on_disk, put, undo};
use super::settle_tests::{every_kind, head, leftovers, stopped_at};
use super::steps::{acting, listing_runs};
use crate::agents::tests::{Case, PLUGIN, git};

const UNSETTLED: &str = "agents_landing_unsettled";

/// Takes every right to a file or folder away, and gives back what puts them in place again.
fn shut(path: &Path) -> impl FnOnce() + use<> {
    let had = fs::symlink_metadata(path).expect("there").permissions();
    fs::set_permissions(path, Permissions::from_mode(0o0)).expect("shut");
    let path = path.to_path_buf();
    move || fs::set_permissions(path, had).expect("open again")
}

/// The one entry of a folder whose name starts with `start`.
fn named(folder: &Path, start: &str) -> PathBuf {
    let entries = fs::read_dir(folder).expect("a folder");
    let mut paths = entries.map(|entry| entry.expect("an entry").path());
    let named = paths.find(|path| {
        let name = path.file_name().expect("a name").to_string_lossy();
        name.starts_with(start)
    });
    named.unwrap_or_else(|| panic!("{start} is not in {}", folder.display()))
}

/// What a change that moved its branch leaves, by its place from the project's git folder.
fn left_by_a_change(git: &Path, what: &str) -> PathBuf {
    match what {
        "next index" => named(&git.join("worktrees"), "crazyagent-owner-").join("index"),
        "older files" => named(git, "crazyagent-kept-").join("older"),
        name => git.join(name),
    }
}

#[test]
fn a_change_on_its_branch_waits_while_what_it_left_cannot_be_read() {
    let cases = [
        ("index.lock", Some("Ready")),
        ("index.lock", Some("Moved")),
        ("index.lock", None),
        ("next index", Some("Ready")),
        ("next index", None),
        ("older files", None),
    ];
    for undoing in [false, true] {
        for (what, stage) in cases {
            let mut stopped = stopped(undoing, "moved");
            stopped.says(stage);
            let project = stopped.case.project.clone();
            let (done, on) = (on_disk(&project), head(&stopped.case));
            let open = shut(&left_by_a_change(&project.join(".git"), what));
            stopped.case.caps = stopped.case.restarted();
            let told = format!("{what} {stage:?} undoing {undoing}");
            assert_eq!(on_disk(&project), done, "{told}");
            assert_eq!(head(&stopped.case), on, "{told}");
            assert!(stopped.list.exists(), "{told}");
            let refused = undo(&stopped.case, &stopped.agent);
            assert_eq!(refused, Err(UNSETTLED.into()), "{told}");
            open();
            let ran = undo(&stopped.case, &stopped.agent);
            if undoing {
                assert_eq!(ran, Err("agents_nothing_to_undo".into()), "{told}");
                assert_eq!(on_disk(&project), done, "{told}");
            } else {
                assert_eq!(ran, Ok(()), "{told}");
                assert_eq!(on_disk(&project), stopped.before, "{told}");
            }
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new(), "{told}");
            stopped.staged_text_is_there(&told);
        }
    }
}

#[test]
fn a_change_before_its_branch_moved_waits_while_what_it_left_cannot_be_read() {
    for what in ["index.lock", "next index", "older files"] {
        let mut stopped = stopped(false, "indexed");
        let project = stopped.case.project.clone();
        let half = on_disk(&project);
        let open = shut(&left_by_a_change(&project.join(".git"), what));
        stopped.case.caps = stopped.case.restarted();
        assert_eq!(on_disk(&project), half, "{what}");
        assert!(stopped.list.exists(), "{what}");
        open();
        stopped.taken_back(what);
    }
}

fn commits(case: &Case) -> Result<(), String> {
    let caps = &case.caps;
    let done = caps.commit_owner_files(PLUGIN, "p1".into(), "mine".into());
    done.map(drop).map_err(|refusal| format!("{refusal:?}"))
}

/// Checks that the owner's commit is on the branch and waits, and that it is finished once
/// its lock can be read.
fn the_owners_commit_waits(case: &Case, old: &str, open: impl FnOnce()) {
    assert_ne!(head(case), old);
    assert_eq!(leftovers(case).len(), 3, "{:?}", leftovers(case));
    open();
    let again = commits(case).expect_err("it is committed already");
    assert!(again.contains("agents_nothing_to_commit"), "{again}");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    assert_eq!(leftovers(case), Vec::<PathBuf>::new());
}

#[test]
fn the_owners_stopped_commit_waits_while_its_lock_cannot_be_read() {
    let mut case = Case::new();
    put(&case.project, "mine.txt", "mine\n");
    let old = head(&case);
    let (passed, _) = stopped_at(5, || commits(&case));
    assert_eq!(passed.last().expect("points"), "moved");
    let open = shut(&case.project.join(".git/index.lock"));
    case.caps = case.restarted();
    the_owners_commit_waits(&case, &old, open);
}

#[test]
fn the_owners_commit_waits_when_its_lock_cannot_be_read_at_its_end() {
    let case = Case::new();
    put(&case.project, "mine.txt", "mine\n");
    let (old, lock) = (head(&case), case.project.join(".git/index.lock"));
    let shuts = {
        let lock = lock.clone();
        move |point: &str| {
            if point == "moved" {
                drop(shut(&lock));
            }
        }
    };
    let refused = acting(shuts, || commits(&case)).expect_err("the lock is shut");
    assert!(refused.contains(UNSETTLED), "{refused}");
    the_owners_commit_waits(&case, &old, || {
        fs::set_permissions(lock, Permissions::from_mode(0o644)).expect("open");
    });
}

#[test]
fn a_list_that_cannot_be_read_holds_back_the_next_change() {
    for whole_folder in [true, false] {
        let mut stopped = stopped(false, "indexed");
        let folder = stopped.list.parent().expect("a folder").to_path_buf();
        let id = stopped.agent.id.clone();
        let shown = stopped.case.caps.diff(PLUGIN, id.clone(), 0);
        let tree = shown.expect("a diff").tree;
        let open = shut(if whole_folder { &folder } else { &stopped.list });
        fs::remove_file(stopped.case.project.join(".git/index.lock")).expect("taken away");
        stopped.case.caps = stopped.case.restarted();
        let half = on_disk(&stopped.case.project);
        assert!(stopped.case.caps.all_closed().is_none());
        let caps = &stopped.case.caps;
        let refused = caps.accept(PLUGIN, id, tree, "agent: work".into());
        let refused = format!("{refused:?}");
        assert!(refused.contains(UNSETTLED), "{whole_folder} {refused}");
        assert_eq!(on_disk(&stopped.case.project), half, "{whole_folder}");
        open();
    }
}

#[test]
fn a_lock_on_the_branch_that_cannot_be_read_is_removed_once_it_can() {
    let mut stopped = stopped(false, "ready");
    let new = stopped.named()["new"]
        .as_str()
        .expect("a commit")
        .to_owned();
    let lock = stopped.case.project.join(".git/refs/heads/main.lock");
    fs::write(&lock, format!("{new}\n")).expect("the lock git left");
    let open = shut(&lock);
    stopped.case.caps = stopped.case.restarted();
    assert!(stopped.list.exists());
    open();
    stopped.taken_back("the branch's lock");
    assert!(!lock.exists());
}

#[test]
fn a_copy_that_cannot_be_looked_at_is_neither_gone_nor_removed() {
    let (case, agent, copy) = every_kind();
    accept(&case, &agent).expect("accepted");
    let on = head(&case);
    let open = shut(copy.parent().expect("the folder of the copies"));
    let ((undone, removed), runs) = listing_runs(|| {
        let undone = undo(&case, &agent);
        (undone, case.caps.remove(PLUGIN, agent.id.clone()))
    });
    open();
    assert_eq!(runs.len(), 0, "no git starts for a copy nobody can look at");
    assert_eq!(undone, Err("agents_copy_unreadable".into()));
    assert!(format!("{removed:?}").contains("agents_copy_remove_failed"));
    assert_eq!(head(&case), on);
    assert!(copy.exists());
    undo(&case, &agent).expect("undone");
    accept(&case, &agent).expect("the copy is still the agent's");
}

#[test]
fn a_branch_git_cannot_read_is_not_taken_for_none() {
    let case = Case::new();
    let at = case.project.join(".git/HEAD");
    let on = head(&case);
    fs::write(&at, format!("{on}\n")).expect("on no branch");
    let none = case.caps.git(&case.project).current_branch();
    assert_eq!(none, Err("agents_head_detached"));
    fs::write(&at, "nothing git knows\n").expect("broken");
    let broken = case.caps.git(&case.project).current_branch();
    assert_eq!(broken, Err("agents_git_failed"));
}

/// Has the project's index refuse to be replaced. Output: what lets it be again.
fn blocked_index(git_folder: &Path) -> impl FnOnce() + use<> {
    let (index, away) = (git_folder.join("index"), git_folder.join("index-away"));
    fs::rename(&index, &away).expect("moved away");
    put(&index, "in the way", "");
    move || {
        fs::remove_dir_all(&index).expect("out of the way");
        fs::rename(away, index).expect("back");
    }
}

#[test]
fn an_index_that_cannot_be_put_in_place_is_at_the_next_try() {
    for undoing in [false, true] {
        for restarts in [false, true] {
            let mut stopped = stopped(undoing, "moved");
            let git_folder = stopped.case.project.join(".git");
            let done = on_disk(&stopped.case.project);
            let open = blocked_index(&git_folder);
            stopped.case.caps = stopped.case.restarted();
            let told = format!("undoing {undoing} restarts {restarts}");
            let refused = undo(&stopped.case, &stopped.agent);
            assert_eq!(refused, Err(UNSETTLED.into()), "{told}");
            assert!(stopped.list.exists(), "{told}");
            assert!(git_folder.join("index.lock").exists(), "{told}");
            open();
            if restarts {
                stopped.case.caps = stopped.case.restarted();
            } else {
                let mut held = stopped.case.caps.held();
                let root = stopped.case.project.clone();
                let settled = stopped.case.caps.settled(&mut held, Some(&root));
                settled.expect("settled");
            }
            assert_eq!(on_disk(&stopped.case.project), done, "{told}");
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new(), "{told}");
            stopped.staged_text_is_there(&told);
        }
    }
}

/// Runs a change whose index cannot be put in place once its branch has moved. Output: what
/// it gave and what lets the index be again.
fn run_blocked<T>(case: &Case, run: impl FnOnce() -> T) -> (T, Box<dyn FnOnce()>) {
    let git_folder = case.project.join(".git");
    let opens = Rc::new(RefCell::new(None::<Box<dyn FnOnce()>>));
    let blocks = {
        let opens = Rc::clone(&opens);
        move |point: &str| {
            if point == "moved" {
                opens.replace(Some(Box::new(blocked_index(&git_folder))));
            }
        }
    };
    let ran = acting(blocks, run);
    let open = opens.take().expect("the branch moved");
    (ran, open)
}

#[test]
fn an_accept_whose_index_cannot_be_put_in_place_says_so_and_ends_later() {
    let (case, agent, _) = every_kind();
    let (refused, open) = run_blocked(&case, || accept(&case, &agent));
    assert_eq!(refused, Err(UNSETTLED.into()));
    assert!(case.project.join(".git/index.lock").exists());
    open();
    undo(&case, &agent).expect("settled, then undone");
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn the_owners_commit_waits_when_its_index_cannot_be_put_in_place() {
    let case = Case::new();
    put(&case.project, "mine.txt", "mine\n");
    let old = head(&case);
    let (refused, open) = run_blocked(&case, || commits(&case));
    let refused = refused.expect_err("the index is in the way");
    assert!(refused.contains(UNSETTLED), "{refused}");
    the_owners_commit_waits(&case, &old, open);
}

#[test]
fn a_list_that_is_damaged_holds_back_the_next_change() {
    let mut stopped = stopped(false, "indexed");
    let text = fs::read(&stopped.list).expect("a list");
    fs::write(&stopped.list, &text[..text.len() / 2]).expect("cut");
    let id = stopped.agent.id.clone();
    stopped.case.caps = stopped.case.restarted();
    let half = on_disk(&stopped.case.project);
    let caps = &stopped.case.caps;
    assert!(caps.all_closed().is_none());
    let shown = caps.diff(PLUGIN, id.clone(), 0).expect("a diff").tree;
    let refused = caps.accept(PLUGIN, id, shown, "agent: work".into());
    let refused = format!("{refused:?}");
    assert!(refused.contains(UNSETTLED), "{refused}");
    assert_eq!(on_disk(&stopped.case.project), half);
    fs::write(&stopped.list, text).expect("whole again");
    stopped.taken_back("the list");
}

#[test]
fn a_moved_branch_that_cannot_be_read_is_not_one_that_stayed() {
    for undoing in [false, true] {
        for folder in [false, true] {
            let mut stopped = stopped(undoing, "moved");
            stopped.says(Some("Ready"));
            let project = stopped.case.project.clone();
            let (done, on) = (on_disk(&project), head(&stopped.case));
            let branch = project
                .join(".git")
                .join(git(&project, &["symbolic-ref", "HEAD"]));
            let shuts = if folder {
                branch.parent().expect("a folder")
            } else {
                &branch
            };
            let told = format!("undoing {undoing} folder {folder}");
            let open = shut(shuts);
            stopped.case.caps = stopped.case.restarted();
            open();
            assert_eq!(on_disk(&project), done, "{told}");
            assert!(stopped.list.exists(), "{told}");
            stopped.case.caps = stopped.case.restarted();
            assert_eq!(on_disk(&project), done, "{told}");
            assert_eq!(head(&stopped.case), on, "{told}");
            assert_eq!(leftovers(&stopped.case), Vec::<PathBuf>::new(), "{told}");
        }
    }
}

#[test]
fn a_change_whose_agents_record_cannot_be_read_is_saved_once_it_can() {
    let mut stopped = stopped(false, "moved");
    let records = stopped.case.caps.held().records.folder().to_owned();
    let open = shut(&records.join(format!("{}.json", stopped.agent.id)));
    stopped.case.caps = stopped.case.restarted();
    open();
    assert!(stopped.list.exists(), "the change's record is only there");
    stopped.case.caps = stopped.case.restarted();
    assert_eq!(undo(&stopped.case, &stopped.agent), Ok(()));
    assert_eq!(on_disk(&stopped.case.project), stopped.before);
}
