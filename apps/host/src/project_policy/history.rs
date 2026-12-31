use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;
use kernel_sandbox::hidden_paths;
use kernel_sandbox::profile::consts::HIDDEN_UNHELD;
use sdk::Refusal;

use super::{rejected, tracked_git};

/// How long one look at the history runs before it is ended, and how often it is asked if it is
/// done.
const LOOK_TIME: Duration = Duration::from_secs(5);
const LOOK_POLL: Duration = Duration::from_millis(2);

/// The most of git's answer read: more than the one commit id it is asked for.
const ANSWER_MAX: u64 = 128;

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

/// Whether another repository may hold the history of a folder: a `.git` in a folder between the
/// project and it, a `.git` file in it, or the store git keeps for a submodule at one of those
/// paths. Inputs: the project folder and the folder's path from it. Output: the answer.
fn kept_elsewhere(project: &Path, name: &str) -> bool {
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
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(LOOK_POLL),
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
        git(&root, &["mv", "private/key", "PRIVATE/old"]);
        commit(&root, "in");
        git(&root, &["rm", "-q", "-r", "--cached", "."]);
        commit(&root, "out");
        put(&root, "private/key");
        assert_eq!(asked(&root), Some(true));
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

    #[cfg(target_os = "macos")]
    #[test]
    fn a_name_git_folds_unlike_the_disk_has_no_answer() {
        let (_temp, root) = project();
        put(&root, "gehe\u{ef}m/key");
        let folder = root.join("gehe\u{ef}m");
        assert_eq!(tracked(&root, folder.to_str().unwrap()), Ok(None));
    }
}
