use crate::exit_wait::{self, ExitWatch};
use crate::spawn_gate;
use std::collections::{BTreeMap, VecDeque};
use std::io::{PipeReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most runs one table holds, live and ended together.
pub const RUNS_MAX: usize = 32;

/// The most runs one owner holds in a table, live and ended together.
pub const RUNS_PER_OWNER_MAX: usize = 8;

/// The most output one run keeps: the newest bytes, in a ring.
pub const KEPT_BYTES_MAX: usize = 1024 * 1024;

/// The most a run started by [`Runs::start_apart`] keeps of its stderr: the newest bytes, in a
/// ring of its own, so that it takes no room from the output.
pub const SAID_BYTES_MAX: usize = 256 * 1024;

/// The most output one read returns.
pub const READ_BYTES_MAX: usize = 64 * 1024;

/// The most input one write takes.
pub const WRITE_BYTES_MAX: usize = 64 * 1024;

/// The most input one run holds queued for its child.
pub const INPUT_QUEUED_BYTES_MAX: usize = 64 * 1024;

/// The most output all runs of one table keep together.
const KEPT_TOTAL_BYTES_MAX: usize = 40 * 1024 * 1024;

/// The most bytes the reader takes from the output pipe, or the writer hands to the input
/// pipe, in one call.
const CHUNK_BYTES: usize = 16 * 1024;

/// How long a run's output stays open after its leader was reaped, so a descendant that
/// left the group and still holds the pipe cannot keep the run from ending.
const DRAIN_TIME: Duration = Duration::from_secs(2);

/// How long a run that is followed waits for its reader before it goes on without it.
const FOLLOW_WAIT: Duration = Duration::from_secs(5);

/// How long a run whose job is not empty is left before it is looked at again.
#[cfg(any(windows, test))]
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How far ahead one wait for the exit looks before it waits again.
const EXIT_WAIT: Duration = Duration::from_secs(3600);

const _: () = assert!(RUNS_PER_OWNER_MAX <= RUNS_MAX);
const _: () = assert!(RUNS_MAX * (KEPT_BYTES_MAX + SAID_BYTES_MAX) <= KEPT_TOTAL_BYTES_MAX);
const _: () = assert!(READ_BYTES_MAX <= KEPT_BYTES_MAX);
const _: () = assert!(WRITE_BYTES_MAX <= INPUT_QUEUED_BYTES_MAX);
const _: () = assert!(CHUNK_BYTES <= READ_BYTES_MAX);

/// A command that must run confined does not start through the launcher.
pub const NOT_CONFINED: &str = "exec_not_confined";

/// The command, its pipes, its job or one of its threads did not start.
pub const SPAWN_FAILED: &str = "exec_spawn_failed";

/// No run of this owner has this id: it never was, was stopped, was evicted or is another
/// owner's.
pub const RUN_UNKNOWN: &str = "exec_run_unknown";

/// The owner, or the table, holds its bound of runs and none of the owner's has ended.
pub const RUNS_FULL: &str = "exec_runs_full";

/// The read position lies past the end of the run's output.
pub const POSITION_INVALID: &str = "exec_position_invalid";

/// The run's process has exited, so it takes no more input.
pub const RUN_ENDED: &str = "exec_run_ended";

/// The write does not fit the room left in the run's input queue now.
pub const INPUT_FULL: &str = "exec_input_full";

/// The run's input was ended by an empty write, or its child closed it.
pub const INPUT_CLOSED: &str = "exec_input_closed";

/// The write is over `WRITE_BYTES_MAX`, so it can never fit.
pub const WRITE_TOO_LARGE: &str = "exec_write_too_large";

/// The run printed past the position a write was tied to.
pub const OUTPUT_MOVED: &str = "exec_output_moved";

/// The run is a pipe run, which has no terminal to resize.
pub const NOT_TERMINAL: &str = "exec_not_terminal";

/// A stop ran, but a run's [`Containment`] did not confirm that every process of the run had
/// ended.
pub const CLEANUP_UNCONFIRMED: &str = "exec_cleanup_unconfirmed";

/// What ends the processes of one run that its group or job cannot reach, such as one that
/// started a session of its own.
pub trait Containment: Send {
    /// Ends those processes. Output: Ok once confirmed, otherwise a cause code.
    fn end(self: Box<Self>) -> Result<(), &'static str>;

    /// What it has done by itself so far, for the log line of a run that a signal ended before
    /// its table did. Output: words that start with a space, or none.
    fn told(&mut self) -> String {
        String::new()
    }
}

/// What is known of the processes of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The run has not ended.
    Open,
    /// The run ended, and every process it started is confirmed to have ended with it.
    Whole,
    /// The run ended where nothing tells whether a process that left its group ended too, as
    /// with a command nothing contains off Windows, or its leader was not seen to end.
    Untold,
    /// The run ended, and its [`Containment`], or its job on Windows, did not confirm that every
    /// process of it did.
    Unconfirmed,
}

/// Spawns a run's command. Output: the child, not yet reaped, and what contains its
/// processes where this command and platform have it, or the spawn's error.
pub type Spawn = fn(&mut Command) -> std::io::Result<(Child, Option<Box<dyn Containment>>)>;

/// One run's id in its table: from a counter, never reused, so an id whose run is gone is
/// unknown and never names another run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(pub u64);

/// A pipe run whose stderr is no part of its output. Only [`Runs::start_apart`] makes one, so
/// what takes an `Apart` never reads a warning as a part of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Apart(RunId);

impl Apart {
    /// The run's id in its table. Output: it.
    #[must_use]
    pub fn id(self) -> RunId {
        self.0
    }
}

/// What a run wrote to its stderr: the newest [`SAID_BYTES_MAX`] bytes, and whether they are
/// all of it, from the first byte to the end of the pipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub data: Vec<u8>,
    pub whole: bool,
}

/// The caller a run belongs to, an opaque key the caller sets; every call names one, and a
/// run is seen only under its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Owner(pub u64);

/// One read of a run's output: the bytes from the position read, the position after them,
/// how many bytes before the oldest kept one the read asked for, whether the run has ended
/// and this read reached the end, the exit code, none until the exit or when the run ended
/// without one, and how the run ended, none until the exit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub data: Vec<u8>,
    pub next: u64,
    pub dropped: u64,
    pub ended: bool,
    pub exit_code: Option<i32>,
    pub ending: Option<Ending>,
}

/// How a run ended. A signal carries its number; the failures carry the system's error
/// number, 0 when it gave none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The leader exited with this code.
    Code(i32),
    /// A signal ended the leader.
    Signal(i32),
    /// The leader ended, but its exit status could not be read.
    ReapFailed(i32),
    /// The system could not be asked whether the leader exited, so the run was ended unseen.
    WatchFailed(i32),
    /// The start helper of a terminal run, not its program, ended with this code: it refused the
    /// start or ended the program. [`Runs::helper_reason`] says why.
    Helper(i32),
}

impl Ending {
    /// The ending a reap's answer tells. Input: the leader's status or the reap's error.
    /// Output: the ending.
    fn of(status: std::io::Result<std::process::ExitStatus>) -> Self {
        let status = match status {
            Ok(status) => status,
            Err(error) => return Self::ReapFailed(error.raw_os_error().unwrap_or_default()),
        };
        if let Some(code) = status.code() {
            return Self::Code(code);
        }
        #[cfg(unix)]
        if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
            return Self::Signal(signal);
        }
        unreachable!("a reaped process ended with a code or a signal")
    }

    /// The exit code. Output: it, or none for an ending without one.
    #[must_use]
    pub fn code(self) -> Option<i32> {
        match self {
            Self::Code(code) => Some(code),
            _ => None,
        }
    }
}

impl std::fmt::Display for Ending {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(code) => write!(to, "code={code}"),
            Self::Signal(signal) => write!(to, "signal={signal}"),
            Self::ReapFailed(errno) => write!(to, "reap_failed errno={errno}"),
            Self::WatchFailed(errno) => write!(to, "watch_failed errno={errno}"),
            Self::Helper(code) => write!(to, "helper code={code}"),
        }
    }
}

#[cfg(target_os = "macos")]
mod descendants;
#[cfg(target_os = "macos")]
mod lineage;
#[cfg(target_os = "macos")]
pub use lineage::followed;
#[cfg(any(windows, test))]
mod framed;
mod memory;
#[cfg(unix)]
mod pty;
mod start_by;
#[cfg(unix)]
pub use pty::TERMINAL_SHIM;

/// The most rows or columns of a terminal.
pub const SIZE_MAX: u16 = 1000;

/// A terminal size was 0 or over [`SIZE_MAX`].
pub const SIZE_INVALID: &str = "exec_size_invalid";

/// The size of a terminal in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

impl Size {
    fn checked(self) -> Result<Self, &'static str> {
        let fits = |count: u16| (1..=SIZE_MAX).contains(&count);
        (fits(self.rows) && fits(self.cols))
            .then_some(self)
            .ok_or(SIZE_INVALID)
    }
}

/// The bounded table of pipe runs one host process keeps. Every call names the owner, no
/// call holds the table across a spawn or process I/O, and dropping the table ends every
/// run's process group, or job on Windows.
#[derive(Default)]
pub struct Runs {
    table: Mutex<Table>,
    threads: Arc<AtomicUsize>,
    contain: Option<Spawn>,
}

/// The runs by id, in start order, and the next id to give.
#[derive(Default)]
struct Table {
    next: u64,
    slots: BTreeMap<RunId, Slot>,
}

/// One entry of the table: its owner and its run, none while the run is still starting.
struct Slot {
    owner: Owner,
    run: Option<Arc<Run>>,
}

/// One run's shared state: its kept output, its input queue, its process hold, whether its
/// leader was reaped and, on Unix, the wake pair roused once the run is terminal: its output
/// closed and its input gone. The pair is never drained, so a roused wake stays readable for
/// both the reader and the writer.
struct Run {
    output: Mutex<Kept>,
    drained: Condvar,
    input: Mutex<Queue>,
    queued: Condvar,
    life: Mutex<Life>,
    exited: AtomicBool,
    #[cfg(unix)]
    wake: crate::fd_wait::Wake,
    #[cfg(unix)]
    woken: crate::fd_wait::Wake,
    /// The master side of a terminal run's pty, none for a pipe run.
    #[cfg(unix)]
    terminal: Option<pty::Terminal>,
    /// Whether a start helper makes the run's terminal and takes its input as frames.
    #[cfg(any(windows, test))]
    framed: bool,
}

/// One live run thread in its table's count: added when made, before its thread starts, and
/// taken away when dropped, when the thread ends or its start fails.
struct Live(Arc<AtomicUsize>);

impl Live {
    /// Counts one more live thread. Input: the table's count. Output: the guard.
    fn counted(threads: &Arc<AtomicUsize>) -> Self {
        threads.fetch_add(1, Ordering::AcqRel);
        Self(threads.clone())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let before = self.0.fetch_sub(1, Ordering::AcqRel);
        assert!(before > 0);
    }
}

/// A run's newest output, what it said on a stderr of its own, how many pipes are still read,
/// `closed` once nothing of them is kept any more, the exit once the run has ended, and up to
/// where the reader that follows it has read, and when.
#[derive(Default)]
struct Kept {
    out: Ring,
    said: Ring,
    reading: usize,
    closed: bool,
    exit: Option<Ending>,
    followed: Option<(u64, Instant)>,
}

/// The newest bytes of one pipe, of which the first sits at absolute position `start`, and
/// whether the pipe was read to its end.
#[derive(Default)]
struct Ring {
    bytes: VecDeque<u8>,
    start: u64,
    ended: bool,
}

impl Ring {
    /// Adds bytes, dropping the oldest past a bound. Inputs: the bytes and the bound.
    fn keep(&mut self, chunk: &[u8], most: usize) {
        self.bytes.extend(chunk);
        let over = self.bytes.len().saturating_sub(most);
        self.bytes.drain(..over);
        self.start += over as u64;
        assert!(self.bytes.len() <= most);
    }

    fn held(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }
}

/// What a run's child gets to write to.
enum Streams {
    /// One pipe for its stdout and its stderr.
    One,
    /// A pipe for each of the two.
    Apart,
    /// A new terminal of a size.
    #[cfg(unix)]
    Terminal(Size),
    /// A pipe for each of the two, of a start helper that draws a terminal on its stdout.
    #[cfg(any(windows, test))]
    Framed,
}

impl Streams {
    fn framed(&self) -> bool {
        #[cfg(any(windows, test))]
        return matches!(self, Self::Framed);
        #[cfg(not(any(windows, test)))]
        false
    }
}

/// One of the pipes a run is read from.
#[derive(Clone, Copy)]
enum Pipe {
    Output,
    Said,
}

impl Pipe {
    /// The most bytes kept of it. Output: the bound.
    fn most(self) -> usize {
        match self {
            Self::Output => KEPT_BYTES_MAX,
            Self::Said => SAID_BYTES_MAX,
        }
    }
}

impl Kept {
    /// Reads the output from a position as [`Runs::read`] describes. Input: the position.
    /// Output: the bytes, or `POSITION_INVALID`.
    fn read(&self, from: u64) -> Result<Output, &'static str> {
        let ring = &self.out;
        assert!(ring.bytes.len() <= KEPT_BYTES_MAX);
        let end = ring.start + ring.bytes.len() as u64;
        if from > end {
            return Err(POSITION_INVALID);
        }
        let at = from.max(ring.start);
        let skip = usize::try_from(at - ring.start).expect("a kept offset fits a usize");
        let take = (ring.bytes.len() - skip).min(READ_BYTES_MAX);
        let data: Vec<u8> = ring.bytes.range(skip..skip + take).copied().collect();
        let next = at + take as u64;
        assert!(next <= end && data.len() <= READ_BYTES_MAX);
        Ok(Output {
            data,
            next,
            dropped: at - from,
            ended: self.exit.is_some() && next == end,
            exit_code: self.exit.and_then(Ending::code),
            ending: self.exit,
        })
    }

    /// How long the output has to wait before it takes more, since its reader has not read what
    /// would be dropped. Input: how many bytes come. Output: the longest wait, none to go on.
    fn full_for(&self, count: usize) -> Option<Duration> {
        let (seen, at) = self.followed.filter(|_| !self.closed)?;
        let over = (self.out.bytes.len() + count).saturating_sub(KEPT_BYTES_MAX);
        if over == 0 || self.out.start + over as u64 <= seen {
            return None;
        }
        FOLLOW_WAIT
            .checked_sub(at.elapsed())
            .filter(|left| !left.is_zero())
    }

    /// The ring a pipe is read into. Input: the pipe. Output: the ring.
    fn ring(&mut self, pipe: Pipe) -> &mut Ring {
        match pipe {
            Pipe::Output => &mut self.out,
            Pipe::Said => &mut self.said,
        }
    }
}

/// A run's queued input, whether an empty write ended it, whether nothing will take it any
/// more, and the newest size a framed run's helper was not told yet.
#[derive(Default)]
struct Queue {
    bytes: VecDeque<u8>,
    closing: bool,
    gone: bool,
    #[cfg(any(windows, test))]
    size: Option<Size>,
}

impl Queue {
    /// Takes what the child's input gets next. Input: whether it goes out as frames, a new size
    /// before what is typed. Output: at most one chunk or frame, or none.
    fn taken(&mut self, framed: bool) -> Option<Vec<u8>> {
        #[cfg(any(windows, test))]
        if framed && let Some(size) = self.size.take() {
            return Some(framed::sized(size));
        }
        if self.bytes.is_empty() {
            return None;
        }
        let take = self.bytes.len().min(CHUNK_BYTES);
        let chunk: Vec<u8> = self.bytes.drain(..take).collect();
        #[cfg(any(windows, test))]
        if framed {
            return Some(framed::typed(&chunk));
        }
        assert!(!framed, "only a start helper takes frames");
        Some(chunk)
    }
}

/// What ends a run's processes: the group its leader leads on Unix, the kill-on-close job
/// on Windows, whether the leader was reaped, after which nothing is signalled, whether its
/// table ended the run before its leader was seen to exit, and on macOS the leader's unique
/// id, which its descendants name as their forking parent, and since when none of its processes
/// was found when their memory was read; and what is known of them.
struct Life {
    reaped: bool,
    ended_here: bool,
    #[cfg(unix)]
    group: u32,
    #[cfg(target_os = "macos")]
    leader: Option<u64>,
    #[cfg(target_os = "macos")]
    unfound: Option<Instant>,
    #[cfg(windows)]
    tree: Option<crazyagent_win_sandbox::ProcessTree>,
    /// What [`Runs::keep_while_running`] was given.
    #[cfg(any(windows, test))]
    kept: Option<Box<dyn Send>>,
    containment: Option<Box<dyn Containment>>,
    end: End,
    #[cfg(target_os = "macos")]
    reason: String,
    #[cfg(target_os = "macos")]
    ended_first: bool,
}

impl Life {
    /// Takes back that the run ended whole, since its leader was not seen to end. Output: none.
    fn unseen(&mut self) {
        if self.end == End::Whole {
            self.end = End::Untold;
        }
    }

    /// Whether a process of the run may still run: its leader is not reaped, or its end is not
    /// confirmed. Output: the answer.
    #[cfg(any(windows, test))]
    fn may_run(&self) -> bool {
        !self.reaped || self.end == End::Unconfirmed
    }
}

/// Puts bytes on a run's input queue as [`Runs::write`] describes. Inputs: the run and the
/// bytes.
fn queue_input(run: &Run, data: &[u8]) -> Result<(), &'static str> {
    let mut queue = locked(&run.input);
    if queue.closing {
        return Err(INPUT_CLOSED);
    }
    if run.exited.load(Ordering::Acquire) {
        return Err(RUN_ENDED);
    }
    if queue.gone {
        return Err(INPUT_CLOSED);
    }
    if data.len() > WRITE_BYTES_MAX {
        return Err(WRITE_TOO_LARGE);
    }
    assert!(data.len() <= WRITE_BYTES_MAX);
    if data.is_empty() {
        queue.closing = true;
    } else {
        if INPUT_QUEUED_BYTES_MAX - queue.bytes.len() < data.len() {
            return Err(INPUT_FULL);
        }
        queue.bytes.extend(data);
    }
    assert!(queue.bytes.len() <= INPUT_QUEUED_BYTES_MAX);
    run.queued.notify_one();
    Ok(())
}

/// Locks a mutex, taking the data of one a panicking thread left. Input: the mutex.
/// Output: the guard.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Runs {
    /// A table whose runs start through `spawn`, so that ending a run also ends what `spawn`
    /// contains; [`Runs::default`] starts each command with no containment. Input: the
    /// spawn. Output: the empty table.
    #[must_use]
    pub fn contained(spawn: Spawn) -> Self {
        let mut runs = Self::default();
        runs.contain = Some(spawn);
        runs
    }

    /// Starts a pipe run for `owner`: stdin piped, stdout and stderr into one ordered
    /// output, the child leading its own group (Unix) or held in its own job (Windows).
    /// Where `required`, a program other than `launcher` is refused before any spawn.
    /// Output: the run's id, or a refusal code.
    pub fn start(
        &self,
        owner: Owner,
        command: &mut Command,
        launcher: &Path,
        required: bool,
    ) -> Result<RunId, &'static str> {
        self.start_by(self.contain, owner, command, launcher, required)
    }

    /// Starts a pipe run as [`Runs::start`] does, with the child's stderr kept apart: reads
    /// give its stdout alone, and [`Runs::said`] its stderr, which never holds the child up
    /// however much it is. Inputs and output: as `start`, the run as an [`Apart`].
    pub fn start_apart(
        &self,
        owner: Owner,
        command: &mut Command,
        launcher: &Path,
        required: bool,
    ) -> Result<Apart, &'static str> {
        assert!(launcher.is_absolute());
        if required && command.get_program() != launcher.as_os_str() {
            return Err(NOT_CONFINED);
        }
        self.started(owner, |threads| {
            launch(command, &Streams::Apart, self.contain, threads)
        })
        .map(Apart)
    }

    /// What a run has said on its stderr so far, all of it once a read says the run ended.
    /// Inputs: the owner and the run. Output: it, or `RUN_UNKNOWN`.
    pub fn said(&self, owner: Owner, run: Apart) -> Result<Said, &'static str> {
        let run = self.found(owner, run.0)?;
        let kept = locked(&run.output);
        assert!(kept.said.bytes.len() <= SAID_BYTES_MAX);
        Ok(Said {
            data: kept.said.held(),
            whole: kept.said.ended && kept.said.start == 0,
        })
    }

    /// Starts a run as [`Runs::start`] does, with a new pseudo-terminal of the given size as
    /// the child's input and output. On Unix a command that starts through `TERMINAL_SHIM` also
    /// gets it as its controlling terminal. On Windows the start helper makes it, so any command
    /// but a start through that helper is refused, and the program gets only the variables the
    /// command sets. Inputs: as `start` takes, and the size. Output: the run's id, or a refusal
    /// code.
    pub fn start_terminal(
        &self,
        owner: Owner,
        command: &mut Command,
        launcher: &Path,
        required: bool,
        size: Size,
    ) -> Result<RunId, &'static str> {
        self.start_terminal_by(self.contain, owner, command, launcher, required, size)
    }

    /// Keeps something alive until a run's processes ended, such as an open folder; it goes at
    /// once when they already have, and with the run when their end is not confirmed. Inputs: the owner, the run and what to keep. Output: none,
    /// or `RUN_UNKNOWN`.
    #[cfg(any(windows, test))]
    pub fn keep_while_running(
        &self,
        owner: Owner,
        id: RunId,
        kept: impl Send + 'static,
    ) -> Result<(), &'static str> {
        let run = self.found(owner, id)?;
        let mut life = locked(&run.life);
        if life.may_run() {
            life.kept = Some(Box::new(kept));
        }
        Ok(())
    }

    /// Why the start helper of a terminal run refused the start or ended the program. Inputs:
    /// the owner and the run. Output: the reason, none for a program that runs or ended by
    /// itself, whatever its exit code, or `RUN_UNKNOWN`, or `NOT_TERMINAL` for a run no such
    /// helper started, as every run on Unix.
    pub fn helper_reason(&self, owner: Owner, id: RunId) -> Result<Option<String>, &'static str> {
        let run = self.found(owner, id)?;
        #[cfg(any(windows, test))]
        if run.framed {
            let kept = locked(&run.output);
            return Ok(match kept.exit {
                Some(Ending::Helper(code)) => framed::reason(code, &kept.said.held()),
                _ => None,
            });
        }
        drop(run);
        Err(NOT_TERMINAL)
    }

    fn started(
        &self,
        owner: Owner,
        launch: impl FnOnce(&Arc<AtomicUsize>) -> Result<Arc<Run>, &'static str>,
    ) -> Result<RunId, &'static str> {
        let id = self.reserved(owner)?;
        let launched = launch(&self.threads);
        let mut table = locked(&self.table);
        let slot = table
            .slots
            .get_mut(&id)
            .expect("a reserved slot stays until its start fills or frees it");
        assert!(slot.owner == owner && slot.run.is_none());
        match launched {
            Ok(run) => {
                slot.run = Some(run);
                Ok(id)
            }
            Err(code) => {
                table.slots.remove(&id);
                Err(code)
            }
        }
    }

    /// Reserves a slot for `owner`, first evicting only that owner's oldest ended run when
    /// the owner or the table is at its bound. Input: the owner. Output: the new id, or
    /// `RUNS_FULL` when the owner or the table holds only live runs it may not evict.
    fn reserved(&self, owner: Owner) -> Result<RunId, &'static str> {
        let mut evicted = None;
        let mut table = locked(&self.table);
        let mine = table
            .slots
            .values()
            .filter(|slot| slot.owner == owner)
            .count();
        let live_mine = table
            .slots
            .values()
            .filter(|slot| slot.owner == owner && slot.live())
            .count();
        let live = table.slots.values().filter(|slot| slot.live()).count();
        assert!(mine <= RUNS_PER_OWNER_MAX && table.slots.len() <= RUNS_MAX);
        if live_mine >= RUNS_PER_OWNER_MAX || live >= RUNS_MAX {
            return Err(RUNS_FULL);
        }
        if mine >= RUNS_PER_OWNER_MAX || table.slots.len() >= RUNS_MAX {
            let oldest = table
                .slots
                .iter()
                .find(|(_, slot)| slot.owner == owner && !slot.live())
                .map(|(id, _)| *id)
                .ok_or(RUNS_FULL)?;
            evicted = table.slots.remove(&oldest).and_then(|slot| slot.run);
        }
        let id = RunId(table.next);
        table.next = table.next.checked_add(1).expect("run ids never run out");
        table.slots.insert(id, Slot { owner, run: None });
        assert!(table.slots.len() <= RUNS_MAX);
        drop(table);
        if let Some(run) = evicted {
            let _ = run.retired();
        }
        Ok(id)
    }

    /// The run `id` of `owner`. Inputs: the owner and the id. Output: the run, or
    /// `RUN_UNKNOWN` for an id that is not that owner's started run.
    fn found(&self, owner: Owner, id: RunId) -> Result<Arc<Run>, &'static str> {
        locked(&self.table)
            .slots
            .get(&id)
            .filter(|slot| slot.owner == owner)
            .and_then(|slot| slot.run.clone())
            .ok_or(RUN_UNKNOWN)
    }

    /// Reads a run's output from the absolute position `from`, never waiting for more. A
    /// position before the oldest kept byte reads from it and counts the gap as dropped.
    /// Inputs: the owner, the run and the position. Output: at most `READ_BYTES_MAX` bytes,
    /// or `RUN_UNKNOWN` or `POSITION_INVALID`.
    pub fn read(&self, owner: Owner, id: RunId, from: u64) -> Result<Output, &'static str> {
        let run = self.found(owner, id)?;
        let kept = locked(&run.output);
        kept.read(from)
    }

    /// Reads as [`Self::read`] does, for the one reader that shows a run to the owner: from now
    /// on nothing past `from` is dropped. A program that prints faster than it is read waits,
    /// as on any terminal, until its reader reads on or has not for [`FOLLOW_WAIT`], or the run
    /// is ended; to read the same position again is not to read on. Inputs and output: those of [`Self::read`].
    pub fn follow(&self, owner: Owner, id: RunId, from: u64) -> Result<Output, &'static str> {
        let run = self.found(owner, id)?;
        let mut kept = locked(&run.output);
        let read = kept.read(from)?;
        if kept.followed.is_some() || !run.exited.load(Ordering::Acquire) {
            let stays = |(before, _): &(u64, Instant)| from <= *before && !read.data.is_empty();
            let at = kept.followed.filter(stays).map(|(_, at)| at);
            kept.followed = Some((from, at.unwrap_or_else(Instant::now)));
        }
        drop(kept);
        run.drained.notify_all();
        Ok(read)
    }

    /// Queues bytes for a run's input; an empty write ends the input once the queue is
    /// written. Inputs: the owner, the run and the bytes. Output: none, or `RUN_UNKNOWN`,
    /// `RUN_ENDED`, `INPUT_CLOSED`, `WRITE_TOO_LARGE` or `INPUT_FULL`, which queues nothing.
    pub fn write(&self, owner: Owner, id: RunId, data: &[u8]) -> Result<(), &'static str> {
        queue_input(&*self.found(owner, id)?, data)
    }

    /// Queues bytes as [`Self::write`] does, only while the run has printed nothing past
    /// `at`, the `next` of the last read; no output is kept between that check and the
    /// queueing. Inputs: the owner, the run, the position and the bytes. Output: none,
    /// `OUTPUT_MOVED`, which queues nothing, or a code of [`Self::write`].
    pub fn write_if_unmoved(
        &self,
        owner: Owner,
        id: RunId,
        at: u64,
        data: &[u8],
    ) -> Result<(), &'static str> {
        let run = self.found(owner, id)?;
        let kept = locked(&run.output);
        if kept.out.start + kept.out.bytes.len() as u64 != at {
            return Err(OUTPUT_MOVED);
        }
        queue_input(&run, data)
    }

    /// Resizes a run's terminal, which tells its program; a pipe run has none. Inputs: the owner, the run, and the rows and columns asked for. Output:
    /// `RUN_UNKNOWN`, `NOT_TERMINAL` for a pipe run, or `SIZE_INVALID` for a size of 0 or
    /// over [`SIZE_MAX`].
    pub fn resize(
        &self,
        owner: Owner,
        id: RunId,
        rows: u16,
        cols: u16,
    ) -> Result<(), &'static str> {
        let run = self.found(owner, id)?;
        #[cfg(unix)]
        if let Some(terminal) = &run.terminal {
            return terminal.resize(Size { rows, cols });
        }
        #[cfg(any(windows, test))]
        if run.framed {
            let size = Size { rows, cols }.checked()?;
            locked(&run.input).size = Some(size);
            run.queued.notify_one();
            return Ok(());
        }
        Err(NOT_TERMINAL)
    }

    /// What is known of a run's processes, waiting while the run is being ended. Inputs: the
    /// owner and the run. Output: it, or `RUN_UNKNOWN`.
    pub fn end(&self, owner: Owner, id: RunId) -> Result<End, &'static str> {
        let run = self.found(owner, id)?;
        let end = locked(&run.life).end;
        Ok(end)
    }

    /// Ends a run as [`Self::stop`] does but keeps it in the table, so its output and its end
    /// stay readable until it is stopped. Inputs: the owner and the run. Output: what is known
    /// of its processes, never [`End::Open`], or `RUN_UNKNOWN`.
    pub fn kill(&self, owner: Owner, id: RunId) -> Result<End, &'static str> {
        Ok(self.found(owner, id)?.retired())
    }

    /// Ends a run's whole group, or job on Windows, unless it already ended, then removes
    /// it, so its id is unknown from then on. Inputs: the owner and the run. Output: none,
    /// `RUN_UNKNOWN`, or `CLEANUP_UNCONFIRMED` once it is removed.
    pub fn stop(&self, owner: Owner, id: RunId) -> Result<(), &'static str> {
        let run = {
            let mut table = locked(&self.table);
            let run = table
                .slots
                .get(&id)
                .filter(|slot| slot.owner == owner)
                .and_then(|slot| slot.run.clone())
                .ok_or(RUN_UNKNOWN)?;
            table.slots.remove(&id);
            run
        };
        match run.retired() {
            End::Unconfirmed => Err(CLEANUP_UNCONFIRMED),
            _ => Ok(()),
        }
    }

    /// Test helper: how many reader, writer and waiter threads of this table's runs are
    /// alive, so a row can show that no run thread outlives its run. Output: the count.
    #[cfg(any(test, feature = "test-support"))]
    pub fn live_threads(&self) -> usize {
        self.threads.load(Ordering::Acquire)
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        let slots = std::mem::take(&mut locked(&self.table).slots);
        for run in slots.into_values().filter_map(|slot| slot.run) {
            let _ = run.retired();
        }
    }
}

impl Slot {
    /// Whether this entry counts as live: still starting, or its leader not yet reaped.
    /// Output: true while live.
    fn live(&self) -> bool {
        self.run
            .as_ref()
            .is_none_or(|run| !run.exited.load(Ordering::Acquire))
    }
}

impl Run {
    /// Makes the run terminal once it leaves its table or fails to start: ends its group or
    /// job while the leader is not reaped, ends its input and its output, then rouses its
    /// reader and writer. Output: what is known of its processes.
    fn retired(&self) -> End {
        let end = {
            let mut life = locked(&self.life);
            life.ended_here = true;
            end_group(&mut life);
            life.end
        };
        assert_ne!(end, End::Open);
        {
            let mut queue = locked(&self.input);
            queue.gone = true;
            queue.bytes.clear();
        }
        self.queued.notify_all();
        locked(&self.output).closed = true;
        self.drained.notify_all();
        self.roused();
        end
    }

    /// Wakes the reader and the writer waiting on their pipes; called only once the run is
    /// terminal. Output: none.
    fn roused(&self) {
        assert!(self.terminal());
        #[cfg(unix)]
        self.wake.rouse();
    }

    /// Whether the run is terminal: its output closed and its input gone. Output: the
    /// answer.
    fn terminal(&self) -> bool {
        locked(&self.output).closed && locked(&self.input).gone
    }
}

/// The log words of a run whose table ended its [`Containment`] before any signal to the leader
/// was noted, so that the signal may be the containment's own.
#[cfg(target_os = "macos")]
const ENDED_FIRST: &str = " containment=ended_by_table";

/// Notes, while the leader is not reaped and its [`Containment`] is still held, which program's
/// signal ended it and what that containment had done, or [`ENDED_FIRST`]. Input: the run's process hold, whose
/// note stays empty for a leader that runs or exited by itself. Output: none.
#[cfg(target_os = "macos")]
fn noted(life: &mut Life) {
    let Some(reason) = i32::try_from(life.group)
        .ok()
        .filter(|_| life.reason.is_empty())
        .and_then(crazyagent_macos_fs::exit_reason)
    else {
        return;
    };
    let held = match life.containment.as_mut() {
        Some(held) => held.told(),
        None if life.ended_first => ENDED_FIRST.to_owned(),
        None => String::new(),
    };
    life.reason = format!(" {reason}{held}");
}

/// Ends what a run's [`Containment`] holds, once and before the sweep that would kill it,
/// recording whether that confirmed them ended. Then kills every process of the run's group, or ends its
/// job, while the leader is not reaped, so a group number is never signalled once it may
/// lead another group; on macOS it first kills the leader's descendants that left the
/// group, unless all of them are confirmed ended. A job, which no other run can be taken for, is
/// given time to empty, and one that did not is kept and looked at again each time the run is
/// ended. Input: the run's process hold. Output: none.
fn end_group(life: &mut Life) {
    #[cfg(windows)]
    let again = life.end != End::Open;
    #[cfg(target_os = "macos")]
    if life.containment.is_some() {
        life.ended_first = life.reason.is_empty();
    }
    if life.end == End::Open {
        life.end = match life.containment.take().map(Containment::end) {
            Some(Ok(())) => End::Whole,
            Some(Err(cause)) => {
                eprintln!("{CLEANUP_UNCONFIRMED} cause={cause}");
                End::Unconfirmed
            }
            None => End::Untold,
        };
    }
    #[cfg(windows)]
    job_ended(life, framed::EMPTY_WITHIN, again);
    #[cfg(unix)]
    if life.reaped {
        return;
    }
    #[cfg(target_os = "macos")]
    if life.end != End::Whole
        && let Some(leader) = life.leader
    {
        descendants::end_descendants(leader);
    }
    #[cfg(unix)]
    crate::run::signal_group(life.group, rustix::process::Signal::KILL);
}

/// Ends a run's job, when it is not known to be empty, and looks whether it is. Inputs: the run's
/// process hold, how long it may take and whether it was asked before. Output: whether no process of
/// the run is left.
#[cfg(windows)]
fn job_ended(life: &mut Life, within: Duration, again: bool) -> bool {
    let Some(tree) = life.tree.take() else {
        return true;
    };
    if !framed::emptied(|| tree.ended(), within) {
        life.end = End::Unconfirmed;
        life.tree = Some(tree);
        return false;
    }
    if again || life.end == End::Untold {
        life.end = End::Whole;
    }
    true
}

/// Asks whether a run's job is empty until it is, or until its table ends the run. Inputs: the run and
/// the question, which also ends what is left.
#[cfg(any(windows, test))]
fn until_empty(run: &Run, mut empty: impl FnMut() -> bool) {
    while !empty() {
        let (output, _) = run
            .drained
            .wait_timeout_while(locked(&run.output), LOOK_AGAIN, |output| !output.closed)
            .unwrap_or_else(PoisonError::into_inner);
        if output.closed {
            return;
        }
    }
}

/// A run's child, not yet reaped, and what contains its processes, if anything does.
type Contained = (Child, Option<Box<dyn Containment>>);

/// Spawns a run's command. Inputs: the command and what contains it. Output: the child and what
/// contains it, or the spawn's error.
fn contained(command: &mut Command, contain: Option<Spawn>) -> std::io::Result<Contained> {
    match contain {
        Some(spawn) => spawn(command),
        None => spawn_gate::spawn(command).map(|child| (child, None)),
    }
}

/// Spawns a run's command on a thread that goes on until the returned keeper drops, since Linux
/// ends a child that asked to end with its parent, as a sandboxed one does, once the thread that
/// forked it ends. Inputs: as [`contained`] takes them; the command is spent where no such thread
/// could be started. Output: what [`contained`] gives, and the keeper, to hold until the child is
/// reaped, none on other systems, where the child does not depend on the thread that forked it.
fn forked(
    command: &mut Command,
    contain: Option<Spawn>,
) -> std::io::Result<(Contained, Option<spawn_gate::Keeper>)> {
    if !cfg!(target_os = "linux") {
        return Ok((contained(command, contain)?, None));
    }
    let mut own = std::mem::replace(command, Command::new("/"));
    let start = move || {
        let spawned = contained(&mut own, contain);
        Ok((spawned, own))
    };
    let ((spawned, own), keeper) = spawn_gate::kept(start)?;
    *command = own;
    Ok((spawned?, Some(keeper)))
}

/// Spawns the command with its output pipes and input, and starts the run's readers, writer
/// and waiter threads, each counted in `threads`. Inputs: the command, whose stdio is reset
/// after the spawn so it holds no pipe end, what it writes to, what contains it and the
/// table's thread count. Output: the run,
/// `SPAWN_FAILED` with no process left behind, or `CLEANUP_UNCONFIRMED` when one may be.
fn launch(
    command: &mut Command,
    streams: &Streams,
    contain: Option<Spawn>,
    threads: &Arc<AtomicUsize>,
) -> Result<Arc<Run>, &'static str> {
    #[cfg(unix)]
    let (wake, woken) = crate::fd_wait::wake_pair().map_err(|_| SPAWN_FAILED)?;
    #[cfg(unix)]
    let pty = match streams {
        Streams::Terminal(size) => Some(pty::open(command, *size).map_err(|_| SPAWN_FAILED)?),
        _ => None,
    };
    #[cfg(unix)]
    let piped = pty.is_none();
    #[cfg(not(unix))]
    let piped = true;
    let pipe = || {
        spawn_gate::guarded(|| {
            let (reader, out) = std::io::pipe()?;
            let apart = matches!(streams, Streams::Apart) || streams.framed();
            let (said, err) = if apart {
                let (said, err) = std::io::pipe()?;
                (Some(said), err)
            } else {
                (None, out.try_clone()?)
            };
            std::io::Result::Ok((reader, out, said, err))
        })
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let (reader, said) = if piped {
        let (reader, out, said, err) = pipe().map_err(|_| SPAWN_FAILED)?;
        command.stdin(Stdio::piped()).stdout(out).stderr(err);
        (Some(reader), said)
    } else {
        (None, None)
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(crate::run::CREATE_SUSPENDED | crate::run::CREATE_NO_WINDOW);
    }
    let spawned = forked(command, contain);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let ((mut child, containment), keeper) = spawned.map_err(|_| SPAWN_FAILED)?;
    let life = Life {
        reaped: false,
        ended_here: false,
        #[cfg(unix)]
        group: child.id(),
        #[cfg(target_os = "macos")]
        leader: i32::try_from(child.id())
            .ok()
            .and_then(crazyagent_macos_fs::process_ids)
            .map(|ids| ids.unique),
        #[cfg(target_os = "macos")]
        unfound: None,
        #[cfg(windows)]
        tree: match crazyagent_win_sandbox::ProcessTree::hold(&child) {
            Ok(tree) => Some(tree),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SPAWN_FAILED);
            }
        },
        #[cfg(any(windows, test))]
        kept: None,
        containment,
        end: End::Open,
        #[cfg(target_os = "macos")]
        reason: String::new(),
        #[cfg(target_os = "macos")]
        ended_first: false,
    };
    #[cfg(unix)]
    let (reader, stdin, terminal) = match pty {
        Some(pty) => (pty.reader, pty.writer, Some(pty.terminal)),
        None => (
            reader.expect("a pipe run has its pipe"),
            child.stdin.take().expect("stdin was piped"),
            None,
        ),
    };
    #[cfg(not(unix))]
    let (reader, stdin) = (
        reader.expect("a pipe run has its pipe"),
        child.stdin.take().expect("stdin was piped"),
    );
    let run = Arc::new(Run {
        output: Mutex::new(Kept {
            reading: 1 + usize::from(said.is_some()),
            ..Kept::default()
        }),
        drained: Condvar::new(),
        input: Mutex::new(Queue::default()),
        queued: Condvar::new(),
        life: Mutex::new(life),
        exited: AtomicBool::new(false),
        #[cfg(unix)]
        wake,
        #[cfg(unix)]
        woken,
        #[cfg(unix)]
        terminal,
        #[cfg(any(windows, test))]
        framed: streams.framed(),
    });
    #[cfg(unix)]
    if exit_wait::has_exited(&child) == Ok(true) {
        let mut life = locked(&run.life);
        #[cfg(target_os = "macos")]
        noted(&mut life);
        end_group(&mut life);
        life.reaped = true;
    }
    let watch = match exit_wait::watch_new(&mut child) {
        Ok(watch) => watch,
        Err(_) => return Err(abandoned(&run, child, None)),
    };
    #[cfg(unix)]
    if nonblocking(&reader).is_err()
        || nonblocking(&stdin).is_err()
        || said.as_ref().is_some_and(|said| nonblocking(said).is_err())
    {
        return Err(abandoned(&run, child, Some(watch)));
    }
    if threads_started(&run, reader, said, stdin, threads).is_err() {
        return Err(abandoned(&run, child, Some(watch)));
    }
    let (hand, handed) = std::sync::mpsc::sync_channel::<(Child, ExitWatch)>(1);
    let waiting = run.clone();
    let live = Live::counted(threads);
    let waiter = std::thread::Builder::new()
        .name("exec-waiter".into())
        .spawn(move || {
            let (_live, _keeper) = (live, keeper);
            if let Ok((child, watch)) = handed.recv() {
                waited(&waiting, child, watch);
            }
        });
    if waiter.is_err() {
        return Err(abandoned(&run, child, Some(watch)));
    }
    hand.send((child, watch))
        .expect("the waiter thread takes its child");
    Ok(run)
}

/// Sets a pipe end the run's threads use as non-blocking, so they wait for it in poll(2)
/// with the run's wake instead of in a read or write. Input: the end. Output: none, or the
/// error.
#[cfg(unix)]
fn nonblocking(end: &impl std::os::fd::AsFd) -> rustix::io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(end)?;
    rustix::fs::fcntl_setfl(end, flags | rustix::fs::OFlags::NONBLOCK)
}

/// Ends and reaps a child whose run could not start all its threads, then retires the run so
/// a thread that did start ends. Inputs: the run, the child and its watch, if armed.
/// Output: `SPAWN_FAILED`, or `CLEANUP_UNCONFIRMED` when a process of it may still run.
fn abandoned(run: &Run, mut child: Child, watch: Option<ExitWatch>) -> &'static str {
    let mut life = locked(&run.life);
    end_group(&mut life);
    let _ = child.kill();
    let reaped = match watch {
        Some(watch) => watch.reap(&mut child),
        None => child.wait(),
    };
    if reaped.is_err() {
        life.unseen();
    }
    life.reaped = true;
    drop(life);
    run.exited.store(true, Ordering::Release);
    match run.retired() {
        End::Whole => SPAWN_FAILED,
        _ => CLEANUP_UNCONFIRMED,
    }
}

/// Waits until a pipe end is ready for `events` or the run's wake is roused, which happens
/// only once the run is terminal. Inputs: the run, the end and the events. Output: true when
/// the end is ready, false once the run is terminal or the wait failed.
#[cfg(unix)]
fn ready_or_terminal(
    run: &Run,
    end: std::os::fd::BorrowedFd<'_>,
    events: rustix::event::PollFlags,
) -> bool {
    use rustix::event::{PollFd, PollFlags};
    let mut fds = [
        PollFd::new(&end, events),
        PollFd::new(&run.woken, PollFlags::IN),
    ];
    if let Err(error) = crate::fd_wait::ready(&mut fds, None) {
        let errno = error.raw_os_error().unwrap_or_default();
        eprintln!("exec_pipe_failed errno={errno}");
        return false;
    }
    if fds[1].revents().contains(PollFlags::IN) {
        assert!(
            run.terminal(),
            "a run's wake is roused only once it is terminal"
        );
        return false;
    }
    true
}

/// Starts a reader thread for each pipe, which keeps what comes, and the writer thread, which
/// feeds the queue into stdin, each counted in `threads`. Inputs: the run, the read end of the
/// output pipe and of a stderr of its own, the child's stdin and the table's thread count.
/// Output: none, or the error starting a thread.
fn threads_started(
    run: &Arc<Run>,
    reader: PipeReader,
    said: Option<PipeReader>,
    stdin: ChildStdin,
    threads: &Arc<AtomicUsize>,
) -> std::io::Result<()> {
    let said = said.map(|said| (said, Pipe::Said));
    for (reader, pipe) in [(reader, Pipe::Output)].into_iter().chain(said) {
        let reading = run.clone();
        let live = Live::counted(threads);
        std::thread::Builder::new()
            .name("exec-reader".into())
            .spawn(move || {
                let _live = live;
                kept(&reading, reader, pipe);
            })?;
    }
    let writing = run.clone();
    let live = Live::counted(threads);
    std::thread::Builder::new()
        .name("exec-writer".into())
        .spawn(move || {
            let _live = live;
            fed(&writing, stdin);
        })?;
    Ok(())
}

/// Reads a pipe into one of the run's rings until the end or until the output is closed,
/// dropping the oldest bytes past the ring's bound, once [`Runs::follow`] lets them go. On Unix it waits for the pipe in poll(2)
/// with the run's wake, so a descendant that holds the pipe and never writes cannot keep it.
/// Inputs: the run, the pipe's read end and which pipe it is. Output: none.
fn kept(run: &Run, mut reader: PipeReader, pipe: Pipe) {
    let mut chunk = vec![0u8; CHUNK_BYTES];
    let mut ended = false;
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            #[cfg(unix)]
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                use std::os::fd::AsFd;
                if ready_or_terminal(run, reader.as_fd(), rustix::event::PollFlags::IN) {
                    continue;
                }
                break;
            }
            Err(_) => break,
        };
        let mut output = locked(&run.output);
        while let Pipe::Output = pipe
            && let Some(left) = output.full_for(count)
        {
            (output, _) = run
                .drained
                .wait_timeout(output, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if output.closed {
            break;
        }
        output.ring(pipe).keep(&chunk[..count], pipe.most());
    }
    let mut output = locked(&run.output);
    output.ring(pipe).ended = ended;
    assert!(output.reading > 0);
    output.reading -= 1;
    drop(output);
    run.drained.notify_all();
}

/// Writes the run's queued input into the child's stdin, in order and with no lock held, until
/// an empty write ended it, the child stopped taking it or the run ended. A framed run's stdin
/// outlives the empty write, since new sizes go through it too. Inputs: the run and the stdin.
/// Output: none; dropping the stdin ends the child's input.
fn fed(run: &Run, mut stdin: ChildStdin) {
    #[cfg(any(windows, test))]
    let framed = run.framed;
    #[cfg(not(any(windows, test)))]
    let framed = false;
    loop {
        let chunk = {
            let mut queue = locked(&run.input);
            loop {
                if queue.gone {
                    return;
                }
                if let Some(chunk) = queue.taken(framed) {
                    break chunk;
                }
                if queue.closing && !framed {
                    return;
                }
                queue = run
                    .queued
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        if !written(run, &mut stdin, &chunk) {
            let mut queue = locked(&run.input);
            queue.gone = true;
            queue.bytes.clear();
            return;
        }
    }
}

/// Writes one chunk into the child's stdin, in order. On Unix it waits for room in poll(2)
/// with the run's wake, so a descendant that holds the pipe and never reads cannot keep the
/// writer. Inputs: the run, the stdin and the chunk. Output: true once all of it is written,
/// false when the child stopped taking input or the run is terminal.
fn written(run: &Run, stdin: &mut ChildStdin, chunk: &[u8]) -> bool {
    let mut at = 0;
    while at < chunk.len() {
        match stdin.write(&chunk[at..]) {
            Ok(0) => return false,
            Ok(count) => at += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            #[cfg(unix)]
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                use std::os::fd::AsFd;
                if !ready_or_terminal(run, stdin.as_fd(), rustix::event::PollFlags::OUT) {
                    return false;
                }
            }
            Err(_) => return false,
        }
        assert!(at <= chunk.len());
    }
    #[cfg(not(unix))]
    let _ = run;
    true
}

/// Waits for the leader's exit, ends what is left of its group or job, reaps it, gives the
/// output `DRAIN_TIME` to reach its end, half of it at the pace of a reader that follows it,
/// then records how it ended, on Windows once its job is empty, too, so nobody reads that a run
/// ended which may have a process left, unless its table ended it. A leader someone else
/// reaped has its group left alone, since the number may name another one by now. A run that
/// ended without an exit code, and was not ended by its table, is named on stderr with its
/// process number, its age and, on macOS, the program that sent the signal and what the run's
/// own [`Containment`] had done. Inputs: the run, the child and its armed watch. Output: none.
fn waited(run: &Run, mut child: Child, mut watch: ExitWatch) {
    let began = Instant::now();
    let unseen = loop {
        match watch.exited_by(&child, Instant::now() + EXIT_WAIT) {
            Ok(true) => break None,
            Ok(false) => {}
            Err(error) => break Some(error.raw_os_error().unwrap_or_default()),
        }
    };
    let (ending, ended_here, reason) = {
        let mut life = locked(&run.life);
        #[cfg(target_os = "macos")]
        noted(&mut life);
        #[cfg(target_os = "macos")]
        let reason = std::mem::take(&mut life.reason);
        #[cfg(not(target_os = "macos"))]
        let reason = "";
        #[cfg(unix)]
        if watch.gone() {
            life.reaped = true;
        }
        end_group(&mut life);
        let reaped = Ending::of(watch.reap(&mut child));
        life.reaped = true;
        let ending = unseen.map_or(reaped, Ending::WatchFailed);
        if matches!(ending, Ending::ReapFailed(_) | Ending::WatchFailed(_)) {
            life.unseen();
        }
        (ending, life.ended_here, reason)
    };
    if ending.code().is_none() && !ended_here {
        let (pid, age) = (child.id(), began.elapsed().as_millis());
        eprintln!("exec_run_ended {ending} pid={pid} after_ms={age}{reason}");
    }
    #[cfg(windows)]
    until_empty(run, || {
        job_ended(&mut locked(&run.life), Duration::ZERO, true)
    });
    #[cfg(any(windows, test))]
    {
        let mut life = locked(&run.life);
        if !life.may_run() {
            drop(life.kept.take());
        }
    }
    run.exited.store(true, Ordering::Release);
    {
        let mut queue = locked(&run.input);
        queue.gone = true;
        queue.bytes.clear();
    }
    run.queued.notify_all();
    let mut output = locked(&run.output);
    for _ in 0..2 {
        (output, _) = run
            .drained
            .wait_timeout_while(output, DRAIN_TIME / 2, |output| output.reading > 0)
            .unwrap_or_else(PoisonError::into_inner);
        output.followed = None;
        run.drained.notify_all();
    }
    output.closed = true;
    #[cfg(any(windows, test))]
    let ending = if run.framed {
        framed::judged(ending, &output.said.held())
    } else {
        ending
    };
    output.exit = Some(ending);
    drop(output);
    run.roused();
}

#[cfg(test)]
mod tests;
