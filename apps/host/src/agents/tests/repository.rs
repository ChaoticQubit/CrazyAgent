use std::fs;

use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::{Case, PLUGIN, git};
use crate::agents::land::steps::acting;

/// The case's project with its repository taken away and some files in it.
fn bare_folder() -> Case {
    let case = Case::new();
    let root = &case.project;
    fs::remove_dir_all(root.join(".git")).expect("no repository");
    fs::create_dir_all(root.join("src")).expect("a folder");
    fs::create_dir_all(root.join("build")).expect("a folder");
    for (path, text) in [
        (".gitignore", "build/\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("src/a file [1].txt", "x\n"),
        ("build/out.bin", "x\n"),
        (".env", "TOKEN=value\n"),
        ("src/deploy", "-----BEGIN OPENSSH PRIVATE KEY-----\n"),
    ] {
        fs::write(root.join(path), text).expect("a file");
    }
    case
}

fn code<T: std::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result {
        Err(Refusal::Rejected { code } | Refusal::Failed { code }) => code,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_folder_becomes_a_repository_only_with_the_files_the_owner_was_shown() {
    let case = bare_folder();
    assert_eq!(code(case.start()), "agents_project_not_a_repo");
    let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    assert_eq!(seen.state, "no_repository");
    assert_eq!(seen.commit, [".gitignore", "kept.txt", "src/ (2 files)"]);
    assert_eq!(seen.left_out, [".env", "src/deploy"]);
    assert!(
        !case.project.join(".git").exists(),
        "looking writes nothing"
    );
    fs::write(case.project.join("late.txt"), "x\n").expect("a file");
    let confirmed = |seen: &sdk::generated::agents::Repository| {
        case.caps.create_repository(
            PLUGIN,
            "p1".into(),
            seen.commit.clone(),
            seen.left_out.clone(),
            seen.digest.clone(),
        )
    };
    assert_eq!(code(confirmed(&seen)), "agents_repository_changed");
    assert!(!case.project.join(".git").exists());
    let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    confirmed(&seen).expect("made");
    let files = git(&case.project, &["ls-tree", "-r", "--name-only", "main"]);
    assert_eq!(
        files,
        ".gitignore\nkept.txt\nlate.txt\nsrc/a file [1].txt\nsrc/main.rs"
    );
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
    let now = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    assert_eq!(now.state, "ready");
    case.start().expect("an agent starts");
}

#[test]
fn a_repository_with_no_commit_and_an_empty_folder_get_a_first_commit() {
    let case = Case::new();
    let root = &case.project;
    fs::remove_dir_all(root.join(".git")).expect("no repository");
    fs::remove_file(root.join("kept.txt")).expect("an empty folder");
    git(root, &["init", "-q", "-b", "trunk"]);
    assert_eq!(code(case.start()), "agents_project_no_commit");
    let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    assert_eq!((seen.state.as_str(), seen.files), ("no_commit", 0));
    case.caps
        .create_repository(PLUGIN, "p1".into(), seen.commit, seen.left_out, seen.digest)
        .expect("made");
    assert_eq!(git(root, &["log", "--format=%s", "trunk"]), "Start project");
    case.start().expect("an agent starts");
}

#[test]
fn a_secret_the_ignore_file_takes_back_stops_the_commit() {
    let case = bare_folder();
    fs::write(case.project.join(".gitignore"), "build/\n!.env\n").expect("a file");
    let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    let made =
        case.caps
            .create_repository(PLUGIN, "p1".into(), seen.commit, seen.left_out, seen.digest);
    assert_eq!(code(made), "agents_repository_changed");
    assert!(!case.project.join(".git").exists());
}

#[test]
fn a_first_commit_whose_index_cannot_be_put_in_place_is_finished_at_the_next_start() {
    for empty in [false, true] {
        let mut case = bare_folder();
        let root = case.project.clone();
        if empty {
            fs::remove_dir_all(&root).expect("removed");
            fs::create_dir(&root).expect("an empty folder");
        }
        let index = root.join(".git/index");
        let in_the_way = {
            let index = index.clone();
            move |point: &str| {
                if point == "moved" {
                    fs::create_dir(&index).expect("in the way");
                }
            }
        };
        let made = acting(in_the_way, || {
            if empty {
                return case.caps.start_repository(&root);
            }
            let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
            let (commit, left_out) = (seen.commit, seen.left_out);
            let made =
                case.caps
                    .create_repository(PLUGIN, "p1".into(), commit, left_out, seen.digest);
            made.map(drop)
        });
        assert_eq!(code(made), "agents_landing_unsettled", "empty {empty}");
        fs::remove_dir(&index).unwrap_or_default();
        case.caps = case.restarted();
        let lists = fs::read_dir(case.state_root().join("landings")).expect("the lists");
        assert_eq!(lists.count(), 0, "empty {empty}");
        let now = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
        assert_eq!(now.state, "ready", "empty {empty}");
        assert_eq!(git(&root, &["status", "--porcelain"]), "", "empty {empty}");
        case.start().expect("an agent starts");
    }
}

/// A git run that something ended before it could answer is a failure, never the answer that
/// a git run gives with a code other than 0.
#[test]
fn a_git_run_ended_by_a_signal_is_no_answer() {
    use kernel_processes::exec::Owner;
    let case = Case::new();
    let git = case.caps.git(&case.project);
    let shell = std::path::Path::new("/bin/sh");
    let ran = |script: &str| {
        let mut command = std::process::Command::new(shell);
        command.args(["-c", script]);
        let run = git
            .runs
            .start(Owner(0), &mut command, shell, true)
            .expect("started");
        git.collected(Owner(0), run, &|| false).map(|ran| ran.code)
    };
    assert_eq!(ran("exit 1"), Ok(1));
    assert_eq!(ran("kill -KILL $$"), Err("agents_git_failed"));
}
