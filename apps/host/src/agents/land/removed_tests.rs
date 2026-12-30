use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel_processes::spawn_gate;
use kernel_sandbox::policy::AgentAccess;
use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide};

use super::only_copy_tests::once;
use super::putback_tests::{accept, code, commit, finished, on_disk, put, undo};
use super::settle_tests::activity;
use super::steps::acting;
use crate::agents::discarded_git;
use crate::agents::records::State;
use crate::agents::tests::policy::under;
use crate::agents::tests::{Case, PLUGIN, git};
use crate::project_policy::new_project_policy;

/// Sets or takes off a file's lock, as `chflags` does, never through a link.
fn flagged(flag: &str, path: &Path) {
    let mut command = Command::new("/usr/bin/chflags");
    let done = spawn_gate::status(command.args(["-h", flag]).arg(path));
    assert!(done.expect("chflags runs").success(), "{flag} {path:?}");
}

/// Has every copy go as soon as its work is accepted.
fn gone_once_landed(case: &Case) {
    let (mode, days) = (CleanupMode::OnceLanded, 1);
    let choice = CleanupSettings { mode, days };
    case.caps.save_cleanup(PLUGIN, choice).expect("saved");
}

/// A finished agent in a project of many files, whose copy goes as soon as its work is accepted.
fn many_files() -> (Case, Agent, PathBuf) {
    let case = Case::new();
    for name in 0..40 {
        put(&case.project, &format!("theirs/{name}/file.txt"), "first\n");
    }
    commit(&case);
    gone_once_landed(&case);
    let (agent, copy) = finished(&case);
    for name in 0..40 {
        put(&copy, &format!("made/{name}/file.txt"), "the agent's\n");
    }
    (case, agent, copy)
}

/// The paths the owner's list of changes names, each with what happened to it.
fn changes(case: &Case, agent: &Agent) -> Vec<String> {
    let page = |page| case.caps.diff(PLUGIN, agent.id.clone(), page);
    let pages = page(0).expect("a diff").pages;
    let files = (0..pages).flat_map(|at| page(at).expect("a page").files);
    let line = |file: sdk::generated::agents::DiffFile| {
        format!("{:?} {:?} {:?}", file.status, file.old_path, file.new_path)
    };
    files.map(line).collect()
}

fn state(case: &Case, agent: &Agent) -> State {
    let held = case.caps.held();
    held.records.get(&agent.id).expect("a record").state
}

/// Undoes an accept and restores the copy where the undo did not find it.
fn back(case: &Case, agent: &Agent) {
    undo(case, agent).expect("undone");
    if state(case, agent) == State::Discarded {
        let id = agent.id.clone();
        case.caps.restore(PLUGIN, id).expect("restored");
    }
}

#[test]
fn an_undo_finds_every_file_of_a_copy_that_held_a_locked_one() {
    let (case, agent, copy) = many_files();
    let locked = copy.join("made/7/file.txt");
    flagged("uchg", &locked);
    let (listed, files) = (changes(&case, &agent), on_disk(&copy));
    accept(&case, &agent).expect("accepted");
    let gone = !copy.exists();
    back(&case, &agent);
    let (after, found) = (changes(&case, &agent), on_disk(&copy));
    if locked.exists() {
        flagged("nouchg", &locked);
    }
    assert_eq!(after, listed);
    assert_eq!(found, files);
    assert!(gone, "a lock the agent set does not keep its copy");
}

/// The rows of the project's activity of a kind that hold a text.
fn told(case: &Case, kind: &str, text: &str) -> usize {
    let rows = activity(case);
    let named = |row: &&(String, String)| row.0 == kind && row.1.contains(text);
    rows.iter().filter(named).count()
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

/// What is set aside in a project.
fn asides(case: &Case) -> Vec<PathBuf> {
    let places = [".crazyagent/worktrees", ".git/crazyagent-discarded"];
    let held = places.map(|place| fs::read_dir(case.project.join(place)));
    let entries = held.into_iter().flatten().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    paths
        .filter(|path| path.to_string_lossy().contains("-removed-"))
        .collect()
}

#[test]
fn a_copy_that_cannot_be_moved_stays_whole_and_the_owner_reads_so() {
    let (case, agent, copy) = many_files();
    let (listed, files) = (changes(&case, &agent), on_disk(&copy));
    let copies = copy.parent().expect("the copies").to_owned();
    let (shut, was_shut) = once("switched", move || mode(&copies, 0o500));
    acting(shut, || accept(&case, &agent)).expect("accepted");
    mode(copy.parent().expect("the copies"), 0o755);
    assert!(was_shut.get());
    let place = format!(".crazyagent/worktrees/{} in", agent.id);
    let said = "could not be deleted after you accepted it, so all of it is still there";
    assert_eq!(told(&case, "files_kept", said), 1);
    assert_eq!(told(&case, "files_kept", &place), 1);
    assert_eq!(told(&case, "files_kept", "changed after you accepted"), 0);
    undo(&case, &agent).expect("undone");
    assert_eq!(state(&case, &agent), State::Stopped);
    assert_eq!(changes(&case, &agent), listed);
    assert_eq!(on_disk(&copy), files);
}

#[test]
fn a_copy_a_disk_is_mounted_in_stays_whole_until_the_disk_is_ejected() {
    let (case, agent, copy) = many_files();
    let files = on_disk(&copy);
    let image = case.project.with_file_name("disk.dmg");
    let mount = copy.join(".git-ignored/mount");
    let hdiutil = |words: &[&str], paths: &[&Path]| {
        let mut command = Command::new("/usr/bin/hdiutil");
        let done = spawn_gate::status(command.args(words).args(paths));
        done.is_ok_and(|status| status.success())
    };
    let made = ["create", "-quiet", "-size", "8m", "-fs", "HFS+", "-o"];
    let attach = ["attach", "-quiet", "-nobrowse", "-noverify", "-mountpoint"];
    accept(&case, &agent).expect("accepted");
    back(&case, &agent);
    fs::create_dir_all(&mount).expect("folders");
    if !(hdiutil(&made, &[&image]) && hdiutil(&attach, &[&mount, &image])) {
        return eprintln!("SKIP: hdiutil could not mount an image");
    }
    fs::write(mount.join("kept"), "value").expect("a file");
    let tree = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    let tree = tree.expect("a diff").tree;
    let discarded = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    let remove = || case.caps.remove(PLUGIN, agent.id.clone()).map_err(code);
    let refused = remove();
    let kept = fs::read_to_string(mount.join("kept"));
    let still = on_disk(&copy);
    let ejected = hdiutil(&["detach", "-quiet"], &[&mount]);
    assert!(ejected, "the disk is where it was mounted");
    assert!(discarded.is_err());
    assert_eq!(refused, Err("agents_copy_remove_failed".into()));
    assert_eq!(kept.expect("the disk's file"), "value");
    assert!(files.keys().all(|path| still.contains_key(path)));
    assert!(told(&case, "files_kept", "A disk is mounted in the agent's copy") > 0);
    remove().expect("removed");
    assert!(!copy.exists());
}

#[test]
fn what_cannot_be_deleted_of_a_copy_is_named_and_listed_and_costs_no_undo() {
    let (mut case, agent, copy) = many_files();
    let outside = case.project.with_file_name("outside");
    fs::write(&outside, "the owner's\n").expect("a file");
    fs::hard_link(&outside, copy.join("made/3/second.txt")).expect("a second name");
    flagged("uchg", &outside);
    let files = on_disk(&copy);
    accept(&case, &agent).expect("accepted");
    case.caps.leaving.wait();
    assert!(!copy.exists());
    let [left] = asides(&case).try_into().expect("one folder");
    let place = left.strip_prefix(&case.project).expect("in the project");
    let place = format!("They are in {} in", place.display());
    assert_eq!(told(&case, "files_left", &place), 1);
    let help = "turn off Locked in Finder's Get Info for each locked file there, then use Remove under Left over copies";
    assert_eq!(told(&case, "files_left", help), 1);
    let listed = |case: &Case| {
        let left = case.caps.leftovers(PLUGIN, "p1".into(), 0);
        left.expect("the leftovers").items
    };
    let name = left.file_name().expect("a name").to_string_lossy();
    assert_eq!(listed(&case), std::slice::from_ref(&name));
    let remove = |case: &Case| {
        let removed = case
            .caps
            .remove_leftover(PLUGIN, "p1".into(), name.to_string());
        removed.map_err(code)
    };
    assert_eq!(remove(&case), Err("agents_copy_remove_failed".into()));
    back(&case, &agent);
    assert_eq!(on_disk(&copy), files);
    case.caps = case.restarted();
    case.caps.leaving.wait();
    assert_eq!(asides(&case), std::slice::from_ref(&left));
    assert_eq!(told(&case, "files_left", &place), 1, "told once");
    flagged("nouchg", &outside);
    case.caps = case.restarted();
    case.caps.leaving.wait();
    assert_eq!(asides(&case), Vec::<PathBuf>::new());
    assert_eq!(listed(&case), Vec::<String>::new());
    assert_eq!(fs::read_to_string(&outside).expect("kept"), "the owner's\n");
}

/// A host that stops after it took an own git folder out of a copy, and before the copy went.
#[test]
fn an_undo_gives_a_copy_back_the_git_folder_a_stopped_removal_took_out() {
    let mut policy = new_project_policy();
    policy.access = AgentAccess::OwnBranch;
    let (case, _) = under(policy);
    let (agent, copy) = finished(&case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    git(&copy, &["config", "user.name", "Agent"]);
    git(&copy, &["config", "user.email", "agent@example.invalid"]);
    git(&copy, &["add", "added.txt"]);
    git(&copy, &["commit", "-qm", "the agent's own commit"]);
    let committed = git(&copy, &["rev-parse", "HEAD"]);
    accept(&case, &agent).expect("accepted");
    let record = case.caps.held().records.get(&agent.id).cloned();
    let record = record.expect("a record");
    let borrowed = case.project.join(".git/worktrees").join(&agent.id);
    assert!(!borrowed.join("merges.git").exists());
    discarded_git::keep(&record, &copy, &case.caps.leaving).expect("taken out");
    assert!(!copy.join(".git").exists());
    undo(&case, &agent).expect("undone");
    assert_eq!(git(&copy, &["rev-parse", "HEAD"]), committed);
}
