use std::fs;
#[cfg(not(unix))]
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;
use kernel_sandbox::hidden_paths;
use kernel_sandbox::profile::consts::HIDDEN_UNHELD;
use sdk::Refusal;

use super::{rejected, tracked_git};
#[cfg(unix)]
use crate::plain_file::opened;

/// How long one look at the history runs before it is ended, and how often it is asked if it is
/// done.
const LOOK_TIME: Duration = Duration::from_secs(5);
const LOOK_POLL: Duration = Duration::from_millis(2);

/// The most of git's answer read: more than the one commit id it is asked for.
const ANSWER_MAX: u64 = 128;

/// The most entries looked at under git's submodule stores, and the most of one store's settings
/// read.
const STORES_MAX: usize = 512;
const CONFIG_MAX: u64 = 64 * 1024;

/// Whether git ever tracked a file in a folder of the project, as [`looked`] answers it in
/// [`LOOK_TIME`]. Inputs: the canonical project folder and the typed path. Output: the answer,
/// none when git could not tell, or the refusal a save of that folder gives.
pub(super) fn tracked(project: &Path, folder: &str) -> Result<Option<bool>, Refusal> {
    if HIDDEN_UNHELD {
        return Err(rejected("hidden_paths_need_macos"));
    }
    let folder = hidden_paths::checked(folder, project).map_err(rejected)?;
    Ok(looked(project, &folder, LOOK_TIME))
}

/// The folder a submodule's store last checked out into, as its `core.worktree` names it, with
/// `..` taken as written. Inputs: the store. Output: the folder, none when the settings name none,
/// are no plain file or cannot be read.
fn checked_out_into(store: &Path) -> Option<PathBuf> {
    let mut text = String::new();
    let config = opened(&store.join("config")).ok()?;
    config.take(CONFIG_MAX).read_to_string(&mut text).ok()?;
    let mut core = false;
    let mut named = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            core = line.eq_ignore_ascii_case("[core]");
        } else if core
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("worktree")
        {
            named = Some(value.trim());
        }
    }
    let mut folder = store.to_path_buf();
    for part in Path::new(named?).components() {
        match part {
            Component::ParentDir => drop(folder.pop()),
            Component::CurDir => {}
            part => folder.push(part),
        }
    }
    Some(folder)
}

/// Off unix no look runs.
#[cfg(not(unix))]
fn opened(file: &Path) -> std::io::Result<File> {
    File::open(file)
}

/// Whether git may keep a submodule's history under a name that does not tell its path: a store in
/// `.git/modules` that did not last check out into the folder it is named after, or stores that
/// cannot all be looked at. Inputs: the project folder. Output: the answer.
fn unplaced_store(project: &Path) -> bool {
    let modules = project.join(".git/modules");
    let mut ahead = vec![modules.clone()];
    let mut seen = 0;
    while let Some(folder) = ahead.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                continue;
            }
            Err(_) => return true,
        };
        for entry in entries {
            seen += 1;
            let found = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?)));
            let Ok((store, kind)) = found else {
                return true;
            };
            if seen > STORES_MAX || kind.is_symlink() {
                return true;
            }
            if !kind.is_dir() {
                continue;
            }
            if store.join("HEAD").symlink_metadata().is_err() {
                ahead.push(store);
                continue;
            }
            let named = store.strip_prefix(&modules).map(|name| project.join(name));
            if checked_out_into(&store) != named.ok() {
                return true;
            }
        }
    }
    false
}

/// Whether another repository may hold the history of a folder: a `.git` in a folder between the
/// project and it, a `.git` file in it, the store git keeps for a submodule at one of those paths,
/// or a store whose path is not known. Inputs: the project folder and the folder's path from it.
/// Output: the answer.
fn kept_elsewhere(project: &Path, name: &str) -> bool {
    if unplaced_store(project) {
        return true;
    }
    let modules = project.join(".git/modules");
    let mut path = PathBuf::new();
    let mut parts = Path::new(name).components().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let inner = project.join(&path).join(".git");
        let inner = match parts.peek() {
            Some(_) => inner.symlink_metadata().is_ok(),
            None => inner.symlink_metadata().is_ok_and(|found| !found.is_dir()),
        };
        if inner || modules.join(&path).join("HEAD").symlink_metadata().is_ok() {
            return true;
        }
    }
    false
}

/// Looks for one commit that a branch, a tag, a stash or a log of either still leads to and that
/// changed a file in the folder, its name taken in any letter case. Inputs: the project folder,
/// the folder inside it and the time the look may take. Output: whether there is one, `false`
/// for a project with no `.git`, or none when another repository may hold the folder's history,
/// git did not end in time, failed or folds the folder's name unlike the disk.
fn looked(project: &Path, folder: &Path, time: Duration) -> Option<bool> {
    let deadline = Instant::now() + time;
    let name = folder.strip_prefix(project).ok()?.to_str()?;
    assert!(!name.is_empty());
    if kept_elsewhere(project, name) {
        return None;
    }
    let Some(mut command) = tracked_git(project).ok()? else {
        return Some(false);
    };
    if cfg!(target_os = "macos") && !name.is_ascii() {
        return None;
    }
    command
        .args(["--no-replace-objects", "rev-list", "--all", "--reflog"])
        .args(["--full-history", "--max-count=1", "--"])
        .arg(format!(":(literal,icase){name}"))
        .stdout(Stdio::piped());
    let mut child = spawn_gate::spawn(&mut command).ok()?;
    let output = child.stdout.take();
    let status = loop {
        match (Instant::now() < deadline).then(|| child.try_wait()) {
            Some(Ok(Some(status))) => break status,
            Some(Ok(None)) => std::thread::sleep(LOOK_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut answer = Vec::new();
    output?.take(ANSWER_MAX).read_to_end(&mut answer).ok()?;
    status.success().then_some(!answer.is_empty())
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let done = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_NAME"), "row")))
            .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_EMAIL"), "row@localhost")))
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}: {done:?}");
    }

    fn commit(root: &Path, words: &str) {
        git(root, &["add", "-A"]);
        git(root, &["commit", "-q", "--allow-empty", "-m", words]);
    }

    /// A repository on branch `main` with one commit and the folder `private`, holding a file
    /// git ignores. Output: what holds the folder open and the project folder.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap().join("project");
        put(&root, "private/key");
        put(&root, "private-notes/a.txt");
        fs::write(root.join(".gitignore"), "/private/\n").unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        commit(&root, "start");
        (temp, root)
    }

    fn put(root: &Path, path: &str) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x").unwrap();
    }

    fn asked(root: &Path) -> Option<bool> {
        tracked(root, root.join("private").to_str().unwrap()).unwrap()
    }

    #[test]
    fn a_folder_git_never_tracked_is_told_apart_from_one_beside_it() {
        let (_temp, root) = project();
        assert_eq!(asked(&root), Some(false));
        let beside = root.join("private-notes");
        assert_eq!(tracked(&root, beside.to_str().unwrap()), Ok(Some(true)));
    }

    #[test]
    fn a_file_git_stopped_tracking_is_found_in_any_letter_case() {
        let (_temp, root) = project();
        git(&root, &["add", "-f", "private/key"]);
        fs::create_dir_all(root.join("PRIVATE")).unwrap();
        git(&root, &["mv", "private/key", "PRIVATE/old"]);
        commit(&root, "in");
        git(&root, &["rm", "-q", "-r", "--cached", "."]);
        commit(&root, "out");
        put(&root, "private/key");
        assert_eq!(asked(&root), Some(true));
    }

    #[test]
    fn a_store_whose_settings_are_a_pipe_or_a_link_is_answered_at_once() {
        for kind in ["pipe", "link"] {
            let (temp, root) = project();
            let store = root.join(".git/modules/sub");
            put(&store, "HEAD");
            let config = store.join("config");
            if kind == "pipe" {
                let made = Command::new("mkfifo").arg(&config).status();
                assert!(made.expect("mkfifo").success());
            } else {
                let elsewhere = temp.path().join("config");
                fs::write(&elsewhere, "[core]\nworktree = ../../../sub\n").unwrap();
                std::os::unix::fs::symlink(elsewhere, &config).unwrap();
            }
            let (answer, answered) = std::sync::mpsc::channel();
            std::thread::spawn(move || answer.send(asked(&root)));
            let within = Duration::from_secs(20);
            let answered = answered.recv_timeout(within);
            assert_eq!(answered, Ok(None), "{kind}");
        }
    }

    #[test]
    fn a_file_only_another_branch_or_a_stash_or_a_gone_branch_held_is_found() {
        for kept in ["branch", "merged", "gone", "stash"] {
            let (_temp, root) = project();
            git(&root, &["checkout", "-q", "-b", "side"]);
            git(&root, &["add", "-f", "private/key"]);
            if kept == "stash" {
                git(&root, &["stash", "-q"]);
            } else {
                commit(&root, "in");
                git(&root, &["rm", "-q", "--cached", "private/key"]);
                commit(&root, "out");
            }
            git(&root, &["checkout", "-q", "main"]);
            match kept {
                "merged" => git(&root, &["merge", "-q", "--no-ff", "-m", "both", "side"]),
                "gone" => git(&root, &["branch", "-q", "-D", "side"]),
                _ => {}
            }
            put(&root, "private/key");
            assert_eq!(asked(&root), Some(true), "{kept}");
        }
    }

    #[test]
    fn a_replaced_commit_does_not_change_the_answer() {
        let (_temp, root) = project();
        git(&root, &["add", "-f", "private/key"]);
        commit(&root, "in");
        git(&root, &["rm", "-q", "--cached", "private/key"]);
        commit(&root, "out");
        git(&root, &["replace", "HEAD~1", "HEAD~2"]);
        assert_eq!(asked(&root), Some(true));
    }

    #[test]
    fn a_history_that_cannot_be_read_in_time_or_at_all_has_no_answer() {
        let (_temp, root) = project();
        let folder = root.join("private");
        assert_eq!(looked(&root, &folder, Duration::ZERO), None);
        fs::write(root.join(".git/HEAD"), "broken").unwrap();
        assert_eq!(asked(&root), None);
        fs::remove_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        assert_eq!(asked(&root), None);
    }

    #[test]
    fn a_folder_with_no_git_or_no_commit_yet_has_no_history() {
        let (_temp, root) = project();
        fs::remove_dir_all(root.join(".git")).unwrap();
        assert_eq!(asked(&root), Some(false));
        git(&root, &["init", "-q"]);
        assert_eq!(asked(&root), Some(false));
    }

    #[test]
    fn every_path_outside_the_project_gets_one_refusal_whether_it_exists_or_not() {
        let (temp, root) = project();
        let outside = fs::canonicalize(temp.path()).unwrap();
        put(&outside, "other/key");
        for (target, link) in [
            ("other", "out"),
            ("gone", "dangling"),
            ("other/key", "file"),
        ] {
            std::os::unix::fs::symlink(outside.join(target), root.join(link)).unwrap();
        }
        for path in [
            outside.join("other"),
            outside.join("other/key"),
            outside.join("gone"),
            outside.join("other/key/under"),
            root.join("../gone"),
            root.join("gone/../../gone"),
            root.join("out"),
            root.join("out/gone"),
            root.join("out/.."),
            root.join("dangling"),
            root.join("dangling/more"),
            root.join("file"),
        ] {
            let refused = tracked(&root, path.to_str().unwrap());
            let code = "hidden_path_outside_project".to_owned();
            assert_eq!(refused, Err(Refusal::Rejected { code }), "{path:?}");
        }
    }

    #[test]
    fn a_folder_that_cannot_be_hidden_is_refused_as_a_save_refuses_it() {
        let (_temp, root) = project();
        let code = |folder: &Path| match tracked(&root, folder.to_str().unwrap()) {
            Err(Refusal::Rejected { code }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(&root), "hidden_path_outside_project");
        assert_eq!(code(root.parent().unwrap()), "hidden_path_outside_project");
        assert_eq!(code(&root.join("gone")), "hidden_path_missing");
        assert_eq!(code(&root.join(".gitignore")), "hidden_path_not_folder");
        assert_eq!(code(Path::new("private")), "hidden_path_not_absolute");
    }

    #[test]
    fn a_folder_a_submodule_or_an_inner_repository_keeps_history_for_has_no_answer() {
        for case in [
            "an inner repository",
            "a submodule folder",
            "a submodule that went",
        ] {
            let (_temp, root) = project();
            put(&root, "lib/private/key");
            match case {
                "an inner repository" => git(&root.join("lib"), &["init", "-q"]),
                "a submodule folder" => {
                    fs::write(root.join("lib/private/.git"), "gitdir: elsewhere").unwrap()
                }
                _ => put(&root, ".git/modules/lib/HEAD"),
            }
            let folder = root.join("lib/private");
            assert_eq!(tracked(&root, folder.to_str().unwrap()), Ok(None), "{case}");
            if case == "an inner repository" {
                fs::remove_dir_all(root.join(".git")).unwrap();
                assert_eq!(tracked(&root, folder.to_str().unwrap()), Ok(None), "{case}");
            }
        }
    }

    #[test]
    fn a_store_of_a_submodule_named_unlike_its_path_has_no_answer() {
        for gone in ["removed", "deinitialised", "never"] {
            let (temp, root) = project();
            let source = fs::canonicalize(temp.path()).unwrap().join("source");
            put(&source, "inner/key");
            git(&source, &["init", "-q"]);
            commit(&source, "in");
            let (name, path) = match gone {
                "never" => ("lib", "lib"),
                _ => ("other", "private/sub"),
            };
            let from = source.to_str().unwrap();
            let add = ["submodule", "add", "-q", "-f", "--name", name, from, path];
            let allowed = ["-c", "protocol.file.allow=always"];
            git(&root, &[&allowed[..], &add[..]].concat());
            commit(&root, "with");
            if gone == "deinitialised" {
                git(&root, &["submodule", "deinit", "-q", "-f", path]);
            }
            if gone != "never" {
                git(&root, &["rm", "-q", "-f", path]);
                commit(&root, "without");
            }
            let folder = root.join("private/sub/inner");
            fs::create_dir_all(&folder).unwrap();
            let answer = if gone == "never" { Some(false) } else { None };
            assert_eq!(
                tracked(&root, folder.to_str().unwrap()),
                Ok(answer),
                "{gone}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_name_git_folds_unlike_the_disk_has_no_answer() {
        let (_temp, root) = project();
        put(&root, "gehe\u{ef}m/key");
        let folder = root.join("gehe\u{ef}m");
        assert_eq!(tracked(&root, folder.to_str().unwrap()), Ok(None));
    }
}
