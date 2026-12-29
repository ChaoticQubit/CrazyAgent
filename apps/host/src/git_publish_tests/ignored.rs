use super::*;

const INVALID: &str = "github_publish_ignore_file_invalid";

impl Case {
    fn in_home(&self, path: &str, text: &str) {
        let path = self.home().join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(path, text).expect("a file of the home");
    }

    fn committed(&self) -> Vec<String> {
        self.commit(&[]).expect("committed");
        let listed = self.git(&["ls-tree", "-r", "--name-only", "HEAD"]);
        listed.lines().map(str::to_owned).collect()
    }
}

fn with_notes() -> Case {
    let case = Case::repository();
    case.write("app.txt", "a\n");
    case.write("notes.private", "n\n");
    case
}

#[test]
fn a_name_ignored_in_another_case_stays_out() {
    for (value, kept) in [("true", false), ("false", true)] {
        let case = Case::repository();
        case.git(&["config", "core.ignorecase", value]);
        case.write(".gitignore", "/secret/\n*.pem\n");
        case.write("Secret/a.txt", "a\n");
        case.write("KEY.PEM", "k\n");
        let listed = case.committed();
        assert_eq!(listed.contains(&"KEY.PEM".to_owned()), kept, "{value}");
        assert_eq!(listed.contains(&"Secret/a.txt".to_owned()), kept, "{value}");
    }
}

#[test]
fn a_repository_the_host_makes_ignores_like_one_git_makes() {
    let made = Case::new();
    made.prepare("x", false).expect("prepared");
    let plain = Case::new();
    plain.git(&["init", "-q"]);
    for key in ["core.ignorecase", "core.precomposeunicode"] {
        let get = ["config", "--local", "--default", "unset", "--get", key];
        assert_eq!(made.git(&get), plain.git(&get), "{key}");
    }
}

#[test]
fn what_the_owner_ignores_everywhere_stays_out() {
    let usual = ".config/git/ignore";
    let named = "[core]\n\texcludesFile = ~/mine\n";
    for (config, at) in [
        (None, usual),
        (Some((".gitconfig", named)), "mine"),
        (Some((".config/git/config", named)), "mine"),
    ] {
        let case = with_notes();
        case.in_home(at, "*.private\n");
        if let Some((place, text)) = config {
            case.in_home(place, text);
        }
        assert_eq!(case.committed(), ["app.txt"], "{at}");
    }
    let case = with_notes();
    case.in_home(usual, "*.private\n");
    case.in_home(".gitconfig", "[core]\n\texcludesFile =\n");
    assert_eq!(case.committed(), ["app.txt", "notes.private"]);
}

#[test]
fn nothing_else_the_owners_settings_name_is_run_or_read() {
    let case = with_notes();
    let mark = case.folder.path().join("ran");
    let script = case.folder.path().join("run.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho x >> '{}'\n", mark.display()),
    )
    .expect("a script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
    let script = script.display();
    let text = format!(
        "[include]\n\tpath = ~/other\n[core]\n\tfsmonitor = {script}\n\tpager = {script}\n[alias]\n\tls-files = !{script}\n[credential]\n\thelper = !{script}\n[filter \"x\"]\n\tclean = {script}\n"
    );
    case.in_home(".gitconfig", &text);
    case.in_home("other", "[core]\n\texcludesFile = ~/mine\n");
    case.in_home("mine", "*\n");
    case.write(".gitattributes", "* filter=x\n");
    assert_eq!(
        case.committed(),
        [".gitattributes", "app.txt", "notes.private"]
    );
    assert!(!mark.exists());
}

#[test]
fn an_ignore_file_that_cannot_be_read_alone_is_refused() {
    let set = |text: &str| {
        let case = with_notes();
        case.in_home(".gitconfig", text);
        case
    };
    let folder = set("[core]\n\texcludesFile = ~/mine\n");
    fs::create_dir(folder.home().join("mine")).expect("a folder");
    let pipe = set("[core]\n\texcludesFile = ~/mine\n");
    let made = Command::new("/usr/bin/mkfifo")
        .arg(pipe.home().join("mine"))
        .status();
    assert!(made.expect("mkfifo runs").success());
    let relative = set("[core]\n\texcludesFile = mine\n");
    let own = with_notes();
    own.git(&["config", "core.excludesFile", "~/mine"]);
    for (number, case) in [folder, pipe, relative, own].iter().enumerate() {
        assert_eq!(case.commit(&[]), Err(INVALID.into()), "{number}");
    }
}

#[test]
fn no_rule_of_the_project_publishes_the_apps_folder() {
    for (docs, expected) in [
        (false, &["app.txt"][..]),
        (true, &[".crazyagent/context/notes.md", "app.txt"][..]),
    ] {
        let case = Case::repository();
        case.write(".git/info/exclude", "!.crazyagent/\n!*\n/.gitignore\n");
        case.write(".gitignore", "!.crazyagent/\n!.CrazyAgent/\n!*\n");
        case.write("app.txt", "a\n");
        case.write(".crazyagent/context/notes.md", "n\n");
        case.write(".crazyagent/state", "s\n");
        case.write("part/.CrazyAgent/state", "s\n");
        let inner = case.project.join(".crazyagent/worktrees/one");
        fs::create_dir_all(&inner).expect("a folder");
        let made = Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .current_dir(&inner)
            .status();
        assert!(made.expect("git runs").success());
        case.commit_choosing(&[], docs).expect("committed");
        let listed = case.git(&["ls-tree", "-r", "--name-only", "HEAD"]);
        let listed: Vec<&str> = listed
            .lines()
            .filter(|path| *path != ".gitignore")
            .collect();
        assert_eq!(listed, expected, "{docs}");
    }
}

/// A project whose first commit held `path` and whose second took it out.
fn once_held(path: &str, text: &str) -> Case {
    let case = Case::repository();
    case.write(path, text);
    case.git(&["add", "-f", path]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["rm", "-q", path]);
    case.git(&["commit", "-q", "--allow-empty", "-m", "gone"]);
    case.write(".gitignore", "*.log\n");
    case
}

#[test]
fn a_file_of_the_apps_own_in_the_tree_refuses_and_changes_nothing() {
    for (path, docs) in [
        (".crazyagent/state", true),
        ("sub/.crazyagent/state", true),
        (".crazyagent/context/notes.md", false),
    ] {
        let case = Case::repository();
        case.write(path, "s\n");
        case.git(&["add", "-f", path]);
        case.git(&["commit", "-q", "-m", "one"]);
        let before = case.state_of();
        for older in [0, 1] {
            let done = case.commit_approved(&[], docs, case.head(), older);
            assert_eq!(done, Err("github_publish_private_folder".into()), "{path}");
        }
        assert_eq!(case.state_of(), before);
    }
}

#[test]
fn files_only_older_commits_hold_are_named_and_go_once_accepted() {
    for (path, docs, named) in [
        (".crazyagent/state", true, true),
        ("sub/.crazyagent/state", true, true),
        (".crazyagent/context/notes.md", false, true),
        (".crazyagent/context/notes.md", true, false),
    ] {
        let case = once_held(path, "s\n");
        let scan = case
            .with(|publish| publish.scan(CALLER, PROJECT.into(), owned(&[".gitignore"]), docs))
            .expect("scanned");
        let wanted: Vec<String> = named.then(|| path.to_owned()).into_iter().collect();
        assert_eq!(scan.older, wanted);
        assert_eq!(scan.older_count, u32::from(named));
        assert_eq!(scan.head, case.head());
        let before = case.state_of();
        for other in [u32::from(!named), 2] {
            let done = case.commit_approved(&[".gitignore"], docs, case.head(), other);
            assert_eq!(done, Err("github_publish_older_private_files".into()));
            assert_eq!(case.state_of(), before);
        }
        case.commit_approved(&[".gitignore"], docs, case.head(), u32::from(named))
            .expect("committed");
    }
}

#[test]
fn an_accept_holds_for_the_history_it_was_given_for() {
    let case = once_held(".crazyagent/state", "s\n");
    let shown = case.head();
    case.git(&["commit", "-q", "--allow-empty", "-m", "later"]);
    let before = case.state_of();
    let done = case.commit_approved(&[".gitignore"], false, shown, 1);
    assert_eq!(done, Err("github_publish_head_moved".into()));
    assert_eq!(case.state_of(), before);
}

#[test]
fn an_accepted_older_file_that_holds_a_secret_still_blocks() {
    let case = once_held(".crazyagent/state", &format!("key {}\n", token()));
    let done = case.commit_approved(&[".gitignore"], false, case.head(), 1);
    assert_eq!(done, Err("github_publish_secret_found".into()));
    let scan = case.scan(&[".gitignore"]).expect("scanned");
    assert_eq!(found(&scan), [(".crazyagent/state", 1, "token")]);
}

#[test]
fn many_older_files_are_counted_and_the_first_ones_named() {
    let case = Case::repository();
    for at in 0..70 {
        case.write(&format!(".crazyagent/f{at:02}"), "s\n");
    }
    case.git(&["add", "-f", ".crazyagent"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["rm", "-rq", ".crazyagent"]);
    case.git(&["commit", "-q", "-m", "gone"]);
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!((scan.older.len(), scan.older_count), (64, 70));
}

#[test]
fn inspect_names_what_a_publish_would_send() {
    let case = Case::repository();
    case.write(".gitignore", "*.log\n");
    case.write("app.txt", "hello\n");
    case.write("a.log", "noise\n");
    case.write(".crazyagent/context/notes.md", "n\n");
    let inspect = |docs| {
        case.with(|publish| publish.inspect(CALLER, PROJECT.into(), docs))
            .expect("inspected")
    };
    let local = inspect(false);
    assert_eq!(local.files, [".gitignore", "app.txt"]);
    assert_eq!(local.file_count, Some(2));
    assert_eq!((local.commits, local.head), (0, None));
    assert_eq!(inspect(true).file_count, Some(3));
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["commit", "-q", "--allow-empty", "-m", "two"]);
    let local = inspect(false);
    assert_eq!(local.files, ["app.txt"]);
    assert_eq!((local.file_count, local.commits), (Some(1), 2));
    assert_eq!(local.head, case.head());
}

#[test]
fn inspect_names_the_kinds_of_project_its_top_files_tell() {
    let case = Case::new();
    let kinds = || {
        case.with(|publish| publish.inspect(CALLER, PROJECT.into(), false))
            .expect("inspected")
            .ecosystems
    };
    assert_eq!(kinds(), Vec::<String>::new());
    case.write("deep/go.mod", "module x\n");
    case.write("package.json", "{}\n");
    case.write("Cargo.toml", "[workspace]\n");
    assert_eq!(kinds(), ["cargo", "npm"]);
}

#[test]
fn inspect_goes_on_when_there_are_too_many_files_to_list() {
    let case = Case::repository();
    let long = "d".repeat(200);
    for folder in 0..90 {
        let at = case
            .project
            .join(format!("node_modules/{long}/{long}/{long}/{folder}"));
        fs::create_dir_all(&at).expect("folders");
        for file in 0..270 {
            fs::write(at.join(format!("{file:05}{}", "f".repeat(100))), b"").expect("a file");
        }
    }
    let local = case
        .with(|publish| publish.inspect(CALLER, PROJECT.into(), false))
        .expect("inspected");
    assert_eq!((local.file_count, local.files.len()), (None, 0));
}
