use std::os::unix::fs::symlink;
use std::path::Path;

use super::*;

const CHANGED: &str = "github_publish_file_changed";
const NOT_PLAIN: &str = "github_publish_not_plain_repo";

/// A script that leaves a mark when it runs. Output: the script and the mark.
fn trap(case: &Case) -> (String, PathBuf) {
    let mark = case.folder.path().join("ran");
    let script = case.folder.path().join("run.sh");
    let text = format!("#!/bin/sh\necho x >> '{}'\ncat\n", mark.display());
    fs::write(&script, text).expect("a script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
    (script.to_str().expect("text").to_owned(), mark)
}

fn git_in(folder: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "o")
        .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
        .env("GIT_COMMITTER_NAME", "o")
        .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// Every file and link below a folder.
fn below(folder: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder).expect("a folder").flatten() {
        if entry.file_type().expect("a type").is_dir() {
            all.extend(below(&entry.path()));
        } else {
            all.push(entry.path());
        }
    }
    all.sort();
    all
}

#[test]
fn a_file_swapped_for_a_repository_runs_nothing_of_it() {
    for history in [false, true] {
        let case = Case::repository();
        let (script, mark) = trap(&case);
        let trapped = case.folder.path().join("trapped");
        fs::create_dir(&trapped).expect("a folder");
        git_in(&trapped, &["init", "-q"]);
        fs::write(trapped.join("a.txt"), "a\n").expect("a file");
        git_in(&trapped, &["add", "a.txt"]);
        git_in(&trapped, &["commit", "-q", "-m", "one"]);
        fs::write(trapped.join(".gitattributes"), "* filter=x\n").expect("attributes");
        fs::write(trapped.join("a.txt"), "b\n").expect("a changed file");
        git_in(&trapped, &["config", "filter.x.clean", &script]);
        case.write("one.txt", "one\n");
        case.write(".gitignore", "*.log\n");
        if history {
            let link = format!(
                "160000,{},.gitignore",
                git_in(&trapped, &["rev-parse", "HEAD"])
            );
            case.git(&["add", "one.txt"]);
            case.git(&["update-index", "--add", "--cacheinfo", &link]);
            case.git(&["commit", "-q", "-m", "one"]);
        }
        let before = case.state_of();
        let swapped = case.project.join(".gitignore");
        let done = case.commit_changing("listed", &[".gitignore"], || {
            fs::remove_file(&swapped).expect("gone");
            fs::rename(&trapped, &swapped).expect("swapped");
        });
        assert!(!mark.exists(), "a program of the nested repository ran");
        assert_eq!(done, Err(CHANGED.into()), "{history}");
        assert_eq!(case.state_of(), before, "{history}");
        assert!(!case.project.join(".git/index.lock").exists());
    }
}

#[test]
fn a_folder_or_file_swapped_for_a_link_brings_nothing_from_outside() {
    let moved = "github_publish_head_moved";
    for (swapped, refused) in [("src", CHANGED), ("src/a.txt", moved)] {
        let case = Case::repository();
        let outside = case.folder.path().join("outside");
        fs::create_dir(&outside).expect("outside");
        fs::write(outside.join("a.txt"), "from outside\n").expect("a file");
        case.write("src/a.txt", "from inside\n");
        let place = case.project.join(swapped);
        let target = if swapped == "src" {
            outside.clone()
        } else {
            outside.join("a.txt")
        };
        let done = case.commit_changing("listed", &[], || {
            fs::rename(&place, case.folder.path().join("aside")).expect("moved away");
            symlink(&target, &place).expect("a link");
        });
        assert_eq!(done, Err(refused.into()), "{swapped}");
        let id = git_in(&outside, &["hash-object", "a.txt"]);
        assert!(!case.holds_object(&id), "{swapped}");
    }
}

#[test]
fn no_attribute_or_filter_changes_the_bytes_that_are_committed() {
    let case = Case::repository();
    let (script, mark) = trap(&case);
    let text = "one\r\n$Id$\r\n";
    case.write("a.txt", text);
    case.write("odd \"name\"\n\\M 100644 x", "odd\n");
    case.write(
        ".gitattributes",
        "* text eol=lf ident filter=x working-tree-encoding=UTF-16\n",
    );
    case.git(&["config", "filter.x.clean", &script]);
    case.git(&["config", "core.autocrlf", "input"]);
    let run = case.project.join("run");
    fs::write(&run, "#!/bin/sh\n").expect("a program");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).expect("mode");
    let commit = case.commit(&[]).expect("committed");
    let kept = Command::new("/usr/bin/git")
        .args(["cat-file", "blob", &format!("{commit}:a.txt")])
        .current_dir(&case.project)
        .output()
        .expect("git runs");
    assert_eq!(kept.stdout, text.as_bytes());
    let listed = case.git(&["ls-tree", "-r", "-z", "--name-only", "HEAD"]);
    let listed: Vec<&str> = listed.split_terminator('\0').collect();
    let odd = "odd \"name\"\n\\M 100644 x";
    assert_eq!(listed, [".gitattributes", "a.txt", odd, "run"]);
    let modes = case.git(&["ls-tree", "HEAD", "a.txt", "run"]);
    let modes: Vec<&str> = modes.lines().map(|line| &line[..6]).collect();
    assert_eq!(modes, ["100644", "100755"]);
    assert!(!mark.exists());
}

#[test]
fn a_link_anywhere_under_objects_is_refused() {
    let other = Case::repository();
    other.write("theirs.txt", "theirs\n");
    other.git(&["add", "theirs.txt"]);
    other.git(&["commit", "-q", "-m", "theirs"]);
    other.git(&["gc", "-q"]);
    let theirs = other.git(&["rev-parse", "HEAD"]);
    let packs = other.project.join(".git/objects/pack");
    for whole in [true, false] {
        let case = Case::repository();
        case.write("app.txt", "a\n");
        let own = case.project.join(".git/objects/pack");
        if whole {
            fs::remove_dir(&own).expect("empty");
            symlink(&packs, &own).expect("a link");
        } else {
            for file in below(&packs) {
                symlink(&file, own.join(file.file_name().expect("a name"))).expect("a link");
            }
        }
        case.write(".git/refs/heads/main", format!("{theirs}\n"));
        assert_eq!(case.commit(&[]), Err(NOT_PLAIN.into()), "{whole}");
    }
}

#[test]
fn a_store_linked_after_the_check_gives_no_other_history() {
    let other = Case::repository();
    other.write("theirs.txt", "theirs\n");
    other.git(&["add", "theirs.txt"]);
    other.git(&["commit", "-q", "-m", "theirs"]);
    let theirs = other.git(&["rev-parse", "HEAD"]);
    let case = Case::repository();
    case.write(".git/refs/heads/main", format!("{theirs}\n"));
    let own = case.project.join(".git/objects");
    let done = case.commit_changing("checked", &[], || {
        fs::rename(&own, case.folder.path().join("aside")).expect("moved away");
        symlink(other.project.join(".git/objects"), &own).expect("a link");
    });
    assert_eq!(done, Err("github_publish_failed".into()));
}

#[test]
fn object_folders_swapped_for_links_send_nothing_outside() {
    for swapped in ["objects", "objects/pack"] {
        let case = Case::repository();
        case.write("app.txt", "hello\n");
        let outside = case.folder.path().join("outside");
        fs::create_dir_all(outside.join("pack")).expect("outside");
        let place = case.project.join(".git").join(swapped);
        let done = case.commit_changing("scanned", &[], || {
            fs::rename(&place, case.folder.path().join("aside")).expect("moved away");
            symlink(&outside, &place).expect("a link");
        });
        assert_eq!(done, Err(NOT_PLAIN.into()), "{swapped}");
        assert_eq!(below(&outside), Vec::<PathBuf>::new(), "{swapped}");
    }
}

#[test]
fn a_shallow_clone_is_refused_by_name() {
    let case = Case::repository();
    for number in 0..2 {
        case.write("app.txt", format!("{number}\n"));
        case.git(&["add", "app.txt"]);
        case.git(&["commit", "-q", "-m", "next"]);
    }
    let shallow = Case::new();
    let from = format!("file://{}", case.project.display());
    shallow.git(&["clone", "-q", "--depth", "1", &from, "."]);
    let refused = Err("github_publish_shallow_clone".to_owned());
    assert_eq!(shallow.commit(&[]), refused);
    assert_eq!(
        shallow.scan(&[]).map(|_| String::new()).map_err(code),
        refused
    );
}

#[test]
fn a_git_of_a_publish_reads_the_project_and_writes_only_its_own_folder() {
    let case = Case::repository();
    case.write("app.txt", "hello\n");
    let outside = case.folder.path().join("outside.txt");
    fs::write(&outside, "outside\n").expect("a file");
    case.with(|publish| {
        use super::super::confined::{Call, STORE, Work};
        let work = Work::new(publish, &case.project).expect("a sandbox");
        let hashed = |path: &Path| {
            let path = path.to_str().expect("text").to_owned();
            let args = ["hash-object", "--no-filters", &path];
            work.read(Call::new(STORE, &args)).is_ok()
        };
        assert!(hashed(&case.project.join("app.txt")));
        assert!(!hashed(&outside));
        let written = |path: PathBuf| {
            let to = format!("--output={}", path.display());
            let args = ["diff", "--no-index", &to, "/dev/null", "app.txt"];
            let mut call = Call::new(STORE, &args);
            call.over = true;
            let _ = work.run(&call, &mut || None);
            path.exists()
        };
        assert!(written(work.path("own")));
        assert!(!written(case.project.join("planted")));
        assert!(!written(case.project.join(".git/planted")));
        fs::write(case.project.join("long.txt"), "long\n".repeat(400)).expect("a file");
        let args = ["diff", "--no-index", "/dev/null", "long.txt"];
        let mut call = Call::new(STORE, &args);
        call.over = true;
        assert!(work.run(&call, &mut || None).is_ok());
        call.max = 1024;
        assert_eq!(
            work.run(&call, &mut || None).err(),
            Some("github_publish_too_large")
        );
    });
}

/// A hook of a ref change that ends with an error stops the change, so a commit that is made ran
/// none of them.
#[test]
fn no_hook_the_projects_settings_name_runs_or_stops_a_commit() {
    let case = Case::repository();
    case.write("a.txt", "one\n");
    let mark = case.project.join(".git/ran");
    let script = format!("echo x >> '{}'; exit 1", mark.display());
    let shared = case.project.join(".git/shared.inc");
    for event in ["reference-transaction", "post-index-change"] {
        let named = format!("hook.{event}.x");
        case.git(&["config", &format!("{named}.command"), &script]);
        case.git(&["config", &format!("{named}.event"), event]);
    }
    fs::copy(case.project.join(".git/config"), &shared).expect("a copy");
    case.git(&["config", "include.path", "shared.inc"]);
    case.commit(&[]).expect("committed");
    assert!(!mark.exists());
    let control = Command::new("/usr/bin/git")
        .args(["update-ref", "refs/x/one", "HEAD"])
        .current_dir(&case.project)
        .output()
        .expect("git runs");
    if control.status.success() {
        eprintln!("skipped: this computer's git runs no configured hook");
    }
}
