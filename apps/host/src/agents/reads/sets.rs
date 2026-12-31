use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use kernel_processes::exec::KEPT_BYTES_MAX;
use landing::Verb;
use landing::diff::{self, RawChange, Status};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use sdk::Refusal;

use super::super::diff::shown_whole;
use super::super::git::FAILED;
use super::super::land::subject;
use super::super::page::at_work;
use super::super::records::{Record, State};
use super::{ANSWER_WITHIN, AgentCaps, Last, READING, Reader, Reading, Want, failed};

/// The most files of a change set that are listed; a set with more is too large to list.
pub(crate) const FILES_MAX: usize = 2_000;

/// The most bytes the paths of a listed change set take together.
const PATHS_BYTES_MAX: usize = 256 * 1024;

/// The most bytes of one file whose text is given: what a run keeps of its output until it is
/// read, with room for the line git puts before it.
const TEXT_BYTES_MAX: usize = KEPT_BYTES_MAX - 1024;

/// The refusal of a file whose text git did not give whole, most often one larger than
/// [`TEXT_BYTES_MAX`].
const TEXT_UNREAD: &str = "ide_change_unread";

/// How deep a copy's folders are looked at, and how many of its entries.
const DEPTH_MAX: usize = 64;
const ENTRIES_MAX: usize = 500_000;

/// Longer than one step of the clock a system stamps a file's times with: two writes within a
/// step can leave the same times.
const CLOCK_STEP: Duration = Duration::from_millis(20);

const LINK: u32 = 0o120_000;
const PROGRAM: u32 = 0o100_755;
const SUBMODULE: u32 = 0o160_000;

/// An agent of a project whose changes are neither accepted nor removed.
#[derive(Clone, Debug)]
pub struct ChangeSet {
    pub(crate) id: String,
    pub(crate) task: String,
    /// Whether the changes wait for the owner, not set aside.
    pub(crate) open: bool,
    pub(crate) running: bool,
    /// The branch an accept puts the changes on.
    pub(crate) target: String,
    /// The commit message an accept proposes.
    pub(crate) message: String,
    /// Differs once the record says that the changes are other ones.
    pub(crate) version: String,
}

/// What a changed file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Text,
    Binary,
    Link,
    Submodule,
}

/// One file of a change set. A path that is no text has no name to ask for it by.
#[derive(Clone, Debug)]
pub struct SetFile {
    pub(crate) path: String,
    pub(crate) named: bool,
    pub(crate) old_path: Option<String>,
    pub(crate) status: &'static str,
    pub(crate) kind: FileKind,
    pub(crate) marks: Vec<&'static str>,
    /// The file before and after the change, as git names what it holds.
    pub(crate) before: Option<String>,
    pub(crate) after: Option<String>,
}

/// The files of a change set and what names them all: the tree an accept takes, or the commit
/// that keeps changes set aside. `whole` is false for a set too large to show, which lists none.
#[derive(Clone, Debug)]
pub struct SetFiles {
    pub(crate) head: String,
    pub(crate) whole: bool,
    pub(crate) files: Vec<SetFile>,
}

/// Whether a path is one an editor reads its settings from.
fn is_settings(path: &str) -> bool {
    let path = path.to_lowercase();
    path.split('/').any(|part| part == ".vscode") || path.ends_with(".code-workspace")
}

/// What an owner should know of a file beyond its lines.
fn marks(change: &RawChange<'_>, path: &str) -> Vec<&'static str> {
    let name = path.rsplit('/').next().unwrap_or_default().to_lowercase();
    let plain = |mode: u32| mode & 0o170_000 == 0o100_000;
    let (old, new) = (change.old_mode, change.new_mode);
    [
        ("program", new == PROGRAM && old != PROGRAM),
        ("mode", plain(old) && plain(new) && old != new),
        ("attributes", name == ".gitattributes"),
        ("modules", name == ".gitmodules"),
        ("settings", is_settings(path)),
    ]
    .into_iter()
    .filter_map(|(mark, holds)| holds.then_some(mark))
    .collect()
}

fn listed(change: &RawChange<'_>, binary: bool) -> SetFile {
    let path = String::from_utf8_lossy(change.path).into_owned();
    let modes = [change.old_mode, change.new_mode];
    let kind = if modes.contains(&SUBMODULE) {
        FileKind::Submodule
    } else if change.new_mode == LINK || (change.new_mode == 0 && change.old_mode == LINK) {
        FileKind::Link
    } else if binary {
        FileKind::Binary
    } else {
        FileKind::Text
    };
    let held = |mode: u32, oid: &str| (mode != 0).then(|| oid.to_owned());
    let old_path = change.old_path.map(String::from_utf8_lossy);
    SetFile {
        named: std::str::from_utf8(change.path).is_ok(),
        marks: marks(change, &path),
        old_path: old_path.map(|path| path.into_owned()),
        status: match change.status {
            Status::Added | Status::Copied(_) => "added",
            Status::Deleted => "deleted",
            Status::Renamed(_) => "renamed",
            _ => "modified",
        },
        kind,
        before: held(change.old_mode, change.old_oid),
        after: held(change.new_mode, change.new_oid),
        path,
    }
}

/// What each file of a patch changes that an editor can draw as two equal sides, or not at
/// all: `encoding` for lines that are not UTF-8, `endings` and `bom` for lines that differ
/// only in how they end or begin. Input: what git printed, whose lines are read whole.
/// Output: the marks of each file, in the patch's order.
fn unseen(out: &[u8]) -> Vec<[Option<&'static str>; 3]> {
    const BOM: &[u8] = b"\xef\xbb\xbf";
    let mut files = Vec::new();
    let mut removed = HashSet::new();
    let mut body = false;
    for line in out.split(|byte| *byte == b'\n') {
        if line.starts_with(b"diff --git ") {
            files.push([None; 3]);
            removed.clear();
            body = false;
            continue;
        }
        body |= line.starts_with(b"@@");
        let (Some((mark, text)), Some(found), true) = (line.split_first(), files.last_mut(), body)
        else {
            continue;
        };
        if !matches!(mark, b' ' | b'-' | b'+') {
            continue;
        }
        if std::str::from_utf8(text).is_err() {
            found[0] = Some("encoding");
        }
        let bare = text.strip_prefix(BOM).unwrap_or(text);
        let bom = bare.len() != text.len();
        let core = bare.strip_suffix(b"\r").unwrap_or(bare);
        let cr = core.len() != bare.len();
        if *mark == b'-' {
            removed.insert((core, bom, cr));
        } else if *mark == b'+' {
            if removed.contains(&(core, bom, !cr)) || removed.contains(&(core, !bom, !cr)) {
                found[1] = Some("endings");
            }
            if removed.contains(&(core, !bom, cr)) || removed.contains(&(core, !bom, !cr)) {
                found[2] = Some("bom");
            }
        }
    }
    files
}

/// Adds what tells every entry below an open folder from itself after a write to `told`, the
/// entries of a folder by their names. No link is followed. Inputs: the folder, how deep it is,
/// how many entries are left to look at, the digest and the latest change time met. Output:
/// none when a folder cannot be read or the bounds are passed.
fn walked(
    folder: OwnedFd,
    depth: usize,
    left: &mut usize,
    told: &mut DefaultHasher,
    changed: &mut Duration,
) -> Option<()> {
    const FOLDER: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    let mut names = Vec::new();
    for entry in Dir::read_from(&folder).ok()? {
        let name = entry.ok()?.file_name().to_owned();
        let skipped = [&b"."[..], b".."].contains(&name.to_bytes());
        if !skipped && !(depth == 0 && name.to_bytes() == b".git") {
            *left = left.checked_sub(1)?;
            names.push(name);
        }
    }
    names.sort_unstable();
    for name in names {
        let found = rustix::fs::statat(&folder, &name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        name.hash(told);
        (found.st_ino, found.st_size, found.st_mode).hash(told);
        (found.st_mtime, found.st_mtime_nsec).hash(told);
        (found.st_ctime, found.st_ctime_nsec).hash(told);
        *changed = (*changed).max(since_epoch(found.st_ctime, found.st_ctime_nsec));
        if FileType::from_raw_mode(found.st_mode) == FileType::Directory {
            let below = rustix::fs::openat(&folder, &name, FOLDER, Mode::empty()).ok()?;
            (depth < DEPTH_MAX).then_some(())?;
            walked(below, depth + 1, left, told, changed)?;
        }
    }
    told.write_u8(0);
    Some(())
}

/// A file time as the length of time since 1970, nothing for one before it.
fn since_epoch<N: TryInto<u32>>(seconds: i64, nanos: N) -> Duration {
    let seconds = u64::try_from(seconds).unwrap_or(0);
    Duration::new(seconds, nanos.try_into().unwrap_or(0))
}

/// The digest of a copy and of how its project has git read files, with the latest change time
/// in them. Inputs: the project's folder and the copy. Output: both, or none for a copy that
/// cannot be looked at whole.
fn looked_at(root: &Path, copy: &Path) -> Option<(u64, Duration)> {
    let mut told = DefaultHasher::new();
    let mut changed = Duration::ZERO;
    for name in ["config", "info/exclude", "info/attributes"] {
        let found = rustix::fs::lstat(root.join(".git").join(name)).ok();
        if let Some(at) = &found {
            changed = changed.max(since_epoch(at.st_ctime, at.st_ctime_nsec));
        }
        let found = found.map(|at| (at.st_ino, at.st_size, at.st_ctime, at.st_ctime_nsec));
        found.hash(&mut told);
    }
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let folder = rustix::fs::open(copy, folder, Mode::empty()).ok()?;
    walked(folder, 0, &mut { ENTRIES_MAX }, &mut told, &mut changed)?;
    Some((told.finish(), changed))
}

/// The digest of a copy when every change time in it was a [`CLOCK_STEP`] old as the look
/// began, so that a later write leaves another time. A younger one is waited for once, and for
/// a copy that stays younger the digest is mixed with the time of the look, so it is not met
/// again. Inputs: the project's folder, the copy and the clock. Output: the number, or none for
/// a copy that cannot be looked at whole.
fn stamped(root: &Path, copy: &Path, now: impl Fn() -> SystemTime) -> Option<u64> {
    let look = || Some((now(), looked_at(root, copy)?));
    let settled = |(began, (_, changed)): &(SystemTime, (u64, Duration))| {
        let began = began.duration_since(SystemTime::UNIX_EPOCH);
        began.is_ok_and(|began| changed.saturating_add(CLOCK_STEP) <= began)
    };
    let mut found = look()?;
    if !settled(&found) {
        std::thread::sleep(CLOCK_STEP);
        found = look()?;
    }
    if settled(&found) {
        return Some(found.1.0);
    }
    let mut once = DefaultHasher::new();
    (found.0, found.1.0).hash(&mut once);
    Some(once.finish())
}

/// A number that stays the same while no file of a copy, nor how its project has git read
/// files, is written to, and differs after any write. It starts no program. Inputs: the
/// project's folder and the copy. Output: it, or none for a copy that cannot be looked at
/// whole.
fn stamp(root: &Path, copy: &Path) -> Option<u64> {
    stamped(root, copy, SystemTime::now)
}

impl AgentCaps {
    /// The agents of a project whose changes wait for the owner or are set aside: those at work
    /// first, then the newest, in the order of the Changes page. Input: the project's id.
    pub(crate) fn change_sets(&self, project: &str) -> Result<Vec<ChangeSet>, Refusal> {
        let held = self.held.look_settled(|held| self.reap(held))?;
        let landing = Self::landing_of(&held, project).ok();
        let chosen = landing.and_then(|landing| landing.branch);
        let mut found: Vec<&Record> = held
            .records
            .all()
            .filter(|record| record.project == project && record.state != State::Accepted)
            .filter(|record| !held.making.contains(&record.id))
            .collect();
        found.sort_by(|a, b| at_work(b).cmp(&at_work(a)).then_with(|| b.id.cmp(&a.id)));
        let sets = found.into_iter().map(|record| ChangeSet {
            id: record.id.clone(),
            task: record.task.clone(),
            open: record.state != State::Discarded,
            running: record.state == State::Running,
            target: chosen.clone().unwrap_or_else(|| record.target.clone()),
            message: ui::without_hidden(&subject(&record.task)),
            version: format!(
                "{} {}",
                record.base,
                record.kept.as_deref().unwrap_or_default()
            ),
        });
        Ok(sets.collect())
    }

    /// A number that stays the same while nothing is written in an agent's copy, found without
    /// git. Input: the agent's id. Output: it, or none when that cannot be told.
    pub(crate) fn copy_stamp(&self, id: &str) -> Option<u64> {
        let record = Self::record(&self.held.look(), id).ok()?;
        stamp(&record.root, &Self::worktree(&record))
    }

    /// Reads the files of an agent's changes with git, as the diff of the Changes page does,
    /// and joins no read that began earlier. Input: the agent's id. Output: them, or the
    /// refusal.
    pub(crate) fn change_files(&self, id: &str) -> Result<SetFiles, Refusal> {
        self.unlocked_for(id)?;
        let open = self.reads.open(ANSWER_WITHIN);
        let open = open.ok_or_else(|| failed(READING))?;
        let reader = Reader {
            layout: self.layout.clone(),
            exec: Arc::clone(&self.exec),
            runs: Arc::clone(&self.runs),
            reads: Arc::clone(&self.reads),
            limits: self.git_limits,
            record: self.readable(id)?,
            last: Last::default(),
        };
        let reading = Arc::new(Reading::default());
        reader.read(open, Arc::clone(&reading));
        let found = reading.found(Want::Lines, ANSWER_WITHIN).map_err(failed)?;
        let too_large = || SetFiles {
            head: found.files.to.clone(),
            whole: false,
            files: Vec::new(),
        };
        let out = found.patch.unwrap_or(Err(FAILED)).map_err(failed)?;
        let Some(patch) = shown_whole(&out).map_err(failed)? else {
            return Ok(too_large());
        };
        let all = diff::raw(&found.files.listed).map_err(failed)?;
        let bytes: usize = all.iter().map(|change| change.path.len()).sum();
        if all.len() > FILES_MAX || bytes > PATHS_BYTES_MAX {
            return Ok(too_large());
        }
        let mut binary = HashSet::new();
        let mut hidden: HashMap<&[u8], Vec<&'static str>> = HashMap::new();
        for (file, found) in patch.files.iter().zip(unseen(&out)) {
            let Some(path) = file.new_path.as_deref().or(file.old_path.as_deref()) else {
                continue;
            };
            if file.binary {
                binary.insert(path);
            }
            hidden
                .entry(path)
                .or_default()
                .extend(found.into_iter().flatten());
        }
        let files = all.iter().map(|change| {
            let mut file = listed(change, binary.contains(change.path));
            file.marks
                .extend(hidden.get(change.path).into_iter().flatten());
            file
        });
        Ok(SetFiles {
            head: found.files.to.clone(),
            whole: true,
            files: files.collect(),
        })
    }

    /// What git keeps under an id in an agent's project. Inputs: the agent's id and the id of a
    /// file's content, from [`Self::change_files`]. Output: the bytes, or [`TEXT_UNREAD`] for
    /// what is no file's content or is over [`TEXT_BYTES_MAX`].
    pub(crate) fn change_content(&self, id: &str, content: &str) -> Result<Vec<u8>, Refusal> {
        #[cfg(test)]
        let _scope = self.scoped();
        let asked = format!("{content}\n");
        landing::object_id(asked.as_bytes()).map_err(failed)?;
        let root = Self::record(&self.held.look(), id)?.root;
        let _turn = self.reads.turn();
        let told = self
            .git(&root)
            .told(&Verb::CatFileBatch, asked.as_bytes())
            .ok();
        told.and_then(|told| blob(&told, content).map(<[u8]>::to_vec))
            .ok_or_else(|| failed(TEXT_UNREAD))
    }
}

#[cfg(test)]
impl AgentCaps {
    /// Points the hooks of a call's own thread at a row's layout while the scope lives.
    pub(crate) fn scoped(&self) -> crate::layout::LayoutScope {
        crate::layout::LayoutScope::enter(&self.layout)
    }
}

/// The one file's content in what git printed for it. Inputs: the output and the id asked for.
/// Output: the bytes, or none for another object, a missing one or one over the bound.
fn blob<'a>(told: &'a [u8], content: &str) -> Option<&'a [u8]> {
    let end = told.iter().position(|byte| *byte == b'\n')?;
    let (head, rest) = told.split_at(end);
    let head = std::str::from_utf8(head).ok()?.strip_prefix(content)?;
    let size: usize = head.strip_prefix(" blob ")?.parse().ok()?;
    (size <= TEXT_BYTES_MAX).then_some(())?;
    rest.get(1..=size)
}

#[cfg(test)]
mod tests;
