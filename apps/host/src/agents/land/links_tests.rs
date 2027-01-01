use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};

use sdk::Refusal;
use sdk::generated::agents::{Agent, CleanupMode, CleanupSettings, Provide as _};

use super::super::large::tests::{NOT_KEPT, changed, code, read, sparse, unkept};
use super::super::putback_tests::{commit, on_disk, put};
use super::super::settle_tests::activity;
use super::super::steps::listing_runs;
use crate::agents::tests::{Case, PLUGIN, finished, git, shown};
use kernel_storage::folder::Below;

const LEAVES: &str = "agents_accept_leaves_files";
const ENDLESS: &str = "large/endless.bin (larger than 512 MB)";

/// Longer than the git runs of one read take on a busy machine.
const BUSY: Duration = Duration::from_secs(10);

/// Names a repository may be at in a copy, with what else a path may hold.
const PLACES: [&str; 3] = ["inner", "deep/er/in  ner", "li\nne"];

fn committed(at: &Path) {
    git(at, &["add", "-A"]);
    let who = ["-c", "user.name=a", "-c", "user.email=a@b"];
    git(at, &[&who[..], &["commit", "-qm", "own"]].concat());
}

/// Makes a repository with one commit at a folder.
fn repository(at: &Path) {
    put(at, "base.txt", "x\n");
    git(at, &["init", "-q"]);
    committed(at);
}

/// Takes the git folder of a repository away and goes on working in it.
fn plain_again(at: &Path) {
    fs::remove_dir_all(at.join(".git")).expect("gone");
    put(at, "src/work.txt", "work\n");
}

/// Discards an agent's changes read at a tree without what is named, if anything is. Output:
/// what was named.
fn discarded(case: &Case, agent: &Agent, tree: &str) -> Vec<String> {
    let (id, tree) = (|| agent.id.clone(), || tree.to_owned());
    let Err(refused) = case.caps.discard(PLUGIN, id(), tree()) else {
        return Vec::new();
    };
    assert_eq!(code(Err::<(), Refusal>(refused)), NOT_KEPT);
    let files = unkept(case, agent);
    let done = case
        .caps
        .discard_without(PLUGIN, id(), tree(), files.clone());
    done.expect("discarded");
    files
}

fn restored(case: &Case, agent: &Agent) {
    let done = case.caps.restore(PLUGIN, agent.id.clone());
    done.expect("restored");
}

/// The tree a discard is asked with: that of the changes, or none for a copy git cannot read.
fn asked(case: &Case, agent: &Agent, copy: &Path, readable: bool) -> String {
    if readable {
        return shown(case, agent);
    }
    sparse(&copy.join("large/endless.bin"), 1 << 40);
    String::new()
}

fn accept(case: &Case, agent: &Agent) -> Result<String, Refusal> {
    let (id, tree) = (agent.id.clone(), shown(case, agent));
    let done = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
    done.map(|done| done.commit)
}

/// The rows of the project's activity that name a folder of the agent's copy.
fn named(case: &Case, kind: &str, folder: &str) -> usize {
    let rows = activity(case).into_iter();
    rows.filter(|(of, text)| of == kind && text.contains(folder))
        .count()
}

#[test]
fn what_was_a_repository_is_kept_by_either_discard() {
    for readable in [true, false] {
        let (mut case, agent, _, copy) = changed();
        case.caps.git_limits.copy_within = BUSY;
        PLACES.iter().for_each(|at| repository(&copy.join(at)));
        let first = shown(&case, &agent);
        PLACES.iter().for_each(|at| plain_again(&copy.join(at)));
        let now = shown(&case, &agent);
        assert_ne!(first, now, "the files are changes of the agent's");
        let had = on_disk(&copy);
        let tree = asked(&case, &agent, &copy, readable);
        let files = discarded(&case, &agent, &tree);
        let lost: &[&str] = if readable { &[] } else { &[ENDLESS] };
        assert_eq!(files, lost, "{readable}");
        restored(&case, &agent);
        let back = on_disk(&copy);
        for (path, thing) in had {
            assert_eq!(back.get(&path), Some(&thing), "{readable} {path:?}");
        }
        assert_eq!(shown(&case, &agent), now, "{readable}");
    }
}

#[test]
fn what_was_a_repository_is_accepted_as_files() {
    let (case, agent, _, copy) = changed();
    PLACES.iter().for_each(|at| repository(&copy.join(at)));
    shown(&case, &agent);
    PLACES.iter().for_each(|at| plain_again(&copy.join(at)));
    accept(&case, &agent).expect("accepted");
    for at in PLACES {
        for (name, text) in [("base.txt", "x\n"), ("src/work.txt", "work\n")] {
            assert_eq!(read(&case.project.join(at).join(name)), text, "{at:?}");
        }
    }
}

#[test]
fn a_repository_in_the_copy_is_named_and_not_accepted_as_a_link() {
    let (case, agent, _, copy) = changed();
    repository(&copy.join("deep/inner"));
    let had = on_disk(&copy);
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    for _ in 0..2 {
        assert_eq!(code(accept(&case, &agent)), LEAVES);
        assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
        assert_eq!(on_disk(&copy), had);
        assert_eq!(named(&case, "not_accepted", "deep/inner/"), 1);
    }
    fs::remove_dir_all(copy.join("deep/inner/.git")).expect("gone");
    accept(&case, &agent).expect("accepted");
    let landed = case.project.join("deep/inner/base.txt");
    assert_eq!(read(&landed), "x\n");
}

/// A case whose project holds a link to another repository at `sub`, and a stopped agent.
fn with_link() -> (Case, Agent, PathBuf) {
    let case = Case::new();
    repository(&case.project.join("sub"));
    commit(&case);
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    (case, agent, copy)
}

#[test]
fn files_in_the_folder_of_a_link_are_named_on_either_discard() {
    for readable in [true, false] {
        let (mut case, agent, copy) = with_link();
        case.caps.git_limits.copy_within = BUSY;
        put(&copy, "sub/src/work.txt", "work\n");
        let tree = asked(&case, &agent, &copy, readable);
        let mut lost = vec!["sub/ (a submodule's folder, whose files Git does not look at)"];
        if !readable {
            lost.push(ENDLESS);
        }
        assert_eq!(discarded(&case, &agent, &tree), lost);
        restored(&case, &agent);
        assert_eq!(read(&copy.join("added.txt")), "new\n");
        assert_eq!(fs::read_dir(copy.join("sub")).expect("a folder").count(), 0);
        assert_eq!(discarded(&case, &agent, &shown(&case, &agent)), [""; 0]);
    }
}

#[test]
fn files_in_the_folder_of_a_link_are_not_left_behind_by_an_accept() {
    let (case, agent, copy) = with_link();
    put(&copy, "sub/src/work.txt", "work\n");
    assert_eq!(code(accept(&case, &agent)), LEAVES);
    assert_eq!(named(&case, "not_accepted", "sub/"), 1);
    assert_eq!(read(&copy.join("sub/src/work.txt")), "work\n");
    fs::remove_dir_all(copy.join("sub/src")).expect("moved out");
    accept(&case, &agent).expect("an empty folder leaves nothing");
    assert_eq!(read(&case.project.join("added.txt")), "new\n");
}

/// Checks the repository of the project's link out in the agent's copy.
fn checked_out(case: &Case, copy: &Path) {
    fs::remove_dir(copy.join("sub")).expect("it was empty");
    let from = case.project.join("sub");
    let words = [OsStr::new("clone"), OsStr::new("-q"), from.as_os_str()];
    let words = words.map(|word| word.to_str().expect("text"));
    git(copy, &[&words[..], &["sub"]].concat());
}

fn once_landed(case: &Case) {
    let (mode, days) = (CleanupMode::OnceLanded, 1);
    let saved = case
        .caps
        .save_cleanup(PLUGIN, CleanupSettings { mode, days });
    saved.expect("saved");
}

#[test]
fn a_checked_out_link_is_named_by_an_accept_and_its_copy_stays() {
    let (case, agent, copy) = with_link();
    once_landed(&case);
    checked_out(&case, &copy);
    put(&copy, "sub/more.txt", "not committed\n");
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project.join("added.txt")), "new\n");
    assert_eq!(named(&case, "files_kept", "sub/"), 1);
    case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
    assert_eq!(read(&copy.join("sub/more.txt")), "not committed\n");
}

#[test]
fn a_link_moved_to_a_commit_of_the_copy_alone_is_not_accepted() {
    let (case, agent, copy) = with_link();
    checked_out(&case, &copy);
    put(&copy, "sub/more.txt", "committed\n");
    committed(&copy.join("sub"));
    assert_eq!(code(accept(&case, &agent)), LEAVES);
    assert_eq!(named(&case, "not_accepted", "sub/"), 1);
}

#[test]
fn a_copy_whose_link_was_filled_after_its_accept_is_not_removed() {
    let (case, agent, copy) = with_link();
    let tree = shown(&case, &agent);
    accept(&case, &agent).expect("accepted");
    put(&copy, "sub/late.txt", "late\n");
    let record = |case: &Case| {
        let held = case.caps.held();
        crate::agents::AgentCaps::record(&held, &agent.id).expect("a record")
    };
    let accepted = record(&case);
    case.caps.clean_up(&mut case.caps.held(), accepted, &tree);
    assert_eq!(read(&copy.join("sub/late.txt")), "late\n");
    assert!(record(&case).copy_changed);
}

#[test]
fn a_link_in_place_of_a_folder_keeps_what_it_leads_to() {
    let (case, agent, _, copy) = changed();
    repository(&copy.join("inner"));
    shown(&case, &agent);
    let outside = case.project.with_file_name("outside");
    put(&outside, "theirs.txt", "theirs\n");
    fs::remove_dir_all(copy.join("inner")).expect("gone");
    symlink(&outside, copy.join("inner")).expect("a link");
    let tree = shown(&case, &agent);
    assert_eq!(discarded(&case, &agent, &tree), [""; 0]);
    assert_eq!(read(&outside.join("theirs.txt")), "theirs\n");
    restored(&case, &agent);
    assert_eq!(fs::read_link(copy.join("inner")).expect("a link"), outside);
}

/// Copies the files and folders below one folder into another.
fn copied(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("a folder") {
        let entry = entry.expect("an entry");
        let to = to.join(entry.file_name());
        match entry.file_type().expect("a kind").is_dir() {
            true => copied(&entry.path(), &to),
            false => drop(fs::copy(entry.path(), to).expect("copied")),
        }
    }
}

#[test]
fn many_repositories_take_no_more_git_runs_than_one() {
    let mut runs = BTreeMap::new();
    for count in [1, 300] {
        let (mut case, agent, _, copy) = changed();
        case.caps.git_limits.copy_within = 6 * BUSY;
        let first = copy.join("many/0");
        repository(&first);
        for at in 1..count {
            copied(&first, &copy.join(format!("many/{at}")));
        }
        let tree = shown(&case, &agent);
        let id = || agent.id.clone();
        let refused = case.caps.discard(PLUGIN, id(), tree);
        assert_eq!(code(refused), NOT_KEPT);
        assert_eq!(
            unkept(&case, &agent).len(),
            1,
            "counted or named in one line"
        );
        for at in 0..count {
            plain_again(&copy.join(format!("many/{at}")));
        }
        let (pressed, listed) = listing_runs(|| case.caps.discard(PLUGIN, id(), "0".repeat(40)));
        assert_eq!(code(pressed), "agents_changes_moved");
        runs.insert(count, listed.len());
        let tree = shown(&case, &agent);
        assert_eq!(discarded(&case, &agent, &tree), [""; 0]);
        restored(&case, &agent);
        let last = copy.join(format!("many/{}/src/work.txt", count - 1));
        assert_eq!(read(&last), "work\n");
    }
    assert_eq!(runs[&1], runs[&300]);
}

#[test]
fn a_copy_without_a_link_is_not_asked_for_any() {
    for readable in [true, false] {
        let (case, agent, _, copy) = changed();
        let tree = asked(&case, &agent, &copy, readable);
        let id = agent.id.clone();
        let (pressed, runs) = listing_runs(|| case.caps.discard(PLUGIN, id, tree));
        assert_eq!(pressed.is_ok(), readable);
        let kinds: Vec<&str> = runs.iter().map(|run| run.kind.as_str()).collect();
        assert!(!kinds.contains(&"Links"), "{readable} {kinds:?}");
    }
}

/// Makes a chain of folders, one in the other, below a folder.
fn chain(below: &Path, levels: usize) {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY;
    let mut at = rustix::fs::open(below, flags, Mode::empty()).expect("a folder");
    for _ in 0..levels {
        rustix::fs::mkdirat(&at, "d", Mode::from_raw_mode(0o755)).expect("a folder");
        at = rustix::fs::openat(&at, "d", flags, Mode::empty()).expect("a folder");
    }
}

#[test]
fn a_deep_chain_in_the_folder_of_a_link_holds_no_call_up_and_is_not_taken() {
    let (mut case, agent, copy) = with_link();
    case.caps.git_limits.copy_within = 6 * BUSY;
    chain(&copy.join("sub"), 1_000);
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    let began = Instant::now();
    let tree = shown(&case, &agent);
    let read = began.elapsed();
    let done = case
        .caps
        .accept(PLUGIN, agent.id.clone(), tree.clone(), "agent: work".into());
    let accepted = began.elapsed() - read;
    let code = done.map(|done| done.commit).map(drop);
    assert_eq!(self::code(code), LEAVES);
    assert_eq!(git(&case.project, &["rev-parse", "HEAD"]), head);
    let began = Instant::now();
    let files = discarded(&case, &agent, &tree);
    let gone = began.elapsed();
    let link = "sub/ (a submodule's folder, whose files Git does not look at)";
    let deep = "Other files in the agent's copy (too many files or folders too deep to look \
                through for Git repositories)";
    assert_eq!(files, [deep, link]);
    eprintln!("deep chain: read {read:?} accept {accepted:?} discard {gone:?}");
    assert!(
        read.max(accepted).max(gone) < 3 * BUSY,
        "{read:?} {accepted:?} {gone:?}"
    );
}

#[test]
fn a_project_with_many_folders_beside_its_link_is_still_accepted() {
    let mut case = Case::new();
    repository(&case.project.join("sub"));
    for at in 0..200 {
        put(&case.project, &format!("d{at}/e/f/g/h/i/j/k/a"), "a\n");
    }
    commit(&case);
    case.caps.git_limits.output = 32 << 10;
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    put(&copy, "added.txt", "new\n");
    accept(&case, &agent).expect("accepted");
    assert_eq!(read(&case.project.join("added.txt")), "new\n");
}

#[test]
fn a_path_with_dots_is_not_followed_out_of_a_folder() {
    let root = tempfile::tempdir().expect("a folder");
    put(root.path(), "copy/in/file.txt", "x\n");
    let below = Below::open(&root.path().join("copy")).expect("open");
    for path in [&b".."[..], b"in/..", b"in/../..", b"."] {
        let kind = |error: std::io::Error| error.kind();
        let read = below.names(path).map_err(kind);
        assert_eq!(read, Err(std::io::ErrorKind::InvalidInput), "{path:?}");
        let opened = below.below(path).map(drop).map_err(kind);
        assert_eq!(opened, Err(std::io::ErrorKind::InvalidInput), "{path:?}");
    }
}
