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

#[test]
fn a_history_that_holds_the_apps_folder_is_refused_by_name() {
    for (path, docs, refused) in [
        (".crazyagent/state", true, true),
        (".crazyagent/context/notes.md", false, true),
        (".crazyagent/context/notes.md", true, false),
    ] {
        let case = Case::repository();
        case.write(path, "s\n");
        case.git(&["add", "-f", path]);
        case.git(&["commit", "-q", "-m", "one"]);
        case.git(&["rm", "-q", path]);
        case.git(&["commit", "-q", "-m", "gone"]);
        case.write(".gitignore", "*.log\n");
        let before = case.state_of();
        let done = case.commit_choosing(&[".gitignore"], docs);
        if refused {
            assert_eq!(done, Err("github_publish_private_folder".into()), "{path}");
            assert_eq!(case.state_of(), before);
        } else {
            done.expect("committed");
        }
    }
}
