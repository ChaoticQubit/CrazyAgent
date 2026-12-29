use std::time::{Duration, Instant};

use super::super::sweep_at_start;
use super::*;

/// A project with one commit, a staged file and a new `.gitignore`.
fn with_history() -> Case {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.write("staged.txt", "staged\n");
    case.git(&["add", "staged.txt"]);
    case.write(".gitignore", "*.log\n");
    case
}

fn records(case: &Case) -> Vec<PathBuf> {
    let folder = case.layout.state_root().join("github-publish");
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect()
}

/// Leaves the disk as it is when the host dies at a point of a commit: the locks and the
/// record of that moment, which the commit would otherwise take away itself.
fn died_at(case: &Case, point: &str) {
    let aside = case.folder.path().join("aside");
    fs::create_dir(&aside).expect("aside");
    let git = case.project.join(".git");
    let locks = ["index.lock", "refs/heads/main.lock"].map(|name| git.join(name));
    let kept = std::cell::RefCell::new(Vec::new());
    let dead = std::cell::Cell::new(false);
    let at = |now: &str| {
        if now != point || dead.replace(true) {
            return;
        }
        for (number, place) in locks.iter().chain(&records(case)).enumerate() {
            let copy = aside.join(number.to_string());
            if fs::rename(place, &copy).is_ok() {
                kept.borrow_mut().push((copy, place.clone()));
            }
        }
    };
    let done = case.with_steps(&|| dead.get(), &at, |publish| {
        let written = owned(&[".gitignore"]);
        publish.commit(
            CALLER,
            PROJECT.into(),
            written,
            false,
            case.head(),
            0,
            "octo".into(),
            7,
        )
    });
    assert!(done.is_err(), "{point}");
    for (copy, place) in kept.into_inner() {
        fs::rename(copy, place).expect("as it was");
    }
}

#[test]
fn work_staged_during_a_publish_is_not_lost() {
    for point in ["listed", "scanned", "indexed"] {
        let case = with_history();
        case.write("late.txt", "late\n");
        let took = std::cell::Cell::new(false);
        case.commit_changing(point, &[".gitignore"], || {
            let status = Command::new("/usr/bin/git")
                .args(["add", "late.txt"])
                .current_dir(&case.project)
                .stderr(std::process::Stdio::null())
                .status();
            took.set(status.expect("git runs").success());
        })
        .expect("committed");
        let staged = case.git(&["diff", "--cached", "--name-only"]);
        assert_eq!(staged.contains("late.txt"), took.get(), "{point}");
        assert!(staged.contains("staged.txt"), "{point}");
        case.git(&["add", "late.txt"]);
    }
}

#[test]
fn a_commit_cut_short_is_finished_or_undone_at_the_next_start() {
    for (point, moves) in [
        ("listed", false),
        ("indexed", false),
        ("ready", false),
        ("moved", true),
    ] {
        let case = with_history();
        let before = case.git(&["rev-parse", "HEAD"]);
        died_at(&case, point);
        assert!(case.project.join(".git/index.lock").exists(), "{point}");
        sweep_at_start(case.layout.state_root());
        assert_eq!(case.git(&["rev-parse", "HEAD"]) != before, moves, "{point}");
        let status = case.git(&["status", "--porcelain"]);
        let expected = if moves {
            "A  staged.txt"
        } else {
            "A  staged.txt\n?? .gitignore"
        };
        assert_eq!(status, expected, "{point}");
        for lock in ["index.lock", "refs/heads/main.lock"] {
            assert!(!case.project.join(".git").join(lock).exists(), "{point}");
        }
        assert_eq!(records(&case), Vec::<PathBuf>::new(), "{point}");
        if !moves {
            case.commit(&[".gitignore"]).expect("the next one commits");
        }
    }
}

#[test]
fn a_start_leaves_the_lock_of_another_git_alone() {
    let case = with_history();
    died_at(&case, "ready");
    let lock = case.project.join(".git/index.lock");
    fs::remove_file(&lock).expect("the owner removes it");
    fs::write(&lock, "another git\n").expect("another git takes it");
    sweep_at_start(case.layout.state_root());
    assert_eq!(fs::read(&lock).expect("still there"), b"another git\n");
}

#[test]
fn a_second_prepare_names_what_the_first_one_wrote() {
    let case = Case::new();
    case.write("Cargo.toml", "[package]\n");
    let first = case.prepare("*.log", false).expect("prepared");
    assert_eq!(
        first,
        [".gitignore", "SECURITY.md", ".github/dependabot.yml"]
    );
    assert_eq!(case.prepare("*.log", false).expect("again"), first);
    case.write("SECURITY.md", "the owner's own\n");
    let own = case.prepare("*.log", false).expect("again");
    assert_eq!(own, [".gitignore", ".github/dependabot.yml"]);
}

#[test]
fn a_pipe_git_would_wait_on_is_refused_soon() {
    for place in [".gitignore", "src/deep/.gitignore", "nested/.git/HEAD"] {
        let case = Case::repository();
        case.write("app.txt", "a\n");
        let pipe = case.project.join(place);
        fs::create_dir_all(pipe.parent().expect("a folder")).expect("folders");
        let made = Command::new("/usr/bin/mkfifo").arg(&pipe).status();
        assert!(made.expect("mkfifo runs").success());
        let since = Instant::now();
        let stop = || since.elapsed() > Duration::from_secs(25);
        let done = case.with_stop(&stop, |publish| {
            publish.commit(
                CALLER,
                PROJECT.into(),
                Vec::new(),
                false,
                case.head(),
                0,
                "octo".into(),
                7,
            )
        });
        let refused = Err("github_publish_unreadable_file".to_owned());
        assert_eq!(
            done.map(|done| done.commit).map_err(code),
            refused,
            "{place}"
        );
    }
}
