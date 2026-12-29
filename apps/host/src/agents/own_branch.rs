use std::fs;
use std::io::Read;
use std::path::Path;

use crate::plain_file;

/// The failure for an agent whose own git folder could not be made.
const FAILED: &str = "agents_own_branch_failed";

/// Gives a new worktree a git folder of its own, on the agent's branch at its base, in
/// place of its link into the project's repository. It borrows the project's objects and
/// keeps its new ones and its refs to itself, so the agent has full git while the project's
/// repository stays read-only to it. Every object folder is made here, since the sandbox lets
/// no agent make one. The host runs no git in this folder: it reads the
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
    let project = root.join(".git");
    let git = worktree.join(".git");
    fs::remove_file(&git).map_err(failed)?;
    fs::create_dir(&git).map_err(failed)?;
    fs::create_dir_all(git.join("objects/info")).map_err(failed)?;
    fs::create_dir(git.join("objects/pack")).map_err(failed)?;
    for first in 0..=u8::MAX {
        fs::create_dir(git.join(format!("objects/{first:02x}"))).map_err(failed)?;
    }
    let objects = project.join("objects");
    let objects = objects.to_str().filter(|text| !text.contains('\n'));
    fs::write(
        git.join("objects/info/alternates"),
        format!("{}\n", objects.ok_or(FAILED)?),
    )
    .map_err(failed)?;
    let head = git.join("refs/heads").join(branch);
    fs::create_dir_all(head.parent().ok_or(FAILED)?).map_err(failed)?;
    fs::write(head, format!("{base}\n")).map_err(failed)?;
    fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n")).map_err(failed)?;
    let format = match base.len() {
        64 => "1\n[extensions]\n\tobjectformat = sha256",
        _ => "0",
    };
    let config = format!(
        "[core]\n\trepositoryformatversion = {format}\n[core]\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n"
    );
    fs::write(git.join("config"), config).map_err(failed)?;
    fs::copy(admin.join("index"), git.join("index")).map_err(failed)?;
    let exclude = project.join("info/exclude");
    if let Ok(mut kept) = plain_file::opened(&exclude) {
        fs::create_dir_all(git.join("info")).map_err(failed)?;
        fs::File::create(git.join("info/exclude"))
            .and_then(|mut copy| std::io::copy(&mut kept, &mut copy))
            .map_err(failed)?;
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
    let name = format!("refs/heads/{branch}");
    let loose = inside(&git, &name).map(|text| text.trim().to_owned());
    let packed = || {
        inside(&git, "packed-refs")?.lines().find_map(|line| {
            let (commit, held) = line.split_once(' ')?;
            (held == name).then(|| commit.to_owned())
        })
    };
    loose
        .or_else(packed)
        .filter(|text| is_commit(text))
        .ok_or(FAILED)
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
