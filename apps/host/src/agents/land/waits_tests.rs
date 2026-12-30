use std::fs;
#[cfg(target_os = "macos")]
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::steps::acting;
#[cfg(target_os = "macos")]
use crate::agents::tests::git;
use crate::agents::tests::{Case, PLUGIN, finished, shown};
use crate::agents::{AgentCaps, SEQ, now_ms};

/// Longer than a call that waits for nothing takes on a busy machine, and far shorter than one
/// git run may take.
const SOON: Duration = Duration::from_secs(30);

const TWO_DAYS_MS: u64 = 2 * 24 * 60 * 60 * 1000;

fn pipe(at: &Path) {
    let made = Command::new("/usr/bin/mkfifo").arg(at).status();
    assert!(made.expect("mkfifo runs").success(), "{at:?}");
}

/// A file git reads for longer than any limit, which takes no room.
fn endless(at: &Path) -> fs::File {
    let file = fs::File::create(at).expect("a file");
    file.set_len(1 << 40).expect("its length");
    file
}

fn timed<T>(work: impl FnOnce() -> T) -> (Duration, T) {
    let began = Instant::now();
    let done = work();
    (began.elapsed(), done)
}

fn code<T: std::fmt::Debug>(refused: Result<T, Refusal>) -> String {
    match refused.expect_err("refused") {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        other => panic!("{other:?}"),
    }
}

fn listed(case: &Case) -> usize {
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    listed.items.len()
}

/// The rows of the project's activity that say a copy stays.
fn told(case: &Case) -> usize {
    let rows = case.caps.activity(PLUGIN, "p1".into(), 0).expect("rows");
    let stays = |text: &String| text.contains("so the copy was kept");
    rows.items.iter().filter(|row| stays(&row.text)).count()
}

fn accept(case: &Case, agent: &Agent, tree: String) -> Result<String, Refusal> {
    let done = case
        .caps
        .accept(PLUGIN, agent.id.clone(), tree, "agent: work".into());
    done.map(|done| done.commit)
}

/// Accepts an agent's work and has that be longer ago than a copy is kept.
fn expired(case: &Case) -> Agent {
    let agent = finished(case);
    accept(case, &agent, shown(case, &agent)).expect("accepted");
    let mut held = case.caps.held();
    let mut record = AgentCaps::record(&held, &agent.id).expect("the record");
    record.accepted_at_ms = now_ms() - TWO_DAYS_MS;
    AgentCaps::put(&mut held, record).expect("saved");
    drop(held);
    agent
}

/// Checks that a list is answered soon, that the copy stays and is told of once, that the next
/// list starts no git, and that the owner can still remove the copy.
fn stays_and_is_left_alone(case: &Case, agent: &Agent) {
    let (took, count) = timed(|| listed(case));
    assert_eq!(count, 1);
    assert!(took < SOON, "{took:?}");
    let before = SEQ.load(Ordering::SeqCst);
    listed(case);
    assert_eq!(SEQ.load(Ordering::SeqCst), before, "no git runs again");
    assert!(case.worktree(agent).join("added.txt").exists());
    assert_eq!(told(case), 1);
    let (took, removed) = timed(|| case.caps.remove(PLUGIN, agent.id.clone()));
    removed.expect("removed");
    assert!(took < SOON, "{took:?}");
    assert!(!case.worktree(agent).exists());
}

#[test]
fn a_pipe_named_as_an_ignore_file_in_an_accepted_copy_holds_no_list_up() {
    let case = Case::new();
    let agent = expired(&case);
    pipe(&case.worktree(&agent).join(".gitignore"));
    stays_and_is_left_alone(&case, &agent);
}

#[test]
fn a_file_git_never_ends_reading_in_an_accepted_copy_holds_no_list_up() {
    let case = Case::new();
    let agent = expired(&case);
    endless(&case.worktree(&agent).join("endless.bin"));
    stays_and_is_left_alone(&case, &agent);
}

#[test]
fn a_pipe_in_place_of_a_file_in_an_accepted_copy_is_looked_at_once() {
    let case = Case::new();
    let agent = expired(&case);
    let kept = case.worktree(&agent).join("kept.txt");
    fs::remove_file(&kept).expect("removed");
    pipe(&kept);
    stays_and_is_left_alone(&case, &agent);
}

/// Puts a pipe at each name git opens in a copy: the ignore and attribute files of a folder and
/// what names the commit of a repository in it.
#[cfg(target_os = "macos")]
fn pipes(copy: &Path) {
    for folder in ["sub", "inner/.git/objects", "inner/.git/refs"] {
        fs::create_dir_all(copy.join(folder)).expect("a folder");
    }
    fs::write(copy.join("sub/work.txt"), "work\n").expect("a file");
    fs::write(copy.join("inner/work.txt"), "work\n").expect("a file");
    for name in ["sub/.gitignore", "sub/.gitattributes", "inner/.git/HEAD"] {
        pipe(&copy.join(name));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn work_beside_pipes_is_shown_and_accepted_as_if_they_were_not_there() {
    let case = Case::new();
    let agent = finished(&case);
    pipes(&case.worktree(&agent));
    let (took, tree) = timed(|| shown(&case, &agent));
    assert!(took < SOON, "{took:?}");
    let (took, commit) = timed(|| accept(&case, &agent, tree));
    let commit = commit.expect("accepted");
    assert!(took < SOON, "{took:?}");
    let landed = git(&case.project, &["ls-tree", "-r", "--name-only", &commit]);
    let landed: Vec<_> = landed.lines().collect();
    assert_eq!(
        landed,
        [
            "added.txt",
            "inner/work.txt",
            "kept.txt",
            "sub/work.txt",
            "task.json"
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn work_beside_pipes_can_be_discarded_and_restored() {
    let case = Case::new();
    let agent = finished(&case);
    pipes(&case.worktree(&agent));
    let tree = shown(&case, &agent);
    let id = || agent.id.clone();
    let (took, refused) = timed(|| case.caps.discard(PLUGIN, id(), tree.clone()));
    assert_eq!(code(refused), "agents_ignored_files_not_kept");
    assert!(took < SOON, "{took:?}");
    let files = case.caps.unkept(PLUGIN, id()).expect("the files").files;
    let discarded = case.caps.discard_without(PLUGIN, id(), tree, files);
    discarded.expect("discarded");
    assert!(!case.worktree(&agent).exists());
    case.caps.restore(PLUGIN, id()).expect("restored");
    let work = fs::read_to_string(case.worktree(&agent).join("sub/work.txt"));
    assert_eq!(work.expect("the work"), "work\n");
}

#[test]
fn a_pipe_put_in_as_the_agent_is_stopped_holds_no_decision_up() {
    for discarding in [false, true] {
        let case = Case::new();
        let agent = finished(&case);
        let tree = shown(&case, &agent);
        let late = case.worktree(&agent).join(".gitignore");
        let put = move |point: &str| {
            if point == "stopping" {
                pipe(&late);
            }
        };
        let (took, ()) = timed(|| {
            acting(put, || match discarding {
                true => drop(case.caps.discard(PLUGIN, agent.id.clone(), tree)),
                false => drop(accept(&case, &agent, tree)),
            });
        });
        assert!(took < SOON, "{discarding} {took:?}");
        let set = fs::symlink_metadata(case.worktree(&agent).join(".gitignore"));
        assert!(!set.expect("the pipe").is_file(), "{discarding}");
        let work = fs::read_to_string(case.worktree(&agent).join("added.txt"));
        assert_eq!(work.expect("the work"), "new\n");
    }
}

#[test]
fn a_stopped_agents_file_git_never_ends_reading_refuses_soon_and_leaves_its_index_free() {
    let mut case = Case::new();
    case.caps.copy_within = Duration::from_secs(3);
    let agent = finished(&case);
    let tree = shown(&case, &agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let file = case.worktree(&agent).join("endless.bin");
    endless(&file);
    let (took, accepted) = timed(|| accept(&case, &agent, tree.clone()));
    assert_eq!(code(accepted), "agents_changes_unchecked");
    assert!(took < SOON, "{took:?}");
    let discard = || case.caps.discard(PLUGIN, agent.id.clone(), tree.clone());
    let (took, discarded) = timed(discard);
    assert_eq!(code(discarded), "agents_changes_unchecked");
    assert!(took < SOON, "{took:?}");
    fs::remove_file(file).expect("removed");
    discard().expect("discarded");
}

#[cfg(target_os = "macos")]
#[test]
fn a_repository_whose_branch_is_a_device_is_refused_soon() {
    let case = Case::new();
    let agent = finished(&case);
    let inner = case.worktree(&agent).join("inner");
    for folder in [".git/objects", ".git/refs/heads"] {
        fs::create_dir_all(inner.join(folder)).expect("a folder");
    }
    fs::write(inner.join("work.txt"), "work\n").expect("a file");
    fs::write(inner.join(".git/HEAD"), "ref: refs/heads/m\n").expect("a file");
    symlink("/dev/zero", inner.join(".git/refs/heads/m")).expect("a link");
    let (took, read) = timed(|| case.caps.diff(PLUGIN, agent.id.clone(), 0));
    assert_eq!(code(read), "agents_git_failed");
    assert!(took < SOON, "{took:?}");
}

#[test]
fn a_read_that_does_not_end_holds_no_other_agents_decision_or_read_up() {
    let mut case = Case::new();
    case.caps.answer_within = Duration::from_millis(500);
    let agents = [finished(&case), finished(&case), finished(&case)];
    let ends: Vec<_> = agents[..2]
        .iter()
        .map(|agent| {
            let file = endless(&case.worktree(agent).join("endless.bin"));
            let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
            assert_eq!(code(read), "agents_changes_reading");
            file
        })
        .collect();
    case.caps.answer_within = SOON;
    let (took, tree) = timed(|| shown(&case, &agents[2]));
    assert!(took < SOON, "{took:?}");
    let (took, accepted) = timed(|| accept(&case, &agents[2], tree));
    accepted.expect("accepted");
    assert!(took < SOON, "{took:?}");
    for file in ends {
        file.set_len(0).expect("an end");
    }
}
