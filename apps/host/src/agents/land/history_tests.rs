use std::fs;
use std::path::{Path, PathBuf};

use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, LandingMode, Provide};

use super::putback_tests::{accept, finished, on_disk, put, undo};
use super::update_tests::{
    copy_state, each, lands_what_was_shown, own_step, owner_step, run, save, text, update,
};
use crate::agents::tests::{Case, PLUGIN, git};

const OLD: &str = "one\ntwo\nthree\n";
const NEW: &str = "ONE\ntwo\nthree\n";
const NEWER: &str = "ONE again\ntwo\nthree\n";

fn conflict() -> Result<(), String> {
    Err("agents_update_conflict".to_owned())
}

/// How far an agent took the merge of the owner's branch in which it put a line back.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PutBack {
    Committed,
    Uncommitted,
    /// The agent had no commit of its own, so its branch went to the owner's commit.
    NoOwnCommit,
}

const PUT_BACK: [PutBack; 3] = [
    PutBack::Committed,
    PutBack::Uncommitted,
    PutBack::NoOwnCommit,
];

/// A stopped agent, with a commit of its own when `own`. Output: the agent and its copy.
fn stopped(case: &Case, own: bool) -> (Agent, PathBuf) {
    let (agent, copy) = finished(case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    if own {
        own_step(&copy, "own.txt");
    }
    (agent, copy)
}

fn commit_all(copy: &Path, message: &str) {
    run(copy, &["add", "-A"]);
    run(copy, &["commit", "-qm", message]);
}

/// An agent that merged the owner's change of a line and put the line back.
fn put_back(case: &Case, how: PutBack) -> (Agent, PathBuf) {
    let (agent, copy) = stopped(case, how != PutBack::NoOwnCommit);
    let main = owner_step(case, "both.txt", NEW);
    run(&copy, &["merge", "-q", "--no-edit", &main]);
    assert_eq!(text(&copy, "both.txt"), NEW);
    put(&copy, "both.txt", OLD);
    if how == PutBack::Committed {
        commit_all(&copy, "put back");
    }
    put(&copy, "later.txt", "later\n");
    (agent, copy)
}

#[test]
fn a_line_the_agent_put_back_after_it_merged_the_branch_stays_so_after_an_update() {
    for how in PUT_BACK {
        each(|case, _, own_git, what| {
            let what = &format!("{what} {how:?}");
            let (agent, copy) = put_back(case, how);
            owner_step(case, "owner.txt", "theirs\n");
            update(case, &agent).expect(what);
            assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
            assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
            assert_eq!(text(&copy, "later.txt"), "later\n", "{what}");
            if !own_git {
                let held = run(&copy, &["show", "HEAD:both.txt"]);
                let wanted = if how == PutBack::Committed { OLD } else { NEW };
                assert_eq!(held, wanted.trim_end(), "{what}");
            }
            owner_step(case, "owner2.txt", "theirs\n");
            update(case, &agent).expect(what);
            assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
            lands_what_was_shown(case, &agent, &copy, what);
            assert_eq!(text(&case.project, "both.txt"), OLD, "{what}");
        });
    }
}

#[test]
fn a_line_the_agent_put_back_and_the_owner_changed_again_is_a_conflict() {
    for how in PUT_BACK {
        each(|case, _, _, what| {
            let what = &format!("{what} {how:?}");
            let (agent, copy) = put_back(case, how);
            owner_step(case, "both.txt", NEWER);
            let before = copy_state(&copy);
            assert_eq!(update(case, &agent), conflict(), "{what}");
            assert_eq!(copy_state(&copy), before, "{what}");
        });
    }
}

/// The agent merged the branch and has not committed the merge, so its history does not say yet
/// that it took the change in.
#[test]
fn a_line_put_back_in_a_merge_not_committed_yet_is_a_conflict() {
    each(|case, _, _, what| {
        let (agent, copy) = stopped(case, true);
        let main = owner_step(case, "both.txt", NEW);
        run(&copy, &["merge", "-q", "--no-commit", "--no-ff", &main]);
        owner_step(case, "owner.txt", "theirs\n");
        put(&copy, "both.txt", OLD);
        let before = copy_state(&copy);
        assert_eq!(update(case, &agent), conflict(), "{what}");
        assert_eq!(copy_state(&copy), before, "{what}");
        put(&copy, "both.txt", NEW);
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), NEW, "{what}");
        assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
    });
}

/// The agent merged on another branch than the one it was given.
#[test]
fn a_line_put_back_on_another_branch_of_the_copy_stays_so_after_an_update() {
    for args in [
        &["checkout", "-q", "--detach"][..],
        &["checkout", "-q", "-b", "mine"],
    ] {
        each(|case, _, _, what| {
            let what = &format!("{what} {args:?}");
            let (agent, copy) = stopped(case, true);
            run(&copy, args);
            let main = owner_step(case, "both.txt", NEW);
            run(&copy, &["merge", "-q", "--no-edit", &main]);
            put(&copy, "both.txt", OLD);
            commit_all(&copy, "put back");
            owner_step(case, "owner.txt", "theirs\n");
            update(case, &agent).expect(what);
            assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
            assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
        });
    }
}

/// The merge is on the agent's branch, while the copy is on one made before it.
#[test]
fn a_merge_on_a_branch_the_copy_is_not_on_settles_nothing() {
    each(|case, _, _, what| {
        let (agent, copy) = stopped(case, true);
        let before = run(&copy, &["rev-parse", "HEAD"]);
        let main = owner_step(case, "both.txt", NEW);
        run(&copy, &["merge", "-q", "--no-edit", &main]);
        run(&copy, &["checkout", "-q", "-b", "mine", &before]);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), NEW, "{what}");
        assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
    });
}

/// A branch with one change of `both.txt`, which the owner's branch takes in later. Output: its
/// commit.
fn side(case: &Case) -> String {
    git(&case.project, &["checkout", "-q", "-b", "side"]);
    let side = owner_step(case, "both.txt", NEW);
    git(&case.project, &["checkout", "-q", "main"]);
    side
}

fn owner_merges(case: &Case, commit: &str) {
    let merge = ["merge", "-q", "--no-ff", "--no-edit", commit];
    let named = ["-c", "user.name=Owner", "-c", "user.email=o@x.invalid"];
    git(&case.project, &[&named[..], &merge].concat());
}

#[test]
fn a_line_put_back_from_a_branch_the_owner_merged_later_stays_so_after_an_update() {
    each(|case, _, _, what| {
        let side = side(case);
        let (agent, copy) = stopped(case, true);
        run(&copy, &["merge", "-q", "--no-edit", &side]);
        put(&copy, "both.txt", OLD);
        commit_all(&copy, "put back");
        owner_merges(case, &side);
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        lands_what_was_shown(case, &agent, &copy, what);
    });
}

/// The agent and the owner each merged the same two branches, so no one commit is the newest
/// both hold.
#[test]
fn a_line_put_back_where_two_shared_commits_disagree_is_a_conflict() {
    for back in [false, true] {
        each(|case, _, _, what| {
            let what = &format!("{what} back {back}");
            let side = side(case);
            let (agent, copy) = stopped(case, true);
            let main = owner_step(case, "owner.txt", "theirs\n");
            run(&copy, &["merge", "-q", "--no-edit", &main]);
            run(&copy, &["merge", "-q", "--no-edit", &side]);
            if back {
                put(&copy, "both.txt", OLD);
                commit_all(&copy, "put back");
            }
            owner_merges(case, &side);
            owner_step(case, "owner2.txt", "theirs\n");
            let before = copy_state(&copy);
            if back {
                assert_eq!(update(case, &agent), conflict(), "{what}");
                assert_eq!(copy_state(&copy), before, "{what}");
                return;
            }
            update(case, &agent).expect(what);
            assert_eq!(text(&copy, "both.txt"), NEW, "{what}");
            assert_eq!(text(&copy, "owner2.txt"), "theirs\n", "{what}");
        });
    }
}

/// The owner replaces a commit an update brought in, and the agent merges the new one itself.
/// Output: the agent, its copy and the new commit.
fn replaced(case: &Case) -> (Agent, PathBuf, String) {
    let (agent, copy) = stopped(case, true);
    owner_step(case, "owner.txt", "first try\n");
    update(case, &agent).expect("updated");
    commit_all(&copy, "all");
    put(&case.project, "owner.txt", "second try\n");
    put(&case.project, "both.txt", NEW);
    git(&case.project, &["commit", "-qa", "--amend", "-m", "again"]);
    let main = git(&case.project, &["rev-parse", "HEAD"]);
    let theirs = ["merge", "-q", "--no-edit", "-X", "theirs", &main];
    run(&copy, &theirs);
    assert_eq!(text(&copy, "owner.txt"), "second try\n");
    (agent, copy, main)
}

#[test]
fn a_line_put_back_from_a_branch_that_was_replaced_is_a_conflict_until_all_of_it_is_merged() {
    each(|case, _, _, what| {
        let (agent, copy, _) = replaced(case);
        put(&copy, "both.txt", OLD);
        commit_all(&copy, "put back");
        let main = owner_step(case, "owner2.txt", "theirs\n");
        let before = copy_state(&copy);
        assert_eq!(update(case, &agent), conflict(), "{what}");
        assert_eq!(copy_state(&copy), before, "{what}");
        run(&copy, &["merge", "-q", "--no-edit", &main]);
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        assert_eq!(text(&copy, "owner2.txt"), "theirs\n", "{what}");
    });
}

#[test]
fn a_replaced_branch_the_agent_merged_and_left_as_it_is_updates() {
    each(|case, _, _, what| {
        let (agent, copy, _) = replaced(case);
        owner_step(case, "owner2.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), NEW, "{what}");
        assert_eq!(text(&copy, "owner.txt"), "second try\n", "{what}");
        assert_eq!(text(&copy, "owner2.txt"), "theirs\n", "{what}");
    });
}

/// The owner sets the branch back to where it was, or to a commit an earlier update brought in.
#[test]
fn an_update_to_an_older_commit_takes_what_came_after_it_out_again() {
    each(|case, _, _, what| {
        let (agent, copy) = stopped(case, true);
        let started = git(&case.project, &["rev-parse", "HEAD"]);
        let first = owner_step(case, "owner.txt", "first try\n");
        update(case, &agent).expect(what);
        git(&case.project, &["reset", "-q", "--hard", &started]);
        owner_step(case, "owner.txt", "second try\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "owner.txt"), "second try\n", "{what}");
        git(&case.project, &["reset", "-q", "--hard", &first]);
        owner_step(case, "owner2.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "owner.txt"), "first try\n", "{what}");
        git(&case.project, &["reset", "-q", "--hard", &started]);
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "owner.txt"), "", "{what}");
        assert_eq!(text(&copy, "owner2.txt"), "", "{what}");
        assert_eq!(text(&copy, "own.txt"), "mine\n", "{what}");
    });
}

/// The project was fetched without its older commits, which the agent's own git is told where it
/// has a git folder of its own.
#[test]
fn a_line_put_back_in_a_project_whose_history_is_cut_short_stays_so_after_an_update() {
    each(|case, _, own_git, what| {
        let head = git(&case.project, &["rev-parse", "HEAD"]);
        let first = git(&case.project, &["rev-parse", "HEAD~1"]);
        put(&case.project, ".git/shallow", &format!("{head}\n"));
        let objects = case.project.join(".git/objects");
        fs::remove_file(objects.join(&first[..2]).join(&first[2..])).expect("not fetched");
        let (agent, copy) = stopped(case, true);
        if own_git {
            put(&copy, ".git/shallow", &format!("{head}\n"));
        }
        let main = owner_step(case, "both.txt", NEW);
        run(&copy, &["merge", "-q", "--no-edit", &main]);
        put(&copy, "both.txt", OLD);
        commit_all(&copy, "put back");
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        lands_what_was_shown(case, &agent, &copy, what);
    });
}

/// Everything of a project a refused accept must leave: its files, its refs and what git says.
fn project_state(case: &Case) -> (String, String, String) {
    (
        format!("{:?}", on_disk(&case.project)),
        git(&case.project, &["for-each-ref", "refs/heads"]),
        git(&case.project, &["status", "--porcelain"]),
    )
}

/// The diff of the agent does not show the line, since it is as it was where the agent started.
#[test]
fn a_line_the_agent_put_back_is_a_conflict_to_accept_until_the_update() {
    for (how, later) in PUT_BACK.into_iter().zip([true, false, true]) {
        each(|case, _, _, what| {
            let what = &format!("{what} {how:?} later {later}");
            let (agent, copy) = put_back(case, how);
            if later {
                owner_step(case, "owner.txt", "theirs\n");
            }
            let before = (project_state(case), copy_state(&copy));
            let conflicts = Err("agents_accept_conflict".to_owned());
            assert_eq!(accept(case, &agent), conflicts, "{what}");
            assert_eq!((project_state(case), copy_state(&copy)), before, "{what}");
            update(case, &agent).expect(what);
            assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
            lands_what_was_shown(case, &agent, &copy, what);
            assert_eq!(text(&case.project, "both.txt"), OLD, "{what}");
        });
    }
}

#[test]
fn an_undone_accept_leaves_the_line_the_agent_put_back_to_the_next_update() {
    each(|case, _, _, what| {
        let (agent, copy) = put_back(case, PutBack::Committed);
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        let before = project_state(case);
        let files = on_disk(&copy);
        accept(case, &agent).expect(what);
        undo(case, &agent).expect(what);
        assert_eq!(project_state(case), before, "{what}");
        assert_eq!(on_disk(&copy), files, "{what}");
        owner_step(case, "owner2.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        assert_eq!(text(&copy, "owner2.txt"), "theirs\n", "{what}");
        lands_what_was_shown(case, &agent, &copy, what);
    });
}

/// The copy is removed once the work landed, so the undo and the restore make it again.
#[test]
fn a_copy_made_again_after_an_undone_accept_keeps_what_the_agent_put_back() {
    each(|case, _, _, what| {
        let once = CleanupSettings {
            mode: CleanupMode::OnceLanded,
            days: 7,
        };
        case.caps.save_cleanup(PLUGIN, once).expect("saved");
        let (agent, copy) = stopped(case, true);
        let main = owner_step(case, "both.txt", NEW);
        run(&copy, &["merge", "-q", "--no-edit", &main]);
        accept(case, &agent).expect(what);
        assert!(!copy.exists(), "{what}");
        undo(case, &agent).expect(what);
        case.caps.restore(PLUGIN, agent.id.clone()).expect(what);
        put(&copy, "both.txt", OLD);
        owner_step(case, "owner.txt", "theirs\n");
        update(case, &agent).expect(what);
        assert_eq!(text(&copy, "both.txt"), OLD, "{what}");
        assert_eq!(text(&copy, "owner.txt"), "theirs\n", "{what}");
        assert_eq!(text(&copy, "own.txt"), "mine\n", "{what}");
    });
}

/// The agent's own branch goes to the commit an update brought in, with no commit of its own over
/// it, and the owner then replaces that commit.
#[test]
fn a_commit_the_owner_replaced_does_not_come_back_with_an_agent_that_moved_to_it() {
    each(|case, mode, own_git, what| {
        let (agent, copy) = stopped(case, false);
        let first = owner_step(case, "owner.txt", "first try\n");
        update(case, &agent).expect(what);
        run(&copy, &["reset", "-q", &first]);
        put(&case.project, "owner.txt", "second try\n");
        git(&case.project, &["commit", "-qa", "--amend", "-m", "again"]);
        update(case, &agent).expect(what);
        own_step(&copy, "own.txt");
        assert_eq!(text(&copy, "owner.txt"), "second try\n", "{what}");
        if mode == LandingMode::Merge && own_git {
            let shared = Err("agents_merge_needs_shared_history".to_owned());
            assert_eq!(accept(case, &agent), shared, "{what}");
            save(case, None, LandingMode::Squash);
        }
        lands_what_was_shown(case, &agent, &copy, what);
        let history = git(&case.project, &["rev-list", "HEAD"]);
        assert!(!history.contains(&first), "{what}");
    });
}
