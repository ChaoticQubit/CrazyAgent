use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel_processes::{open_files, spawn_gate};
use sdk::generated::agents::Provide as _;

use super::large::tests::{NOT_KEPT, UNREAD, changed, code, read, unkept};
use super::putback_tests::put;
use super::settle_tests::activity;
use crate::agents::aside::Leaving;
use crate::agents::tests::{PLUGIN, git, shown};

/// More folders one in the other than the files a row may hold open.
const LEVELS: usize = 300;

/// What is said of a copy whose folders lie deeper than is looked through for repositories.
const UNSEEN: &str = "Other files in the agent's copy (too many files or folders too deep to look through for Git repositories)";

/// A file at the end of a chain of folders in a copy.
fn deep(copy: &Path) -> PathBuf {
    let folder = copy.join(vec!["d"; LEVELS].join("/"));
    fs::create_dir_all(&folder).expect("folders");
    fs::write(folder.join("file.txt"), "deep\n").expect("a file");
    folder.join("file.txt")
}

/// Runs an ignored row in a process of its own, once a shell has set how many files it may hold open.
fn alone(row: &str, limit: &str) {
    let row = format!("agents::land::deep_tests::{row}");
    let script = format!("{limit}; exec \"$0\" --exact {row} --ignored --nocapture");
    let mut child = Command::new("/bin/sh");
    child.args(["-c", &script]);
    child.arg(std::env::current_exe().expect("the test binary"));
    let done = spawn_gate::collected(&mut child).expect("the row runs");
    let said = String::from_utf8_lossy(&done.stdout);
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{said}{errors}");
    assert!(said.contains("1 passed"), "{said}");
}

#[test]
#[ignore = "run by the row below in a process of its own"]
fn deep_with_few_files() {
    let (case, agent, _, copy) = changed();
    let file = deep(&copy);
    open_files::raise().expect("raised");
    let tree = shown(&case, &agent);
    let id = || agent.id.clone();
    let refused = case.caps.discard(PLUGIN, id(), tree.clone());
    assert_eq!(code(refused), NOT_KEPT);
    let lines = unkept(&case, &agent);
    assert_eq!(lines, [UNSEEN]);
    let done = case.caps.discard_without(PLUGIN, id(), tree.clone(), lines);
    done.expect("discarded");
    case.caps.leaving.wait();
    let names = fs::read_dir(copy.parent().expect("a folder")).expect("the copies");
    assert_eq!(names.count(), 0, "{:?}", activity(&case));
    case.caps.restore(PLUGIN, id()).expect("restored");
    assert_eq!(read(&file), "deep\n");
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
    assert_eq!(shown(&case, &agent), tree);
}

/// A copy with folders deeper than the files the host was started with is discarded and comes back
/// whole.
#[test]
fn a_deep_copy_is_discarded_and_restored_however_few_files_a_host_starts_with() {
    alone("deep_with_few_files", "ulimit -S -n 256");
}

#[test]
#[ignore = "run by the row below in a process of its own"]
fn deep_with_few_files_for_good() {
    let (case, agent, tree, copy) = changed();
    let file = deep(&copy);
    open_files::raise().expect("as far as it goes");
    let id = || agent.id.clone();
    let accepted = case.caps.accept(PLUGIN, id(), tree, "agent: work".into());
    assert_eq!(code(accepted), UNREAD);
    assert_eq!(code(case.caps.diff(PLUGIN, id(), 0)), UNREAD);
    let refused = case.caps.discard(PLUGIN, id(), String::new());
    assert_eq!(code(refused), NOT_KEPT);
    let lines = unkept(&case, &agent);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Every change since")),
        "{lines:?}"
    );
    assert_eq!(read(&file), "deep\n");
    let done = case
        .caps
        .discard_without(PLUGIN, id(), String::new(), lines);
    done.expect("discarded");
    assert!(!copy.exists());
    case.caps.restore(PLUGIN, id()).expect("restored");
    assert!(!file.exists());
}

/// Where no more files can be had, no change is taken without the files git passed over, and the
/// owner reads that they are lost before they are.
#[test]
fn a_copy_too_deep_for_git_is_never_taken_for_a_whole_one() {
    alone("deep_with_few_files_for_good", "ulimit -n 256");
}

#[test]
#[ignore = "run by the row below in a process of its own"]
fn no_file_free() {
    let folder = tempfile::tempdir().expect("a folder");
    let place = folder.path().canonicalize().expect("its place");
    fs::create_dir_all(place.join("ag-1/deep")).expect("folders");
    let leaving = Leaving::new(&place, &place);
    let files: Vec<_> = std::iter::from_fn(|| fs::File::open("/dev/null").ok()).collect();
    let done = leaving.set_aside(&place.join("ag-1"), &place, "ag-1", None);
    drop(files);
    assert_eq!(done, Err("agents_too_many_open_files"));
    assert!(place.join("ag-1/deep").exists());
}

/// A copy that stays since the host can open no more files is not said to stay for its rights.
#[test]
fn a_host_out_of_files_says_so() {
    alone("no_file_free", "ulimit -n 256");
}

/// Folders of 200 bytes that together pass the longest path this system opens: 1024 bytes on
/// macOS, 4096 on Linux.
const PAST_PATH_MAX: usize = if cfg!(target_os = "linux") { 21 } else { 6 };

/// A folder too long for git to open, its first name the one given.
fn too_long(copy: &Path, name: &str) {
    let script = "cd \"$0\" && mkdir \"$1\" && cd \"$1\" && for ((i = 0; i < $3; i++)); do \\
                  mkdir \"$2\" && cd -P \"$2\" || exit 1; done; echo mine > work.txt";
    let mut shell = Command::new("/bin/bash");
    shell.args(["-c", script]).arg(copy).arg(name);
    shell.arg("d".repeat(200)).arg(PAST_PATH_MAX.to_string());
    let made = spawn_gate::collected(&mut shell).expect("a shell");
    let said = String::from_utf8_lossy(&made.stderr);
    assert!(made.status.success(), "{said}");
}

/// A folder git passes over refuses the accept also when its name holds a line break.
#[test]
fn a_folder_passed_over_refuses_whatever_its_name_holds() {
    for name in ["a\nb", "a': Permission denied\nwarning: b"] {
        let (case, agent, _, copy) = changed();
        let tree = shown(&case, &agent);
        too_long(&copy, name);
        let id = agent.id.clone();
        let accepted = case.caps.accept(PLUGIN, id, tree, "agent: work".into());
        assert_eq!(code(accepted), UNREAD, "{name:?}");
    }
}

/// A project that has git end its lines with a carriage return warns of each file it stages, which
/// hides no change of many files and no folder passed over among them.
#[test]
fn many_files_git_warns_of_are_accepted_and_a_folder_among_them_still_refuses() {
    for passed in [false, true] {
        let (case, agent, _, copy) = changed();
        put(&copy, ".gitattributes", "* text eol=crlf\n");
        let name = "n".repeat(200);
        for at in 0..1500 {
            put(&copy, &format!("{at}{name}"), "a\nb\n");
        }
        if passed {
            too_long(&copy, "deep");
        }
        let id = || agent.id.clone();
        let diff = case.caps.diff(PLUGIN, id(), 0);
        if passed {
            assert_eq!(code(diff), UNREAD);
            continue;
        }
        let tree = diff.expect("a diff").tree;
        let done = case.caps.accept(PLUGIN, id(), tree, "agent: work".into());
        done.expect("accepted");
    }
}

/// A project that has git refuse a change of line endings it could not undo has such a change
/// refused, and no setting of the agent's copy lifts that.
#[test]
fn a_line_ending_change_the_project_refuses_stays_refused() {
    for by_the_copy in [false, true] {
        let (case, agent, tree, copy) = changed();
        git(&case.project, &["config", "core.autocrlf", "input"]);
        git(&case.project, &["config", "core.safecrlf", "true"]);
        if by_the_copy {
            git(
                &case.project,
                &["config", "extensions.worktreeConfig", "true"],
            );
            git(&copy, &["config", "--worktree", "core.safecrlf", "false"]);
        }
        put(&copy, "mixed.txt", "a\r\nb\n");
        let id = || agent.id.clone();
        let diff = case.caps.diff(PLUGIN, id(), 0);
        assert_eq!(code(diff), UNREAD, "{by_the_copy}");
        let accepted = case.caps.accept(PLUGIN, id(), tree, "agent: work".into());
        assert_eq!(code(accepted), UNREAD, "{by_the_copy}");
        assert!(!case.project.join("mixed.txt").exists(), "{by_the_copy}");
    }
}
