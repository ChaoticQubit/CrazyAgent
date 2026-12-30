use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use super::Case;
use super::editor_reach::{ADDRESS, Left};
use crate::editor::git_shim::{Change, Question, Sending};

impl Case {
    /// Commits one file. Output: the commit.
    fn commits(&self, file: &str) -> String {
        self.write(file, file);
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", file]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Runs a push whose owner says yes. Output: how it went and what the owner was shown.
    fn pushes(&self, line: &str) -> (Left, Vec<Question>) {
        let seen = RefCell::new(Vec::new());
        let left = self.asks(line, &|| false, &|question| {
            seen.borrow_mut().push(question);
            true
        });
        (left, seen.into_inner())
    }

    /// The commit a branch of the made-up remote is at, empty when it has no such branch.
    pub(super) fn there(&self, branch: &str) -> String {
        let reference = format!("refs/heads/{branch}");
        let out = Command::new("/usr/bin/git")
            .args(["for-each-ref", "--format=%(objectname)", &reference])
            .current_dir(self.far())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
}

fn changes(commits: u64, new: bool, lost: u64) -> Option<Change> {
    Some(Change { commits, new, lost })
}

/// What the one question of a push said it changes.
fn change(seen: &[Question]) -> Option<Change> {
    let [
        Question {
            push: Some(push), ..
        },
    ] = seen
    else {
        panic!("one question about a push: {seen:?}");
    };
    push.change.clone()
}

#[test]
fn a_push_sends_what_the_owner_saw_and_then_there_is_nothing_to_send() {
    let case = Case::following();
    case.commits("b.txt");
    let tip = case.commits("c.txt");
    let ((left, place), seen) = case.pushes("push origin main:main");
    assert_eq!(left.unwrap().code, 0);
    let wanted = Question {
        project: "project".into(),
        server: "far.invalid".into(),
        address: ADDRESS.into(),
        push: Some(Sending {
            branch: "main".into(),
            commit: tip.clone(),
            subject: "c.txt".into(),
            change: changes(2, false, 0),
        }),
    };
    assert_eq!(seen, [wanted]);
    assert_eq!(case.there("main"), tip);
    case.takes(&place);
    assert_eq!(case.git(&["rev-parse", "origin/main"]), tip);
    let again = case.reaches("push").0.unwrap();
    assert_eq!(
        (again.code, again.said.as_str()),
        (0, "Everything up-to-date")
    );
}

#[test]
fn a_push_the_owner_declines_sends_nothing() {
    let case = Case::following();
    let before = case.there("main");
    case.commits("b.txt");
    let (left, place) = case.asks("push", &|| false, &|_| false);
    assert!(left.unwrap_err().contains("nothing was sent"));
    assert_eq!(case.there("main"), before);
    assert!(!place.join("refs").exists());
}

#[test]
fn nothing_that_changes_in_the_project_after_the_question_changes_what_is_sent() {
    let case = Case::following();
    let ran = case.home().join("ran");
    let touch = format!("#!/bin/sh\ntouch '{}'\n", ran.display());
    let hook = case.project.join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, &touch).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    case.git(&[
        "config",
        "core.hooksPath",
        hook.parent().unwrap().to_str().unwrap(),
    ]);
    case.git(&["config", "push.recurseSubmodules", "on-demand"]);
    case.git(&[
        "config",
        "alias.push",
        &format!("!touch '{}'", ran.display()),
    ]);
    let tip = case.commits("b.txt");
    let (left, _) = case.asks("push", &|| false, &|_| {
        case.commits("later.txt");
        case.git(&[
            "config",
            "remote.origin.url",
            "ssh://git@elsewhere.invalid/x",
        ]);
        true
    });
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(case.there("main"), tip);
    assert!(!ran.exists());
    let log = fs::read_to_string(case.home().join("ssh.log")).unwrap();
    assert!(!log.contains("elsewhere"), "{log}");
    let env = fs::read_to_string(case.home().join("ssh.env")).unwrap();
    assert!(!env.contains(case.project.to_str().unwrap()), "{env}");
}

#[test]
fn a_push_that_would_drop_commits_of_others_is_rejected_before_the_question() {
    let case = Case::following();
    case.commits("b.txt");
    let theirs = case.elsewhere("main", "theirs.txt");
    let left = case.reaches("push").0.unwrap();
    assert_eq!(left.code, 1);
    assert!(
        left.said
            .contains("(non-fast-forward)\nerror: failed to push some refs to")
    );
    let left = case.reaches("push --force-with-lease").0.unwrap();
    assert_eq!(left.code, 1);
    assert!(
        left.said
            .contains("[rejected]        main -> main (stale info)")
    );
    assert_eq!(case.there("main"), theirs);

    let (left, place) = case.reaches("fetch");
    assert_eq!(left.unwrap().code, 0);
    case.takes(&place);
    let tip = case.git(&["rev-parse", "HEAD"]);
    let ((left, _), seen) = case.pushes("push --force-with-lease --force-if-includes");
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(change(&seen), changes(1, false, 1));
    assert_eq!(case.there("main"), tip);
}

#[test]
fn a_commit_that_came_while_the_owner_was_asked_is_kept() {
    for line in ["push", "push --force-with-lease"] {
        let case = Case::following();
        case.commits("b.txt");
        let theirs = RefCell::new(String::new());
        let (left, place) = case.asks(line, &|| false, &|_| {
            *theirs.borrow_mut() = case.elsewhere("main", "theirs.txt");
            true
        });
        assert_ne!(left.unwrap().code, 0, "{line}");
        assert_eq!(case.there("main"), theirs.into_inner());
        assert!(!place.join("refs").exists());
    }
}

#[test]
fn a_new_branch_is_published_and_followed_from_then_on() {
    let case = Case::following();
    case.git(&["checkout", "-q", "-b", "feat/x"]);
    let tip = case.commits("b.txt");
    let refused = case.reaches("push").0.unwrap_err();
    assert!(refused.starts_with("The current branch feat/x has no upstream branch"));
    let ((left, _), seen) = case.pushes("push -u origin feat/x");
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(change(&seen), changes(1, true, 0));
    assert_eq!(case.there("feat/x"), tip);
    assert_eq!(case.git(&["config", "branch.feat/x.remote"]), "origin");
    assert_eq!(
        case.git(&["config", "branch.feat/x.merge"]),
        "refs/heads/feat/x"
    );
    assert!(!case.project.join(".git/config.lock").exists());
    let tip = case.commits("c.txt");
    let ((left, _), _) = case.pushes("push");
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(case.there("feat/x"), tip);
}

#[test]
fn a_push_goes_where_the_projects_own_settings_and_the_owners_lead() {
    let case = Case::following();
    case.commits("b.txt");
    let far = case.far();
    let other = far.parent().unwrap().join("other.git");
    let other = other.to_str().unwrap();
    case.git(&["clone", "-q", "--bare", far.to_str().unwrap(), other]);
    let main = case.there("main");
    case.git(&[
        "config",
        "remote.origin.pushurl",
        "ssh://git@far.invalid/other.git",
    ]);
    case.allows("ssh://git@far.invalid/other.git");
    let ((left, _), seen) = case.pushes("push");
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(seen[0].address, "ssh://git@far.invalid/other.git");
    assert_eq!(case.there("main"), main, "the other address was pushed to");

    for (key, value) in [
        (
            "url.ssh://git@elsewhere.invalid/.pushInsteadOf",
            "ssh://git@far.invalid/",
        ),
        ("remote.origin.receivepack", "touch ran"),
        ("remote.origin.pushurl", "ext::sh -c touch% ran"),
        ("include.path", "../more"),
    ] {
        let case = Case::following();
        case.commits("b.txt");
        case.git(&["config", key, value]);
        case.reaches("push").0.expect_err(key);
        assert!(!case.went_out(), "{key}");
    }
}

#[test]
fn an_address_the_project_names_for_pushes_is_not_rewritten_even_when_it_is_the_same_one() {
    let case = Case::following();
    let tip = case.commits("b.txt");
    let moved =
        "[url \"ssh://git@far.invalid/moved/\"]\n\tpushInsteadOf = ssh://git@far.invalid/\n";
    case.settings(moved);
    case.git(&["config", "remote.origin.pushurl", ADDRESS]);
    let ((left, _), seen) = case.pushes("push");
    assert_eq!(left.unwrap().code, 0);
    assert_eq!(seen[0].address, ADDRESS);
    assert_eq!(case.there("main"), tip);
}

#[test]
fn a_commit_whose_objects_are_not_whole_is_not_sent() {
    let case = Case::following();
    let before = case.there("main");
    case.commits("b.txt");
    let blob = case.git(&["rev-parse", "HEAD:b.txt"]);
    let place: PathBuf = case
        .project
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    fs::remove_file(place).unwrap();
    let (left, _) = case.reaches("push");
    assert!(left.unwrap_err().contains("could not read the commits"));
    assert_eq!(case.there("main"), before);
}

#[test]
fn a_branch_the_remote_has_already_is_followed_only_after_a_yes() {
    let case = Case::following();
    case.git(&["checkout", "-q", "-b", "feat/x"]);
    let tip = case.commits("b.txt");
    let far = case.far();
    case.git(&["push", "-q", far.to_str().unwrap(), "feat/x"]);
    let config = || fs::read_to_string(case.project.join(".git/config")).unwrap();
    let before = config();

    let (left, place) = case.asks("push -u origin feat/x", &|| false, &|_| false);
    let left = left.unwrap();
    assert_eq!(left.code, 0);
    assert!(left.said.contains("does not follow"), "{}", left.said);
    assert_eq!(config(), before);
    case.takes(&place);
    assert_eq!(case.git(&["rev-parse", "origin/feat/x"]), tip);

    let ((left, _), seen) = case.pushes("push -u origin feat/x");
    assert_eq!(left.unwrap().said, "Everything up-to-date");
    assert_eq!(change(&seen), changes(0, false, 0));
    assert_eq!(case.git(&["config", "branch.feat/x.remote"]), "origin");

    let after = config();
    let left = case.reaches("push -u origin feat/x").0.unwrap();
    assert_eq!(left.said, "Everything up-to-date");
    assert_eq!(config(), after);
}
