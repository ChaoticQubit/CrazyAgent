use super::*;

const MOVED: &str = "github_publish_head_moved";
const NOT_SEEN: &str = "github_publish_files_not_seen";

impl Case {
    /// Publishes with what a look showed, as the plugin does after the owner's approval.
    fn publish_seen(&self, looked: &Local, lines: &str, docs: bool) -> Result<String, String> {
        let prepared = self.prepare_seen(lines, docs, looked.digest.clone())?;
        let written: Vec<&str> = prepared.written.iter().map(String::as_str).collect();
        let head = looked.head.clone();
        self.commit_seen(&written, docs, head, 0, prepared.digest)
    }

    fn sent(&self) -> String {
        self.git(&["ls-tree", "-r", "--name-only", "HEAD"])
    }
}

/// A project with two files and an ignore line, with or without a repository of its own.
fn project(repository: bool) -> Case {
    let case = match repository {
        true => Case::repository(),
        false => Case::new(),
    };
    case.write("app.txt", "one\n");
    case.write("notes.txt", "mine\n");
    case.write(".gitignore", "*.log\nnotes.txt\n");
    case.write("debug.log", "noise\n");
    case.write("Cargo.toml", "[package]\n");
    case
}

#[test]
fn a_look_names_the_branch_and_every_file_with_its_contents() {
    for repository in [true, false] {
        let case = project(repository);
        let looked = case.look(false);
        assert_eq!(looked.repository, repository);
        assert_eq!(looked.file_count, Some(3));
        let digest = looked.digest.expect("a digest");
        case.write("notes.txt", "left out\n");
        assert_eq!(case.look(false).digest.as_ref(), Some(&digest));
        case.write("app.txt", "two\n");
        let changed = case.look(false).digest.expect("a digest");
        assert_ne!(changed, digest);
        case.write("late.txt", "late\n");
        assert_ne!(case.look(false).digest, Some(changed));
        case.write("app.txt", "one\n");
        fs::remove_file(case.project.join("late.txt")).expect("gone");
        assert_eq!(case.look(false).digest.as_ref(), Some(&digest));
        if repository {
            case.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
            assert_ne!(case.look(false).digest, Some(digest));
        }
    }
}

#[test]
fn a_look_leaves_out_what_only_the_repository_itself_ignores() {
    let case = project(true);
    case.write(".git/info/exclude", "app.txt\n");
    let looked = case.look(false);
    assert_eq!(looked.files, [".gitignore", "Cargo.toml"]);
}

#[test]
fn what_was_looked_at_is_published_after_one_approval() {
    for repository in [true, false] {
        let case = project(repository);
        let looked = case.look(false);
        assert_eq!(looked.repository, repository);
        assert_eq!(looked.file_count, Some(3));
        case.publish_seen(&looked, "Cargo.toml", false)
            .expect("published");
        assert_eq!(
            case.sent(),
            ".github/dependabot.yml\n.gitignore\nSECURITY.md\napp.txt"
        );
    }
}

#[test]
fn a_project_that_changed_since_the_look_is_not_written_to_or_committed() {
    type Change = fn(&Case);
    let changes: [(&str, Change); 8] = [
        ("a file added", |case| case.write("late.txt", "late\n")),
        ("a file changed", |case| case.write("app.txt", "two\n")),
        ("a file gone", |case| {
            fs::remove_file(case.project.join("app.txt")).expect("gone");
        }),
        ("a file that runs now", |case| {
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(case.project.join("app.txt"), mode).expect("mode");
        }),
        ("a link in its place", |case| {
            let place = case.project.join("app.txt");
            fs::remove_file(&place).expect("gone");
            std::os::unix::fs::symlink("one\n", place).expect("a link");
        }),
        ("an ignore line removed", |case| {
            case.write(".gitignore", "*.log\n")
        }),
        ("an ignore line added", |case| {
            case.write(".gitignore", "*.log\nnotes.txt\nx\n");
        }),
        ("another branch", |case| {
            case.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
        }),
    ];
    for (name, change) in changes {
        let case = project(true);
        let looked = case.look(false);
        change(&case);
        let ignored = fs::read(case.project.join(".gitignore")).expect("read");
        let done = case.publish_seen(&looked, "x", false);
        assert_eq!(done, Err(MOVED.into()), "{name}");
        assert_eq!(fs::read(case.project.join(".gitignore")).unwrap(), ignored);
        assert_eq!(case.head(), None, "{name}");
        case.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        let again = case.look(false);
        case.publish_seen(&again, "x", false).expect("a new look");
    }
}

#[test]
fn a_change_between_the_written_files_and_the_commit_is_refused() {
    for (path, text) in [
        ("late.txt", "late\n"),
        ("app.txt", "two\n"),
        (".gitignore", "*.log\n"),
        ("SECURITY.md", "more\n"),
    ] {
        let case = project(true);
        let looked = case.look(false);
        let prepared = case
            .prepare_seen("x", false, looked.digest)
            .expect("prepared");
        case.write(path, text);
        let done = case.commit_seen(&[".gitignore"], false, None, 0, prepared.digest);
        assert_eq!(done, Err(MOVED.into()), "{path}");
        assert_eq!(case.head(), None, "{path}");
    }
}

#[test]
fn a_commit_without_a_digest_is_refused_whatever_the_project_is() {
    let case = project(true);
    let done = case.commit_seen(&[], false, None, 0, None);
    assert_eq!(done, Err(NOT_SEEN.into()));
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    let done = case.commit_seen(&[], false, case.head(), 0, None);
    assert_eq!(done, Err(NOT_SEEN.into()));
}

#[test]
fn a_file_the_approved_lines_let_in_is_shown_before_it_is_sent() {
    let case = project(true);
    let looked = case.look(false);
    let done = case.publish_seen(&looked, "!notes.txt", false);
    assert_eq!(done, Err(NOT_SEEN.into()));
    assert_eq!(case.head(), None);
    let again = case.look(false);
    assert!(again.files.contains(&"notes.txt".to_owned()));
    case.publish_seen(&again, "!notes.txt", false)
        .expect("published");
    assert!(case.sent().contains("notes.txt"));
}

#[test]
fn a_look_that_cannot_take_every_file_asks_again_once_the_lines_leave_them_out() {
    let case = project(true);
    case.write("inner/a.txt", "a\n");
    case.git(&["init", "-q", "inner"]);
    let looked = case.look(false);
    assert_eq!(looked.digest, None);
    let done = case.publish_seen(&looked, "inner", false);
    assert_eq!(done, Err(NOT_SEEN.into()));
    let again = case.look(false);
    case.publish_seen(&again, "inner", false)
        .expect("published");
    assert!(!case.sent().contains("inner"));
}

#[test]
fn with_history_the_branch_and_the_files_a_publish_writes_are_held_too() {
    let committed = || {
        let case = project(true);
        case.git(&["add", "app.txt"]);
        case.git(&["commit", "-q", "-m", "one"]);
        case
    };
    let case = committed();
    let looked = case.look(false);
    case.git(&["checkout", "-q", "-b", "other"]);
    assert_eq!(case.head(), looked.head);
    let done = case.publish_seen(&looked, "x", false);
    assert_eq!(done, Err(MOVED.into()));

    let case = committed();
    let looked = case.look(false);
    case.write(".gitignore", "secret plan\n");
    let done = case.publish_seen(&looked, "x", false);
    assert_eq!(done, Err(MOVED.into()));

    let case = committed();
    let looked = case.look(false);
    case.write("app.txt", "not sent\n");
    case.publish_seen(&looked, "x", false).expect("published");
    assert_eq!(case.git(&["show", "HEAD:app.txt"]), "one");
}

#[test]
fn a_stopped_publish_goes_on_with_what_its_files_became() {
    let case = project(true);
    let looked = case.look(false);
    let first = case
        .prepare_seen("Cargo.toml", false, looked.digest)
        .expect("prepared");
    let again = case
        .prepare_seen("Cargo.toml", false, first.digest.clone())
        .expect("again");
    assert_eq!(again, first);
    case.write("late.txt", "late\n");
    let late = case.prepare_seen("Cargo.toml", false, again.digest);
    assert_eq!(late, Err(MOVED.into()));
}
