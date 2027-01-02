use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use landing::{Lease, Verb};
use sdk::Refusal;
use sdk::generated::agents::{Accepted, Repository};
use sha2::{Digest, Sha256};

use super::git::{Git, OwnerIndex};
use super::land::list::{List, Noted};
use super::land::settle::UNSETTLED;
use super::land::steps::at;
use super::{AgentCaps, failed, rejected};
use crate::key_files::is_key_file;

/// The most files a first commit may hold.
const FILES_MAX: usize = 20_000;

/// The most lines each list of a plan holds, with room for the count of the rest a longer one ends
/// with, so that one answer holds the list.
const LINES_MAX: usize = sdk::LIST_ITEMS_MAX - 1;

/// The bytes read from the start of a file to find a private key in it.
const HEAD_BYTES: u64 = 4096;

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

const SECRET_NAMES: [&str; 5] = [".env", ".envrc", ".netrc", ".npmrc", ".pypirc"];
const SECRET_WORDS: [&str; 3] = ["secret", "credential", "password"];
const SECRET_FOLDERS: [&str; 3] = [".aws", ".ssh", ".gnupg"];

/// What a first commit of a folder would hold.
struct Plan {
    committed: Vec<String>,
    left_out: Vec<String>,
}

impl Plan {
    /// The files by top folder, as the owner reads them.
    fn commit_lines(&self) -> Vec<String> {
        let mut lines: Vec<(String, usize)> = Vec::new();
        for path in &self.committed {
            let top = match path.split_once('/') {
                Some((folder, _)) => format!("{folder}/"),
                None => path.clone(),
            };
            match lines.last_mut() {
                Some((last, count)) if *last == top => *count += 1,
                _ => lines.push((top, 1)),
            }
        }
        bounded(
            lines
                .into_iter()
                .map(|(name, count)| match name.ends_with('/') {
                    true => format!("{name} ({count} files)"),
                    false => name,
                }),
        )
    }

    fn left_out_lines(&self) -> Vec<String> {
        bounded(self.left_out.iter().cloned())
    }

    /// A digest of every path on both lists, so a confirmation holds for exactly them.
    fn digest(&self) -> String {
        let mut hash = Sha256::new();
        for list in [&self.committed, &self.left_out] {
            for path in list {
                hash.update(path.as_bytes());
                hash.update([0]);
            }
            hash.update([1]);
        }
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// The first lines of a list for the owner to read, and how many more there are.
fn bounded(lines: impl Iterator<Item = String>) -> Vec<String> {
    let mut all: Vec<String> = lines.collect();
    if all.len() > LINES_MAX {
        let rest = all.len() - LINES_MAX;
        all.truncate(LINES_MAX);
        all.push(format!("and {rest} more"));
    }
    all
}

/// Whether a file looks like it holds a secret: by its name, a folder it sits in, or a
/// private key at its start. Inputs: the project root and the file's path under it.
fn looks_secret(root: &Path, path: &str) -> bool {
    named_secret(path) || holds_private_key(&root.join(path))
}

/// Whether a file's name, or a folder it sits in, is one secrets are kept under. Input: the
/// file's path under its project.
pub(super) fn named_secret(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    parts.iter().any(|part| SECRET_FOLDERS.contains(part))
        || SECRET_NAMES.contains(&name)
        || name.starts_with(".env.")
        || is_key_file(name)
        || SECRET_WORDS.iter().any(|word| name.contains(word))
}

/// Whether a plain file starts with a private key. Input: the file.
pub(super) fn holds_private_key(file: &Path) -> bool {
    let mut head = Vec::new();
    let read = crate::plain_file::opened(file)
        .and_then(|open| open.take(HEAD_BYTES).read_to_end(&mut head));
    read.is_ok() && String::from_utf8_lossy(&head).contains("PRIVATE KEY-----")
}

/// The line of an exclude file that names exactly one path from the top of the repository.
fn exclude_line(path: &str) -> String {
    let mut line = String::from("/");
    for letter in path.chars() {
        if matches!(letter, '\\' | '*' | '?' | '[' | ' ') {
            line.push('\\');
        }
        line.push(letter);
    }
    line
}

/// Whether the folder holds a repository, and whether that has a commit.
enum Found {
    None,
    Empty,
    Ready,
}

impl Found {
    fn id(&self) -> &'static str {
        match self {
            Self::None => "no_repository",
            Self::Empty => "no_commit",
            Self::Ready => "ready",
        }
    }
}

fn found(git: &Git<'_>, root: &Path) -> Result<Found, Refusal> {
    match fs::symlink_metadata(root.join(".git")) {
        Err(_) => Ok(Found::None),
        Ok(metadata) if metadata.is_dir() && half_made(&root.join(".git")) => Ok(Found::None),
        Ok(metadata) if !metadata.is_dir() => Err(rejected("agents_project_folder_unsafe")),
        Ok(_) => Ok(match git.run(&Verb::Head).map_err(failed)?.code {
            0 => Found::Ready,
            _ => Found::Empty,
        }),
    }
}

/// The files git would add to the folder, read with a throwaway repository outside it, so
/// nothing in the folder is written. Inputs: the git and the folder. Output: the plan.
fn plan(git: &Git<'_>, root: &Path) -> Result<Plan, Refusal> {
    let listed = git.untracked().map_err(failed)?;
    let mut plan = Plan {
        committed: Vec::new(),
        left_out: Vec::new(),
    };
    let state = format!("{}/", kernel_common::names::CRAZYAGENT_DIRECTORY);
    for path in listed.split(|byte| *byte == 0) {
        let path = std::str::from_utf8(path)
            .ok()
            .filter(|path| !path.contains(['\n', '\r']))
            .ok_or_else(|| rejected("agents_repository_name_unsupported"))?;
        if path.is_empty() || path.starts_with(&state) {
            continue;
        }
        if path.ends_with('/') || looks_secret(root, path) {
            plan.left_out.push(path.to_owned());
        } else {
            plan.committed.push(path.to_owned());
        }
        if plan.committed.len() + plan.left_out.len() > FILES_MAX {
            return Err(rejected("agents_repository_too_many_files"));
        }
    }
    plan.committed.sort();
    plan.left_out.sort();
    Ok(plan)
}

/// The folders of an empty repository, its own, which has no name here, last.
const FOLDERS: [&str; 8] = [
    "objects",
    "objects/info",
    "objects/pack",
    "refs",
    "refs/heads",
    "refs/tags",
    "info",
    "",
];

/// The files of an empty repository, in the order they are written.
const FILES: [(&str, &str); 2] = [
    (
        "config",
        "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n",
    ),
    ("HEAD", "ref: refs/heads/main\n"),
];

/// Whether a git folder is one that [`init`] was stopped in: it holds nothing but what that
/// writes, and not all of it. Input: the folder. Output: the answer, no for one that cannot be
/// read.
fn half_made(git: &Path) -> bool {
    let mut whole = 0;
    for folder in FOLDERS {
        let entries = match fs::read_dir(git.join(folder)) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return false,
            Ok(entries) => entries,
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let path = Path::new(folder).join(entry.file_name());
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_folder && FOLDERS.iter().any(|known| Path::new(known) == path) {
                continue;
            }
            let text = FILES.iter().find(|(name, _)| Path::new(name) == path);
            let Some((_, text)) = text else {
                return false;
            };
            let mut held = Vec::new();
            let read = crate::plain_file::opened(&entry.path())
                .and_then(|file| file.take(HEAD_BYTES).read_to_end(&mut held));
            if read.is_err() || !text.as_bytes().starts_with(&held) {
                return false;
            }
            whole += usize::from(held.len() == text.len());
        }
    }
    whole < FILES.len()
}

/// Writes the empty repository git init would, by hand, since the host's git may not, and
/// finishes one that was stopped half way ([`half_made`]). Git takes the folder for a
/// repository only from the last file on.
fn init(root: &Path) -> Result<(), &'static str> {
    let git = root.join(".git");
    let folders = |()| {
        FOLDERS
            .iter()
            .try_for_each(|folder| fs::create_dir_all(git.join(folder)))
    };
    let write = |(name, text): &(&str, &str)| {
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(crate::plain_file::unfollowed())
            .open(git.join(name))
            .and_then(|mut file| file.write_all(text.as_bytes()))
    };
    let files = |()| FILES.iter().try_for_each(write);
    let made = Ok(()).and_then(folders).and_then(files);
    made.map_err(|_: std::io::Error| "agents_repository_failed")
}

fn exclude(root: &Path, paths: &[String]) -> Result<(), &'static str> {
    const FAILED: &str = "agents_repository_failed";
    let info = root.join(".git/info");
    fs::create_dir_all(&info).map_err(|_| FAILED)?;
    let file = info.join("exclude");
    if fs::symlink_metadata(&file).is_ok_and(|found| !found.is_file()) {
        return Err(FAILED);
    }
    let mut text = String::from("\n");
    for path in paths {
        text.push_str(&exclude_line(path));
        text.push('\n');
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(crate::plain_file::unfollowed())
        .open(file)
        .and_then(|mut open| open.write_all(text.as_bytes()))
        .map_err(|_| FAILED)
}

/// Commits exactly the planned files as the first commit of the folder's branch. Inputs:
/// the git, the folder and the plan. Output: the commit, or the refusal, with no ref
/// written.
fn commit(git: &Git<'_>, root: &Path, plan: &Plan) -> Result<String, Refusal> {
    let branch = git.current_branch().map_err(failed)?;
    git.worktrees_folder().map_err(failed)?;
    exclude(root, &plan.left_out).map_err(failed)?;
    let list = List::new(root, &branch, None);
    let mut noted = Noted::new(git.layout.state_root(), list).map_err(failed)?;
    let mut index = OwnerIndex::take(root, &mut noted).map_err(failed)?;
    index.emptied().map_err(failed)?;
    let lease: Lease = index.lease();
    git.no_programs(&lease).map_err(failed)?;
    git.stage_all(&lease).map_err(failed)?;
    let tree = git.id(&Verb::WriteTree { lease }).map_err(failed)?;
    let added = git
        .output(&Verb::ChangedTree {
            from: EMPTY_TREE.to_owned(),
            to: tree.clone(),
        })
        .map_err(failed)?;
    let mut added: Vec<&[u8]> = added
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty() && !field.starts_with(b":"))
        .collect();
    added.sort_unstable();
    if !added
        .iter()
        .copied()
        .eq(plan.committed.iter().map(String::as_bytes))
    {
        return Err(rejected("agents_repository_changed"));
    }
    let commit = git
        .id(&Verb::RootCommit {
            tree,
            identity: git.owner_identity().map_err(failed)?,
            message: "Start project".to_owned(),
        })
        .map_err(failed)?;
    noted.list.new = Some(commit.clone());
    noted.write().map_err(failed)?;
    index.stage().map_err(failed)?;
    index
        .begin(&branch, &commit)
        .map_err(|_| failed("agents_repository_failed"))?;
    at("moved");
    let installed = index.install();
    noted.keep = installed == Err(UNSETTLED);
    installed.map_err(failed)?;
    Ok(commit)
}

impl AgentCaps {
    /// What agents find in a project's folder, and what a first commit there would hold.
    pub(super) fn repository_of(&self, project: &str) -> Result<Repository, Refusal> {
        let root = self.project_root(project)?;
        let git = self.git(&root);
        let found = found(&git, &root)?;
        let plan = match found {
            Found::Ready => Plan {
                committed: Vec::new(),
                left_out: Vec::new(),
            },
            Found::None | Found::Empty => plan(&git, &root)?,
        };
        Ok(Repository {
            state: found.id().to_owned(),
            files: u32::try_from(plan.committed.len()).unwrap_or(u32::MAX),
            commit: plan.commit_lines(),
            left_out: plan.left_out_lines(),
            digest: plan.digest(),
        })
    }

    /// Makes a folder that holds nothing yet a repository with one empty commit, so agents
    /// can work in it at once. A folder that already is or lies in a repository is left as
    /// it is, and a repository made here is removed again when the commit fails, but for one
    /// that is settled later.
    ///
    /// # Errors
    ///
    /// The code of what failed.
    pub(crate) fn start_repository(&self, root: &Path) -> Result<(), Refusal> {
        let above = |up: &Path| fs::symlink_metadata(up.join(".git")).is_ok();
        if root.ancestors().skip(1).any(above) {
            return Ok(());
        }
        let _turn = self.held.alone();
        let git = self.git(root);
        if !matches!(found(&git, root)?, Found::None) {
            return Ok(());
        }
        let plan = plan(&git, root)?;
        if !plan.commit_lines().is_empty() {
            return Ok(());
        }
        git.may_write().map_err(failed)?;
        init(root).map_err(failed)?;
        let done = commit(&git, root, &plan);
        if done.is_err() {
            self.taken_back(root);
        }
        done.map(drop)
    }

    /// Removes a repository made here whose first commit failed, unless a change of it may
    /// still have to be settled, which needs the repository. Input: the folder.
    fn taken_back(&self, root: &Path) {
        let (lists, whole) = Noted::all(self.layout.state_root());
        if whole && lists.iter().all(|noted| noted.list.root != root) {
            let _ = fs::remove_dir_all(root.join(".git"));
        }
    }

    /// Makes the folder a repository with its first commit, as the owner confirmed it: the
    /// lists and the digest must still be those of the folder. A repository made here is
    /// removed again when the commit fails, but for one that is settled later.
    pub(super) fn created_repository(
        &self,
        project: &str,
        commit_lines: &[String],
        left_out: &[String],
        digest: &str,
    ) -> Result<Accepted, Refusal> {
        let root = self.project_root(project)?;
        let _turn = self.held.alone();
        let git = self.git(&root);
        let found = found(&git, &root)?;
        if matches!(found, Found::Ready) {
            return Err(rejected("agents_repository_exists"));
        }
        let plan = plan(&git, &root)?;
        if plan.commit_lines() != commit_lines
            || plan.left_out_lines() != left_out
            || plan.digest() != digest
        {
            return Err(rejected("agents_repository_changed"));
        }
        let made = matches!(found, Found::None);
        if made {
            git.may_write().map_err(failed)?;
            init(&root).map_err(failed)?;
        }
        let done = commit(&git, &root, &plan);
        if done.is_err() && made {
            self.taken_back(&root);
        }
        Ok(Accepted { commit: done? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_of_any_length_fits_one_answer_and_counts_the_rest() {
        let files = || (0..70).map(|at| format!("{at}.txt")).collect();
        let plan = Plan {
            committed: files(),
            left_out: files(),
        };
        for lines in [plan.commit_lines(), plan.left_out_lines()] {
            assert_eq!(lines.len(), sdk::LIST_ITEMS_MAX);
            assert_eq!(lines.last().map(String::as_str), Some("and 7 more"));
        }
    }

    /// A first repository is written whole, and with a named pipe or a link in the place of one of
    /// its files it is refused at once, with nothing written through the link.
    #[test]
    fn a_repository_is_never_written_through_a_pipe_or_a_link() {
        use crate::plain_file::pipes::{pipe, soon};
        let base = tempfile::tempdir().expect("a folder");
        let made = |name: &str| {
            let root = base.path().join(name);
            fs::create_dir_all(root.join(".git")).expect("a folder");
            root
        };
        let begun = |root: &Path| {
            let root = root.to_owned();
            soon(move || init(&root))
        };
        let whole = made("whole");
        fs::write(whole.join(".git/config"), "[core]").expect("a file");
        assert_eq!(begun(&whole), Ok(()));
        for (name, text) in FILES {
            let held = fs::read_to_string(whole.join(".git").join(name));
            assert_eq!(held.expect("written"), text, "{name}");
        }
        let outside = base.path().join("outside");
        fs::write(&outside, "kept").expect("a file");
        for (name, _) in FILES {
            let (piped, linked) = (made(&format!("pipe-{name}")), made(&format!("link-{name}")));
            pipe(&piped.join(".git").join(name));
            std::os::unix::fs::symlink(&outside, linked.join(".git").join(name)).expect("a link");
            for root in [piped, linked] {
                assert_eq!(begun(&root), Err("agents_repository_failed"), "{root:?}");
            }
        }
        assert_eq!(fs::read_to_string(&outside).expect("kept"), "kept");
    }
}
