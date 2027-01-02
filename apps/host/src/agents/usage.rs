use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kernel_processes::exec::{Owner, RunId, Runs};
use kernel_storage::{StorageError, folder};
use rusqlite::{Connection, TransactionBehavior};

use super::codex::Lines;
use crate::model_rows::record::{RunSource, record_output, record_transcript};
use crate::store;
use transcripts::{Patience, Transcripts};

#[cfg(test)]
#[path = "usage/rollout_tests.rs"]
mod rollout_tests;
mod transcripts;

/// How often a run's output is looked at for usage.
const EVERY: Duration = Duration::from_millis(500);

/// The most bytes read of one Codex rollout file.
const ROLLOUT_BYTES_MAX: u64 = 32 * 1024 * 1024;

/// The most rollout files followed for one run, and the deepest folder looked in.
const ROLLOUTS_MAX: usize = 16;
const ROLLOUT_DEPTH_MAX: usize = 4;

/// The most bytes of Claude Code's transcripts read in one look, the most looks taken when
/// a run is over, and the most lines held while the store cannot be written.
const LOOK_BYTES: usize = 8 << 20;
const LAST_LOOKS: usize = 16;
/// How long the last look at the files of a run that another program keeps to itself is taken again,
/// and how long it is between two of them.
const LAST_WAIT: Duration = Duration::from_secs(2);
const BETWEEN: Duration = Duration::from_millis(50);
const UNWRITTEN_BYTES_MAX: usize = 32 << 20;

/// The longest run name the usage store keeps.
const RUN_NAME_BYTES_MAX: usize = 128;

/// How often a last write is tried while another writer holds the store.
const LAST_WRITES: usize = 20;

/// The marks of the lines that report usage, per harness and place.
const CLAUDE_MARKS: [&str; 2] = ["\"modelUsage\"", "\"rate_limit_event\""];
const TRANSCRIPT_MARKS: [&str; 1] = ["\"usage\""];
const CODEX_MARKS: [&str; 4] = [
    "session_meta",
    "turn_context",
    "token_usage_record",
    "token_count",
];

/// The live run whose usage is recorded, all of it the host's own.
pub(super) struct Source {
    pub state_root: PathBuf,
    pub runs: Arc<Runs>,
    pub owner: Owner,
    pub run: RunId,
    pub account: u64,
    pub project: String,
    pub agent: String,
    pub model: Option<String>,
    pub records: Records,
}

/// Where a run reports its usage.
pub(super) enum Records {
    /// On its output, as headless Claude Code does.
    Output,
    /// In the rollout files under the agent's home, as Codex does.
    Rollouts(PathBuf),
    /// In the transcripts under the agent's home, as Claude Code on a terminal does.
    Transcripts(PathBuf),
}

/// What has been read of a run and waits to be written.
struct Tail {
    source: Source,
    from: u64,
    lines: Lines,
    /// The size each rollout file had when it was last read.
    sizes: BTreeMap<PathBuf, u64>,
    transcripts: Option<Transcripts>,
    /// How many files and folders the last look left unread since another program keeps them to itself.
    unread: usize,
    /// The usage lines not yet written, by the name the store counts them under.
    pending: BTreeMap<String, Vec<u8>>,
}

fn marked(line: &[u8], marks: &[&str]) -> bool {
    marks
        .iter()
        .any(|mark| line.windows(mark.len()).any(|part| part == mark.as_bytes()))
}

impl Tail {
    /// Reads what the run has said since the last look, and everything left when `last`.
    /// Output: whether the run has ended.
    fn collect(&mut self, last: bool) -> bool {
        match &self.source.records {
            Records::Output => self.collect_output(),
            Records::Rollouts(home) => {
                let home = home.clone();
                self.read_all(last, |tail| tail.collect_rollouts(&home));
                let ended = self.output().is_none_or(|(_, ended)| ended);
                if ended && !last && self.unread > 0 {
                    self.read_all(true, |tail| tail.collect_rollouts(&home));
                }
                ended
            }
            Records::Transcripts(_) => {
                let ended = self.pass_output();
                let all = last || ended;
                self.read_all(all, |tail| tail.collect_transcripts(all));
                ended
            }
        }
    }

    /// Takes a look at the files of the run, and takes it again for [`LAST_WAIT`] while it leaves some
    /// unread, when no other look follows. What stays unread is logged, the first time and at the end.
    /// Inputs: whether this is the last look, and what takes one and says how many it left unread.
    fn read_all(&mut self, last: bool, mut look: impl FnMut(&mut Self) -> usize) {
        let began = Instant::now();
        let mut unread = look(self);
        while last && unread > 0 && began.elapsed() < LAST_WAIT {
            std::thread::sleep(BETWEEN);
            unread = look(self);
        }
        if unread > 0 && (last || self.unread == 0) {
            eprintln!(
                "agents_usage_unread {unread} files or folders another program keeps to itself"
            );
        }
        self.unread = unread;
    }

    /// Passes over the output of a run that reports elsewhere, so a quiet run costs no copy
    /// of it. Output: whether the run has ended.
    fn pass_output(&mut self) -> bool {
        let Some((read, ended)) = self.output() else {
            return true;
        };
        self.from = read.next;
        ended
    }

    /// Takes the usage lines the transcripts gained. Input: whether to go on to their end. Output: how
    /// many files and folders the last of the looks left unread.
    fn collect_transcripts(&mut self, all: bool) -> usize {
        let Some(transcripts) = &mut self.transcripts else {
            return 0;
        };
        let mut unread = 0;
        for _ in 0..if all { LAST_LOOKS } else { 1 } {
            let look = transcripts.look(LOOK_BYTES, |line| marked(line, &TRANSCRIPT_MARKS));
            if !look.lines.is_empty() {
                let pending = self.pending.entry(self.source.agent.clone()).or_default();
                pending.extend(look.lines);
            }
            unread = look.unread;
            let held: usize = self.pending.values().map(Vec::len).sum();
            if !look.more || held >= UNWRITTEN_BYTES_MAX {
                break;
            }
        }
        unread
    }

    fn output(&self) -> Option<(kernel_processes::exec::Output, bool)> {
        let source = &self.source;
        let read = source.runs.read(source.owner, source.run, self.from).ok()?;
        let ended = read.ended && read.data.is_empty();
        Some((read, ended))
    }

    fn collect_output(&mut self) -> bool {
        loop {
            let Some((read, ended)) = self.output() else {
                return true;
            };
            if read.data.is_empty() {
                return ended;
            }
            self.from = read.next;
            for line in self.lines.push(&read.data, read.dropped > 0) {
                if marked(&line, &CLAUDE_MARKS) {
                    let pending = self.pending.entry(self.source.agent.clone()).or_default();
                    pending.extend(line);
                    pending.push(b'\n');
                }
            }
        }
    }

    /// Takes the usage lines of every rollout file that grew, each file from its start, where
    /// its model is named. Output: how many of them were left unread.
    fn collect_rollouts(&mut self, home: &Path) -> usize {
        let mut patience = Patience::new();
        let mut files = Vec::new();
        rollouts(&home.join("sessions"), ROLLOUT_DEPTH_MAX, &mut files);
        for (path, size) in files {
            if self.sizes.get(&path) == Some(&size) {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let name: String = name.chars().take(RUN_NAME_BYTES_MAX).collect();
            let Some(bytes) = rollout(home, &path, &mut patience) else {
                continue;
            };
            let kept = bytes
                .split_inclusive(|byte| *byte == b'\n')
                .filter(|line| line.ends_with(b"\n") && marked(line, &CODEX_MARKS))
                .flatten()
                .copied()
                .collect();
            self.sizes.insert(path, size);
            self.pending.insert(name, kept);
        }
        patience.unread
    }
}

/// The rollout files under a folder with their sizes, following no link.
fn rollouts(folder: &Path, depth: usize, found: &mut Vec<(PathBuf, u64)>) {
    for listed in fs::read_dir(folder).into_iter().flatten().flatten() {
        if found.len() >= ROLLOUTS_MAX {
            return;
        }
        let Ok(kind) = listed.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth > 1 {
                rollouts(&listed.path(), depth - 1, found);
            }
        } else if kind.is_file() && is_rollout_name(&listed.file_name()) {
            let size = listed.metadata().map_or(0, |stat| stat.len());
            found.push((listed.path(), size));
        }
    }
}

/// The start of one listed rollout file. Inputs: the agent's home, the file and what the look may still
/// wait. Output: its bytes, or none once it is anything but a plain file reached through no link, and
/// while another program keeps it to itself.
fn rollout(home: &Path, path: &Path, patience: &mut Patience) -> Option<Vec<u8>> {
    let below = path.strip_prefix(home).ok()?;
    let file = patience.opened(|| crate::plain_file::below_now(home, below).map(Some))?;
    let mut text = Vec::new();
    let read = file.take(ROLLOUT_BYTES_MAX).read_to_end(&mut text);
    let locked = read.as_ref().err().is_some_and(folder::is_held);
    patience.unread += usize::from(locked);
    read.ok().map(|_| text)
}

fn is_rollout_name(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"rollout-") && name.ends_with(b".jsonl")
}

type Record = fn(&Connection, u64, &RunSource<'_>, &[u8]) -> Result<(), StorageError>;

/// Writes the pending usage in one short transaction. Output: whether it was written.
fn write(
    db: &mut Connection,
    record: Record,
    source: (u64, &str, Option<&str>),
    pending: &BTreeMap<String, Vec<u8>>,
) -> bool {
    let (account, project, model) = source;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        });
    let Ok(tx) = db.transaction_with_behavior(TransactionBehavior::Immediate) else {
        return false;
    };
    for (run, output) in pending {
        let run = RunSource {
            account,
            project,
            run,
            model,
        };
        if let Err(error) = record(&tx, now_ms, &run, output) {
            eprintln!("agents_{}", error.0);
            return false;
        }
    }
    tx.commit().is_ok()
}

fn locked(tail: &Mutex<Tail>) -> MutexGuard<'_, Tail> {
    tail.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Follows one run and records its usage until the run ends or this value is dropped. The
/// store is opened and written only when there is usage to record, on the follower's own
/// thread, so no call of the owner waits for the write lock.
pub(super) struct Follower {
    tail: Arc<Mutex<Tail>>,
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl Follower {
    pub(super) fn start(source: Source) -> Result<Self, &'static str> {
        let state_root = source.state_root.clone();
        let (account, project, model) =
            (source.account, source.project.clone(), source.model.clone());
        let transcripts = match &source.records {
            Records::Transcripts(home) => Some(Transcripts::new(home.clone())),
            Records::Output | Records::Rollouts(_) => None,
        };
        let replaces = matches!(source.records, Records::Rollouts(_));
        let record: Record = match source.records {
            Records::Transcripts(_) => record_transcript,
            Records::Output | Records::Rollouts(_) => record_output,
        };
        let tail = Arc::new(Mutex::new(Tail {
            transcripts,
            unread: 0,
            source,
            from: 0,
            lines: Lines::default(),
            sizes: BTreeMap::new(),
            pending: BTreeMap::new(),
        }));
        let followed = Arc::clone(&tail);
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("agent-usage".into())
            .spawn(move || {
                let mut db = None;
                let mut outbox = BTreeMap::<String, Vec<u8>>::new();
                let mut tries = 0;
                loop {
                    let closing = stopped.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout);
                    let unwritten: usize = outbox.values().map(Vec::len).sum();
                    let (ended, fresh) = {
                        let mut tail = locked(&followed);
                        let ended = unwritten < UNWRITTEN_BYTES_MAX && tail.collect(closing);
                        (ended, std::mem::take(&mut tail.pending))
                    };
                    for (run, lines) in fresh {
                        if replaces {
                            outbox.insert(run, lines);
                        } else {
                            outbox.entry(run).or_default().extend(lines);
                        }
                    }
                    if !outbox.is_empty() {
                        if db.is_none() {
                            db = store::open(&state_root).ok();
                        }
                        let source = (account, project.as_str(), model.as_deref());
                        if db
                            .as_mut()
                            .is_some_and(|db| write(db, record, source, &outbox))
                        {
                            outbox.clear();
                        }
                    }
                    if closing || ended {
                        tries += 1;
                        if outbox.is_empty() || tries >= LAST_WRITES {
                            return;
                        }
                        std::thread::sleep(EVERY / 5);
                    }
                }
            })
            .map_err(|_| "agents_thread_failed")?;
        Ok(Self { tail, stop, thread })
    }

    /// Reads what the run has said, before its output and files are taken away.
    pub(super) fn collect(&self) {
        locked(&self.tail).collect(true);
    }

    /// Stops following and waits until what was read is written.
    pub(super) fn finish(self) {
        drop(self.stop);
        let _ = self.thread.join();
    }
}
