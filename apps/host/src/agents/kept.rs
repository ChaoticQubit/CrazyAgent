//! The conversation of a terminal agent between two of its runs: the harness's own
//! conversation files, copied out of the agent's home into a private folder named by the
//! agent id, and copied into the home of its next run. The agent writes these files, so only
//! the named shapes are copied, no link is followed, and the copy is bounded.

use std::fs::{self, FileTimes};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crazyagent_plugin_harnesses::launch::Account;
use kernel_storage::folder::{self, Below};
use kernel_storage::private_files;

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
    path: Vec<Vec<u8>>,
    changed: (i64, i64),
}

/// Whether a path leads to a conversation file (`whole`) or to a folder that may hold one.
fn wanted(shapes: &[&[Part]], path: &[Vec<u8>], whole: bool) -> bool {
    shapes.iter().any(|shape| {
        let long = match whole {
            true => shape.len() == path.len(),
            false => shape.len() > path.len(),
        };
        long && shape.iter().zip(path).all(|(part, name)| part.fits(name))
    })
}

/// Lists the conversation files below a folder, following no link. Output: whether every
/// entry was looked at.
fn list(
    folder: &Below,
    shapes: &[&[Part]],
    path: &mut Vec<Vec<u8>>,
    examined: &mut usize,
    found: &mut Vec<Found>,
) -> io::Result<bool> {
    let left = ENTRIES_MAX.saturating_sub(*examined);
    for (name, _) in folder.entries_up_to(left + 1)? {
        if *examined >= ENTRIES_MAX {
            return Ok(false);
        }
        *examined += 1;
        let Ok(Some(about)) = folder.look(&name) else {
            continue;
        };
        path.push(name);
        let mut all = true;
        if about.kind == folder::Kind::Folder {
            if wanted(shapes, path, false) {
                let below = inside(folder, path.last().expect("the name just put there"))?;
                all = list(&below, shapes, path, examined, found)?;
            }
        } else if about.is_own_file() && wanted(shapes, path, true) {
            found.push(Found {
                path: path.clone(),
                changed: about.written,
            });
        }
        path.pop();
        if !all {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inside(folder: &Below, name: &[u8]) -> io::Result<Below> {
    folder
        .inside(name)?
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Reads a listed file one folder at a time, so no part of its path can be a link, up to its
/// last whole line. Output: its bytes, or none when it is over `bound`.
fn read(top: &Below, path: &[Vec<u8>], bound: u64) -> io::Result<Option<Vec<u8>>> {
    let (name, folders) = path.split_last().expect("a listed file has a name");
    let mut folder = None;
    for part in folders {
        let at = folder.as_ref().unwrap_or(top);
        folder = Some(inside(at, part)?);
    }
    let at = folder.as_ref().unwrap_or(top);
    let file = at.plain(name)?.ok_or(io::ErrorKind::NotFound)?;
    if !folder::about(&file)?.is_own_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    file.take(bound + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > bound {
        return Ok(None);
    }
    let whole = bytes.iter().rposition(|byte| *byte == b'\n');
    bytes.truncate(whole.map_or(0, |end| end + 1));
    Ok(Some(bytes))
}

/// What a copy goes into: a private folder of the host's, or an agent's home.
#[derive(Clone, Copy)]
enum Place<'a> {
    Shelf(&'a Path),
    Home(&'a Path),
}

/// Writes one new private file and its private folders, with the time it last changed, which
/// the harnesses pick the latest conversation by. A file that is there is an error and stays.
fn write(into: Place<'_>, path: &Path, bytes: &[u8], changed: (i64, i64)) -> io::Result<()> {
    let (Place::Shelf(top) | Place::Home(top)) = into;
    let to = top.join(path);
    let folder = to.parent().expect("a copied file is in a folder");
    let mut file = match into {
        Place::Shelf(_) => {
            private_files::make_folder(folder)?;
            private_files::new_file(&to)?
        }
        Place::Home(home) => {
            private_files::make_folder_in_home(home, folder)?;
            private_files::new_file_in_home(home, &to)?
        }
    };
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
fn copy(from: &Path, into: Place<'_>, kind: Kind) -> io::Result<Copied> {
    let mut copied = Copied::default();
    let top = match Below::open(from) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(copied),
        top => top?,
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
        let path = folder::path_of(&file.path.join(&b'/'))?;
        write(into, &path, &bytes, file.changed)?;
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
        let copied = copy(home, Place::Shelf(&self.next.join(kind.folder())), kind)?;
        if copied.files > 0 {
            absent(fs::remove_dir_all(&self.kept))?;
            fs::rename(&self.next, &self.kept)?;
            private_files::sync_folder(&self.base)?;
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
    match copy(&from, Place::Home(home), kind) {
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
