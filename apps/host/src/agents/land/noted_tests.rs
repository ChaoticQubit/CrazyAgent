use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::only_copy_tests::once;
use super::super::putback_tests::{Thing, commit, finished, on_disk, put};
use super::super::settle_tests::leftovers;
use super::super::steps::acting;
use super::tests::code;
use crate::agents::tests::{Case, PLUGIN, shown};

/// What a program an agent left does. Inputs: the copy and a folder outside of it with older files.
type Late = (&'static str, fn(&Path, &Path));

const LATES: [Late; 12] = [
    ("writes a file", |copy, _| put(copy, "late.txt", "late\n")),
    ("writes a file and sets its time back", |copy, _| {
        put(copy, "late.txt", "late\n");
        dated(&copy.join("late.txt"), SystemTime::UNIX_EPOCH);
    }),
    ("writes over a file with its size and time", |copy, _| {
        let at = copy.join("kept.txt");
        let had = fs::metadata(&at).expect("a file").modified();
        fs::write(&at, "THE AGENT'S\n").expect("written");
        dated(&at, had.expect("a time"));
    }),
    ("moves an old file in", |copy, out| {
        fs::rename(out.join("old.txt"), copy.join("late.txt")).expect("moved");
    }),
    ("moves an old file over another", |copy, out| {
        fs::rename(out.join("old.txt"), copy.join("kept.txt")).expect("moved");
    }),
    ("moves an old folder in", |copy, out| {
        fs::rename(out.join("pkg"), copy.join("pkg")).expect("moved");
    }),
    (
        "moves an old folder in and takes a file of it",
        |copy, out| {
            fs::rename(out.join("pkg"), copy.join("pkg")).expect("moved");
            fs::remove_file(copy.join("pkg/b.txt")).expect("removed");
        },
    ),
    (
        "moves a file out of a folder that is not kept",
        |copy, _| {
            fs::rename(copy.join("node_modules/a.js"), copy.join("late.txt")).expect("moved");
        },
    ),
    ("copies a file in with its times", |copy, out| {
        let mut cp = Command::new("/bin/cp");
        let cp = cp
            .arg("-p")
            .arg(out.join("old.txt"))
            .arg(copy.join("late.txt"));
        assert!(cp.status().expect("cp").success());
    }),
    ("gives an old file a second name", |copy, out| {
        fs::hard_link(out.join("old.txt"), copy.join("late.txt")).expect("a link");
    }),
    ("takes a file away", |copy, _| {
        fs::remove_file(copy.join("new.txt")).expect("removed");
    }),
    ("moves an old file where git ignores all", |copy, out| {
        fs::rename(out.join("old.txt"), copy.join("tool/late.txt")).expect("moved");
    }),
];

fn dated(at: &Path, time: SystemTime) {
    let file = File::options().write(true).open(at).expect("a file");
    file.set_modified(time).expect("a time");
}

/// A stopped agent with changes and ignored files in its copy, the copy and the tree of the changes.
fn changed() -> (Case, Agent, PathBuf, String) {
    let case = Case::new();
    put(&case.project, ".gitignore", "node_modules/\n/tool/\n.env\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    for name in [
        "kept.txt",
        "new.txt",
        ".env",
        "tool/state",
        "node_modules/a.js",
    ] {
        put(&copy, name, "the agent's\n");
    }
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let tree = shown(&case, &agent);
    (case, agent, copy, tree)
}

fn discard(case: &Case, agent: &Agent, tree: &str) -> Result<(), Refusal> {
    case.caps.discard(PLUGIN, agent.id.clone(), tree.to_owned())
}

/// Checks that a discard is refused for whatever is done at a point of it, with all of that in the copy
/// and nothing beside it, and is done once the owner saw it.
fn stays_whole(point: &'static str) {
    let goes_out = |what: &str| point == "copy checked" && what.ends_with("git ignores all");
    for (what, late) in LATES.into_iter().filter(|(what, _)| !goes_out(what)) {
        let label = format!("{point}: {what}");
        let (case, agent, copy, tree) = changed();
        let out = case.project.with_file_name("outside");
        for name in ["old.txt", "pkg/a.txt", "pkg/b.txt"] {
            put(&out, name, "older\n");
        }
        let (at, from) = (copy.clone(), out.clone());
        let (act, acted) = once(point, move || late(&at, &from));
        let refused = acting(act, || discard(&case, &agent, &tree));
        assert!(refused.is_err(), "{label}");
        assert_eq!(code(refused), "agents_changes_moved", "{label}");
        assert!(acted.get(), "{label}");
        let there = on_disk(&copy);
        let file = |name: &str| {
            there
                .get(Path::new(name))
                .is_some_and(|of| matches!(of, Thing::File(..)))
        };
        let came = ["late.txt", "tool/late.txt", "pkg/a.txt"]
            .into_iter()
            .any(file);
        let over = ["over", "takes a file away"]
            .iter()
            .any(|word| what.contains(word));
        assert!(came || over, "{label} {there:?}");
        for name in [".env", "tool/state"] {
            assert!(file(name), "{label} {name}");
        }
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{label}");
        discard(&case, &agent, &shown(&case, &agent)).expect(&label);
        assert!(!copy.exists(), "{label}");
    }
}

#[test]
fn what_comes_before_a_copy_is_read_for_the_last_time_stops_its_discard() {
    stays_whole("copy checked");
}

#[test]
fn what_comes_while_the_ignored_files_go_stops_a_discard() {
    stays_whole("ignored file out");
}

#[test]
fn what_comes_after_the_ignored_files_are_out_stops_a_discard() {
    stays_whole("ignored files out");
}

#[test]
fn a_file_dated_ahead_does_not_stop_a_discard() {
    for name in ["new.txt", ".env", "tool/state", "node_modules/a.js"] {
        let (case, agent, copy, _) = changed();
        let ahead = SystemTime::now() + Duration::from_secs(24 * 60 * 60);
        dated(&copy.join(name), ahead);
        let tree = shown(&case, &agent);
        discard(&case, &agent, &tree).expect(name);
        assert!(!copy.exists(), "{name}");
        let restored = case.caps.restore(PLUGIN, agent.id.clone());
        restored.expect(name);
        assert_eq!(shown(&case, &agent), tree, "{name}");
    }
}

/// A file dated ahead is still told from itself after a change that gives it its size and time back.
#[test]
fn a_file_dated_ahead_that_changes_meanwhile_stops_a_discard() {
    let (case, agent, copy, _) = changed();
    let at = copy.join("new.txt");
    let ahead = SystemTime::now() + Duration::from_secs(24 * 60 * 60);
    dated(&at, ahead);
    let tree = shown(&case, &agent);
    let (act, acted) = once("ignored files out", move || {
        fs::write(&at, "THE AGENT'S\n").expect("written");
        dated(&at, ahead);
    });
    let refused = acting(act, || discard(&case, &agent, &tree));
    assert_eq!(code(refused), "agents_changes_moved");
    assert!(acted.get());
}

/// An ignored file that comes between the note of a copy and the moves goes out with the others.
#[test]
fn an_ignored_file_written_before_the_moves_is_set_aside_with_the_others() {
    let (case, agent, copy, tree) = changed();
    let at = copy.clone();
    let (act, acted) = once("copy checked", move || put(&at, "tool/late.txt", "late\n"));
    acting(act, || discard(&case, &agent, &tree)).expect("discarded");
    assert!(acted.get() && !copy.exists());
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
    let late = fs::read_to_string(copy.join("tool/late.txt"));
    assert_eq!(late.expect("a file"), "late\n");
}

/// The names by which a file git takes is ignored too.
const TWICE: [&str; 3] = [".env", "tool/state", "node_modules/a.js"];

#[test]
fn a_file_git_takes_that_is_ignored_by_another_name_does_not_stop_a_discard() {
    let (case, agent, copy, _) = changed();
    let taken = |at: usize| copy.join(format!("taken-{at}.txt"));
    for (at, name) in TWICE.iter().enumerate() {
        fs::hard_link(copy.join(name), taken(at)).expect("a second name");
    }
    let tree = shown(&case, &agent);
    discard(&case, &agent, &tree).expect("discarded");
    assert!(!copy.join("new.txt").exists());
    let restored = case.caps.restore(PLUGIN, agent.id.clone());
    restored.expect("restored");
    assert_eq!(shown(&case, &agent), tree);
    for path in [copy.join(".env"), copy.join("tool/state"), taken(0)] {
        let text = fs::read_to_string(&path);
        assert_eq!(text.expect("a file"), "the agent's\n", "{path:?}");
    }
}

/// A file with several names that is written over with its size and time, by the name git takes or by
/// one outside of the copy.
#[test]
fn a_file_with_another_name_that_changes_meanwhile_stops_a_discard() {
    for outside in [false, true] {
        for point in ["ignored file out", "ignored files out"] {
            let (case, agent, copy, _) = changed();
            let (taken, third) = (copy.join("taken.txt"), case.project.with_file_name("third"));
            for name in [&taken, &third] {
                fs::hard_link(copy.join(".env"), name).expect("another name");
            }
            let tree = shown(&case, &agent);
            let at = if outside { third } else { taken };
            let (act, acted) = once(point, move || {
                let had = fs::metadata(&at).expect("a file").modified();
                fs::write(&at, "THE AGENT'S\n").expect("written");
                dated(&at, had.expect("a time"));
            });
            let refused = acting(act, || discard(&case, &agent, &tree));
            assert_eq!(code(refused), "agents_changes_moved", "{point} {outside}");
            assert!(acted.get(), "{point} {outside}");
        }
    }
}
