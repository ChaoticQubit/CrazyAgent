use std::fs;
use std::path::Path;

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
    if fs::symlink_metadata(&exclude).is_ok_and(|found| found.is_file()) {
        fs::create_dir_all(git.join("info")).map_err(failed)?;
        fs::copy(exclude, git.join("info/exclude")).map_err(failed)?;
    }
    Ok(())
}
