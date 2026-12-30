//! When the owner is asked before a project reaches a remote, and that it is once.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use super::super::editor::address::address;
use super::super::editor::allowed::{ALLOWED, Allowed};
use super::Case;
use super::editor_reach::ADDRESS;
use crate::editor::git_shim::{Change, Question};

impl Case {
    /// Runs a command whose owner gives one answer to every question. Output: its exit code or
    /// why nothing was done, and what the owner was shown.
    fn answered(&self, line: &str, yes: bool) -> (Result<i32, String>, Vec<Question>) {
        let seen = RefCell::new(Vec::new());
        let (left, _) = self.asks(line, &|| false, &|question| {
            seen.borrow_mut().push(question);
            yes
        });
        (left.map(|left| left.code), seen.into_inner())
    }

    fn leads_to(&self, address: &str) {
        self.git(&["config", "remote.origin.url", address]);
    }

    /// The files that hold the owner's answers.
    fn answers(&self) -> Vec<PathBuf> {
        let folder = fs::read_dir(self.layout.state_root().join(ALLOWED));
        let files = folder.into_iter().flatten().flatten();
        files.map(|entry| entry.path()).collect()
    }
}

#[test]
fn nothing_goes_to_a_new_address_before_the_owner_says_yes() {
    let case = Case::new_to_its_remote();
    for line in ["fetch", "fetch --all", "fetch origin main", "pull"] {
        let (left, seen) = case.answered(line, false);
        assert!(left.unwrap_err().contains("nothing was fetched"));
        let wanted = Question {
            project: "project".into(),
            server: "far.invalid".into(),
            address: ADDRESS.into(),
            push: None,
        };
        assert_eq!(seen, [wanted], "{line}");
    }
    let (left, seen) = case.answered("push", false);
    assert!(left.unwrap_err().contains("nothing was sent"));
    let push = seen[0].push.as_ref().unwrap();
    assert_eq!((push.subject.as_str(), &push.change), ("first", &None));
    assert_eq!(push.commit, case.git(&["rev-parse", "main"]));
    assert!(!case.went_out());
    assert_eq!(case.answers(), Vec::<PathBuf>::new());
}

#[test]
fn a_yes_counts_for_one_project_and_one_address_from_then_on() {
    let case = Case::new_to_its_remote();
    let asked = |line: &str| {
        let (left, seen) = case.answered(line, true);
        assert_eq!(left, Ok(0), "{line}");
        seen.len()
    };
    assert_eq!(asked("fetch"), 1);
    assert_eq!(asked("fetch"), 0);
    assert_eq!(asked("pull"), 0);
    assert_eq!(asked("push"), 0, "there is nothing to send");
    for other in [
        "ssh://me@far.invalid/repo.git",
        "ssh://git@far.invalid:22/repo.git",
    ] {
        case.leads_to(other);
        assert_eq!(asked("fetch"), 1, "{other}");
        assert_eq!(asked("fetch"), 0, "{other}");
    }
    case.leads_to(ADDRESS);
    assert_eq!(asked("fetch"), 0);
    assert_eq!(case.answers().len(), 3);
    let (state, there) = (case.layout.state_root(), address(ADDRESS).unwrap());
    assert!(Allowed::of(state, &case.project, &there).holds());
    let other = case.project.with_file_name("other");
    assert!(!Allowed::of(state, &other, &there).holds());
}

#[test]
fn a_first_push_is_one_question_and_its_yes_counts_for_a_fetch() {
    let case = Case::new_to_its_remote();
    case.write("b.txt", "b");
    case.git(&["add", "b.txt"]);
    case.git(&["commit", "-q", "-m", "second\nline\n\nmore"]);
    let tip = case.git(&["rev-parse", "main"]);
    let (left, seen) = case.answered("push", true);
    assert_eq!((left, seen.len()), (Ok(0), 1));
    assert_eq!(seen[0].push.as_ref().unwrap().subject, "second line");
    assert_eq!(case.there("main"), tip);
    assert_eq!(case.answered("fetch", true).1, []);
}

#[test]
fn a_first_push_that_removes_commits_is_asked_about_again() {
    let case = Case::new_to_its_remote();
    let theirs = case.elsewhere("main", "theirs.txt");
    case.git(&[
        "fetch",
        "-q",
        case.far().to_str().unwrap(),
        "main:refs/remotes/origin/main",
    ]);
    case.write("b.txt", "b");
    case.git(&["add", "b.txt"]);
    case.git(&["commit", "-q", "-m", "b"]);
    let tip = case.git(&["rev-parse", "main"]);
    let count = RefCell::new(0);
    let (left, _) = case.asks("push --force-with-lease", &|| false, &|_| {
        *count.borrow_mut() += 1;
        *count.borrow() == 1
    });
    assert!(left.unwrap_err().contains("nothing was sent"));
    assert_eq!((count.into_inner(), case.there("main")), (2, theirs));

    let (left, seen) = case.answered("push --force-with-lease", true);
    let lost = Change {
        commits: 1,
        new: false,
        lost: 1,
    };
    assert_eq!((left, seen.len()), (Ok(0), 1));
    assert_eq!(seen[0].push.as_ref().unwrap().change, Some(lost));
    assert_eq!(case.there("main"), tip);
}

#[test]
fn an_answer_that_is_not_as_the_host_wrote_it_is_no_yes() {
    let case = Case::following();
    let [answer] = &case.answers()[..] else {
        panic!("one answer");
    };
    let whole = fs::read(answer).unwrap();
    let aside = case.home().join("aside");
    let mode = |mode| fs::set_permissions(answer, fs::Permissions::from_mode(mode)).unwrap();
    let asked = || case.answered("fetch", false).1.len();
    assert_eq!(asked(), 0);
    mode(0o644);
    assert_eq!(asked(), 1, "open to others");
    mode(0o600);
    fs::hard_link(answer, &aside).unwrap();
    assert_eq!(asked(), 1, "two names");
    fs::remove_file(answer).unwrap();
    symlink(&aside, answer).unwrap();
    assert_eq!(asked(), 1, "a link");
    fs::remove_file(answer).unwrap();
    fs::write(answer, vec![b'0'; whole.len()]).unwrap();
    mode(0o600);
    assert_eq!(asked(), 1, "another text");
    assert_eq!(case.answered("fetch", true).1.len(), 1);
    assert_eq!(asked(), 0);
    assert_eq!(fs::read(answer).unwrap(), whole);
}

#[cfg(target_os = "macos")]
#[test]
fn a_program_of_the_editor_cannot_say_yes() {
    let case = Case::following();
    let held = tempfile::Builder::new()
        .prefix("ca-ea-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    let project = case.project.clone();
    let desk = crate::editor::git_shim::tests::Desk::around(held, project, |_, _| Vec::new());
    let allowed = desk.build().with_file_name(ALLOWED);
    let says = r#"
        echo yes > "$TMPDIR/yes" || exit 9
        mkdir "$0"
        echo yes > "$0/new"
        ln "$TMPDIR/yes" "$0/linked"
        mv "$TMPDIR/yes" "$0/moved"
        rm "$0/kept"
        mv "$0" "$0.away"
        exit 0
    "#;
    for there in [false, true] {
        if there {
            fs::create_dir(&allowed).unwrap();
            fs::write(allowed.join("kept"), "").unwrap();
        }
        let mut command = desk.command(std::path::Path::new("/bin/sh"), &[]);
        let out = command.args(["-c", says]).arg(&allowed).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let names = fs::read_dir(&allowed).into_iter().flatten().flatten();
        let names: Vec<_> = names.map(|entry| entry.file_name()).collect();
        assert_eq!(names.len(), usize::from(there), "{names:?}");
        assert!(!allowed.with_extension("away").exists());
    }
}
