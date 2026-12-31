use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sdk::Refusal;
use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide as _};

use super::super::large::tests::{NOT_KEPT, changed, code, sparse, unkept};
use super::super::putback_tests::{on_disk, put};
use super::super::settle_tests::leftovers;
use super::super::steps::acting;
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};
use crate::layout::LayoutScope;
#[cfg(target_os = "macos")]
use {super::super::large::tests::read, super::super::settle_tests::activity};

const REMOVING: &str = "agents_copy_removing";

/// Longer than a call that waits for nothing takes on a busy machine.
const MIDDLE: Duration = Duration::from_secs(40);

/// How a copy comes to be deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Way {
    Discard,
    DiscardUnread,
    Accept,
    Remove,
    Days,
}

const WAYS: [Way; 5] = [
    Way::Discard,
    Way::DiscardUnread,
    Way::Accept,
    Way::Remove,
    Way::Days,
];

pub(super) fn cleaned(case: &Case, mode: CleanupMode) {
    let settings = CleanupSettings { mode, days: 1 };
    case.caps.save_cleanup(PLUGIN, settings).expect("saved");
}

pub(super) fn accept(case: &Case, agent: &Agent) {
    let (id, tree) = (agent.id.clone(), shown(case, agent));
    let done = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
    done.expect("accepted");
}

/// Has an accept of an agent's count as one of long ago, since when no ignored file was written.
fn long_ago(case: &Case, agent: &Agent) {
    let mut held = case.caps.held();
    let mut record = AgentCaps::record(&held, &agent.id).expect("a record");
    record.accepted_at_ms = 1;
    AgentCaps::put(&mut held, record).expect("saved");
}

/// What a way needs before the press that deletes the copy. Output: the press.
pub(super) fn ready<'a>(
    case: &'a Case,
    agent: &'a Agent,
    way: Way,
) -> impl FnOnce() -> Result<(), Refusal> + 'a {
    let id = agent.id.clone();
    let mut tree = String::new();
    let mut files = Vec::new();
    match way {
        Way::Discard => tree = shown(case, agent),
        Way::DiscardUnread => {
            sparse(&case.worktree(agent).join("sub/endless.bin"), 1 << 40);
            let refused = case.caps.discard(PLUGIN, id.clone(), String::new());
            assert_eq!(code(refused), NOT_KEPT);
            files = unkept(case, agent);
        }
        Way::Accept => {
            cleaned(case, CleanupMode::OnceLanded);
            tree = shown(case, agent);
        }
        Way::Remove => {
            cleaned(case, CleanupMode::Manual);
            accept(case, agent);
        }
        Way::Days => {
            cleaned(case, CleanupMode::AfterDays);
            git(&case.worktree(agent), &["clean", "-fdqX"]);
            accept(case, agent);
            long_ago(case, agent);
        }
    }
    move || match way {
        Way::Discard => case.caps.discard(PLUGIN, id, tree),
        Way::DiscardUnread => case.caps.discard_without(PLUGIN, id, tree, files),
        Way::Accept => {
            let done = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
            done.map(drop)
        }
        Way::Remove => case.caps.remove(PLUGIN, id),
        Way::Days => case.caps.list(PLUGIN, "p1".into(), 0).map(drop),
    }
}

/// Has another thread do `work` at the point where the copy is about to be deleted. Output:
/// whether that ended before the copy went on being deleted, and what the press gave.
pub(super) fn while_deleted<T>(
    case: &Case,
    at: &'static str,
    press: impl FnOnce() -> T,
    work: impl FnOnce() + Send,
) -> (bool, T) {
    let (reached, middle) = mpsc::channel();
    let (done, ended) = mpsc::channel();
    let meanwhile = Arc::new(Mutex::new(false));
    let seen = Arc::clone(&meanwhile);
    let mut first = Some(reached);
    let act = move |point: &str| {
        if point == at
            && let Some(reached) = first.take()
        {
            reached.send(()).expect("the other thread waits");
            *seen.lock().expect("whole") = ended.recv_timeout(MIDDLE).is_ok();
        }
    };
    let pressed = std::thread::scope(|scope| {
        scope.spawn(move || {
            let _scope = LayoutScope::enter(&case.caps.layout);
            if middle.recv().is_ok() {
                work();
                let _ = done.send(());
            }
        });
        acting(act, press)
    });
    let meanwhile = *meanwhile.lock().expect("whole");
    (meanwhile, pressed)
}

/// Whether nothing of an agent's copy is left: its folder, its admin folder and its branch.
pub(super) fn gone(case: &Case, agent: &Agent, copy: &Path) -> bool {
    let admin = case.project.join(".git/worktrees").join(&agent.id);
    let branches = git(&case.project, &["branch", "--list"]);
    !copy.exists() && !admin.exists() && !branches.contains(&agent.id)
}

#[test]
fn others_go_on_while_a_copy_is_deleted_and_its_own_agent_waits() {
    for way in WAYS {
        let (case, agent, tree, copy) = changed();
        let others = [finished(&case), finished(&case)];
        let other_tree = shown(&case, &others[1]);
        let press = ready(&case, &agent, way);
        let id = || agent.id.clone();
        let work = || {
            let [stopped, discarded] = others.each_ref().map(|agent| agent.id.clone());
            case.caps.stop(PLUGIN, stopped).expect("stopped");
            case.start().expect("started");
            let done = case.caps.discard(PLUGIN, discarded, other_tree);
            done.expect("discarded");
            let list = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert_eq!(list.items.len(), 4, "{way:?}");
            case.caps
                .changes(PLUGIN, id(), 0)
                .expect("its changes are kept");
            let twice = [
                case.caps.discard(PLUGIN, id(), tree.clone()),
                case.caps.restore(PLUGIN, id()),
                case.caps.undo(PLUGIN, id()),
                case.caps.remove(PLUGIN, id()),
            ];
            for (at, pressed) in twice.into_iter().enumerate() {
                assert_eq!(code(pressed), REMOVING, "{way:?} {at}");
            }
            assert_eq!(
                code(case.caps.restart(PLUGIN, id())),
                "agents_already_closed"
            );
            assert!(case.caps.holds("p1"), "{way:?}");
            assert!(copy.exists(), "{way:?}");
        };
        let (meanwhile, pressed) = while_deleted(&case, "copy goes", press, work);
        assert!(meanwhile, "{way:?}: another agent waited for the copy");
        pressed.expect("done");
        assert!(gone(&case, &agent, &copy), "{way:?}");
        assert!(case.caps.held().apart.is_empty(), "{way:?}");
    }
}

#[test]
fn no_project_moves_while_a_copy_is_deleted() {
    let (case, agent, _, _) = changed();
    let press = ready(&case, &agent, Way::Discard);
    let work = || assert!(case.caps.all_closed().is_none());
    let (meanwhile, pressed) = while_deleted(&case, "copy goes", press, work);
    assert!(meanwhile, "the look waited for the copy");
    pressed.expect("discarded");
    assert!(case.caps.all_closed().is_some());
}

/// The points of a deletion: before the copy goes, and before its admin folder does.
const STOPS: [&str; 2] = ["copy goes", "copy removed"];

/// Stops at a point as a killed host does, with nothing cleaned up. Input: the point and the press.
pub(super) fn killed_at<T>(stop: &'static str, press: impl FnOnce() -> T) {
    let act = move |point: &str| {
        if point == stop {
            resume_unwind(Box::new("stopped"));
        }
    };
    let ran = catch_unwind(AssertUnwindSafe(|| acting(act, press)));
    assert!(ran.is_err(), "it passes {stop}");
}

#[test]
fn a_copy_whose_removal_was_cut_short_goes_at_the_next_look_and_all_comes_back() {
    for way in WAYS {
        for stop in STOPS {
            let (mut case, agent, tree, copy) = changed();
            let had = on_disk(&copy);
            let press = ready(&case, &agent, way);
            killed_at(stop, press);
            let label = format!("{way:?} {stop}");
            let _ = fs::remove_file(copy.join("added.txt"));
            let _ = fs::remove_file(copy.join(".git"));
            case.caps = case.restarted();
            let undoes = way != Way::Discard && way != Way::DiscardUnread;
            if undoes && copy.exists() {
                case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
            }
            case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert!(gone(&case, &agent, &copy), "{label}");
            if undoes {
                let _ = case.caps.undo(PLUGIN, agent.id.clone());
            }
            let back = case.caps.restore(PLUGIN, agent.id.clone());
            back.expect(&label);
            assert_eq!(shown(&case, &agent), tree, "{label}");
            assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{label}");
            let back = on_disk(&copy);
            for (path, thing) in had {
                assert!(
                    undoes || back.get(&path) == Some(&thing),
                    "{label} {path:?}"
                );
            }
        }
    }
}

#[test]
fn a_restore_after_a_removal_cut_short_needs_no_look_first() {
    let (mut case, agent, tree, copy) = changed();
    let press = ready(&case, &agent, Way::Discard);
    killed_at(STOPS[0], press);
    fs::remove_file(copy.join("added.txt")).expect("gone");
    case.caps = case.restarted();
    let back = case.caps.restore(PLUGIN, agent.id.clone());
    back.expect("restored");
    assert_eq!(shown(&case, &agent), tree);
    case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_leftover_is_deleted_while_others_go_on() {
    let (case, agent, _, _) = changed();
    let name = "ag-left".to_owned();
    let left = case.project.join(".crazyagent/worktrees").join(&name);
    put(&left, "deep/file.txt", "left\n");
    let press = || case.caps.remove_leftover(PLUGIN, "p1".into(), name.clone());
    let work = || {
        let twice = case.caps.remove_leftover(PLUGIN, "p1".into(), name.clone());
        assert_eq!(code(twice), REMOVING);
        case.caps
            .restart(PLUGIN, agent.id.clone())
            .expect("started");
    };
    let (meanwhile, pressed) = while_deleted(&case, "copy goes", press, work);
    assert!(meanwhile, "another agent waited for the leftover");
    pressed.expect("removed");
    assert!(!left.exists());
}

/// Sets or clears the flag that lets nobody delete a file.
#[cfg(target_os = "macos")]
pub(super) fn locked(path: &Path, on: bool) {
    let flag = if on { "uchg" } else { "nouchg" };
    let done = std::process::Command::new("chflags")
        .arg(flag)
        .arg(path)
        .status();
    assert!(done.expect("chflags").success());
}

/// Gives an agent's copy a git folder of its own, as an own branch has.
#[cfg(target_os = "macos")]
pub(super) fn own_git(case: &Case, agent: &Agent, copy: &Path) {
    let mut held = case.caps.held();
    let mut record = AgentCaps::record(&held, &agent.id).expect("a record");
    record.own_branch = true;
    AgentCaps::put(&mut held, record).expect("saved");
    fs::remove_file(copy.join(".git")).expect("a link into the project");
    put(copy, ".git/own", "mine\n");
}

#[cfg(target_os = "macos")]
#[test]
fn a_removal_that_failed_half_way_loses_nothing_and_says_nothing_untrue() {
    let ways = [
        (Way::Accept, false),
        (Way::Remove, false),
        (Way::Days, false),
    ];
    for (way, own) in ways
        .into_iter()
        .chain([(Way::Remove, true), (Way::Days, true)])
    {
        let label = format!("{way:?} {own}");
        let (mut case, agent, _, copy) = changed();
        let files: Vec<String> = (0..24).map(|at| format!("more/{at}/file.txt")).collect();
        files.iter().for_each(|file| put(&copy, file, "x\n"));
        let tree = shown(&case, &agent);
        let press = ready(&case, &agent, way);
        if own {
            own_git(&case, &agent, &copy);
        }
        let held = copy.join("more/12/file.txt");
        locked(&held, true);
        let pressed = press();
        assert_eq!(pressed.is_err(), way == Way::Remove, "{label}");
        let left = files.iter().filter(|file| copy.join(file).exists()).count();
        assert!(left > 0 && left < files.len(), "{label} {left} left");
        let tries = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&tries);
        let act = move |point: &str| {
            if point == "copy goes" {
                *counted.lock().expect("whole") += 1;
            }
        };
        acting(act, || {
            case.caps.list(PLUGIN, "p1".into(), 0).expect("a list")
        });
        assert_eq!(*tries.lock().expect("whole"), 0, "{label} tried again");
        locked(&held, false);
        if own {
            case.caps = case.restarted();
            case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert!(copy.exists(), "{label}");
        }
        case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
        case.caps
            .restore(PLUGIN, agent.id.clone())
            .expect("restored");
        assert_eq!(shown(&case, &agent), tree, "{label}");
        for file in &files {
            assert_eq!(read(&copy.join(file)), "x\n", "{label}");
        }
        if own {
            assert_eq!(read(&copy.join(".git/own")), "mine\n", "{label}");
        }
        let said = activity(&case);
        let untrue = |(_, text): &(String, String)| text.contains("changed after you accepted");
        assert!(!said.iter().any(untrue), "{label} {said:?}");
    }
}

#[test]
fn a_copy_that_is_only_looked_at_is_not_said_to_be_deleted() {
    let (case, agent, _, _) = changed();
    cleaned(&case, CleanupMode::OnceLanded);
    let press = ready(&case, &agent, Way::Accept);
    let work = || {
        let refused = case.caps.remove(PLUGIN, agent.id.clone());
        assert_eq!(code(refused), "agents_changes_reading");
    };
    let (meanwhile, pressed) = while_deleted(&case, "copy looked", press, work);
    assert!(meanwhile, "another call waited for the look");
    pressed.expect("accepted");
}
