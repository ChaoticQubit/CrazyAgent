use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Thing {
    Folder,
    Link(PathBuf),
    File(u32, Vec<u8>),
}

/// Everything under `root` as the disk has it, git's and the host's folders aside.
pub(super) fn on_disk(root: &Path) -> BTreeMap<PathBuf, Thing> {
    let mut held = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder") {
            let entry = entry.expect("an entry");
            let name = entry.file_name();
            if folder == root && (name == ".git" || name == ".crazyagent") {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).expect("metadata");
            let thing = if meta.is_dir() {
                folders.push(path.clone());
                Thing::Folder
            } else if meta.is_symlink() {
                Thing::Link(fs::read_link(&path).expect("a link"))
            } else {
                let mode = meta.permissions().mode() & 0o777;
                Thing::File(mode, fs::read(&path).expect("a file"))
            };
            held.insert(path.strip_prefix(root).expect("inside").into(), thing);
        }
    }
    held
}

pub(super) fn put(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
    fs::write(path, text).expect("a file");
}

pub(super) fn commit(case: &Case) {
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "more"]);
}

pub(in crate::agents) fn finished(case: &Case) -> (Agent, PathBuf) {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let copy = case.worktree(&agent);
    (agent, copy)
}

pub(in crate::agents) fn accept(case: &Case, agent: &Agent) -> Result<String, String> {
    let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = shown.expect("a diff").tree;
    let id = agent.id.clone();
    let accepted = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
    accepted.map(|done| done.commit).map_err(code)
}

pub(super) fn undo(case: &Case, agent: &Agent) -> Result<(), String> {
    case.caps.undo(PLUGIN, agent.id.clone()).map_err(code)
}

pub(in crate::agents) fn code(refusal: Refusal) -> String {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => code,
        other => format!("{other:?}"),
    }
}

/// Holds the branch as another git does, so it cannot move, while `run` runs.
pub(super) fn branch_held<T>(case: &Case, run: impl FnOnce() -> T) -> T {
    let lock = case.project.join(".git/refs/heads/main.lock");
    fs::write(&lock, "").expect("a held branch");
    let done = run();
    fs::remove_file(lock).expect("released");
    done
}

/// The files kept for the owner under a project's git folder, by their paths there.
pub(super) fn kept(project: &Path) -> BTreeMap<PathBuf, Thing> {
    let mut all = BTreeMap::new();
    for entry in fs::read_dir(project.join(".git")).expect("git's folder") {
        let place = entry.expect("an entry").path().join("kept");
        if place.is_dir() {
            all.extend(on_disk(&place));
        }
    }
    all.retain(|_, thing| *thing != Thing::Folder);
    all
}

pub(super) fn file(text: &str) -> Thing {
    Thing::File(0o644, text.as_bytes().to_vec())
}

/// A failed landing and a failed undo of a change that swaps a tracked folder and a link to
/// `target`. Inputs: the folder, the file below it and what the link leads to.
fn swapped_with_a_link(folder: &str, below: &str, target: &Path) {
    let case = Case::new();
    put(
        &case.project,
        &format!("{folder}/{below}"),
        "the project's\n",
    );
    commit(&case);
    let (agent, copy) = finished(&case);
    fs::remove_dir_all(copy.join(folder)).expect("removed");
    symlink(target, copy.join(folder)).expect("a link");
    let (before, there) = (on_disk(&case.project), on_disk(target));
    let refused = branch_held(&case, || accept(&case, &agent));
    assert_eq!(refused, Err("agents_branch_held".into()));
    assert_eq!(on_disk(target), there);
    assert_eq!(on_disk(&case.project), before);
    accept(&case, &agent).expect("accepted");
    let landed = on_disk(&case.project);
    assert_eq!(landed[Path::new(folder)], Thing::Link(target.into()));
    let refused = branch_held(&case, || undo(&case, &agent));
    assert_eq!(refused, Err("agents_branch_held".into()));
    assert_eq!(on_disk(target), there);
    assert_eq!(on_disk(&case.project), landed);
    undo(&case, &agent).expect("undone");
    assert_eq!(on_disk(target), there);
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

#[test]
fn a_failed_landing_never_reaches_through_a_link_it_made() {
    let outside = tempfile::tempdir().expect("a folder");
    put(outside.path(), "f", "outside\n");
    swapped_with_a_link("d", "f", outside.path());
}

#[test]
fn a_failed_landing_never_reaches_through_a_link_two_levels_up() {
    let outside = tempfile::tempdir().expect("a folder");
    put(outside.path(), "in/f", "outside\n");
    swapped_with_a_link("d", "in/f", outside.path());
}

#[test]
fn a_failed_landing_never_reaches_through_a_link_to_the_same_bytes() {
    let outside = tempfile::tempdir().expect("a folder");
    put(outside.path(), "f", "the project's\n");
    swapped_with_a_link("d", "f", outside.path());
}

#[test]
fn a_save_after_the_files_were_switched_is_kept_when_the_landing_fails() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    put(&copy, "new.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let project = case.project.clone();
    let save = move |point: &str| {
        if point == "switched" {
            put(&project, "kept.txt", "a save\n");
            put(&project, "new.txt", "another save\n");
        }
    };
    let refused = branch_held(&case, || acting(save, || accept(&case, &agent)));
    assert_eq!(refused, Err("agents_files_set_aside".into()));
    assert_eq!(on_disk(&case.project), before);
    let saves = [("kept.txt", "a save\n"), ("new.txt", "another save\n")];
    let saves = saves.map(|(name, text)| (PathBuf::from(name), file(text)));
    assert_eq!(kept(&case.project), BTreeMap::from(saves));
}

#[test]
fn a_save_just_before_the_files_are_switched_stays_where_it_is() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let project = case.project.clone();
    let save = move |point: &str| {
        if point == "listed" {
            put(&project, "kept.txt", "saved\n");
        }
    };
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    let refused = acting(save, || accept(&case, &agent));
    assert_eq!(refused, Err("agents_your_files_changed".into()));
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
    let now = on_disk(&case.project);
    assert_eq!(now, BTreeMap::from([("kept.txt".into(), file("saved\n"))]));
}

#[test]
fn a_file_named_in_another_accent_form_comes_back_under_its_own_name() {
    let (git_form, disk_form) = ("caf\u{e9}.txt", "cafe\u{301}.txt");
    let case = Case::new();
    put(&case.project, git_form, "the owner's\n");
    commit(&case);
    let moved = case.project.join("aside");
    fs::rename(case.project.join(git_form), &moved).expect("aside");
    fs::rename(&moved, case.project.join(disk_form)).expect("renamed");
    if !case.project.join(git_form).exists() {
        return;
    }
    let (agent, copy) = finished(&case);
    put(&copy, git_form, "the agent's\n");
    let before = on_disk(&case.project);
    assert_eq!(before[Path::new(disk_form)], file("the owner's\n"));
    let refused = branch_held(&case, || accept(&case, &agent));
    assert_eq!(refused, Err("agents_branch_held".into()));
    assert_eq!(on_disk(&case.project), before);
}

#[test]
fn a_file_named_in_another_letter_case_comes_back_under_its_own_name() {
    let case = Case::new();
    put(&case.project, "Docs/Notes.md", "the owner's\n");
    commit(&case);
    let docs = case.project.join("Docs");
    fs::rename(docs.join("Notes.md"), docs.join("aside")).expect("aside");
    fs::rename(docs.join("aside"), docs.join("notes.md")).expect("renamed");
    if !docs.join("Notes.md").exists() {
        return;
    }
    let (agent, copy) = finished(&case);
    fs::remove_dir_all(copy.join("Docs")).expect("removed");
    let before = on_disk(&case.project);
    let refused = branch_held(&case, || accept(&case, &agent));
    assert_eq!(refused, Err("agents_branch_held".into()));
    assert_eq!(on_disk(&case.project), before);
}

/// Makes a folder one nothing can be written into, or an ordinary one again.
pub(super) fn locked(folder: &Path, locked: bool) {
    let mode = if locked { 0o500 } else { 0o755 };
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).expect("mode");
}

#[test]
fn a_disk_that_takes_no_new_file_leaves_every_file_and_says_so() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let own = case.project.join(".crazyagent");
    let full = move |point: &str| {
        if point == "staging" {
            for entry in fs::read_dir(&own).expect("the folder") {
                let entry = entry.expect("an entry");
                if entry.file_name().to_string_lossy().starts_with("landing-") {
                    locked(&entry.path(), true);
                }
            }
        }
    };
    let refused = acting(full, || accept(&case, &agent));
    assert_eq!(refused, Err("agents_landing_write_failed".into()));
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    accept(&case, &agent).expect("accepted once there is room");
}

#[test]
fn a_list_that_cannot_be_written_stops_the_change_before_its_first_step() {
    let case = Case::new();
    let (agent, copy) = finished(&case);
    put(&copy, "kept.txt", "the agent's\n");
    let before = on_disk(&case.project);
    let lists = case.state_root().join("landings");
    fs::create_dir_all(&lists).expect("the folder");
    locked(&lists, true);
    let refused = accept(&case, &agent);
    locked(&lists, false);
    assert_eq!(refused, Err("agents_record_write_failed".into()));
    assert_eq!(on_disk(&case.project), before);
    assert!(!case.project.join(".git/index.lock").exists());
}

#[test]
fn files_that_cannot_be_put_back_are_kept_told_and_put_back_the_next_time() {
    let case = Case::new();
    put(&case.project, "deep/old.txt", "the owner's\n");
    put(&case.project, "deep/stays.txt", "stays\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    put(&copy, "deep/old.txt", "the agent's\n");
    let before = on_disk(&case.project);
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
    assert!(!case.project.join(".git/index.lock").exists());
    let rows = case.caps.activity(PLUGIN, "p1".into(), 0).expect("rows");
    let row = &rows.items[0];
    assert_eq!(row.kind, "files_left");
    let mut words = row.text.split(' ');
    let place = words
        .find(|word| word.starts_with(".git/"))
        .expect("a place");
    let there = case.project.join(place).join("deep/old.txt");
    assert_eq!(fs::read_to_string(there).expect("kept"), "the owner's\n");
    let again = accept(&case, &agent);
    assert_eq!(again, Err("agents_landing_unsettled".into()));
    locked(&deep, false);
    let restarted = case.restarted();
    assert_eq!(on_disk(&case.project), before);
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    drop(restarted);
}

#[test]
fn a_submodule_move_a_project_hides_is_named_and_lands_with_its_name() {
    let case = Case::new();
    let hides = "[submodule \"m\"]\n\tpath = m\n\turl = ../m\n\tignore = all\n";
    put(&case.project, ".gitmodules", hides);
    let old = git(&case.project, &["rev-parse", "HEAD"]);
    let entry = format!("160000,{old},m");
    git(
        &case.project,
        &["update-index", "--add", "--cacheinfo", &entry],
    );
    git(&case.project, &["add", ".gitmodules"]);
    git(&case.project, &["commit", "-qm", "a submodule"]);
    fs::create_dir(case.project.join("m")).expect("its folder");
    let new = git(&case.project, &["rev-parse", "HEAD"]);
    let (agent, copy) = finished(&case);
    let entry = format!("160000,{new},m");
    git(&copy, &["update-index", "--cacheinfo", &entry]);
    let named = case.caps.changes(PLUGIN, agent.id.clone(), 0);
    let named = named.expect("changes").files;
    let lands = git(&case.project, &["config", "--get", "core.bare"]);
    assert_eq!(lands, "false");
    accept(&case, &agent).expect("accepted");
    let landed = git(&case.project, &["ls-tree", "HEAD", "m"]);
    let moved = landed.contains(&new);
    assert_eq!(named.iter().any(|file| file.path == "m"), moved, "{landed}");
    assert!(moved, "{landed}");
}

#[test]
fn a_sparse_project_lands_a_change_and_stays_sparse() {
    let case = Case::new();
    put(&case.project, "shown/a.txt", "a\n");
    put(&case.project, "hidden/b.txt", "b\n");
    commit(&case);
    let (agent, copy) = finished(&case);
    put(&copy, "shown/a.txt", "changed\n");
    git(&case.project, &["sparse-checkout", "set", "shown"]);
    assert!(!case.project.join("hidden").exists());
    accept(&case, &agent).expect("accepted");
    assert_eq!(
        on_disk(&case.project)[Path::new("shown/a.txt")],
        file("changed\n")
    );
    assert!(!case.project.join("hidden").exists());
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}
