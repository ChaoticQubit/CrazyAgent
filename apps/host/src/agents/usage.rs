use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kernel_processes::exec::{Owner, RunId, Runs};
use rusqlite::{Connection, TransactionBehavior};

use super::codex::Lines;
use crate::model_rows::record::{RunSource, record_output};
use crate::store;

/// How often a run's output is looked at for usage.
const EVERY: Duration = Duration::from_millis(500);

/// The most bytes read of one Codex rollout file.
const ROLLOUT_BYTES_MAX: u64 = 32 * 1024 * 1024;

/// The most rollout files followed for one run, and the deepest folder looked in.
const ROLLOUTS_MAX: usize = 16;
const ROLLOUT_DEPTH_MAX: usize = 4;

/// The longest run name the usage store keeps.
const RUN_NAME_BYTES_MAX: usize = 128;

/// How often a last write is tried while another writer holds the store.
const LAST_WRITES: usize = 20;

/// The marks of the lines that report usage, per harness.
const CLAUDE_MARKS: [&str; 2] = ["\"modelUsage\"", "\"rate_limit_event\""];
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
    /// The agent's home, where Codex keeps its rollout files; none for Claude Code, which
    /// reports on its output.
    pub rollouts: Option<PathBuf>,
}

/// What has been read of a run and waits to be written.
struct Tail {
    source: Source,
    from: u64,
    lines: Lines,
    /// The size each rollout file had when it was last read.
    sizes: BTreeMap<PathBuf, u64>,
    /// The usage lines not yet written, by the name the store counts them under.
    pending: BTreeMap<String, Vec<u8>>,
}

fn marked(line: &[u8], marks: &[&str]) -> bool {
    marks
        .iter()
        .any(|mark| line.windows(mark.len()).any(|part| part == mark.as_bytes()))
}

impl Tail {
    /// Reads what the run has said since the last look. Output: whether the run has ended.
    fn collect(&mut self) -> bool {
        match &self.source.rollouts {
            Some(home) => {
                let home = home.clone();
                self.collect_rollouts(&home);
                self.output().is_none_or(|(_, ended)| ended)
            }
            None => self.collect_output(),
        }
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
    /// its model is named.
    fn collect_rollouts(&mut self, home: &Path) {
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
            let Some(bytes) = rollout(&path) else {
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
    }
}

/// The rollout files under a folder with their sizes, following no link.
fn rollouts(folder: &Path, depth: usize, found: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= ROLLOUTS_MAX {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() && depth > 1 {
            rollouts(&entry.path(), depth - 1, found);
        } else if kind.is_file() && name.starts_with("rollout-") && name.ends_with(".jsonl") {
            let size = entry.metadata().map_or(0, |stat| stat.len());
            found.push((entry.path(), size));
        }
    }
}

fn rollout(path: &Path) -> Option<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(super::account_home::no_follow())
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(ROLLOUT_BYTES_MAX).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Writes the pending usage in one short transaction. Output: whether it was written.
fn write(
    db: &mut Connection,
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
        if let Err(error) = record_output(&tx, now_ms, &run, output) {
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
        let tail = Arc::new(Mutex::new(Tail {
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
                    let (ended, fresh, rollouts) = {
                        let mut tail = locked(&followed);
                        let ended = tail.collect();
                        let rollouts = tail.source.rollouts.is_some();
                        (ended, std::mem::take(&mut tail.pending), rollouts)
                    };
                    for (run, lines) in fresh {
                        if rollouts {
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
                        if db.as_mut().is_some_and(|db| write(db, source, &outbox)) {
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
        locked(&self.tail).collect();
    }

    /// Stops following and waits until what was read is written.
    pub(super) fn finish(self) {
        drop(self.stop);
        let _ = self.thread.join();
    }
}
