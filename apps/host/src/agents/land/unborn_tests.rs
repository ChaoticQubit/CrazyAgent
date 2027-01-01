use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::AgentCaps;
use super::large::tests::{NOT_KEPT, UNREAD, code, read, unkept};
use super::putback_tests::{accept, commit, on_disk, put};
use super::settle_tests::activity;
use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};

/// Longer than the git runs of one read take on a busy machine.
const BUSY: Duration = Duration::from_secs(60);

/// Names a repository may be at in a copy, with what else a path may hold.
const PLACES: [&str; 3] = ["inner", "deep/er/in  ner", "li\nne"];

/// What the owner reads of the one repository of the project's own folder.
const ONE: &str = "The accepted changes for \"fix the thing\" have the files in old/, but not the Git \
                   repository there, nor any commits in it. The agent's copy was kept for it.";

/// A case with a stopped agent whose copy has new files, the project one it ignores a folder of.
pub(super) fn stopped() -> (Case, Agent, PathBuf) {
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

/// Commits everything in a repository.
fn born(at: &Path) {
    git(at, &["config", "user.name", "a"]);
    git(at, &["config", "user.email", "a@b"]);
    git(at, &["add", "-A"]);
    git(at, &["commit", "-qm", "own"]);
}

/// The files the owner is shown as changed, those of the fake agent left out.
pub(super) fn names(case: &Case, agent: &Agent) -> Vec<String> {
    let list = case.caps.changes(PLUGIN, agent.id.clone(), 0);
    let files = list.expect("a list").files.into_iter();
    files
        .map(|file| file.path)
        .filter(|path| !["added.txt", "kept.txt", "task.json"].contains(&&path[..]))
        .collect()
}

/// Starts the host again, which then knows of no look.
pub(super) fn restart(case: &mut Case) {
    case.caps = case.restarted();
    case.caps.git_limits.copy_within = BUSY;
}

/// Does something to a copy before or after its first look. Output: the tree of the look after it,
/// which one of a host that started again gives too.
fn shown_with(case: &mut Case, agent: &Agent, looked: bool, act: impl FnOnce()) -> String {
    if looked {
        shown(case, agent);
    }
    act();
    let tree = shown(case, agent);
    assert_eq!(shown(case, agent), tree, "{looked}");
    restart(case);
    assert_eq!(shown(case, agent), tree, "{looked}");
    tree
}

#[test]
fn the_files_of_a_repository_without_a_commit_are_shown_and_accepted_and_it_is_named() {
    for looked in [false, true] {
        let (mut case, agent, copy) = stopped();
        PLACES
            .iter()
            .for_each(|at| put(&copy, &format!("{at}/src/a.txt"), "a\n"));
        shown_with(&mut case, &agent, looked, || {
            PLACES.iter().for_each(|at| unborn(&copy.join(at)));
            put(&copy, "inner/later.txt", "later\n");
        });
        let files = [
            "deep/er/in  ner/src/a.txt",
            "inner/later.txt",
            "inner/src/a.txt",
            "li\nne/src/a.txt",
            "new.txt",
            "zoo.txt",
        ];
        assert_eq!(names(&case, &agent), files, "{looked}");
        accept(&case, &agent).expect("accepted");
        assert_eq!(read(&case.project.join("inner/later.txt")), "later\n");
        assert_eq!(read(&case.project.join("li\nne/src/a.txt")), "a\n");
        assert!(!case.project.join("inner/.git").exists());
        assert!(copy.join("inner/.git/HEAD").exists(), "the copy stays");
        let rows = activity(&case);
        let (_, text) = rows
            .iter()
            .find(|(kind, _)| kind == "files_kept")
            .expect("a row that says what was not taken");
        assert!(
            text.contains("deep/er/in ner/") && text.contains("inner/"),
            "{text}"
        );
    }
}

#[test]
fn a_repository_without_a_commit_is_named_by_a_discard_and_its_files_come_back() {
    for looked in [false, true] {
        let (mut case, agent, copy) = stopped();
        put(&copy, "inner/a.txt", "a\n");
        let tree = shown_with(&mut case, &agent, looked, || unborn(&copy.join("inner")));
        let id = || agent.id.clone();
        let pressed = case.caps.discard(PLUGIN, id(), tree.clone());
        assert_eq!(code(pressed), NOT_KEPT, "{looked}");
        let files = unkept(&case, &agent);
        let line = "inner/ (a Git repository of its own, with its commits and files)";
        assert_eq!(files, [line], "{looked}");
        let done = case.caps.discard_without(PLUGIN, id(), tree.clone(), files);
        done.expect("discarded");
        case.caps.restore(PLUGIN, id()).expect("restored");
        assert_eq!(read(&copy.join("inner/a.txt")), "a\n");
        assert_eq!(shown(&case, &agent), tree, "{looked}");
    }
}

#[test]
fn empty_nested_and_ignored_repositories_without_a_commit_keep_nothing_else_back() {
    for looked in [false, true] {
        let (mut case, agent, copy) = stopped();
        put(&copy, "outer/a.txt", "a\n");
        put(&copy, "outer/deep/in/b.txt", "b\n");
        put(&copy, "made/c.txt", "c\n");
        shown_with(&mut case, &agent, looked, || {
            for at in ["empty", "outer", "outer/deep/in", "made", "zz/empty"] {
                unborn(&copy.join(at));
            }
        });
        let files = ["new.txt", "outer/a.txt", "outer/deep/in/b.txt", "zoo.txt"];
        assert_eq!(names(&case, &agent), files, "{looked}");
        accept(&case, &agent).expect("accepted");
        let landed = on_disk(&case.project);
        assert!(landed.contains_key(Path::new("outer/deep/in/b.txt")));
        assert!(!landed.contains_key(Path::new("empty")));
        let rows = activity(&case);
        let named = rows.iter().find(|(kind, _)| kind == "files_kept");
        let (_, text) = named.expect("a row that says what was not taken");
        let words = "have the files in empty/ and outer/ and 2 more folders, but not the Git \
                     repositories there, nor any commits in them. The agent's copy was kept for them.";
        assert!(text.contains(words), "{text}");
    }
}

/// Git names a repository in one that holds nothing else only while it looks into the one around it.
#[test]
fn repositories_without_a_commit_that_hold_only_one_another_are_shown_and_accepted() {
    for looked in [false, true] {
        let (mut case, agent, copy) = stopped();
        put(&copy, "outer/pkg/a.txt", "a\n");
        put(&copy, "top/one/two/b.txt", "b\n");
        shown_with(&mut case, &agent, looked, || {
            for at in ["outer", "outer/pkg", "top", "top/one", "top/one/two"] {
                unborn(&copy.join(at));
            }
        });
        let files = ["new.txt", "outer/pkg/a.txt", "top/one/two/b.txt", "zoo.txt"];
        assert_eq!(names(&case, &agent), files, "{looked}");
        accept(&case, &agent).expect("accepted");
        assert_eq!(read(&case.project.join("outer/pkg/a.txt")), "a\n");
        assert_eq!(read(&case.project.join("top/one/two/b.txt")), "b\n");
        let rows = activity(&case);
        let named = rows.iter().find(|(kind, _)| kind == "files_kept");
        let (_, text) = named.expect("a row that says what was not taken");
        assert!(text.contains("outer/ and outer/pkg/ and 3 more"), "{text}");
    }
}

#[test]
fn a_repository_with_a_commit_in_ones_without_is_a_link() {
    for looked in [false, true] {
        let (mut case, agent, copy) = stopped();
        for at in ["outer/own", "top/mid/own"] {
            put(&copy, &format!("{at}/a.txt"), "a\n");
            unborn(&copy.join(at));
            born(&copy.join(at));
        }
        put(&copy, "outer/pkg/b.txt", "b\n");
        shown_with(&mut case, &agent, looked, || {
            for at in ["outer", "outer/pkg", "top", "top/mid"] {
                unborn(&copy.join(at));
            }
        });
        let files = [
            "new.txt",
            "outer/own",
            "outer/pkg/b.txt",
            "top/mid/own",
            "zoo.txt",
        ];
        assert_eq!(names(&case, &agent), files, "{looked}");
    }
}

#[test]
fn a_repository_that_gets_its_first_commit_is_a_link_to_the_next_look() {
    for again in [false, true] {
        let (mut case, agent, copy) = stopped();
        put(&copy, "inner/a.txt", "a\n");
        unborn(&copy.join("inner"));
        shown(&case, &agent);
        assert!(names(&case, &agent).contains(&"inner/a.txt".to_owned()));
        born(&copy.join("inner"));
        if again {
            restart(&mut case);
        }
        shown(&case, &agent);
        assert_eq!(names(&case, &agent), ["inner", "new.txt", "zoo.txt"]);
        let refused = accept(&case, &agent).expect_err("not taken");
        assert_eq!(refused, "agents_accept_leaves_files", "{again}");
        fs::remove_dir_all(copy.join("inner/.git")).expect("gone");
        accept(&case, &agent).expect("accepted");
        assert_eq!(read(&case.project.join("inner/a.txt")), "a\n");
    }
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

/// The rows of a sparse checkout, which takes the files git tracks outside its patterns off the disk
/// and leaves the others.
#[test]
fn a_copy_with_a_sparse_checkout_is_shown_and_accepted_whole() {
    for looked in [false, true] {
        for words in [&["--cone", "old"][..], &["--no-cone", "/new.txt"]] {
            let (mut case, agent, copy) = stopped();
            shown_with(&mut case, &agent, looked, || {
                git(&copy, &[&["sparse-checkout", "set"], words].concat());
                put(&copy, "out/side.txt", "side\n");
            });
            let files = ["new.txt", "out/side.txt", "zoo.txt"];
            assert_eq!(names(&case, &agent), files, "{looked} {words:?}");
            accept(&case, &agent).expect("accepted");
            for (name, text) in [("out/side.txt", "side\n"), ("old/o.txt", "old\n")] {
                assert_eq!(read(&case.project.join(name)), text, "{words:?}");
            }
        }
    }
}

#[test]
fn a_copy_with_a_sparse_checkout_is_discarded_and_restored() {
    let (mut case, agent, copy) = stopped();
    let tree = shown_with(&mut case, &agent, false, || {
        git(&copy, &["sparse-checkout", "set", "--no-cone", "/new.txt"]);
    });
    let id = || agent.id.clone();
    let done = case.caps.discard(PLUGIN, id(), tree.clone());
    done.expect("discarded");
    case.caps.restore(PLUGIN, id()).expect("restored");
    assert_eq!(read(&copy.join("zoo.txt")), "zoo\n");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_repository_in_a_folder_the_agent_emptied_is_named_by_an_accept() {
    let (case, agent, copy) = stopped();
    fs::remove_file(copy.join("old/o.txt")).expect("removed");
    unborn(&copy.join("old"));
    accept(&case, &agent).expect("accepted");
    assert!(!case.project.join("old").exists());
    let rows = activity(&case);
    let named = rows
        .iter()
        .any(|(kind, text)| kind == "files_kept" && text.contains(ONE));
    assert!(named, "{rows:?}");
}

/// An index of a sparse checkout may name a folder and not the files in it.
#[test]
fn a_sparse_index_keeps_no_repository_from_being_named() {
    let (case, agent, copy) = stopped();
    let set = ["sparse-checkout", "set", "--cone", "--sparse-index", "made"];
    git(&copy, &set);
    put(&copy, "inner/a.txt", "a\n");
    unborn(&copy.join("inner"));
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project.join("old/o.txt")), "old\n");
    assert_eq!(read(&case.project.join("inner/a.txt")), "a\n");
    let rows = activity(&case);
    let named = rows
        .iter()
        .any(|(kind, text)| kind == "files_kept" && text.contains("inner/"));
    assert!(named, "{rows:?}");
}

/// A link the last look took is the files of its folder once the repository there is made anew
/// without a commit, or is gone.
#[test]
fn a_repository_that_loses_its_commits_is_its_files_to_the_next_look() {
    for made_anew in [true, false] {
        let (mut case, agent, copy) = stopped();
        let inner = copy.join("inner");
        put(&copy, "inner/a.txt", "a\n");
        unborn(&inner);
        born(&inner);
        shown(&case, &agent);
        assert_eq!(names(&case, &agent), ["inner", "new.txt", "zoo.txt"]);
        fs::remove_dir_all(inner.join(".git")).expect("gone");
        if made_anew {
            unborn(&inner);
        }
        let tree = shown(&case, &agent);
        let files = ["inner/a.txt", "new.txt", "zoo.txt"];
        assert_eq!(names(&case, &agent), files, "{made_anew}");
        restart(&mut case);
        assert_eq!(shown(&case, &agent), tree, "{made_anew}");
        accept(&case, &agent).expect("accepted");
        assert_eq!(read(&case.project.join("inner/a.txt")), "a\n");
    }
}

fn rights(at: &Path, mode: u32) {
    fs::set_permissions(at, fs::Permissions::from_mode(mode)).expect("rights");
}

/// The host names a file in the folder of such a repository to git, which drops it again but where it
/// cannot look into the folder.
#[test]
fn no_file_of_the_host_stays_in_a_look_at_a_folder_that_is_closed_meanwhile() {
    const NAMED: &str = "inner/.crazyagent-no-file";
    for real in [false, true] {
        let (case, agent, copy) = stopped();
        put(&copy, "inner/a.txt", "a\n");
        if real {
            put(&copy, NAMED, "real\n");
        }
        unborn(&copy.join("inner"));
        let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
        let look = || AgentCaps::staged_copy(&case.caps.git(&record.root), &record);
        let inner = copy.join("inner");
        let closes = move |point: &str| {
            if point == "repository named" {
                rights(&inner, 0o000);
            }
        };
        let read = acting(closes, look);
        rights(&copy.join("inner"), 0o755);
        assert_eq!(read, Err(UNREAD), "{real}");
        for _ in 0..2 {
            let tree = look().expect("a tree");
            let held = git(&case.project, &["ls-tree", "-r", "--name-only", &tree]);
            assert!(held.lines().any(|name| name == "inner/a.txt"), "{real}");
            assert_eq!(held.lines().any(|name| name == NAMED), real);
            if real {
                let text = git(
                    &case.project,
                    &["cat-file", "-p", &format!("{tree}:{NAMED}")],
                );
                assert_eq!(text, "real");
            }
        }
    }
}

/// Git names a repository without a commit only once it looks into the one around it, so each takes
/// it more runs.
#[test]
fn repositories_without_a_commit_in_one_another_are_looked_into_only_so_deep() {
    for (deep, is_read) in [(8, true), (9, false)] {
        for each in [true, false] {
            let (case, agent, copy) = stopped();
            let mut at = "in".to_owned();
            for level in 1..=deep {
                unborn(&copy.join(&at));
                if each || level == deep {
                    put(&copy, &format!("{at}/a.txt"), "a\n");
                }
                at.push_str("/in");
            }
            let looked = case.caps.diff(PLUGIN, agent.id.clone(), 0);
            if is_read {
                looked.expect("a look");
                let files = if each { deep } else { 1 };
                assert_eq!(names(&case, &agent).len(), files + 2, "{each}");
            } else {
                assert_eq!(code(looked), UNREAD, "{each}");
                let (id, any) = (agent.id.clone(), "1".repeat(40));
                let pressed = case.caps.accept(PLUGIN, id, any, "agent: work".into());
                assert_eq!(code(pressed), UNREAD, "{each}");
            }
        }
    }
}

/// Git takes more blanks in a `HEAD` than it writes.
#[test]
fn a_first_commit_is_seen_whatever_blanks_the_head_has() {
    let (case, agent, copy) = stopped();
    put(&copy, "inner/a.txt", "a\n");
    unborn(&copy.join("inner"));
    shown(&case, &agent);
    born(&copy.join("inner"));
    let head = read(&copy.join("inner/.git/HEAD"));
    put(&copy, "inner/.git/HEAD", &head.replace("ref: ", "ref:  "));
    shown(&case, &agent);
    assert_eq!(names(&case, &agent), ["inner", "new.txt", "zoo.txt"]);
}
