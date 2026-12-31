//! The conversation of a terminal agent between two of its runs: the harness's own
//! conversation files, copied out of the agent's home into a private folder named by the
//! agent id, and copied into the home of its next run. The agent writes these files, so only
//! the named shapes are copied, no link is followed, and the copy is bounded.

use std::ffi::{CStr, CString};
use std::fs::{self, DirBuilder, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crazyagent_plugin_harnesses::launch::Account;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat};

use super::AgentCaps;
use super::entries::is_agent;
use super::records::Records;

/// The folder of the kept conversations under the host's state folder.
const KEPT_FOLDER: &str = "agent-conversations";

/// The most files of one conversation, the most bytes of one file and of all of them, and
/// the most folder entries looked at.
const FILES_MAX: usize = 64;
const FILE_BYTES_MAX: u64 = 32 << 20;
const TOTAL_BYTES_MAX: u64 = 96 << 20;
const ENTRIES_MAX: usize = 4096;

/// What a Claude Code transcript that can be continued holds.
const ANSWERED: &[u8] = b"\"type\":\"assistant\"";

const UNKEPT: &str = "agents_conversation_unkept";
const LEFT_OUT: &str = "agents_conversation_left_out";
const CUT: &str = "agents_conversation_cut";
const OTHER_PROVIDER: &str = "agents_conversation_other_provider";
const UNRESTORED: &str = "agents_conversation_unrestored";

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PLAIN: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// One part of the path of a conversation file below a home.
#[derive(Clone, Copy)]
enum Part {
    Named(&'static str),
    Any,
    /// A `.jsonl` file.
    Transcript,
    /// A `rollout-*.jsonl` file.
    Rollout,
}

impl Part {
    fn fits(self, name: &[u8]) -> bool {
        match self {
            Self::Named(wanted) => name == wanted.as_bytes(),
            Self::Any => true,
            Self::Transcript => name.ends_with(b".jsonl"),
            Self::Rollout => name.starts_with(b"rollout-") && name.ends_with(b".jsonl"),
        }
    }
}

/// The files Claude Code keeps a conversation in: a session's transcript and those of its
/// sub-agents.
const CLAUDE_FILES: &[&[Part]] = &[
    &[Part::Named("projects"), Part::Any, Part::Transcript],
    &[
        Part::Named("projects"),
        Part::Any,
        Part::Any,
        Part::Named("subagents"),
        Part::Transcript,
    ],
];

/// The files Codex keeps a conversation in: its rollouts, by year, month and day.
const CODEX_FILES: &[&[Part]] = &[&[
    Part::Named("sessions"),
    Part::Any,
    Part::Any,
    Part::Any,
    Part::Rollout,
]];

/// Whose conversation it is. Codex refuses to resume one under another model provider, so
/// each provider's is kept apart.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Claude,
    /// Codex with its maker's sign-in.
    CodexOpenai,
    /// Codex with a key or an address of the owner's.
    CodexKeyed,
}

impl Kind {
    pub(super) fn of(codex: bool, account: &Account) -> Self {
        match (codex, account) {
            (false, _) => Self::Claude,
            (true, Account::Subscription) => Self::CodexOpenai,
            (true, _) => Self::CodexKeyed,
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::CodexOpenai => "codex-openai",
            Self::CodexKeyed => "codex-keyed",
        }
    }

    /// The folder of a home that all of these files are in.
    fn top(self) -> &'static str {
        match self {
            Self::Claude => "projects",
            Self::CodexOpenai | Self::CodexKeyed => "sessions",
        }
    }

    fn files(self) -> &'static [&'static [Part]] {
        match self {
            Self::Claude => CLAUDE_FILES,
            Self::CodexOpenai | Self::CodexKeyed => CODEX_FILES,
        }
    }
}

/// How a start found the agent's conversation.
pub(super) enum Restored {
    /// The home holds it: the harness is to continue.
    Resume,
    /// There is none to continue.
    Fresh,
    /// There was one and the home does not get it, for the fixed code.
    Lost(&'static str),
}

/// What one copy did.
#[derive(Default)]
struct Copied {
    files: usize,
    /// Whether a conversation file was over a bound.
    left_out: bool,
    /// Whether the harness can continue what was copied.
    resumable: bool,
}

struct Found {
    path: Vec<CString>,
    changed: (i64, i64),
}

fn plain(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && stat.st_nlink == 1
        && stat.st_uid == rustix::process::geteuid().as_raw()
}

/// Whether a path leads to a conversation file (`whole`) or to a folder that may hold one.
fn wanted(shapes: &[&[Part]], path: &[CString], whole: bool) -> bool {
    shapes.iter().any(|shape| {
        let long = match whole {
            true => shape.len() == path.len(),
            false => shape.len() > path.len(),
        };
        long && shape
            .iter()
            .zip(path)
            .all(|(part, name)| part.fits(name.to_bytes()))
    })
}

/// Lists the conversation files below a folder, following no link. Output: whether every
/// entry was looked at.
fn list(
    folder: &OwnedFd,
    shapes: &[&[Part]],
    path: &mut Vec<CString>,
    examined: &mut usize,
    found: &mut Vec<Found>,
) -> io::Result<bool> {
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name: &CStr = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        if *examined >= ENTRIES_MAX {
            return Ok(false);
        }
        *examined += 1;
        let Ok(stat) = rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) else {
            continue;
        };
        path.push(name.to_owned());
        let mut all = true;
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            if wanted(shapes, path, false) {
                let below = rustix::fs::openat(folder, name, FOLDER, Mode::empty())?;
                all = list(&below, shapes, path, examined, found)?;
            }
        } else if plain(&stat) && wanted(shapes, path, true) {
            found.push(Found {
                path: path.clone(),
                changed: (stat.st_mtime, stat.st_mtime_nsec as _),
            });
        }
        path.pop();
        if !all {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Reads a listed file one folder at a time, so no part of its path can be a link, up to its
/// last whole line. Output: its bytes, or none when it is over `bound`.
fn read(top: &OwnedFd, path: &[CString], bound: u64) -> io::Result<Option<Vec<u8>>> {
    let (name, folders) = path.split_last().expect("a listed file has a name");
    let mut folder = None;
    for part in folders {
        let at = folder.as_ref().unwrap_or(top);
        folder = Some(rustix::fs::openat(at, part, FOLDER, Mode::empty())?);
    }
    let at = folder.as_ref().unwrap_or(top);
    let file = rustix::fs::openat(at, name, PLAIN, Mode::empty())?;
    if !plain(&rustix::fs::fstat(&file)?) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    File::from(file).take(bound + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > bound {
        return Ok(None);
    }
    let whole = bytes.iter().rposition(|byte| *byte == b'\n');
    bytes.truncate(whole.map_or(0, |end| end + 1));
    Ok(Some(bytes))
}

/// Writes one new private file and its private folders, with the time it last changed, which
/// the harnesses pick the latest conversation by.
fn write(to: &Path, bytes: &[u8], changed: (i64, i64)) -> io::Result<()> {
    let folder = to.parent().expect("a copied file is in a folder");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    file.write_all(bytes)?;
    let since = Duration::new(
        u64::try_from(changed.0).unwrap_or(0),
        u32::try_from(changed.1).unwrap_or(0),
    );
    file.set_times(FileTimes::new().set_modified(UNIX_EPOCH + since))?;
    file.sync_all()
}

/// Copies the conversation files of one folder into another, the last changed first. An
/// absent source holds none.
fn copy(from: &Path, to: &Path, kind: Kind) -> io::Result<Copied> {
    let mut copied = Copied::default();
    let top = match rustix::fs::open(from, FOLDER, Mode::empty()) {
        Ok(top) => top,
        Err(rustix::io::Errno::NOENT) => return Ok(copied),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    copied.left_out = !list(&top, kind.files(), &mut Vec::new(), &mut 0, &mut found)?;
    found.sort_by_key(|file| std::cmp::Reverse(file.changed));
    let mut total = 0;
    for file in found {
        let bound = FILE_BYTES_MAX.min(TOTAL_BYTES_MAX - total);
        let room = copied.files < FILES_MAX;
        let bytes = match room {
            true => read(&top, &file.path, bound)?,
            false => None,
        };
        let Some(bytes) = bytes else {
            copied.left_out = true;
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let mut target = to.to_path_buf();
        for part in &file.path {
            target.push(std::os::unix::ffi::OsStrExt::from_bytes(part.to_bytes()) as &std::ffi::OsStr);
        }
        write(&target, &bytes, file.changed)?;
        total += bytes.len() as u64;
        copied.files += 1;
        copied.resumable |= match kind {
            Kind::Claude => {
                file.path.len() == 3 && bytes.windows(ANSWERED.len()).any(|part| part == ANSWERED)
            }
            Kind::CodexOpenai | Kind::CodexKeyed => true,
        };
    }
    Ok(copied)
}

fn absent(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The kept conversation of one agent and the folder a copy of it is built in. A start reads
/// only the first, and the second left behind means a copy was cut.
struct Shelf {
    base: PathBuf,
    kept: PathBuf,
    next: PathBuf,
}

impl Shelf {
    fn of(state_root: &Path, id: &str) -> Self {
        let host_made = |byte: u8| byte == b'-' || byte.is_ascii_alphanumeric();
        assert!(id.bytes().all(host_made), "a record id is a host-made name");
        let base = state_root.join(KEPT_FOLDER);
        Self {
            kept: base.join(id),
            next: base.join(format!("{id}.next")),
            base,
        }
    }

    /// Removes the kept conversation, then what marks it as cut.
    fn clear(&self) -> io::Result<()> {
        absent(fs::remove_dir_all(&self.kept))?;
        absent(fs::remove_dir_all(&self.next))
    }

    /// Replaces the kept conversation with that of a home. A home without one leaves it.
    fn replace(&self, home: &Path, kind: Kind) -> io::Result<Copied> {
        absent(fs::remove_dir_all(&self.next))?;
        let copied = copy(home, &self.next.join(kind.folder()), kind)?;
        if copied.files > 0 {
            absent(fs::remove_dir_all(&self.kept))?;
            fs::rename(&self.next, &self.kept)?;
            File::open(&self.base)?.sync_all()?;
        } else if copied.left_out {
            self.clear()?;
        }
        Ok(copied)
    }
}

/// Puts an agent's kept conversation into the home of a run that has not started. Inputs: the
/// host's state folder, the agent, whose conversation, and the home. Output: what the home
/// holds.
pub(super) fn restore(state_root: &Path, id: &str, kind: Kind, home: &Path) -> Restored {
    let shelf = Shelf::of(state_root, id);
    if exists(&shelf.next) {
        if shelf.clear().is_err() {
            eprintln!("agents_conversation_uncleared id={id}");
        }
        return Restored::Lost(CUT);
    }
    if !exists(&shelf.kept) {
        return Restored::Fresh;
    }
    let from = shelf.kept.join(kind.folder());
    if !exists(&from) {
        return Restored::Lost(OTHER_PROVIDER);
    }
    match copy(&from, home, kind) {
        Ok(copied) if copied.resumable => Restored::Resume,
        Ok(_) => Restored::Fresh,
        Err(error) => {
            eprintln!("{UNRESTORED} id={id} kind={:?}", error.kind());
            if absent(fs::remove_dir_all(home.join(kind.top()))).is_err() {
                eprintln!("agents_conversation_uncleared id={id}");
            }
            Restored::Lost(UNRESTORED)
        }
    }
}

/// Deletes an agent's kept conversation. Inputs: the host's state folder and the agent.
pub(super) fn forget(state_root: &Path, id: &str) {
    if let Err(error) = Shelf::of(state_root, id).clear() {
        eprintln!(
            "agents_conversation_uncleared id={id} kind={:?}",
            error.kind()
        );
    }
}

/// Deletes what is kept for agents that are seen to have no record. A folder with a name the host
/// gives no agent stays. Inputs: the host's state folder and the records.
pub(super) fn sweep(state_root: &Path, records: &Records) {
    let Ok(entries) = fs::read_dir(state_root.join(KEPT_FOLDER)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let id = name.strip_suffix(".next").unwrap_or(name);
        if is_agent(id)
            && records.is_absent(id)
            && let Err(error) = fs::remove_dir_all(entry.path())
        {
            eprintln!("agents_conversation_uncleared kind={:?}", error.kind());
        }
    }
}

impl AgentCaps {
    /// Keeps the conversation a run leaves in its home, before that home is removed, and has
    /// the caller tell the agent's record when it could not all be kept. A failure stops nothing:
    /// the next start is then a fresh one. Inputs: the agent, whose conversation it is and the home.
    /// Output: what the record is to say, none when the run left no conversation.
    pub(super) fn conversation_kept(
        &self,
        id: &str,
        kind: Kind,
        home: &Path,
    ) -> Option<Option<&'static str>> {
        let shelf = Shelf::of(self.layout.state_root(), id);
        Some(match shelf.replace(home, kind) {
            Ok(copied) if copied.left_out => Some(LEFT_OUT),
            Ok(copied) if copied.files > 0 => None,
            Ok(_) => return None,
            Err(error) => {
                eprintln!("{UNKEPT} id={id} kind={:?}", error.kind());
                if shelf.clear().is_err() {
                    eprintln!("agents_conversation_uncleared id={id}");
                }
                Some(UNKEPT)
            }
        })
    }
}

#[cfg(test)]
mod tests;
