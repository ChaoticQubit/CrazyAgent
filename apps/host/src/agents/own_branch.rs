use std::fs;
use std::io::Read;
use std::path::Path;

use kernel_storage::folder::Below;

use super::clone_git::{UNSAFE, files};
use crate::plain_file;

/// The failure for an agent whose own git folder could not be made.
const FAILED: &str = "agents_own_branch_failed";

/// The file git keeps of what a copy has checked out.
const INDEX: &str = "index";

/// Gives a new worktree a git folder of its own, on the agent's branch at its base, in
/// place of its link into the project's repository. It borrows the project's objects and
/// keeps its new ones and its refs to itself, so the agent has full git while the project's
/// repository stays read-only to it. The host runs no git in this folder: it reads the
/// worktree's files through the link's admin folder. Inputs: the project root, the
/// worktree, its admin folder, the branch and the base commit. Output: done, or
/// `agents_own_branch_failed`.
pub(super) fn give(
    root: &Path,
    worktree: &Path,
    admin: &Path,
    branch: &str,
    base: &str,
) -> Result<(), &'static str> {
    let failed = |_| FAILED;
    let git = worktree.join(".git");
    fs::remove_file(&git).map_err(failed)?;
    fs::create_dir(&git).map_err(failed)?;
    let made = files::folder(&git).map_err(|_| FAILED)?;
    settings(&made, root, base).map_err(|_| FAILED)?;
    let written = || {
        let mut at = files::below(&made, &["refs", "heads"])?;
        let (folders, name) = branch.rsplit_once('/').unwrap_or(("", branch));
        for folder in folders.split_terminator('/') {
            at = files::made(&at, folder)?;
        }
        files::write(&at, name, format!("{base}\n").as_bytes())?;
        let head = format!("ref: refs/heads/{branch}\n");
        files::write(&made, "HEAD", head.as_bytes())?;
        files::copy_small(&files::folder(admin)?, &made, INDEX.as_bytes(), &|| false)
    };
    written().map_err(|_| FAILED)?;
    files::exists(&made, INDEX).then_some(()).ok_or(FAILED)
}

/// Puts into an empty folder everything git reads there as a setting, all of it the host's:
/// the config, the project's exclude file and the project's objects to borrow, beside every
/// object folder, since the sandbox lets no agent make one. Inputs: the folder, the project
/// root and the base commit, whose length says the object format. Output: done, or
/// `agents_copy_unsafe`.
pub(super) fn settings(git: &Below, root: &Path, base: &str) -> Result<(), &'static str> {
    let objects = files::made(git, "objects")?;
    let info = files::made(&objects, "info")?;
    files::made(&objects, "pack")?;
    for first in 0..=u8::MAX {
        files::made(&objects, format!("{first:02x}"))?;
    }
    let refs = files::made(git, "refs")?;
    files::made(&refs, "heads")?;
    let borrowed = root.join(".git/objects");
    let borrowed = borrowed.to_str().filter(|text| !text.contains('\n'));
    let line = format!("{}\n", borrowed.ok_or(UNSAFE)?);
    files::write(&info, "alternates", line.as_bytes())?;
    let format = match base.len() {
        64 => "1\n[extensions]\n\tobjectformat = sha256",
        _ => "0",
    };
    let config = format!(
        "[core]\n\trepositoryformatversion = {format}\n[core]\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n"
    );
    files::write(git, "config", config.as_bytes())?;
    let project = files::below(&files::folder(root)?, &[".git"])?;
    if let Ok(Some(from)) = files::inside(&project, "info")
        && let Ok(Some(lines)) = files::read(&from, "exclude")
    {
        files::write(&files::made(git, "info")?, "exclude", &lines)?;
    }
    Ok(())
}

/// The most bytes read of an agent's ref file or packed refs.
const REFS_BYTES_MAX: u64 = 1024 * 1024;

/// A plain file inside the agent's git folder, read as text. The agent writes this folder,
/// so a link that leaves it, or a file too large for refs, reads as absent.
fn inside(git: &Path, name: &str) -> Option<String> {
    let folder = fs::canonicalize(git).ok()?;
    let file = fs::canonicalize(folder.join(name)).ok()?;
    let file = plain_file::below(&folder, file.strip_prefix(&folder).ok()?).ok()?;
    let mut text = String::new();
    file.take(REFS_BYTES_MAX + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= REFS_BYTES_MAX).then_some(text)
}

fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The commit the agent's branch is on in the git folder of its own, read as files with no
/// git run there. Inputs: the worktree and the agent's branch. Output: the commit, or
/// `agents_own_branch_failed`.
pub(super) fn head(worktree: &Path, branch: &str) -> Result<String, &'static str> {
    let git = worktree.join(".git");
    if !fs::symlink_metadata(&git).is_ok_and(|found| found.is_dir()) {
        return Err(FAILED);
    }
    tip(&git, branch).ok_or(FAILED)
}

/// The commit a branch is on, read as files with no git run. Inputs: the git folder that holds
/// the branch and its name. Output: the commit, or none when no file says it plainly.
pub(super) fn tip(git: &Path, branch: &str) -> Option<String> {
    let name = format!("refs/heads/{branch}");
    let loose = inside(git, &name).map(|text| text.trim().to_owned());
    let packed = || {
        inside(git, "packed-refs")?.lines().find_map(|line| {
            let (commit, held) = line.split_once(' ')?;
            (held == name).then(|| commit.to_owned())
        })
    };
    loose.or_else(packed).filter(|text| is_commit(text))
}

/// What a copy has checked out.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum On {
    Branch(String),
    Commit(String),
}

/// What a copy has checked out, read as a file with no git run. Input: the folder its `HEAD`
/// is in. Output: it, or none when the file does not say it plainly.
pub(super) fn checked_out(git: &Path) -> Option<On> {
    let text = inside(git, "HEAD")?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    match text.strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(On::Branch(branch.to_owned())),
        None => is_commit(text).then(|| On::Commit(text.to_owned())),
    }
}

/// The commits a merge that is not committed yet brings in, read as a file with no git run.
/// Input: the folder the copy's `HEAD` is in. Output: them, none when no merge is under way.
pub(super) fn merging(git: &Path) -> Vec<String> {
    let text = inside(git, "MERGE_HEAD").unwrap_or_default();
    let commits = text.lines().filter(|line| is_commit(line));
    commits.map(str::to_owned).collect()
}

/// Makes the repository the host packs an agent's commits from: its own files only, which
/// borrow the objects of the agent and of the project, so no setting of the agent's is read.
/// Inputs: the folder to make, the project root, the worktree, the branch and its commit.
/// Output: done, or `agents_own_branch_failed`.
pub(super) fn staging(
    folder: &Path,
    root: &Path,
    worktree: &Path,
    branch: &str,
    head: &str,
) -> Result<(), &'static str> {
    let failed = |_| FAILED;
    let theirs = worktree.join(".git/objects");
    if !fs::symlink_metadata(&theirs).is_ok_and(|found| found.is_dir()) {
        return Err(FAILED);
    }
    let ours = root.join(".git/objects");
    let lines: Option<Vec<&str>> = [&theirs, &ours]
        .iter()
        .map(|path| path.to_str().filter(|text| !text.contains('\n')))
        .collect();
    let alternates = format!("{}\n", lines.ok_or(FAILED)?.join("\n"));
    let name = folder.join("refs/heads").join(branch);
    for made in [
        folder.join("objects/info").as_path(),
        name.parent().ok_or(FAILED)?,
    ] {
        fs::create_dir_all(made).map_err(failed)?;
    }
    fs::write(folder.join("objects/info/alternates"), alternates).map_err(failed)?;
    fs::write(name, format!("{head}\n")).map_err(failed)?;
    fs::write(folder.join("HEAD"), format!("ref: refs/heads/{branch}\n")).map_err(failed)
}

/// Tells a repository made by [`staging`] where the project's history is cut short, so a read of
/// the commits both hold does not ask for older ones. Inputs: its folder and the project root.
/// Output: done, or `agents_own_branch_failed`.
pub(super) fn cut_short(folder: &Path, root: &Path) -> Result<(), &'static str> {
    match inside(&root.join(".git"), "shallow") {
        Some(text) => fs::write(folder.join("shallow"), text).map_err(|_| FAILED),
        None => Ok(()),
    }
}

/// Writes an empty repository of the host's own that reads the project's objects and none of
/// the agent's. Inputs: the new folder and the project folder. Output: none, or the code.
pub(super) fn quarantine(folder: &Path, root: &Path) -> Result<(), &'static str> {
    let failed = |_| FAILED;
    let ours = root.join(".git/objects");
    let line = ours
        .to_str()
        .filter(|text| !text.contains('\n'))
        .ok_or(FAILED)?;
    for made in ["objects/info", "refs"] {
        fs::create_dir_all(folder.join(made)).map_err(failed)?;
    }
    fs::write(folder.join("objects/info/alternates"), format!("{line}\n")).map_err(failed)?;
    fs::write(folder.join("HEAD"), "ref: refs/heads/main\n").map_err(failed)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::plain_file::pipes::{pipe, soon};

    const BASE: &str = "0123456789012345678901234567890123456789";

    /// A copy gets its branch, its head and the index of its admin folder, and with a named pipe in
    /// the place of that index a refusal at once.
    #[test]
    fn a_copy_gets_its_own_git_folder_and_a_pipe_for_an_index_is_refused_at_once() {
        let base = tempfile::tempdir().expect("a folder");
        let base = base.path().canonicalize().expect("a real folder");
        fs::create_dir_all(base.join("root/.git/objects")).expect("a project");
        let given = |name: &str, index: &dyn Fn(&Path)| {
            let (copy, admin) = (base.join(name), base.join(format!("{name}-admin")));
            fs::create_dir(&copy).expect("a copy");
            fs::write(copy.join(".git"), "gitdir: elsewhere").expect("a link");
            fs::create_dir(&admin).expect("an admin folder");
            index(&admin.join("index"));
            let root = base.join("root");
            let git = copy.join(".git");
            (
                soon(move || give(&root, &copy, &admin, "crazyagent/one", BASE)),
                git,
            )
        };
        let (done, git) = given("whole", &|index| fs::write(index, "index").expect("a file"));
        assert_eq!(done, Ok(()));
        let read = |name: &str| fs::read_to_string(git.join(name)).expect("written");
        assert_eq!(read("refs/heads/crazyagent/one"), format!("{BASE}\n"));
        assert_eq!(read("HEAD"), "ref: refs/heads/crazyagent/one\n");
        assert_eq!(read("index"), "index");
        assert_eq!(given("piped", &pipe).0, Err(FAILED));
        assert_eq!(given("bare", &|_| {}).0, Err(FAILED));
    }
}
