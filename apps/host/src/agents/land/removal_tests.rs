use std::fmt::Debug;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sdk::Refusal;
use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide as _};

use super::super::large::tests::{ENDLESS, NOT_KEPT, SOON, changed, code, sparse, unkept};
use super::super::putback_tests::{on_disk, put};
use super::super::settle_tests::leftovers;
use super::super::steps::{acting, stops};
use crate::agents::AgentCaps;
use crate::agents::records::Removal;
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};
use crate::layout::LayoutScope;
#[cfg(target_os = "macos")]
use {super::super::large::tests::read, super::super::settle_tests::activity};

/// Longer than a call that waits for nothing takes on a busy machine.
const MIDDLE: Duration = Duration::from_secs(40);

/// Longer than a change that waits for nothing takes to begin.
const A_WHILE: Duration = Duration::from_millis(300);

const CLOSED: &str = "agents_already_closed";

/// How a copy comes to be deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Way {
    Discard,
    DiscardUnread,
    Accept,
    Remove,
    Days,
}

pub(super) const WAYS: [Way; 5] = [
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

/// Gives a case whose copy stays readable all the time a look at it may need. A way that writes a
/// file without end keeps the shorter time, all of which each look at that file takes.
pub(super) fn patient(case: &mut Case, way: Way) {
    if way != Way::DiscardUnread {
        case.caps.git_limits.copy_within = SOON;
    }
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
            assert_eq!(files, [ENDLESS]);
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

/// Has another thread do `work` at a point of a press. Output: whether that ended before the press
/// went on, and what the press gave.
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

/// Has one thread look and then another one change at a point of a press. The look must end before
/// the press goes on, and the change must wait for the press. Output: what the press gave, and what
/// the change did.
pub(in crate::agents) fn in_the_midst<T, R: Send>(
    case: &Case,
    at: &'static str,
    press: impl FnOnce() -> T,
    look: impl FnOnce() + Send,
    change: impl FnOnce() -> R + Send,
) -> (T, R) {
    let (asks, asked) = mpsc::channel();
    let (done, ended) = mpsc::channel();
    let work = move || {
        look();
        asks.send(()).expect("the change waits");
        let early = ended.recv_timeout(A_WHILE).is_ok();
        assert!(!early, "a change had the turn beside the press");
    };
    std::thread::scope(|scope| {
        let changed = scope.spawn(move || {
            let _scope = LayoutScope::enter(&case.caps.layout);
            asked.recv().expect("the look went on");
            let changed = change();
            let _ = done.send(());
            changed
        });
        let (meanwhile, pressed) = while_deleted(case, at, press, work);
        assert!(meanwhile, "a look waited for the press");
        (pressed, changed.join().expect("the change went on"))
    })
}

/// Whether nothing of an agent's copy is left: its folder, its admin folder and its branch.
pub(super) fn gone(case: &Case, agent: &Agent, copy: &Path) -> bool {
    let admin = case.project.join(".git/worktrees").join(&agent.id);
    let branches = git(&case.project, &["branch", "--list"]);
    !copy.exists() && !admin.exists() && !branches.contains(&agent.id)
}

#[test]
fn looks_go_on_while_a_copy_is_deleted_and_changes_wait_and_find_it_gone() {
    for way in WAYS {
        let (case, agent, tree, copy) = changed();
        let others = [finished(&case), finished(&case)];
        let other_tree = shown(&case, &others[1]);
        let press = ready(&case, &agent, way);
        let id = || agent.id.clone();
        let look = || {
            let list = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert_eq!(list.items.len(), 3, "{way:?}");
            assert_eq!(case.caps.counts(PLUGIN).expect("counts").items.len(), 1);
            assert_eq!(shown(&case, &others[1]), other_tree, "{way:?}");
            case.caps
                .changes(PLUGIN, id(), 0)
                .expect("its changes are kept");
            assert!(copy.exists(), "{way:?}");
        };
        let change = || {
            let started = case.caps.restart(PLUGIN, id());
            assert_eq!(code(started), CLOSED, "{way:?}");
            assert!(gone(&case, &agent, &copy), "{way:?}");
            let twice = case.caps.discard(PLUGIN, id(), tree.clone());
            assert_eq!(code(twice), CLOSED, "{way:?}");
            let [stopped, discarded] = others.each_ref().map(|agent| agent.id.clone());
            case.caps.stop(PLUGIN, stopped).expect("stopped");
            let done = case.caps.discard(PLUGIN, discarded, other_tree.clone());
            done.expect("discarded");
        };
        let (pressed, ()) = in_the_midst(&case, "copy goes", press, look, change);
        pressed.expect("done");
        assert!(gone(&case, &agent, &copy), "{way:?}");
    }
}

#[test]
fn a_project_moves_only_once_a_copy_is_deleted() {
    let (case, agent, _, copy) = changed();
    let press = ready(&case, &agent, Way::Discard);
    let change = || {
        let still = case.caps.all_closed();
        still.is_some() && !copy.exists()
    };
    let (pressed, may) = in_the_midst(&case, "copy goes", press, || {}, change);
    pressed.expect("discarded");
    assert!(may, "nothing is open and nothing is being deleted");
}

/// The points of a deletion: before the copy goes, and before its admin folder does.
const STOPS: [&str; 2] = ["copy goes", "copy removed"];

/// Stops at a point as a killed host does, with nothing cleaned up. Input: the point and the press.
pub(in crate::agents) fn killed_at<T: Debug>(stop: &'static str, press: impl FnOnce() -> T) {
    let act = move |point: &str| {
        if point == stop {
            stops();
        }
    };
    let ran = catch_unwind(AssertUnwindSafe(|| acting(act, press)));
    if let Ok(ended) = ran {
        panic!("it passes {stop}: {ended:?}");
    }
}

#[test]
fn a_copy_whose_removal_was_cut_short_goes_at_the_next_look_and_all_comes_back() {
    for way in WAYS {
        for stop in STOPS {
            let (mut case, agent, tree, copy) = changed();
            patient(&mut case, way);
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
fn a_leftover_goes_once_while_looks_go_on() {
    let (case, _, _, _) = changed();
    let name = "ag-left".to_owned();
    let left = case.project.join(".crazyagent/worktrees").join(&name);
    put(&left, "deep/file.txt", "left\n");
    let press = || case.caps.remove_leftover(PLUGIN, "p1".into(), name.clone());
    let look = || {
        let listed = case.caps.leftovers(PLUGIN, "p1".into(), 0);
        assert_eq!(
            listed.expect("the leftovers").items,
            std::slice::from_ref(&name)
        );
    };
    let (pressed, twice) = in_the_midst(&case, "copy goes", press, look, press);
    pressed.expect("removed");
    assert_eq!(code(twice), "agents_leftover_unknown");
    assert!(!left.exists());
}

/// What keeps a copy from going: the folder of the copies lets none out, or the project's git
/// folder keeps the copy's admin folder.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Stuck {
    Copy,
    Admin,
}

/// Shuts or opens the folder that keeps a copy from going.
#[cfg(target_os = "macos")]
fn shut(project: &Path, by: Stuck, on: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = project.join(match by {
        Stuck::Copy => ".crazyagent/worktrees",
        Stuck::Admin => ".git/worktrees",
    });
    let mode = if on { 0o500 } else { 0o755 };
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).expect("a mode");
}

/// Presses while something keeps a copy from going from a point of the press on, or from its begin.
#[cfg(target_os = "macos")]
pub(super) fn stuck<T>(
    case: &Case,
    by: Stuck,
    from: Option<&'static str>,
    press: impl FnOnce() -> T,
) -> T {
    let project = case.project.clone();
    if from.is_none() {
        shut(&project, by, true);
    }
    let act = move |point: &str| {
        if from == Some(point) {
            shut(&project, by, true);
        }
    };
    let pressed = acting(act, press);
    shut(&case.project, by, false);
    pressed
}

/// Gives an agent's copy a git folder of its own, as an own branch has.
pub(in super::super) fn own_git(case: &Case, agent: &Agent, copy: &Path) {
    let mut held = case.caps.held();
    let mut record = AgentCaps::record(&held, &agent.id).expect("a record");
    record.own_branch = true;
    AgentCaps::put(&mut held, record).expect("saved");
    fs::remove_file(copy.join(".git")).expect("a link into the project");
    put(copy, ".git/own", "mine\n");
}

#[cfg(target_os = "macos")]
#[test]
fn a_removal_that_failed_loses_nothing_and_says_nothing_untrue() {
    let ways = [Way::Accept, Way::Remove, Way::Days].map(|way| (way, false));
    let ways = ways
        .into_iter()
        .chain([(Way::Remove, true), (Way::Days, true)]);
    for ((way, own), by) in ways.flat_map(|way| [(way, Stuck::Copy), (way, Stuck::Admin)]) {
        let label = format!("{way:?} {own} {by:?}");
        let (mut case, agent, _, copy) = changed();
        patient(&mut case, way);
        put(&copy, "more/file.txt", "x\n");
        let tree = shown(&case, &agent);
        let press = ready(&case, &agent, way);
        if own {
            own_git(&case, &agent, &copy);
        }
        let pressed = stuck(&case, by, Some("copy goes"), press);
        assert_eq!(pressed.is_err(), way == Way::Remove, "{label}");
        let stays = copy.join("more/file.txt").exists();
        assert_eq!(stays, by == Stuck::Copy, "{label} {:?}", activity(&case));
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
        case.caps = case.restarted();
        case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        assert_eq!(copy.exists(), by == Stuck::Copy, "{label}");
        case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
        if by == Stuck::Admin {
            let restored = case.caps.restore(PLUGIN, agent.id.clone());
            restored.expect(&label);
        }
        assert_eq!(shown(&case, &agent), tree, "{label}");
        assert_eq!(read(&copy.join("more/file.txt")), "x\n", "{label}");
        if own {
            assert_eq!(read(&copy.join(".git/own")), "mine\n", "{label}");
        }
        let said = activity(&case);
        let untrue = |(_, text): &(String, String)| text.contains("changed after you accepted");
        assert!(!said.iter().any(untrue), "{label} {said:?}");
        let stays = |(_, text): &&(String, String)| text.contains("so all of it is still there");
        let told = usize::from(by == Stuck::Copy && way != Way::Remove);
        assert_eq!(said.iter().filter(stays).count(), told, "{label} {said:?}");
    }
}

#[test]
fn a_copy_that_is_only_looked_at_is_not_noted_as_deleted() {
    let (case, agent, _, _) = changed();
    cleaned(&case, CleanupMode::OnceLanded);
    let press = ready(&case, &agent, Way::Accept);
    let look = || {
        let record = AgentCaps::record(&case.caps.held.look(), &agent.id).expect("a record");
        assert_eq!(record.removal, Removal::None);
    };
    let change = || case.caps.remove(PLUGIN, agent.id.clone());
    let (pressed, removed) = in_the_midst(&case, "copy looked", press, look, change);
    pressed.expect("accepted");
    removed.expect("nothing of it is left");
}
