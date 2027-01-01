use std::fs;
#[cfg(target_os = "macos")]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::settle_tests::{leftovers, stopped_at};
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};

/// Longer than two tries to read a copy take on a busy machine, and far shorter than a read of
/// a file without end.
pub(in super::super) const SOON: Duration = Duration::from_secs(60);

/// How long a row that must succeed gives a look at a copy. A look at a file without end lasts
/// all of it.
pub(in super::super) const LOOK: Duration = Duration::from_secs(6);

pub(in super::super) const UNREAD: &str = "agents_copy_unread";
pub(in super::super) const NOT_KEPT: &str = "agents_ignored_files_not_kept";
pub(in super::super) const READING: &str = "agents_changes_reading";
pub(in super::super) const ENDLESS: &str = "sub/endless.bin (larger than 512 MB)";
pub(super) const ALL: &str =
    "Every change since the last commit on the agent's branch (Git could not read the copy)";

pub(in super::super) fn code<T: std::fmt::Debug>(refused: Result<T, Refusal>) -> String {
    match refused.expect_err("refused") {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

/// A file of a size that takes no room on the disk.
pub(in super::super) fn sparse(at: &Path, bytes: u64) {
    fs::create_dir_all(at.parent().expect("a parent")).expect("its folder");
    let file = fs::File::create(at).expect("a file");
    file.set_len(bytes).expect("its length");
}

/// A case whose git reads a copy for a few seconds at most, a stopped agent that ignores one
/// file, the tree of its changes and its copy.
pub(in super::super) fn changed() -> (Case, Agent, String, PathBuf) {
    let mut case = Case::new();
    fs::write(case.project.join(".gitignore"), "/.env\n").expect("a file");
    git(&case.project, &["add", "."]);
    git(&case.project, &["commit", "-qm", "ignores"]);
    case.caps.git_limits.copy_within = LOOK;
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    fs::write(copy.join(".env"), "KEY=mine\n").expect("a file");
    let tree = shown(&case, &agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    (case, agent, tree, copy)
}

fn discard(case: &Case, agent: &Agent, tree: &str) -> Result<(), Refusal> {
    let began = Instant::now();
    let done = case.caps.discard(PLUGIN, agent.id.clone(), tree.to_owned());
    assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
    done
}

fn without(case: &Case, agent: &Agent, files: &[String]) -> Result<(), Refusal> {
    let began = Instant::now();
    let (id, files) = (agent.id.clone(), files.to_vec());
    let done = case.caps.discard_without(PLUGIN, id, String::new(), files);
    assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
    done
}

pub(in super::super) fn unkept(case: &Case, agent: &Agent) -> Vec<String> {
    let unkept = case.caps.unkept(PLUGIN, agent.id.clone());
    unkept.expect("a list").files
}

pub(in super::super) fn read(at: &Path) -> String {
    fs::read_to_string(at).expect("a file")
}

/// The names in the project's git folder that a set aside copy leaves there.
fn left(case: &Case) -> Vec<PathBuf> {
    let mut folders = vec![case.project.join(".git")];
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if fs::metadata(&path).expect("a file").len() >= 512 << 20 {
                files.push(path);
            }
        }
    }
    files
}

#[test]
fn a_stopped_agents_endless_file_is_named_keeps_accept_away_and_can_be_discarded() {
    let (case, agent, tree, copy) = changed();
    let file = copy.join("sub/endless.bin");
    sparse(&file, 1 << 40);
    let began = Instant::now();
    let (id, message) = (agent.id.clone(), "agent: work".to_owned());
    let accepted = case.caps.accept(PLUGIN, id, tree.clone(), message);
    assert_eq!(code(accepted), UNREAD);
    assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
    assert_eq!(unkept(&case, &agent), [ENDLESS]);
    assert_eq!(code(discard(&case, &agent, &tree)), UNREAD);
    assert_eq!(unkept(&case, &agent), [ENDLESS]);
    for other in [vec![], vec!["other.bin".to_owned()]] {
        assert_eq!(code(without(&case, &agent, &other)), NOT_KEPT);
        assert_eq!(fs::metadata(&file).expect("the file").len(), 1 << 40);
        assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
    }
    assert_eq!(unkept(&case, &agent), [ENDLESS]);
    without(&case, &agent, &[ENDLESS.to_owned()]).expect("discarded");
    assert!(!copy.exists());
    assert_eq!(left(&case), Vec::<PathBuf>::new());
    assert_eq!(unkept(&case, &agent), Vec::<String>::new());
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(read(&copy.join("added.txt")), "new\n");
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
    assert!(!file.exists());
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_copy_that_is_still_read_can_be_discarded_at_once() {
    let (mut case, agent, _, copy) = changed();
    case.caps.answer_within = Duration::from_millis(500);
    sparse(&copy.join("sub/endless.bin"), 1 << 40);
    let reading = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    assert_eq!(code(reading), READING);
    assert_eq!(code(discard(&case, &agent, "")), NOT_KEPT);
    let files = unkept(&case, &agent);
    assert_eq!(files, [ENDLESS]);
    let again = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    assert_eq!(code(again), READING);
    without(&case, &agent, &files).expect("discarded");
    assert!(!copy.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_read_that_takes_too_much_memory_names_the_file() {
    let (mut case, agent, _, copy) = changed();
    case.caps.git_limits.memory = 96 << 20;
    sparse(&copy.join("sub/.gitignore"), 700 << 20);
    let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    assert_eq!(code(read), UNREAD);
    let files = unkept(&case, &agent);
    assert_eq!(files, ["sub/.gitignore (larger than 512 MB)"]);
    without(&case, &agent, &files).expect("discarded");
    assert!(!copy.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_copy_git_cannot_read_for_another_reason_is_discarded_down_to_its_last_commit() {
    let (case, agent, _, copy) = changed();
    fs::create_dir_all(copy.join("inner/.git/objects")).expect("a folder");
    fs::create_dir_all(copy.join("inner/.git/refs/heads")).expect("a folder");
    fs::write(copy.join("inner/.git/HEAD"), "ref: refs/heads/m\n").expect("a file");
    fs::write(copy.join("inner/work.txt"), "work\n").expect("a file");
    symlink("/dev/zero", copy.join("inner/.git/refs/heads/m")).expect("a link");
    assert_eq!(code(discard(&case, &agent, "")), NOT_KEPT);
    let files = unkept(&case, &agent);
    assert!(files.contains(&ALL.to_owned()), "{files:?}");
    assert_eq!(read(&copy.join("added.txt")), "new\n");
    without(&case, &agent, &files).expect("discarded");
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(read(&copy.join("kept.txt")), "first\n");
    assert!(!copy.join("added.txt").exists());
}

#[test]
fn a_copy_git_can_read_is_not_discarded_unseen() {
    let (case, agent, tree, copy) = changed();
    assert_eq!(code(discard(&case, &agent, "")), READING);
    assert_eq!(code(without(&case, &agent, &[])), READING);
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_large_file_git_can_read_is_not_deleted_unseen() {
    let (mut case, agent, _, copy) = changed();
    case.caps.git_limits.copy_within = SOON;
    let file = copy.join("sub/data.bin");
    sparse(&file, 513 << 20);
    assert_eq!(code(discard(&case, &agent, "")), READING);
    let line = "sub/data.bin (larger than 512 MB)".to_owned();
    assert_eq!(code(without(&case, &agent, &[line])), READING);
    assert_eq!(fs::metadata(&file).expect("the file").len(), 513 << 20);
}

#[test]
fn a_tracked_file_made_endless_is_restored_as_it_was_last_read() {
    let mut case = Case::new();
    case.caps.git_limits.copy_within = LOOK;
    let agent = finished(&case);
    let kept = case.worktree(&agent).join("kept.txt");
    fs::write(&kept, "second\n").expect("a file");
    let tree = shown(&case, &agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    sparse(&kept, 1 << 40);
    assert_eq!(code(discard(&case, &agent, "")), NOT_KEPT);
    assert_eq!(fs::metadata(&kept).expect("the file").len(), 1 << 40);
    let files = unkept(&case, &agent);
    assert_eq!(files, ["kept.txt (larger than 512 MB)"]);
    without(&case, &agent, &files).expect("discarded");
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(read(&kept), "second\n");
    assert_eq!(shown(&case, &agent), tree);
}

#[test]
fn a_running_agent_is_not_stopped_by_a_discard_of_what_was_not_read() {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let refused = code(discard(&case, &agent, ""));
    assert!(refused.starts_with("agents_changes_"), "{refused}");
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    assert_eq!(listed.items[0].state, "running");
}

#[test]
fn a_host_that_stops_with_a_large_file_outside_the_copy_has_it_back_in_place() {
    let (mut case, agent, _, copy) = changed();
    let file = copy.join("sub/endless.bin");
    sparse(&file, 1 << 40);
    let (points, ended) = stopped_at(1, || discard(&case, &agent, ""));
    assert_eq!(points, ["large file out"]);
    assert!(ended.is_none() && !file.exists());
    case.caps = case.restarted();
    assert_eq!(fs::metadata(&file).expect("the file").len(), 1 << 40);
    assert_eq!(leftovers(&case), Vec::<PathBuf>::new());
}
