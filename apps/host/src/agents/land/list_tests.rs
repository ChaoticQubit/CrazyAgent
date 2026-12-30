use std::fs;
use std::path::{Path, PathBuf};

use sdk::generated::agents::Provide;

use super::putback_tests::{
    Thing, accept, branch_held, commit, file, finished, kept, locked, on_disk, put, undo,
};
use super::settle_tests::{activity, every_kind, head, leftovers, nothing_lost, stopped_at};
use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git};

/// Saves a file as an editor does that writes a new one and renames it over the old.
fn saved_over(project: &Path, name: &str, text: &str) {
    put(project, "save.tmp", text);
    fs::rename(project.join("save.tmp"), project.join(name)).expect("saved");
}

/// The change's own folder under the project's git folder.
fn own_folder(project: &Path) -> PathBuf {
    let held = fs::read_dir(project.join(".git")).expect("git's folder");
    let mut held = held.map(|entry| entry.expect("an entry").path());
    held.find(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("crazyagent-kept-")
    })
    .expect("the change's folder")
}

/// A landing that failed and could put back all but one file, whose folder is locked.
fn half_put_back() -> (Case, PathBuf) {
    let case = Case::new();
    put(&case.project, "deep/old.txt", "the owner's\n");
    put(&case.project, "gone/old.txt", "the owner's too\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    put(&copy, "deep/old.txt", "the agent's\n");
    put(&copy, "kept.txt", "the agent's\n");
    put(&copy, "new.txt", "the agent's\n");
    fs::remove_dir_all(copy.join("gone")).expect("removed");
    let deep = case.project.join("deep");
    let lock = {
        let deep = deep.clone();
        move |point: &str| {
            if point == "switched" {
                locked(&deep, true);
            }
        }
    };
    let refused = branch_held(&case, || acting(lock, || accept(&case, &agent)));
    assert_eq!(refused, Err("agents_project_left_changed".into()));
    (case, deep)
}

#[test]
fn work_done_after_a_landing_that_was_half_put_back_stays_where_it_is() {
    let (mut case, deep) = half_put_back();
    saved_over(&case.project, "kept.txt", "an hour of my work\n");
    put(&case.project, "new.txt", "my own new file\n");
    fs::remove_dir_all(case.project.join("gone")).expect("removed");
    put(&case.project, "gone", "a file of mine now\n");
    git(&case.project, &["add", "-A", "kept.txt", "new.txt", "gone"]);
    git(&case.project, &["commit", "-qm", "my work"]);
    let mut wanted = on_disk(&case.project);
    case.caps = case.restarted();
    assert_eq!(on_disk(&case.project), wanted, "a second failure");
    saved_over(&case.project, "kept.txt", "and another hour\n");
    wanted.insert("kept.txt".into(), file("and another hour\n"));
    locked(&deep, false);
    case.caps = case.restarted();
    wanted.insert("deep/old.txt".into(), file("the owner's\n"));
    assert_eq!(on_disk(&case.project), wanted);
    assert_eq!(kept(&case.project).len(), 0);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}

#[test]
fn a_file_that_waits_goes_to_the_kept_folder_when_a_newer_one_has_its_place() {
    let (mut case, deep) = half_put_back();
    locked(&deep, false);
    saved_over(&case.project, "deep/old.txt", "written anew\n");
    case.caps = case.restarted();
    let now = on_disk(&case.project);
    assert_eq!(now[Path::new("deep/old.txt")], file("written anew\n"));
    let older = kept(&case.project);
    assert_eq!(older[Path::new("deep/old.txt")], file("the owner's\n"));
}

/// The numbers of the points at which a failed landing puts files back.
fn undoing_points() -> Vec<usize> {
    let (case, agent, _copy) = every_kind();
    let run = || branch_held(&case, || accept(&case, &agent));
    let (points, _) = stopped_at(usize::MAX, run);
    let all = points.iter().enumerate();
    let all = all.filter(|(_, point)| *point == "undoing");
    all.map(|(at, _)| at + 1).collect()
}

#[test]
fn a_file_already_put_back_is_the_owners_whenever_the_undo_stops() {
    let points = undoing_points();
    let half = points.len() / 2;
    let mut later = 0;
    for number in points[half - 1..].iter().step_by(2) {
        let (mut case, agent, _copy) = every_kind();
        let before = on_disk(&case.project);
        stopped_at(*number, || branch_held(&case, || accept(&case, &agent)));
        let half = on_disk(&case.project);
        let mut wanted = before.clone();
        for name in ["kept.txt", "run.sh", "folder/one.txt", "gone/deep/old.txt"] {
            let path = Path::new(name);
            if half.get(path) == before.get(path) {
                saved_over(&case.project, name, "saved since\n");
                wanted.insert(path.into(), file("saved since\n"));
                later += 1;
            }
        }
        for name in ["added.txt", "own.txt"] {
            assert_eq!(half.get(Path::new(name)), None, "{name}");
            put(&case.project, name, "added since\n");
            wanted.insert(name.into(), file("added since\n"));
        }
        case.caps = case.restarted();
        case.caps = case.restarted();
        assert_eq!(on_disk(&case.project), wanted, "{number} {half:?}");
        assert_eq!(leftovers(&case), Vec::<PathBuf>::new(), "{number}");
        nothing_lost(&case, &wanted);
        assert_eq!(kept(&case.project).len(), 0);
    }
    assert!(later > 4, "{later}");
}

#[test]
fn a_folder_already_put_back_is_the_owners_to_replace() {
    let last = undoing_points().pop().expect("a point");
    let (mut case, agent, _copy) = every_kind();
    stopped_at(last, || branch_held(&case, || accept(&case, &agent)));
    fs::remove_dir_all(case.project.join("gone")).expect("removed");
    put(&case.project, "gone", "a file of mine now\n");
    fs::remove_dir_all(case.project.join("folder")).expect("removed");
    let wanted = on_disk(&case.project);
    case.caps = case.restarted();
    assert_eq!(on_disk(&case.project), wanted);
    assert_eq!(kept(&case.project).len(), 0);
}

/// Makes the folder of the agents' records one nothing can be written into, or not.
fn records_locked(case: &Case, lock: bool) {
    locked(&case.records_folder(), lock);
}

#[test]
fn a_change_that_is_done_is_never_taken_back_when_the_owner_moves_the_branch() {
    let (mut case, agent, _copy) = every_kind();
    let records = case.records_folder();
    let lock = move |point: &str| {
        if point == "moved" {
            locked(&records, true);
        }
    };
    acting(lock, || accept(&case, &agent)).expect("accepted");
    let landed = on_disk(&case.project);
    git(&case.project, &["reset", "-q", "--soft", "HEAD~1"]);
    let start = head(&case);
    records_locked(&case, false);
    case.caps = case.restarted();
    assert_eq!(on_disk(&case.project), landed);
    assert_eq!(head(&case), start);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
    assert!(
        !activity(&case)
            .iter()
            .any(|(kind, _)| kind == "landing_undone")
    );
}

#[test]
fn a_record_already_saved_is_not_saved_again_from_an_old_list() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let project = case.project.clone();
    let write = move |point: &str| {
        if point == "saved" && own_folder(&project).join("older/kept.txt").exists() {
            put(&own_folder(&project), "older/kept.txt", "a late save\n");
            locked(&own_folder(&project), true);
        }
    };
    acting(write, || accept(&case, &agent)).expect("accepted");
    let first = own_folder(&case.project);
    undo(&case, &agent).expect("undone");
    assert_eq!(on_disk(&case.project), before);
    locked(&first, false);
    let restarted = case.restarted();
    let again = restarted.undo(PLUGIN, agent.id.clone());
    assert!(again.is_err(), "the undo is still the last word");
    let saves: Vec<Thing> = kept(&case.project).into_values().collect();
    assert_eq!(saves, [file("a late save\n")]);
}

#[test]
fn a_list_that_cannot_be_removed_holds_back_the_next_change() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let lists = case.state_root().join("landings");
    let lock = {
        let lists = lists.clone();
        move |point: &str| {
            if point == "saved" {
                locked(&lists, true);
            }
        }
    };
    acting(lock, || accept(&case, &agent)).expect("accepted");
    let landed = on_disk(&case.project);
    let refused = undo(&case, &agent);
    locked(&lists, false);
    assert!(refused.is_err(), "a change whose list cannot be written");
    assert_eq!(on_disk(&case.project), landed);
    undo(&case, &agent).expect("undone");
    let restarted = case.restarted();
    assert!(restarted.undo(PLUGIN, agent.id.clone()).is_err());
    assert_eq!(on_disk(&case.project), before);
}

#[test]
fn files_of_a_folder_wait_while_the_new_file_in_its_place_cannot_be_taken_out() {
    let mut case = Case::new();
    put(&case.project, "folder/one.txt", "one\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    fs::remove_dir_all(copy.join("folder")).expect("removed");
    put(&copy, "folder", "a file now\n");
    let before = on_disk(&case.project);
    let root = case.project.clone();
    let lock = move |point: &str| {
        if point == "switched" {
            locked(&root, true);
        }
    };
    let refused = branch_held(&case, || acting(lock, || accept(&case, &agent)));
    assert_eq!(refused, Err("agents_project_left_changed".into()));
    let again = accept(&case, &agent);
    locked(&case.project, false);
    assert_eq!(again, Err("agents_landing_unsettled".into()));
    case.caps = case.restarted();
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}
