use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{NOT_KEPT, READING, changed, code, read, unkept};
use super::super::putback_tests::put;
use super::super::steps::{acting, while_others_wait};
use super::tests::{in_the_midst, killed_at};
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};
use crate::layout::LayoutScope;
#[cfg(target_os = "macos")]
use {
    super::super::large::tests::{ENDLESS, UNREAD, sparse},
    super::tests::{Way, gone, own_git, ready},
};

const MOVED: &str = "agents_changes_moved";

/// More file work than a press does while others wait for it, whatever is in the copy, and far less
/// than one call for each thing in the copies of these rows.
const FEW: usize = 300;

/// How deep the chains of these rows are, and how many things are in one folder.
pub(in super::super) const LEVELS: usize = 50;
const MANY: usize = 1_500;

/// Makes folders one in the other. Inputs: the folder that gets the first one, and how many.
fn chain(below: &Path, levels: usize) {
    fs::create_dir_all(below.join(vec!["d"; levels].join("/"))).expect("folders");
}

/// Puts links to commits that are not there into the index of a project, each with a folder.
fn links(project: &Path, paths: &[String]) {
    let mut lines = String::new();
    for path in paths {
        fs::create_dir_all(project.join(path)).expect("a folder");
        lines.push_str(&format!("160000 {} 0\t{path}\0", "1".repeat(40)));
    }
    let mut child = Command::new("git")
        .args(["update-index", "-z", "--index-info"])
        .current_dir(project)
        .stdin(Stdio::piped())
        .spawn()
        .expect("git");
    let mut input = child.stdin.take().expect("its input");
    input.write_all(lines.as_bytes()).expect("told");
    drop(input);
    assert!(child.wait().expect("ends").success());
}

/// What the presses of these rows do to an agent whose changes are the tree given.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    Accept,
    Discard,
    Update,
}

const PRESSES: [Press; 3] = [Press::Accept, Press::Discard, Press::Update];

fn pressed(case: &Case, agent: &Agent, tree: &str, press: Press) -> Result<(), Refusal> {
    let (id, tree) = (agent.id.clone(), tree.to_owned());
    match press {
        Press::Accept => {
            let done = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
            done.map(drop)
        }
        Press::Discard => case.caps.discard(PLUGIN, id, tree),
        Press::Update => case.caps.update(PLUGIN, id),
    }
}

/// Commits a file of the owner's, so that an update has something to bring in.
fn ahead(case: &Case) {
    put(&case.project, "owner.txt", "owner\n");
    git(&case.project, &["add", "owner.txt"]);
    git(&case.project, &["commit", "-qm", "owner"]);
}

/// Checks that a press does few things while the calls of other agents wait, and at least one, so
/// that a row whose count is never lowered to nothing shows that things are counted. Input: what
/// is named when it does not.
pub(in super::super) fn few<T>(label: &str, press: impl FnOnce() -> T) -> T {
    let (done, all) = few_or_none(label, press);
    assert!(all > 0, "{label}: nothing was counted");
    done
}

/// [`few`] for a press that may have nothing to do meanwhile. Output: what it gave and the count.
pub(in super::super) fn few_or_none<T>(label: &str, press: impl FnOnce() -> T) -> (T, usize) {
    let (done, calls) = while_others_wait(press);
    let all: usize = calls.values().sum();
    println!("{label} {all} {calls:?}");
    assert!(all < FEW, "{label}: {all} {calls:?}");
    (done, all)
}

/// A stopped agent whose copy makes what looks through it do much, in a project that has the same
/// links. Output: the case, the agent and its copy.
fn hostile(kind: &str) -> (Case, Agent, PathBuf) {
    let (case, _, _, _) = changed();
    let above = vec!["d"; LEVELS].join("/");
    match kind {
        "links far down" => {
            let paths: Vec<_> = (0..40).map(|at| format!("{above}/l{at}")).collect();
            links(&case.project, &paths);
        }
        "a link over many folders" => links(&case.project, &["wide".to_owned()]),
        "chains" => {}
        _ => panic!("{kind}"),
    }
    git(&case.project, &["commit", "--allow-empty", "-qm", "links"]);
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let wide = copy.join("wide");
    match kind {
        "a link over many folders" => {
            for at in 0..MANY {
                fs::create_dir_all(wide.join(at.to_string())).expect("a folder");
            }
        }
        "chains" => {
            for at in 0..20 {
                chain(&copy.join(format!("c{at}")), LEVELS);
            }
        }
        _ => {}
    }
    (case, agent, copy)
}

/// Checks that each press does few things while others wait, whatever is in the copy.
fn few_for_each_press(kind: &str) {
    for press in PRESSES {
        let (case, agent, _) = hostile(kind);
        let tree = shown(&case, &agent);
        ahead(&case);
        let label = format!("{kind} {press:?}");
        let done = few(&label, || pressed(&case, &agent, &tree, press));
        done.expect(&label);
    }
}

#[test]
fn links_far_down_in_a_copy_do_not_make_other_agents_wait() {
    few_for_each_press("links far down");
}

#[test]
fn many_folders_under_a_link_do_not_make_other_agents_wait() {
    few_for_each_press("a link over many folders");
}

#[test]
fn deep_folders_in_a_copy_do_not_make_other_agents_wait() {
    few_for_each_press("chains");
}

#[test]
fn a_host_that_stops_while_a_copy_is_looked_through_has_changed_nothing() {
    for press in PRESSES {
        for stop in ["copy apart", "copy looked through"] {
            let label = format!("{press:?} {stop}");
            let (mut case, agent, tree, copy) = changed();
            let head = git(&case.project, &["rev-parse", "HEAD"]);
            ahead(&case);
            let ahead = git(&case.project, &["rev-parse", "HEAD"]);
            assert_ne!(ahead, head);
            killed_at(stop, || pressed(&case, &agent, &tree, press));
            case.caps = case.restarted();
            let now = git(&case.project, &["rev-parse", "HEAD"]);
            assert_eq!(now, ahead, "{label}");
            assert_eq!(shown(&case, &agent), tree, "{label}");
            assert_eq!(read(&copy.join(".env")), "KEY=mine\n", "{label}");
            pressed(&case, &agent, &tree, press).expect(&label);
        }
    }
}

#[test]
fn a_running_agents_copy_is_looked_through_only_once_it_stopped() {
    let (case, agent, _) = hostile("a link over many folders");
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("started");
    let tree = shown(&case, &agent);
    let done = few("running", || pressed(&case, &agent, &tree, Press::Accept));
    done.expect("accepted");
}

#[cfg(target_os = "macos")]
#[test]
fn many_files_git_cannot_read_do_not_make_other_agents_wait() {
    let (case, agent, tree, copy) = changed();
    for at in 0..MANY {
        put(&copy, &format!("many/{}/{at}.txt", at % 30), "");
    }
    sparse(&copy.join("sub/endless.bin"), 1 << 40);
    for press in [Press::Accept, Press::Discard] {
        let label = format!("{press:?}");
        let refused = few(&label, || pressed(&case, &agent, &tree, press));
        assert_eq!(code(refused), UNREAD, "{label}");
        assert_eq!(
            unkept(&case, &agent),
            ["sub/endless.bin (larger than 512 MB)"]
        );
    }
    let refused = few("unread", || pressed(&case, &agent, "", Press::Discard));
    assert_eq!(code(refused), NOT_KEPT);
    let files = unkept(&case, &agent);
    assert_eq!(files, [ENDLESS]);
    let (id, none) = (agent.id.clone(), String::new());
    few("without", || {
        case.caps.discard_without(PLUGIN, id, none, files)
    })
    .expect("discarded");
}

#[cfg(target_os = "macos")]
#[test]
fn a_large_git_folder_is_deleted_while_nothing_is_held() {
    let (case, agent, _, copy) = changed();
    let other = finished(&case);
    let press = ready(&case, &agent, Way::Remove);
    own_git(&case, &agent, &copy);
    for at in 0..MANY {
        put(&copy, &format!(".git/objects/{:02x}/{at}", at % 256), "x");
    }
    let (_, calls) = while_others_wait(|| {
        let id = || agent.id.clone();
        let aside = case.project.join(".git/crazyagent-discarded").join(id());
        let look = || {
            assert!(aside.join("own").exists(), "it is still there");
            case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        };
        let change = || {
            case.caps.stop(PLUGIN, other.id.clone()).expect("stopped");
            case.caps.restore(PLUGIN, id())
        };
        let (pressed, restored) = in_the_midst(&case, "copy gone", press, look, change);
        pressed.expect("removed");
        assert_eq!(code(restored), "agents_nothing_to_restore");
        assert!(!aside.exists());
    });
    assert_eq!(calls.get("remove folder"), None, "{calls:?}");
    assert!(gone(&case, &agent, &copy));
}

/// The points of a press between which it looks through a copy.
const LOOKS: [&str; 2] = ["copy apart", "copy looked through"];

#[test]
fn looks_go_on_while_a_copy_is_looked_through_and_changes_wait() {
    for (press, at) in PRESSES
        .into_iter()
        .flat_map(|press| LOOKS.map(|at| (press, at)))
    {
        let label = format!("{press:?} {at}");
        let (case, agent, _, copy) = changed();
        let other = finished(&case);
        let other_tree = shown(&case, &other);
        let tree = shown(&case, &agent);
        ahead(&case);
        let look = || {
            case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
            assert_eq!(shown(&case, &other), other_tree, "{label}");
            let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
            assert_eq!(code(read), READING, "{label}");
            assert!(copy.join("added.txt").exists());
        };
        let change = || {
            pressed(&case, &other, &other_tree, Press::Discard).expect("discarded");
            case.caps.restart(PLUGIN, agent.id.clone())
        };
        let done = || pressed(&case, &agent, &tree, press);
        let (done, restarted) = in_the_midst(&case, at, done, look, change);
        done.expect(&label);
        match press {
            Press::Update => restarted.expect("started"),
            _ => assert_eq!(code(restarted), "agents_already_closed", "{label}"),
        }
        assert_eq!(case.caps.held().deciding, None, "{label}");
    }
}

#[test]
fn a_host_told_to_stop_while_a_copy_is_looked_through_stops_after_the_press() {
    for (press, asked) in PRESSES
        .into_iter()
        .flat_map(|press| [(press, true), (press, false)])
    {
        let (case, agent, tree, _) = changed();
        ahead(&case);
        let done = || pressed(&case, &agent, &tree, press);
        let stop = || match asked {
            true => case.caps.close(true),
            false => case.caps.leave(),
        };
        let (done, stopped) = in_the_midst(&case, "copy apart", done, || {}, stop);
        done.expect("done");
        stopped.expect("stopped");
        let started = case.start();
        assert_eq!(code(started), "agents_host_stopping", "{press:?} {asked}");
    }
}

#[test]
fn a_press_that_waits_for_a_slow_start_keeps_no_read_waiting() {
    let (case, agent, tree, _) = changed();
    let other = finished(&case);
    let other_tree = shown(&case, &other);
    let mut slow = case.caps.held();
    std::thread::scope(|scope| {
        let waiting = slow.apart(|| {
            let waiting = scope.spawn(|| {
                let _scope = LayoutScope::enter(&case.caps.layout);
                pressed(&case, &agent, &tree, Press::Discard)
            });
            let (_never, pause) = std::sync::mpsc::channel::<()>();
            assert!(pause.recv_timeout(Duration::from_secs(1)).is_err());
            assert!(!waiting.is_finished(), "a change waits for the start");
            assert_eq!(shown(&case, &other), other_tree);
            assert_eq!(shown(&case, &agent), tree);
            waiting
        });
        drop(slow);
        let done = waiting.join().expect("the press went on");
        done.expect("discarded");
    });
}

/// What someone does to a copy once it was looked through.
#[derive(Clone, Copy, Debug)]
enum Late {
    File,
    Commit,
}

#[test]
fn a_copy_that_changed_since_it_was_looked_through_is_not_decided_on() {
    for press in [Press::Accept, Press::Discard] {
        for late in [Late::File, Late::Commit] {
            let label = format!("{press:?} {late:?}");
            let (case, agent, tree, copy) = changed();
            let head = git(&case.project, &["rev-parse", "HEAD"]);
            let at = copy.clone();
            let act = move |point: &str| match late {
                _ if point != "copy looked through" => {}
                Late::File => put(&at, "late.txt", "late\n"),
                Late::Commit => {
                    git(&at, &["add", "-A"]);
                    git(&at, &["commit", "-qm", "late"]);
                }
            };
            let refused = acting(act, || pressed(&case, &agent, &tree, press));
            assert_eq!(code(refused), MOVED, "{label}");
            assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head, "{label}");
            assert_eq!(read(&copy.join("added.txt")), "new\n", "{label}");
            assert_eq!(read(&copy.join(".env")), "KEY=mine\n", "{label}");
            let tree = shown(&case, &agent);
            pressed(&case, &agent, &tree, press).expect(&label);
        }
    }
}

#[test]
fn an_update_takes_what_was_written_since_the_copy_was_looked_through() {
    let (case, agent, _, copy) = changed();
    ahead(&case);
    let at = copy.clone();
    let act = move |point: &str| {
        if point == "copy looked through" {
            put(&at, "late.txt", "late\n");
        }
    };
    acting(act, || pressed(&case, &agent, "", Press::Update)).expect("updated");
    assert_eq!(read(&copy.join("late.txt")), "late\n");
    assert_eq!(read(&copy.join("owner.txt")), "owner\n");
}

#[test]
fn a_copy_that_was_not_looked_through_to_the_end_is_not_discarded_unsaid() {
    let (case, agent, _, copy) = changed();
    chain(&copy, 70);
    let tree = shown(&case, &agent);
    let refused = few("deep", || pressed(&case, &agent, &tree, Press::Discard));
    assert_eq!(code(refused), NOT_KEPT);
    let said = "Other files in the agent's copy (too many files or folders too deep to look through for Git repositories)";
    assert_eq!(unkept(&case, &agent), [said]);
}
