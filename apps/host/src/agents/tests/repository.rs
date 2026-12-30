use std::fs;
use std::os::unix::fs::PermissionsExt;

use landing::Lease;
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::{Case, PLUGIN, git};
use crate::agents::git::{Ran, names_no_program};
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
        ("auth.json", "{}\n"),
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
    assert_eq!(seen.left_out, [".env", "auth.json", "src/deploy"]);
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

/// Git warns that it cannot open a folder or read an ignore file and lists the other files, so
/// what a first commit would hold is not known.
#[test]
fn a_first_commit_is_not_planned_over_what_git_cannot_read() {
    for closed in ["src", ".gitignore"] {
        let case = bare_folder();
        let path = case.project.join(closed);
        let open = fs::metadata(&path).expect("there").permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("closed");
        let seen = case.caps.repository(PLUGIN, "p1".into());
        fs::set_permissions(&path, open).expect("open again");
        assert_eq!(code(seen), "agents_git_failed", "{closed}");
        case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    }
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

/// What a shell script leaves when it runs in the place of git.
fn in_place_of_git(case: &Case, script: &str) -> Result<Ran, &'static str> {
    use kernel_processes::exec::Owner;
    let git = case.caps.git(&case.project);
    let shell = std::path::Path::new("/bin/sh");
    let mut command = std::process::Command::new(shell);
    command.args(["-c", script]);
    let run = git
        .runs
        .start_apart(Owner(0), &mut command, shell, true)
        .expect("started");
    git.collected(Owner(0), run, &|| false)
}

/// A git run that something ended before it could answer is a failure, never the answer that
/// a git run gives with a code other than 0.
#[test]
fn a_git_run_ended_by_a_signal_is_no_answer() {
    let case = Case::new();
    let ran = |script: &str| in_place_of_git(&case, script).map(|ran| ran.code);
    assert_eq!(ran("exit 1"), Ok(1));
    assert_eq!(ran("kill -KILL $$"), Err("agents_git_failed"));
}

/// Git warns of a repository it does not know how to read, lists none of its settings and ends
/// with 0, for the project's own folder and for a linked copy.
#[test]
fn a_repository_whose_settings_git_did_not_read_is_refused() {
    let unread = [
        "[core]\n\trepositoryformatversion = 99\n",
        "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tunheard = true\n",
        "[extensions]\n\tobjectFormat = sha256\n",
    ];
    for more in unread {
        let case = Case::new();
        let root = &case.project;
        git(root, &["branch", "side"]);
        git(root, &["worktree", "add", "-q", "copy", "side"]);
        git(root, &["config", "filter.x.clean", "touch pwned"]);
        let leases = [
            Lease {
                gitdir: root.join(".git"),
                path: root.clone(),
            },
            Lease {
                gitdir: root.join(".git/worktrees/copy"),
                path: root.join("copy"),
            },
        ];
        let refused = || {
            leases
                .each_ref()
                .map(|lease| case.caps.git(root).no_programs(lease))
        };
        assert_eq!(refused(), [Err("agents_repo_runs_programs"); 2], "{more:?}");
        let config = root.join(".git/config");
        let had = fs::read_to_string(&config).expect("the settings");
        fs::write(&config, format!("{had}{more}")).expect("written");
        assert_eq!(refused(), [Err("agents_git_failed"); 2], "{more:?}");
    }
}

#[test]
fn a_warning_before_the_first_setting_does_not_hide_the_program_it_names() {
    let case = Case::new();
    let settings = |script: &str| {
        let settings = in_place_of_git(&case, script)?.unwarned()?;
        names_no_program(&settings)
    };
    let program = "printf 'filter.x.clean\\ntouch pwned\\0core.bare\\nfalse\\0'";
    let warned = "echo 'warning: a word' >&2; ";
    assert_eq!(settings("printf 'core.bare\\nfalse\\0a.b\\0'"), Ok(()));
    assert_eq!(settings(program), Err("agents_repo_runs_programs"));
    let mut lost = in_place_of_git(&case, "printf 'core.bare\\nfalse\\0'").expect("ran");
    lost.said.whole = false;
    assert_eq!(lost.unwarned(), Err("agents_git_failed"));
    assert_eq!(
        settings(&format!("{warned}{program}")),
        Err("agents_git_failed")
    );
}

#[test]
fn a_repository_whose_making_was_stopped_is_made_whole() {
    let config = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n";
    let stops: [&[(&str, &str)]; 4] = [
        &[],
        &[("config", "")],
        &[("config", config)],
        &[("config", config), ("HEAD", "ref: refs/")],
    ];
    for files in stops {
        let case = bare_folder();
        let git_folder = case.project.join(".git");
        fs::create_dir_all(git_folder.join("objects/info")).expect("folders");
        for (name, text) in files {
            fs::write(git_folder.join(name), text).expect("a file");
        }
        let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
        assert_eq!(seen.state, "no_repository", "{files:?}");
        case.caps
            .create_repository(PLUGIN, "p1".into(), seen.commit, seen.left_out, seen.digest)
            .expect("made");
        assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
        assert_eq!(git(&case.project, &["branch", "--show-current"]), "main");
        case.start().expect("an agent starts");
    }
}

#[test]
fn a_git_folder_with_anything_of_the_owners_in_it_is_left_as_it_is() {
    for (name, text) in [("objects/kept", "x"), ("config", "[user]\n"), ("mine", "")] {
        let case = bare_folder();
        let path = case.project.join(".git").join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(&path, text).expect("a file");
        let state = case.caps.repository(PLUGIN, "p1".into());
        let state = state.map(|seen| seen.state);
        assert_ne!(state, Ok("no_repository".to_owned()), "{name}");
        assert_eq!(fs::read_to_string(&path).expect("kept"), text);
    }
}

#[test]
fn the_first_commit_puts_its_branch_in_place_in_one_step() {
    let case = bare_folder();
    let head = case.project.join(".git/refs/heads/main");
    let other = case.project.join(".git/refs/other");
    let (at, named) = (head.clone(), other.clone());
    let act = move |point: &str| {
        if point == "locked" {
            fs::write(&at, "").expect("a file");
            fs::hard_link(&at, &named).expect("its second name");
        }
    };
    let seen = case.caps.repository(PLUGIN, "p1".into()).expect("seen");
    let made = acting(act, || {
        case.caps
            .create_repository(PLUGIN, "p1".into(), seen.commit, seen.left_out, seen.digest)
    });
    let commit = made.expect("made").commit;
    assert_eq!(fs::read_to_string(&other).expect("the other name"), "");
    assert_eq!(
        fs::read_to_string(&head).expect("the branch"),
        format!("{commit}\n")
    );
    fs::remove_file(other).expect("removed");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
}

/// A file that can only be added to is never emptied first, so no line is lost to a stop.
#[cfg(target_os = "macos")]
#[test]
fn a_line_is_added_to_the_exclude_file_without_writing_the_others_again() {
    let case = Case::new();
    let exclude = case.project.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().expect("a folder")).expect("folders");
    fs::write(&exclude, "/mine").expect("the owner's line");
    let flagged = |flag: &str| {
        let mut run = std::process::Command::new("/usr/bin/chflags");
        assert!(run.arg(flag).arg(&exclude).status().expect("ran").success());
    };
    flagged("uappend");
    let started = case.start();
    flagged("nouappend");
    started.expect("an agent starts");
    let text = fs::read_to_string(&exclude).expect("the lines");
    assert_eq!(text, "/mine\n/.crazyagent/\n");
}
