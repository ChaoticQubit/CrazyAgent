//! What a press moves or writes, however much of it there is, while the calls of other agents go
//! on: how little of it they wait for, and how it ends when it is cut, when the host stops in the
//! middle of it and when somebody else writes there meanwhile.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::large::tests::{NOT_KEPT, changed, code, read, unkept};
use super::putback_tests::{Thing, finished, on_disk, put};
use super::removal::hold_tests::{LEVELS, few, few_or_none};
use super::removal::tests::{in_the_midst, killed_at};
use super::settle::{INDEX_LEFT, UNSETTLED, of_time};
use super::settle_tests::{activity, leftovers};
use super::steps::{acting, late_at_check, later, now};
#[cfg(target_os = "macos")]
use super::{
    removal::tests::own_git,
    steps::{Calls, while_others_wait},
};
use crate::agents::tests::{Case, PLUGIN, shown};

const MOVED: &str = "agents_changes_moved";
const TOOK_LONG: &str = "agents_change_took_long";

/// What a discard says when the time to keep the ignored files was over.
const LATE: &str = "Every file Git ignores (there was no time to keep all of them)";

/// How many chains of folders with a file at their end these rows make.
const CHAINS: usize = 20;

/// Time enough for a look or a move on a busy computer.
const LONG: Duration = Duration::from_secs(120);

/// Acts at the first time a press passes a point.
fn once(at: &'static str, act: impl FnOnce() + 'static) -> impl FnMut(&str) + 'static {
    let mut act = Some(act);
    move |point: &str| {
        if point == at
            && let Some(act) = act.take()
        {
            act();
        }
    }
}

/// The path of a file at the end of a chain of folders.
fn far_down(top: &str, name: &str) -> String {
    format!("{top}/{}/{name}", vec!["d"; LEVELS].join("/"))
}

/// A stopped agent with an ignored file at the end of each of many chains of folders, the tree of
/// its changes, its copy and what that holds.
fn ignored_far_down() -> (Case, Agent, String, PathBuf, BTreeMap<PathBuf, Thing>) {
    let (mut case, agent, _, copy) = changed();
    case.caps.git_limits.copy_within = LONG;
    put(&copy, ".gitignore", "/.env\n/logs/\n");
    for at in 0..CHAINS {
        put(
            &copy,
            &far_down(&format!("logs/{at}"), "one.log"),
            "a log\n",
        );
    }
    let tree = shown(&case, &agent);
    let had = on_disk(&copy);
    (case, agent, tree, copy, had)
}

fn discard(case: &Case, agent: &Agent, tree: &str) -> Result<(), sdk::Refusal> {
    case.caps.discard(PLUGIN, agent.id.clone(), tree.to_owned())
}

fn restore(case: &Case, agent: &Agent) {
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
}

#[test]
fn ignored_files_far_down_do_not_make_other_agents_wait() {
    let (mut case, agent, tree, copy, had) = ignored_far_down();
    let large = fs::File::create(copy.join("logs/large.log")).expect("made");
    large.set_len(65 << 20).expect("sized");
    let refused = few("refused", || discard(&case, &agent, &tree));
    assert_eq!(code(refused), NOT_KEPT);
    let files = unkept(&case, &agent);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].starts_with("logs/large.log ("), "{files:?}");
    let (id, shown) = (agent.id.clone(), tree.clone());
    let done = few("without", || {
        case.caps.discard_without(PLUGIN, id, shown, files)
    });
    done.expect("the owner read that the large file is lost");
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    few("discard", || discard(&case, &agent, &tree)).expect("discarded");
    few_or_none("restore", || restore(&case, &agent));
    assert_eq!(on_disk(&copy), had);
    killed_at("ignored file out", || discard(&case, &agent, &tree));
    assert_ne!(on_disk(&copy), had, "one is out");
    (case.caps, _) = few_or_none("start", || case.restarted());
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn a_discard_whose_time_is_over_keeps_every_ignored_file_in_the_copy_and_says_so() {
    let (mut case, agent, tree, copy, had) = ignored_far_down();
    case.caps.git_limits.copy_within = LONG;
    let cut = || once("ignored file out", || later(LONG));
    let refused = acting(cut(), || discard(&case, &agent, &tree));
    assert_eq!(code(refused), NOT_KEPT);
    assert_eq!(unkept(&case, &agent), [LATE]);
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    let (id, files) = (agent.id.clone(), vec![LATE.to_owned()]);
    let done = acting(cut(), || {
        case.caps.discard_without(PLUGIN, id, tree.clone(), files)
    });
    done.expect("the owner read that some may be lost");
    case.caps.git_limits.copy_within = LONG;
    restore(&case, &agent);
    let logs = |at: &usize| {
        copy.join(far_down(&format!("logs/{at}"), "one.log"))
            .exists()
    };
    let kept = (0..CHAINS).filter(logs).count() + usize::from(copy.join(".env").exists());
    assert_eq!(kept, 1, "what was out in time is kept");
}

#[test]
fn a_discard_whose_check_after_the_moves_is_not_done_in_time_says_so_and_keeps_every_file() {
    for late in [1, 2] {
        let (mut case, agent, tree, copy, had) = ignored_far_down();
        let usual = case.caps.git_limits.copy_within;
        case.caps.git_limits.copy_within = LONG;
        late_at_check(late, LONG);
        let refused = discard(&case, &agent, &tree);
        assert_eq!(code(refused), TOOK_LONG, "{late}");
        assert_eq!(on_disk(&copy), had, "{late}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{late}");
        case.caps.git_limits.copy_within = usual;
        discard(&case, &agent, &tree).expect("discarded");
    }
}

#[test]
fn a_file_written_while_the_ignored_files_are_moved_keeps_the_copy() {
    for late in ["late.txt", "logs/late.log", ".env"] {
        let (case, agent, tree, copy, _) = ignored_far_down();
        let at = copy.clone();
        let act = once("ignored files out", move || put(&at, late, "late\n"));
        let refused = acting(act, || discard(&case, &agent, &tree));
        assert_eq!(code(refused), MOVED, "{late}");
        assert_eq!(read(&copy.join(late)), "late\n");
        let aside = format!(".git/crazyagent-ignored-{}", agent.id);
        let told = activity(&case)
            .iter()
            .any(|(kind, text)| kind == "files_left" && text.contains(&aside));
        assert_eq!(told, late == ".env", "{late}");
        if told {
            let older = case.project.join(aside).join("1/.env");
            assert_eq!(read(&older), "KEY=mine\n", "the one that was there");
        }
        let logs = copy.join(far_down("logs/0", "one.log"));
        assert_eq!(read(&logs), "a log\n", "{late}");
        let tree = shown(&case, &agent);
        discard(&case, &agent, &tree).expect("discarded");
    }
}

#[test]
fn a_restore_whose_time_is_over_leaves_the_rest_aside_for_the_next_start() {
    let (mut case, agent, tree, copy, had) = ignored_far_down();
    case.caps.git_limits.back_within = LONG;
    discard(&case, &agent, &tree).expect("discarded");
    let cut = once("ignored file back", || later(LONG));
    acting(cut, || restore(&case, &agent));
    assert_ne!(on_disk(&copy), had);
    let aside = format!(".git/crazyagent-ignored-{}", agent.id);
    let rows = activity(&case);
    let told = |(kind, text): &(String, String)| kind == "files_left" && text.contains(&aside);
    assert!(rows.iter().any(told), "{rows:?}");
    let next = |(_, text): &(String, String)| text.contains("tries again when it next starts");
    assert!(rows.iter().any(next), "{rows:?}");
    case.caps = case.restarted();
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn a_start_stopped_while_it_puts_ignored_files_back_is_finished_by_the_next() {
    let (mut case, agent, tree, copy, had) = ignored_far_down();
    killed_at("ignored files out", || discard(&case, &agent, &tree));
    killed_at("ignored file back", || drop(case.restarted()));
    assert_ne!(on_disk(&copy), had);
    case.caps = case.restarted();
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn files_in_folders_deeper_than_are_kept_open_are_kept_too() {
    let (mut case, agent, _, copy) = changed();
    case.caps.git_limits.copy_within = LONG;
    put(&copy, ".gitignore", "/.env\n/logs/\n");
    let deep = |top: &str| format!("{top}/{}", vec!["d"; 150].join("/"));
    for name in ["logs/a", "logs/b"] {
        let deep = deep(name);
        put(&copy, &format!("{deep}/one.log"), "deep\n");
        put(&copy, &format!("{name}/d/two.log"), "near\n");
    }
    let had = on_disk(&copy);
    let tree = shown(&case, &agent);
    discard(&case, &agent, &tree).expect("discarded");
    assert!(!copy.exists());
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

/// An agent whose changed and new files are each at the end of a chain of folders, the tree of
/// its changes, its copy and what the project holds.
fn changed_far_down() -> (Case, Agent, String, PathBuf, BTreeMap<PathBuf, Thing>) {
    let (mut case, agent, _, copy) = changed();
    case.caps.git_limits.copy_within = LONG;
    for at in 0..CHAINS {
        put(&copy, &far_down(&format!("src/{at}"), "one.txt"), "new\n");
    }
    let tree = shown(&case, &agent);
    let had = on_disk(&case.project);
    (case, agent, tree, copy, had)
}

fn accept(case: &Case, agent: &Agent, tree: &str) -> Result<(), sdk::Refusal> {
    let (id, tree) = (agent.id.clone(), tree.to_owned());
    let done = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
    done.map(drop)
}

fn undo(case: &Case, agent: &Agent) -> Result<(), sdk::Refusal> {
    case.caps.undo(PLUGIN, agent.id.clone())
}

#[test]
fn files_far_down_do_not_make_other_agents_wait_for_an_accept_an_undo_or_a_restore() {
    let (mut case, agent, tree, copy, had) = changed_far_down();
    let changes = on_disk(&copy);
    let (done, _) = few_or_none("accept", || accept(&case, &agent, &tree));
    done.expect("accepted");
    let after = on_disk(&case.project);
    assert_ne!(after, had);
    let (done, _) = few_or_none("undo", || undo(&case, &agent));
    done.expect("undone");
    assert_eq!(on_disk(&case.project), had);
    discard(&case, &agent, &tree).expect("discarded");
    few_or_none("restore", || restore(&case, &agent));
    assert_eq!(on_disk(&copy), changes);
    for (stop, now) in [("placed", &had), ("moved", &after)] {
        let tree = shown(&case, &agent);
        killed_at(stop, || accept(&case, &agent, &tree));
        (case.caps, _) = few_or_none(stop, || case.restarted());
        assert_eq!(on_disk(&case.project), *now, "{stop}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{stop}");
    }
}

#[test]
fn a_change_of_the_project_whose_time_is_over_is_taken_back() {
    let (mut case, agent, tree, _, had) = changed_far_down();
    let usual = case.caps.git_limits.change_within;
    let cut = || once("placed", || later(LONG));
    case.caps.git_limits.change_within = LONG;
    let refused = acting(cut(), || accept(&case, &agent, &tree));
    assert_eq!(code(refused), TOOK_LONG);
    assert_eq!(on_disk(&case.project), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    case.caps.git_limits.change_within = usual;
    accept(&case, &agent, &tree).expect("accepted");
    let after = on_disk(&case.project);
    case.caps.git_limits.change_within = LONG;
    let gone = once("aside", || later(LONG));
    let refused = acting(gone, || undo(&case, &agent));
    assert_eq!(code(refused), TOOK_LONG);
    assert_eq!(on_disk(&case.project), after);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    case.caps.git_limits.change_within = usual;
    undo(&case, &agent).expect("undone");
    assert_eq!(on_disk(&case.project), had);
}

#[test]
fn a_failure_that_says_what_is_left_to_settle_is_not_told_as_one_of_time() {
    let case = Case::new();
    let git = case.caps.git(&case.project).until(now());
    for code in [UNSETTLED, INDEX_LEFT] {
        assert_eq!(of_time(&git, code), code);
    }
    assert_eq!(of_time(&git, "agents_git_failed"), TOOK_LONG);
}

#[test]
fn a_restore_whose_copy_is_not_made_in_time_is_refused_and_can_be_done_again() {
    let (mut case, agent, tree, copy, had) = ignored_far_down();
    let usual = case.caps.git_limits.change_within;
    discard(&case, &agent, &tree).expect("discarded");
    case.caps.git_limits.change_within = Duration::ZERO;
    let refused = case.caps.restore(PLUGIN, agent.id.clone());
    assert_eq!(code(refused), TOOK_LONG);
    assert!(!copy.exists());
    case.caps.git_limits.change_within = LONG;
    let cut = once("copy begun", || later(LONG));
    let refused = acting(cut, || case.caps.restore(PLUGIN, agent.id.clone()));
    assert_eq!(code(refused), TOOK_LONG);
    assert!(!copy.exists());
    case.caps.git_limits.change_within = usual;
    restore(&case, &agent);
    assert_eq!(on_disk(&copy), had);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn an_agent_that_is_opened_again_is_not_read_before_it_is_open_and_others_are() {
    let (case, agent, tree, copy, had) = ignored_far_down();
    let other = finished(&case).0;
    discard(&case, &agent, &tree).expect("discarded");
    let look = || {
        let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
        assert_eq!(code(read.map(drop)), "agents_changes_reading");
        let read = case.caps.diff(PLUGIN, other.id.clone(), 0);
        read.expect("another agent's changes");
    };
    let stop = || case.caps.stop(PLUGIN, other.id.clone());
    let ((), stopped) = in_the_midst(&case, "restored", || restore(&case, &agent), look, stop);
    stopped.expect("stopped");
    assert_eq!(on_disk(&copy), had);
    assert_eq!(shown(&case, &agent), tree);
}

#[cfg(target_os = "macos")]
#[test]
fn a_git_folder_of_an_agents_own_is_moved_while_other_agents_go_on() {
    let (mut case, agent, tree, copy) = changed();
    case.caps.git_limits.copy_within = LONG;
    own_git(&case, &agent, &copy);
    let moves = |calls: Calls| calls.get("move folder").copied();
    let (done, calls) = while_others_wait(|| discard(&case, &agent, &tree));
    done.expect("discarded");
    assert_eq!(moves(calls), None, "a discard");
    assert!(!copy.exists());
    let ((), calls) = while_others_wait(|| restore(&case, &agent));
    assert_eq!(moves(calls), None, "a restore");
    assert_eq!(read(&copy.join(".git/own")), "mine\n");
    killed_at("copy goes", || discard(&case, &agent, &tree));
    let (again, calls) = while_others_wait(|| case.restarted());
    case.caps = again;
    assert_eq!(moves(calls), None, "a start");
    restore(&case, &agent);
    assert_eq!(read(&copy.join(".git/own")), "mine\n");
    assert_eq!(shown(&case, &agent), tree);
}
