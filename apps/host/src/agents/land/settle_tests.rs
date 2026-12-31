use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sdk::generated::agents::{Agent, Provide};

use super::putback_tests::{Thing, accept, commit, file, finished, kept, on_disk, put, undo};
use super::steps::acting;
use crate::agents::records::State;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::agents::writer::boot;
use crate::agents::{AgentAccess, AgentCaps};

/// Stops at the point numbered `number` as a killed host does, with nothing cleaned up.
/// Output: the points passed, and the answer when the run came to its end before that.
pub(in crate::agents) fn stopped_at<T>(
    number: usize,
    run: impl FnOnce() -> T,
) -> (Vec<String>, Option<T>) {
    let passed = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&passed);
    let act = move |point: &str| {
        if [
            "stopping",
            "run ends",
            "copy apart",
            "copy read",
            "copy looked through",
            "copy checked",
            "ignored files out",
            "copy goes",
        ]
        .contains(&point)
        {
            return;
        }
        seen.borrow_mut().push(point.to_owned());
        if seen.borrow().len() == number {
            resume_unwind(Box::new("stopped"));
        }
    };
    let ran = catch_unwind(AssertUnwindSafe(|| acting(act, run)));
    let passed = passed.borrow().clone();
    if ran.is_err() {
        assert_eq!(passed.len(), number, "only the stop unwinds: {passed:?}");
    }
    (passed, ran.ok())
}

/// A project and an agent whose change holds every kind of step.
pub(super) fn every_kind() -> (Case, Agent, PathBuf) {
    let case = Case::new();
    put(&case.project, "gone/deep/old.txt", "gone\n");
    put(&case.project, "turns", "a file\n");
    put(&case.project, "folder/one.txt", "one\n");
    put(&case.project, "folder/two.txt", "two\n");
    put(&case.project, "run.sh", "#!/bin/sh\n");
    let runs = fs::Permissions::from_mode(0o755);
    fs::set_permissions(case.project.join("run.sh"), runs).expect("mode");
    symlink("kept.txt", case.project.join("link")).expect("a link");
    commit(&case);
    put(&case.project, "mine.txt", "not committed\n");
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "changed\n");
    fs::remove_dir_all(copy.join("gone")).expect("removed");
    fs::remove_file(copy.join("turns")).expect("removed");
    put(&copy, "turns/inner.txt", "inner\n");
    fs::remove_dir_all(copy.join("folder")).expect("removed");
    put(&copy, "folder", "a file now\n");
    put(&copy, "run.sh", "#!/bin/sh\nexit\n");
    fs::remove_file(copy.join("link")).expect("removed");
    symlink("run.sh", copy.join("link")).expect("a link");
    (case, agent, copy)
}

pub(super) fn head(case: &Case) -> String {
    git(&case.project, &["rev-parse", "HEAD"])
}

pub(super) fn leftovers(case: &Case) -> Vec<PathBuf> {
    let git = case.project.join(".git");
    let mut found = Vec::new();
    let own = case.project.join(".crazyagent");
    for folder in [&git, &git.join("worktrees"), &own] {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("crazyagent-")
                || name.starts_with("landing-")
                || name.ends_with(".lock")
            {
                found.push(entry.path());
            }
        }
    }
    let lists = fs::read_dir(case.state_root().join("landings"));
    found.extend(
        lists
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path()),
    );
    found
}

/// Whether every file of `had` is in the project or under its git folder, byte for byte.
pub(super) fn nothing_lost(case: &Case, had: &std::collections::BTreeMap<PathBuf, Thing>) {
    let mut held: Vec<Thing> = on_disk(&case.project).into_values().collect();
    for entry in fs::read_dir(case.project.join(".git")).expect("git") {
        let place = entry.expect("an entry").path();
        let own = place
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("crazyagent-kept-"));
        if own {
            held.extend(on_disk(&place).into_values());
        }
    }
    for (path, thing) in had {
        assert!(*thing == Thing::Folder || held.contains(thing), "{path:?}");
    }
}

pub(in crate::agents) fn activity(case: &Case) -> Vec<(String, String)> {
    let rows = case.caps.activity(PLUGIN, "p1".into(), 0).expect("rows");
    let rows = rows.items.into_iter();
    rows.map(|row| (row.kind, row.text)).collect()
}

fn settled_whole(case: &Case, passed: &[String]) {
    assert_eq!(leftovers(case), Vec::<PathBuf>::new(), "{passed:?}");
    let status = git(&case.project, &["status", "--porcelain"]);
    assert_eq!(status, "?? mine.txt", "{passed:?}");
}

/// Every point of a change in the order it passes them.
const POINTS: [&str; 17] = [
    "noted",
    "made",
    "locked",
    "seen",
    "staging",
    "listed",
    "aside",
    "between",
    "placed",
    "switched",
    "indexed",
    "ready",
    "moved",
    "told",
    "installed",
    "saved",
    "swept",
];

/// The numbers of the first and the last time each point is passed.
fn spread(passed: &[String]) -> BTreeSet<usize> {
    let mut chosen = BTreeSet::new();
    for point in passed {
        let at: Vec<usize> = (1..=passed.len())
            .filter(|at| passed[at - 1] == *point)
            .collect();
        chosen.extend([at[0], at[at.len() - 1]]);
    }
    chosen
}

/// Stops an accept or an undo at a number of points, each time as a killed host does, starts
/// again and compares the project with what it was or was to be.
fn stopped_and_started(undoing: bool) {
    let (mut case, agent, _copy) = every_kind();
    let before = on_disk(&case.project);
    let (accepted, done) = stopped_at(usize::MAX, || accept(&case, &agent));
    done.expect("no stop").expect("accepted");
    let after = on_disk(&case.project);
    let (undone, done) = stopped_at(usize::MAX, || undo(&case, &agent));
    done.expect("no stop").expect("undone");
    assert_eq!(on_disk(&case.project), before);
    let points = if undoing { undone } else { accepted };
    for point in POINTS {
        assert!(
            points.iter().any(|passed| passed == point),
            "{point} {points:?}"
        );
    }
    let (from, to) = if undoing {
        (&after, &before)
    } else {
        (&before, &after)
    };
    for number in spread(&points) {
        if undoing {
            accept(&case, &agent).expect("accepted");
        }
        let start = head(&case);
        let (passed, ended) = stopped_at(number, || {
            if undoing {
                undo(&case, &agent)
            } else {
                accept(&case, &agent).map(drop)
            }
        });
        assert!(ended.is_none(), "{number}");
        let has = |name: &str| passed.iter().any(|point| point == name);
        if !has("saved") {
            nothing_lost(&case, from);
        }
        case.caps = case.restarted();
        let done = has("moved");
        assert_eq!(head(&case) != start, done, "{passed:?}");
        assert_eq!(
            &on_disk(&case.project),
            if done { to } else { from },
            "{passed:?}"
        );
        settled_whole(&case, &passed);
        let told = if done {
            "landing_finished"
        } else {
            "landing_undone"
        };
        assert!(activity(&case).iter().any(|(kind, _)| kind == told));
        if done != undoing {
            undo(&case, &agent).expect("undone");
        }
        assert_eq!(on_disk(&case.project), before, "{passed:?}");
    }
}

#[test]
fn an_accept_stopped_at_any_point_is_finished_or_undone_at_the_next_start() {
    stopped_and_started(false);
}

#[test]
fn an_undo_stopped_at_any_point_is_finished_or_undone_at_the_next_start() {
    stopped_and_started(true);
}

#[test]
fn a_start_stopped_while_it_undoes_a_change_is_undone_by_the_next() {
    let (mut case, agent, _copy) = every_kind();
    let before = on_disk(&case.project);
    let (passed, _) = stopped_at(usize::MAX, || accept(&case, &agent));
    undo(&case, &agent).expect("undone");
    let switched = passed
        .iter()
        .position(|point| point == "switched")
        .expect("a point")
        + 1;
    stopped_at(switched, || accept(&case, &agent));
    let (steps, _) = stopped_at(usize::MAX, || case.restarted());
    assert!(steps.iter().any(|step| step == "undoing"), "{steps:?}");
    for number in (1..=steps.len()).step_by(4) {
        stopped_at(switched, || accept(&case, &agent));
        let (passed, ended) = stopped_at(number, || case.restarted());
        assert!(ended.is_none(), "{number}");
        nothing_lost(&case, &before);
        case.caps = case.restarted();
        assert_eq!(on_disk(&case.project), before, "{passed:?}");
        settled_whole(&case, &passed);
    }
}

#[test]
fn files_saved_after_a_stop_are_kept_and_their_place_is_told() {
    let (mut case, agent, _copy) = every_kind();
    let before = on_disk(&case.project);
    let (passed, _) = stopped_at(usize::MAX, || accept(&case, &agent));
    undo(&case, &agent).expect("undone");
    let switched = passed.iter().position(|point| point == "switched");
    stopped_at(switched.expect("a point") + 1, || accept(&case, &agent));
    put(&case.project, "kept.txt", "a later save\n");
    put(&case.project, "turns/inner.txt", "and another\n");
    put(&case.project, "turns/fresh.txt", "a new file\n");
    case.caps = case.restarted();
    assert_eq!(on_disk(&case.project), before);
    let saves: Vec<Thing> = kept(&case.project).into_values().collect();
    for text in ["a later save\n", "and another\n", "a new file\n"] {
        assert!(saves.contains(&file(text)), "{text:?} {saves:?}");
    }
    let rows = activity(&case);
    let (_, text) = rows
        .iter()
        .find(|(kind, _)| kind == "files_kept")
        .expect("told");
    let place = text
        .split(' ')
        .find(|word| word.starts_with(".git/"))
        .expect("a place");
    let there = on_disk(&case.project.join(place));
    assert_eq!(there[Path::new("kept.txt")], file("a later save\n"));
}

#[test]
fn work_done_after_the_owner_took_the_lock_away_stays_in_place() {
    let (mut case, agent, _copy) = every_kind();
    let (passed, _) = stopped_at(usize::MAX, || accept(&case, &agent));
    undo(&case, &agent).expect("undone");
    let switched = passed.iter().position(|point| point == "switched");
    stopped_at(switched.expect("a point") + 1, || accept(&case, &agent));
    fs::remove_file(case.project.join(".git/index.lock")).expect("taken away");
    git(&case.project, &["reset", "-q", "--hard"]);
    put(&case.project, "kept.txt", "my work since\n");
    git(&case.project, &["add", "kept.txt"]);
    git(&case.project, &["commit", "-qm", "since"]);
    let commit = head(&case);
    let mut now = on_disk(&case.project);
    now.retain(|path, _| {
        !["added.txt", "task.json"]
            .map(Path::new)
            .contains(&path.as_path())
    });
    case.caps = case.restarted();
    assert_eq!(head(&case), commit);
    for path in now.keys() {
        assert!(
            case.project.join(path).symlink_metadata().is_ok(),
            "{path:?}"
        );
    }
    assert_eq!(on_disk(&case.project), now);
    let older: Vec<Thing> = kept(&case.project).into_values().collect();
    assert_eq!(older, [file("first\n")]);
    let status = git(&case.project, &["status", "--porcelain"]);
    assert_eq!(status, "?? mine.txt");
}

#[test]
fn a_lock_of_the_owners_own_git_is_left_after_a_stop() {
    let (mut case, agent, _copy) = every_kind();
    let before = on_disk(&case.project);
    stopped_at(1, || accept(&case, &agent));
    let lock = case.project.join(".git/index.lock");
    fs::write(&lock, "theirs").expect("the owner's lock");
    case.caps = case.restarted();
    assert_eq!(fs::read_to_string(&lock).expect("still there"), "theirs");
    assert_eq!(on_disk(&case.project), before);
}

/// Takes the right to write the records away once a landing's branch has moved.
fn closed_once_moved(records: &Path) -> impl Fn(&str) + 'static {
    let records = records.to_path_buf();
    move |point: &str| {
        if point == "moved" {
            let read = fs::Permissions::from_mode(0o500);
            fs::set_permissions(&records, read).expect("read only");
        }
    }
}

#[test]
fn a_record_that_cannot_be_saved_after_the_branch_moved_can_still_be_undone() {
    let (mut case, agent, _copy) = every_kind();
    let before = on_disk(&case.project);
    let old = head(&case);
    let records = case.records_folder();
    let landed = acting(closed_once_moved(&records), || accept(&case, &agent));
    let open = fs::Permissions::from_mode(0o700);
    let landed = landed.expect("the change is on the branch");
    assert_eq!(head(&case), landed);
    let again = accept(&case, &agent);
    assert!(again.is_err(), "{again:?}");
    assert_eq!(head(&case), landed);
    fs::set_permissions(&records, open).expect("writable");
    case.caps = case.restarted();
    assert_eq!(accept(&case, &agent), Err("agents_already_closed".into()));
    undo(&case, &agent).expect("undone");
    assert_eq!(head(&case), old);
    assert_eq!(on_disk(&case.project), before);
}

#[test]
fn a_change_settled_late_keeps_what_was_since_noted_as_able_to_write_the_copy() {
    let (mut case, agent, _copy) = every_kind();
    accept(&case, &agent).expect("accepted");
    let records = case.records_folder();
    let _ = acting(closed_once_moved(&records), || undo(&case, &agent));
    let open = fs::Permissions::from_mode(0o700);
    fs::set_permissions(&records, open).expect("writable");
    let writer = {
        let mut held = case.caps.held();
        let mut record = AgentCaps::record(&held, &agent.id).expect("a record");
        assert_eq!(record.state, State::Stopped, "it can start again");
        AgentCaps::written_by(&mut held, &mut record, |writer| {
            writer.begun(AgentAccess::OwnBranch, boot()).ended(false)
        })
        .expect("saved");
        record.writer
    };
    assert!(writer.may_remain(boot()));
    case.caps = case.restarted();
    let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
    assert_eq!(record.writer, writer);
}

#[test]
fn the_owners_own_commit_stopped_at_any_point_leaves_no_lock() {
    let mut case = Case::new();
    for number in 1.. {
        put(&case.project, "mine.txt", &format!("{number}\n"));
        let (before, disk) = (head(&case), on_disk(&case.project));
        let (passed, ended) = stopped_at(number, || {
            case.caps
                .commit_owner_files(PLUGIN, "p1".into(), "mine".into())
        });
        if let Some(done) = ended {
            done.expect("committed");
            assert!(number > 5, "{passed:?}");
            break;
        }
        case.caps = case.restarted();
        let moved = passed.iter().any(|point| point == "moved");
        assert_eq!(head(&case) != before, moved, "{passed:?}");
        assert_eq!(on_disk(&case.project), disk);
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{passed:?}");
        let status = git(&case.project, &["status", "--porcelain"]);
        assert_eq!(status.is_empty(), moved, "{passed:?} {status}");
    }
}
