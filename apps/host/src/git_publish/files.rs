//! The project's files and git folder, read and written from the unconfined host: every
//! step goes through an open folder and follows no link.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::FAILED;
use crate::git_remote::push::branch_plain;

pub(super) const NOT_PLAIN: &str = "github_publish_not_plain_repo";
const DETACHED: &str = "github_publish_detached";
const SHALLOW: &str = "github_publish_shallow_clone";
const UNSUPPORTED: &str = "github_publish_unsupported_repository";
const GITIGNORE_INVALID: &str = "github_publish_gitignore_invalid";
const IGNORE_INVALID: &str = "github_publish_ignore_invalid";
const FILE_INVALID: &str = "github_publish_file_invalid";

pub(super) const DIR: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const NEW: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) const CONFIG_BYTES_MAX: u64 = 64 << 10;
const REFS_BYTES_MAX: u64 = 16 << 20;
const TEXT_BYTES_MAX: u64 = 1 << 20;
/// The deepest folder git keeps under `objects`.
const OBJECT_FOLDERS_MAX: u32 = 3;
/// The deepest folder looked in for what blocks git.
const WALK_FOLDERS_MAX: u32 = 128;
const LINES_BYTES_MAX: usize = 8192;
const LINES_MAX: usize = 200;
const LINE_BYTES_MAX: usize = 256;

/// The branch a new repository starts on.
pub(super) const FIRST_BRANCH: &str = "main";

pub(super) const GITIGNORE: &str = ".gitignore";
pub(super) const SECURITY: &str = "SECURITY.md";
pub(super) const DEPENDABOT: &str = ".github/dependabot.yml";
/// The only paths a publish writes.
pub(super) const WRITTEN: [&str; 3] = [GITIGNORE, SECURITY, DEPENDABOT];

const EXCLUDES: [&str; 2] = [".crazyagent/", "graphify-out/"];
const DOCS_OFF: [&str; 2] = ["/.crazyagent/", "/graphify-out/"];
const DOCS_ON: [&str; 4] = [
    "!/.crazyagent/",
    "/.crazyagent/*",
    "!/.crazyagent/context/",
    "/graphify-out/",
];
const DOCS_ON_ONLY: [&str; 3] = ["!/.crazyagent/", "/.crazyagent/*", "!/.crazyagent/context/"];
const ECOSYSTEMS: [(&str, &str); 6] = [
    ("Cargo.toml", "cargo"),
    ("package.json", "npm"),
    ("requirements.txt", "pip"),
    ("pyproject.toml", "pip"),
    ("go.mod", "gomod"),
    (".github/workflows", "github-actions"),
];
const SECURITY_POLICY: &str = "# Security Policy\n\n## Reporting a Vulnerability\n\nPlease report a vulnerability privately through GitHub's private vulnerability reporting: open this repository's Security tab and choose \"Report a vulnerability\". Please do not open a public issue for it.\n";

/// What a publish writes beside the approved lines.
pub(super) struct Choices {
    pub docs: bool,
    pub dependabot: bool,
    pub security: bool,
}

/// An open folder.
pub(super) fn folder(path: &Path) -> Result<OwnedFd, &'static str> {
    rustix::fs::open(path, DIR, Mode::empty()).map_err(|_| NOT_PLAIN)
}

/// The folder `name` inside `at`, or none when nothing is there.
pub(super) fn inside(at: BorrowedFd<'_>, name: &str) -> Result<Option<OwnedFd>, &'static str> {
    match rustix::fs::openat(at, name, DIR, Mode::empty()) {
        Ok(found) => Ok(Some(found)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(NOT_PLAIN),
    }
}

/// The folder `name` inside `at`, made when nothing is there.
pub(super) fn made(at: BorrowedFd<'_>, name: &str) -> Result<OwnedFd, &'static str> {
    let usual = Mode::from_raw_mode(0o755);
    match rustix::fs::mkdirat(at, name, usual) {
        Err(error) if error != Errno::EXIST => Err(NOT_PLAIN),
        _ => inside(at, name).and_then(|folder| folder.ok_or(NOT_PLAIN)),
    }
}

pub(super) fn exists(at: BorrowedFd<'_>, name: &str) -> bool {
    !matches!(
        rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    )
}

/// The bytes of the plain file `name` inside `at`, at most `max`, or none when nothing is
/// there; `code` for anything else.
pub(super) fn read(
    at: BorrowedFd<'_>,
    name: &str,
    max: u64,
    code: &'static str,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(file) = open_plain(at, name).map_err(|_| code)? else {
        return Ok(None);
    };
    let found = file.metadata().map_err(|_| code)?;
    if !found.is_file() || found.len() > max {
        return Err(code);
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| code)?;
    (bytes.len() as u64 <= max)
        .then_some(Some(bytes))
        .ok_or(code)
}

/// A new empty file, never one over or through an entry that is there.
pub(super) fn new_file(at: BorrowedFd<'_>, name: &str) -> Result<File, &'static str> {
    rustix::fs::openat(at, name, NEW, Mode::from_raw_mode(0o644))
        .map(File::from)
        .map_err(|_| FAILED)
}

/// The file at a name, open to read, or none when nothing is there. A link is a refusal and
/// a pipe does not block.
pub(super) fn open_plain(at: BorrowedFd<'_>, name: &str) -> Result<Option<File>, &'static str> {
    let opened = rustix::fs::openat(at, name, READ, Mode::empty()).map(File::from);
    if let Err(Errno::NOENT) = opened {
        return Ok(None);
    }
    opened.map(Some).map_err(|_| NOT_PLAIN)
}

/// Whether some folder of the project holds a pipe or device where git opens a file while it
/// lists: a `.gitignore`, or an entry of a nested `.git`. Inputs: the project's open folder
/// and what says to stop looking.
pub(super) fn blocks_git(top: BorrowedFd<'_>, stop: &dyn Fn() -> bool) -> bool {
    blocks_below(top, false, WALK_FOLDERS_MAX, stop)
}

fn blocks_below(at: BorrowedFd<'_>, in_git: bool, depth: u32, stop: &dyn Fn() -> bool) -> bool {
    let Ok(entries) = Dir::read_from(at) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        if stop() {
            return false;
        }
        let kind = match entry.file_type() {
            FileType::Unknown => rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_or(FileType::Unknown, |found| {
                    FileType::from_raw_mode(found.st_mode)
                }),
            kind => kind,
        };
        match kind {
            FileType::RegularFile | FileType::Symlink | FileType::Unknown => {}
            FileType::Directory if in_git || depth == 0 => {}
            FileType::Directory => {
                let nested = name.to_bytes().eq_ignore_ascii_case(b".git");
                if let Ok(next) = rustix::fs::openat(at, name, DIR, Mode::empty())
                    && blocks_below(next.as_fd(), nested, depth - 1, stop)
                {
                    return true;
                }
            }
            _ if in_git || name.to_bytes().eq_ignore_ascii_case(b".gitignore") => return true,
            _ => {}
        }
    }
    false
}

/// Writes a new file, never over or through an entry that is there.
pub(super) fn create(at: BorrowedFd<'_>, name: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let mut file = new_file(at, name)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    if written.is_err() {
        remove(at, name);
        return Err(FAILED);
    }
    Ok(())
}

pub(super) fn remove(at: BorrowedFd<'_>, name: &str) {
    let _ = rustix::fs::unlinkat(at, name, AtFlags::empty());
}

pub(super) fn rename(at: BorrowedFd<'_>, from: &str, to: &str) -> Result<(), &'static str> {
    rustix::fs::renameat(at, from, at, to).map_err(|_| FAILED)
}

/// Puts new bytes at `name` through a new file renamed over it.
fn replace(at: BorrowedFd<'_>, name: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let temporary = format!("{name}.publish-{}", random()?);
    create(at, &temporary, bytes)?;
    rename(at, &temporary, name).inspect_err(|_| remove(at, &temporary))
}

/// The plain file at a path of the host's own, open to read. A link is none.
pub(super) fn plain_file(path: &Path) -> Option<File> {
    let opened = rustix::fs::open(path, READ, Mode::empty()).map(File::from);
    let regular = |file: &File| file.metadata().is_ok_and(|found| found.is_file());
    opened.ok().filter(regular)
}

/// Sixteen random hex digits.
pub(super) fn random() -> Result<String, &'static str> {
    let mut drawn = [0_u8; 8];
    match getrandom::fill(&mut drawn) {
        Ok(()) => Ok(format!("{:016x}", u64::from_be_bytes(drawn))),
        Err(_) => Err(FAILED),
    }
}

/// A project's own git folder: the branch HEAD names and the commit it is at, if any.
pub(super) struct Repository {
    pub git: OwnedFd,
    pub branch: String,
    pub head: Option<String>,
}

/// Reads a project's git folder by hand, so no git opens its config. Input: the project's
/// open folder. Output: the repository, none without a `.git`, or the refusal for one a
/// publish cannot vouch for: a link or file anywhere git would write, a link anywhere under
/// `objects`, borrowed objects, a shared git folder, a history cut short, a detached HEAD or
/// another object or ref format.
pub(super) fn repository(top: BorrowedFd<'_>) -> Result<Option<Repository>, &'static str> {
    let Some(git) = inside(top, ".git")? else {
        return Ok(None);
    };
    if exists(git.as_fd(), "commondir") {
        return Err(NOT_PLAIN);
    }
    if exists(git.as_fd(), "shallow") {
        return Err(SHALLOW);
    }
    plain_objects(git.as_fd())?;
    let config = read(git.as_fd(), "config", CONFIG_BYTES_MAX, NOT_PLAIN)?.unwrap_or_default();
    let config = String::from_utf8_lossy(&config).to_ascii_lowercase();
    if config.contains("objectformat") || config.contains("refstorage") {
        return Err(UNSUPPORTED);
    }
    let head = read(git.as_fd(), "HEAD", CONFIG_BYTES_MAX, NOT_PLAIN)?.ok_or(NOT_PLAIN)?;
    let branch = String::from_utf8(head)
        .ok()
        .as_deref()
        .map(str::trim_end)
        .and_then(|head| head.strip_prefix("ref: refs/heads/"))
        .filter(|branch| branch_plain(branch))
        .ok_or(DETACHED)?
        .to_owned();
    let head = tip(git.as_fd(), &branch)?;
    Ok(Some(Repository { git, branch, head }))
}

/// Refuses a git folder whose objects are not all its own. Input: the git folder.
pub(super) fn plain_objects(git: BorrowedFd<'_>) -> Result<(), &'static str> {
    let objects = inside(git, "objects")?.ok_or(NOT_PLAIN)?;
    inside(git, "refs")?.ok_or(NOT_PLAIN)?;
    if let Some(info) = inside(objects.as_fd(), "info")?
        && (exists(info.as_fd(), "alternates") || exists(info.as_fd(), "http-alternates"))
    {
        return Err(NOT_PLAIN);
    }
    plain_below(objects.as_fd(), OBJECT_FOLDERS_MAX)
}

/// Refuses a folder that holds, at any depth, anything but folders and plain files.
fn plain_below(at: BorrowedFd<'_>, depth: u32) -> Result<(), &'static str> {
    for entry in Dir::read_from(at).map_err(|_| NOT_PLAIN)? {
        let entry = entry.map_err(|_| NOT_PLAIN)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let kind = match entry.file_type() {
            FileType::Unknown => rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW)
                .map(|found| FileType::from_raw_mode(found.st_mode))
                .map_err(|_| NOT_PLAIN)?,
            kind => kind,
        };
        match kind {
            FileType::RegularFile => {}
            FileType::Directory if depth > 0 => {
                let next =
                    rustix::fs::openat(at, name, DIR, Mode::empty()).map_err(|_| NOT_PLAIN)?;
                plain_below(next.as_fd(), depth - 1)?;
            }
            _ => return Err(NOT_PLAIN),
        }
    }
    Ok(())
}

/// Puts a pack and its index into a git folder's own store, each through a new file in the
/// open folder, the pack first, so a git that sees the index finds the pack. Inputs: the git
/// folder, the pack's name and the open pack and index. Output: done, or the refusal.
pub(super) fn keep_pack(
    git: BorrowedFd<'_>,
    name: &str,
    pack: &mut File,
    index: &mut File,
) -> Result<(), &'static str> {
    let objects = inside(git, "objects")?.ok_or(NOT_PLAIN)?;
    let packs = made(objects.as_fd(), "pack")?;
    let mode = Mode::from_raw_mode(0o444);
    for (from, end) in [(pack, "pack"), (index, "idx")] {
        let temporary = format!("tmp_{end}_{}", random()?);
        let to = rustix::fs::openat(packs.as_fd(), &temporary, NEW, mode).map_err(|_| FAILED)?;
        let mut to = File::from(to);
        std::io::copy(from, &mut to)
            .and_then(|_| to.sync_all())
            .map_err(|_| FAILED)
            .and_then(|()| rename(packs.as_fd(), &temporary, &format!("{name}.{end}")))
            .inspect_err(|_| remove(packs.as_fd(), &temporary))?;
    }
    rustix::fs::fsync(&packs).map_err(|_| FAILED)
}

pub(super) fn object_id(text: &str) -> Result<String, &'static str> {
    match text.len() {
        40 if text.bytes().all(|byte| byte.is_ascii_hexdigit()) => Ok(text.into()),
        64 => Err(UNSUPPORTED),
        _ => Err(NOT_PLAIN),
    }
}

/// The folder that holds a branch's ref and the ref's file name. Inputs: the git folder,
/// the branch and whether missing folders are made. Output: both, or none.
pub(super) fn ref_place<'b>(
    git: BorrowedFd<'_>,
    branch: &'b str,
    make: bool,
) -> Result<Option<(OwnedFd, &'b str)>, &'static str> {
    ref_below(git, &["refs", "heads"], branch, make)
}

/// As [`ref_place`], for a ref below the folders `at` names.
pub(super) fn ref_below<'b>(
    git: BorrowedFd<'_>,
    at: &[&str],
    branch: &'b str,
    make: bool,
) -> Result<Option<(OwnedFd, &'b str)>, &'static str> {
    let (folders, leaf) = match branch.rsplit_once('/') {
        Some((folders, leaf)) => (Some(folders), leaf),
        None => (None, branch),
    };
    let parts = at
        .iter()
        .copied()
        .chain(folders.into_iter().flat_map(|folders| folders.split('/')));
    let mut at = git.try_clone_to_owned().map_err(|_| FAILED)?;
    for part in parts {
        at = if make {
            made(at.as_fd(), part)?
        } else {
            match inside(at.as_fd(), part)? {
                Some(next) => next,
                None => return Ok(None),
            }
        };
    }
    Ok(Some((at, leaf)))
}

/// The commit a branch is at, from its own file or the packed list.
pub(super) fn tip(git: BorrowedFd<'_>, branch: &str) -> Result<Option<String>, &'static str> {
    reference(git, &["refs", "heads"], branch)
}

/// As [`tip`], for a ref below the folders `below` names.
pub(super) fn reference(
    git: BorrowedFd<'_>,
    below: &[&str],
    branch: &str,
) -> Result<Option<String>, &'static str> {
    if let Some((at, leaf)) = ref_below(git, below, branch, false)?
        && let Some(bytes) = read(at.as_fd(), leaf, CONFIG_BYTES_MAX, NOT_PLAIN)?
    {
        let text = String::from_utf8(bytes).map_err(|_| NOT_PLAIN)?;
        return object_id(text.trim_end()).map(Some);
    }
    let Some(packed) = read(git, "packed-refs", REFS_BYTES_MAX, NOT_PLAIN)? else {
        return Ok(None);
    };
    let name = format!("{}/{branch}", below.join("/"));
    String::from_utf8_lossy(&packed)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, reference)| *reference == name)
        .map(|(id, _)| object_id(id))
        .transpose()
}

/// Writes the empty repository `git init` would.
fn init(top: BorrowedFd<'_>) -> Result<(), &'static str> {
    let git = made(top, ".git")?;
    let objects = made(git.as_fd(), "objects")?;
    made(objects.as_fd(), "info")?;
    made(objects.as_fd(), "pack")?;
    let refs = made(git.as_fd(), "refs")?;
    made(refs.as_fd(), "heads")?;
    made(refs.as_fd(), "tags")?;
    let head = format!("ref: refs/heads/{FIRST_BRANCH}\n");
    create(git.as_fd(), "HEAD", head.as_bytes())?;
    let mut config = String::from(
        "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n",
    );
    if exists(git.as_fd(), "hEaD") {
        config.push_str("\tignorecase = true\n");
    }
    if cfg!(target_os = "macos") {
        config.push_str("\tprecomposeunicode = true\n");
    }
    create(git.as_fd(), "config", config.as_bytes())
}

/// The text of a file with each missing line added, or none when nothing is missing.
fn appended(text: &str, lines: &[&str]) -> Option<String> {
    let mut all = text.to_owned();
    for line in lines {
        if !all.lines().any(|present| present.trim_end() == *line) {
            if !all.is_empty() && !all.ends_with('\n') {
                all.push('\n');
            }
            all.push_str(line);
            all.push('\n');
        }
    }
    (all != text).then_some(all)
}

fn text(at: BorrowedFd<'_>, name: &str) -> Result<String, &'static str> {
    let bytes = read(at, name, TEXT_BYTES_MAX, GITIGNORE_INVALID)?.unwrap_or_default();
    String::from_utf8(bytes).map_err(|_| GITIGNORE_INVALID)
}

/// The project's own ignore file, empty when there is none.
pub(super) fn gitignore(top: BorrowedFd<'_>) -> Result<String, &'static str> {
    text(top, GITIGNORE)
}

/// The lines the owner approved, or the refusal for one no ignore file takes.
pub(super) fn approved(lines: &str) -> Result<Vec<&str>, &'static str> {
    let all: Vec<&str> = lines.split_terminator('\n').collect();
    let fine = lines.len() <= LINES_BYTES_MAX
        && all.len() <= LINES_MAX
        && all.iter().all(|line| {
            line.len() <= LINE_BYTES_MAX
                && !line.chars().any(char::is_control)
                && !line.ends_with(char::is_whitespace)
        });
    fine.then(|| all.into_iter().filter(|line| !line.is_empty()).collect())
        .ok_or(IGNORE_INVALID)
}

/// Whether a path of at most two parts holds a plain file or nothing, with no link on the
/// way. Output: done, or the refusal.
pub(super) fn plain(top: BorrowedFd<'_>, path: &str) -> Result<(), &'static str> {
    let (at, name) = match path.split_once('/') {
        None => (None, path),
        Some((first, rest)) => match inside(top, first)? {
            None => return Ok(()),
            at => (at, rest),
        },
    };
    let at = at.as_ref().map_or(top, |at| at.as_fd());
    match rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        Ok(found) if FileType::from_raw_mode(found.st_mode) == FileType::RegularFile => Ok(()),
        _ => Err(NOT_PLAIN),
    }
}

/// Whether the project has a GitHub workflow of its own.
pub(super) fn workflows(top: BorrowedFd<'_>) -> bool {
    let named = || {
        let github = inside(top, ".github").ok()??;
        let folder = inside(github.as_fd(), "workflows").ok()??;
        let mut entries = Dir::read_from(&folder).ok()?.flatten();
        Some(entries.any(|entry| {
            let name = entry.file_name().to_bytes();
            name.ends_with(b".yml") || name.ends_with(b".yaml")
        }))
    };
    named().unwrap_or(false)
}

/// The package ecosystems a project's own top files name, as Dependabot calls them.
pub(super) fn ecosystems(top: BorrowedFd<'_>) -> Vec<&'static str> {
    let mut found: Vec<&str> = Vec::new();
    for (marker, ecosystem) in ECOSYSTEMS {
        if present(top, marker) && !found.contains(&ecosystem) {
            found.push(ecosystem);
        }
    }
    found
}

/// Whether anything is at a path of at most two parts inside the project.
fn present(top: BorrowedFd<'_>, path: &str) -> bool {
    match path.split_once('/') {
        None => exists(top, path),
        Some((first, rest)) => inside(top, first)
            .ok()
            .flatten()
            .is_some_and(|at| exists(at.as_fd(), rest)),
    }
}

/// Whether a file of at most two parts holds exactly this text.
fn holds(top: BorrowedFd<'_>, path: &str, text: &str) -> bool {
    let bytes = match path.split_once('/') {
        None => read(top, path, CONFIG_BYTES_MAX, NOT_PLAIN),
        Some((first, rest)) => inside(top, first).and_then(|at| {
            at.map_or(Ok(None), |at| {
                read(at.as_fd(), rest, CONFIG_BYTES_MAX, NOT_PLAIN)
            })
        }),
    };
    bytes.is_ok_and(|bytes| bytes.as_deref() == Some(text.as_bytes()))
}

/// Makes the project ready: a repository, the ignore lines the owner approved and the
/// files the choices add where none of their kind exists. Inputs: the project's open folder,
/// its ignore file as it was read, the lines and the choices. Output: the paths that hold what
/// was asked for, each with its text, those an earlier call wrote included.
pub(super) fn prepare(
    top: BorrowedFd<'_>,
    existing: &str,
    lines: &str,
    choices: &Choices,
) -> Result<Vec<(&'static str, Vec<u8>)>, &'static str> {
    let approved = approved(lines)?;
    if repository(top)?.is_none() {
        init(top)?;
    }
    let repository = repository(top)?.ok_or(FAILED)?;

    let info = made(repository.git.as_fd(), "info")?;
    if let Some(all) = appended(&text(info.as_fd(), "exclude")?, &EXCLUDES) {
        replace(info.as_fd(), "exclude", all.as_bytes())?;
    }

    let docs: &[&str] = if choices.docs { &DOCS_ON } else { &DOCS_OFF };
    let kept: String = existing
        .split_inclusive('\n')
        .filter(|line| choices.docs || !DOCS_ON_ONLY.contains(&line.trim_end()))
        .collect();
    let wanted: Vec<&str> = docs.iter().copied().chain(approved).collect();
    let all = appended(&kept, &wanted).unwrap_or(kept);
    if all != existing {
        replace(top, GITIGNORE, all.as_bytes())?;
    }
    let mut written = vec![(GITIGNORE, all.into_bytes())];

    let policies = [SECURITY, ".github/SECURITY.md", "docs/SECURITY.md"];
    let policy = || (SECURITY, SECURITY_POLICY.as_bytes().to_vec());
    if choices.security && !policies.iter().any(|path| present(top, path)) {
        create(top, SECURITY, SECURITY_POLICY.as_bytes())?;
        written.push(policy());
    } else if choices.security && holds(top, SECURITY, SECURITY_POLICY) {
        written.push(policy());
    }
    let ecosystems = ecosystems(top);
    let kept = [DEPENDABOT, ".github/dependabot.yaml"];
    if choices.dependabot && !ecosystems.is_empty() {
        let mut update = String::from("version: 2\nupdates:\n");
        for ecosystem in ecosystems {
            update.push_str(&format!(
                "  - package-ecosystem: \"{ecosystem}\"\n    directory: \"/\"\n    schedule:\n      interval: \"weekly\"\n"
            ));
        }
        if !kept.iter().any(|path| present(top, path)) {
            let github = made(top, ".github").map_err(|_| FILE_INVALID)?;
            create(github.as_fd(), "dependabot.yml", update.as_bytes())?;
            written.push((DEPENDABOT, update.into_bytes()));
        } else if holds(top, DEPENDABOT, &update) {
            written.push((DEPENDABOT, update.into_bytes()));
        }
    }
    Ok(written)
}
