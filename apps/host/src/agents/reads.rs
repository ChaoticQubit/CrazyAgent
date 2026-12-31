//! The reads of what agents changed. A read runs on a thread of its own and holds none of
//! the agents, so every other call is answered meanwhile. Askers of one change share it, and
//! an asker it keeps waiting is told that it goes on.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kernel_processes::exec::Runs;
use sdk::Refusal;

use super::git::{FAILED, Git, Limits, Looks, Stamp, WAIT_MAX};
use super::land::steps::Mark;
use super::records::{Record, State};
use super::{AgentCaps, failed, turn};
use crate::layout::HostLayout;
use crate::sdk_exec::ExecCaps;

/// The refusal of a read that is still going on: asking again gets what it reads.
pub(crate) const READING: &str = "agents_changes_reading";

/// How long an asker waits for a read before it is told that the read goes on.
pub(super) const ANSWER_WITHIN: Duration = Duration::from_secs(2);

/// The longest one git run of a read is waited for.
const RUN_WAIT_MAX: Duration = Duration::from_secs(10 * 60);

/// How long a read that ended is given to an asker of the other kind.
const SHARED_FOR: Duration = Duration::from_secs(2);

/// How long a read that ended is given to an asker it kept waiting.
const TOLD_FOR: Duration = Duration::from_secs(30);

/// The longest a read or a change of one agent's copy waits for the reads of others, which take
/// as long as what is in those copies has them take.
const OTHERS_WITHIN: Duration = Duration::from_secs(5);

/// The most reads that run git at once, unless one waited [`OTHERS_WITHIN`] for its turn.
const AT_ONCE_MAX: usize = 2;

/// The most ended reads kept, and the most bytes they hold, apart from the newest.
const KEPT_MAX: usize = 8;
const KEPT_BYTES_MAX: usize = 32 * 1024 * 1024;

/// The most agents the last tree of which is kept.
const SHOWN_MAX: usize = 256;

/// What an asker wants of a change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Want {
    Files,
    Lines,
}

/// The two ends of a change, the tree the owner is shown, empty once the change is closed,
/// and git's raw list of the files that differ, renames found.
pub(super) struct Files {
    pub(super) from: String,
    pub(super) to: String,
    pub(super) tree: String,
    pub(super) listed: Vec<u8>,
}

/// One change read: its files, and its patch or why there is none, unless that is still read.
pub(super) struct Found {
    pub(super) files: Arc<Files>,
    pub(super) patch: Option<Result<Arc<Vec<u8>>, &'static str>>,
}

#[derive(Default)]
struct Stage {
    files: Option<Result<Arc<Files>, &'static str>>,
    patch: Option<Result<Arc<Vec<u8>>, &'static str>>,
    /// Set as the read ends: how long an asker who wants the change as it is now gets it.
    until: Option<Instant>,
    told: bool,
    given: [bool; 2],
}

/// One read, running or ended.
#[derive(Default)]
struct Reading {
    stage: Mutex<Stage>,
    moved: Condvar,
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Reading {
    /// Whether an asker gets this read. Inputs: what is wanted and whether of the change as
    /// it is now, not as it was last read. Output: true while it runs, and once it ended for
    /// any part of what was read or for the first who asks for the whole anew.
    fn serves(&self, want: Want, anew: bool) -> bool {
        let stage = lock(&self.stage);
        let Some(until) = stage.until else {
            return true;
        };
        let lasting = matches!(&stage.files, Some(Ok(files)) if files.tree.is_empty());
        let whole = matches!((&stage.files, &stage.patch), (Some(Ok(_)), Some(Ok(_))));
        (whole && (lasting || !anew)) || (Instant::now() < until && !stage.given[want as usize])
    }

    /// Waits for what is wanted: the files alone are given as soon as they are read. Inputs:
    /// what, and how long. Output: what was read, [`READING`] past that time, or the failure
    /// of the read.
    fn found(&self, want: Want, within: Duration) -> Result<Found, &'static str> {
        let (mut stage, _) = self
            .moved
            .wait_timeout_while(lock(&self.stage), within, |stage| {
                stage.until.is_none() && (want == Want::Lines || stage.files.is_none())
            })
            .unwrap_or_else(PoisonError::into_inner);
        if stage.until.is_some() {
            stage.given[want as usize] = true;
        } else {
            stage.told = true;
            if want == Want::Lines {
                return Err(READING);
            }
        }
        Ok(Found {
            files: stage.files.clone().unwrap_or(Err(READING))?,
            patch: stage.patch.clone(),
        })
    }

    /// Ends the read. Input: its patch, or why there is none.
    fn end(&self, patch: Result<Arc<Vec<u8>>, &'static str>) {
        let mut stage = lock(&self.stage);
        if stage.until.is_some() {
            return;
        }
        stage.files.get_or_insert(Err(FAILED));
        stage.patch = Some(patch);
        let kept = if stage.told { TOLD_FOR } else { SHARED_FOR };
        stage.until = Some(Instant::now() + kept);
        self.moved.notify_all();
    }

    fn listed(&self, files: Result<Arc<Files>, &'static str>) {
        lock(&self.stage).files = Some(files);
        self.moved.notify_all();
    }

    /// What an ended read found, none when part of it failed.
    fn whole(&self) -> Option<(Arc<Files>, Arc<Vec<u8>>)> {
        let stage = lock(&self.stage);
        let files = stage.files.clone()?.ok()?;
        Some((files, stage.patch.clone()?.ok()?))
    }

    fn running(&self) -> bool {
        lock(&self.stage).until.is_none()
    }

    fn bytes(&self) -> usize {
        let stage = lock(&self.stage);
        let files = stage.files.iter().flatten().map(|files| files.listed.len());
        let patch = stage.patch.iter().flatten().map(|patch| patch.len());
        files.chain(patch).sum()
    }
}

/// Ends a read however its thread ends, so no asker waits for one that is gone.
struct Ending(Arc<Reading>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.end(Err(FAILED));
    }
}

/// How many reads are open, how many of them run git, and whether an agent's copy is being
/// changed, which no read of that copy overlaps.
#[derive(Default)]
struct Doors {
    open: usize,
    /// The agents whose copies the open reads that have said so are of.
    of: Vec<String>,
    at_git: usize,
    changing: bool,
    /// The agents whose copies are to be read no further.
    quitting: Vec<String>,
}

impl Doors {
    /// Whether no open read can be of the copy that changes. Input: its agent, none for all.
    fn pass(&self, id: Option<&str>) -> bool {
        let others = |id| self.of.len() == self.open && !self.of.iter().any(|of| of == id);
        self.open == 0 || id.is_some_and(others)
    }
}

/// The tree the owner was last shown of an agent's copy, and what the copy's own index was then.
struct Shown {
    id: String,
    tree: String,
    index: Stamp,
}

/// Every agent's last read, and what keeps reads and changes of the copies apart.
pub(super) struct Reads {
    /// The longest a read or a change of one agent's copy waits for the reads of others.
    pub(super) others_within: Duration,
    /// The last look at each copy, for the next one.
    pub(super) looks: Looks,
    kept: Mutex<VecDeque<(String, Arc<Reading>)>>,
    shown: Mutex<VecDeque<Shown>>,
    doors: Mutex<Doors>,
    freed: Condvar,
}

impl Default for Reads {
    fn default() -> Self {
        Self {
            others_within: OTHERS_WITHIN,
            looks: Looks::default(),
            kept: Mutex::default(),
            shown: Mutex::default(),
            doors: Mutex::default(),
            freed: Condvar::new(),
        }
    }
}

/// A read's leave to look at the copies, held until it ends, and the agent whose copy it is of
/// once it has said so.
struct Open(Arc<Reads>, Option<String>);

impl Open {
    fn is_of(&mut self, id: &str) {
        assert!(self.1.is_none(), "a read is of one copy");
        self.1 = Some(id.to_owned());
        self.0.leave(|doors| doors.of.push(id.to_owned()));
    }
}

/// One of the turns to run git.
pub(super) struct Turn<'a>(&'a Reads);

/// Holds every agent's copy still for one change of it.
pub(super) struct Changing<'a> {
    reads: &'a Reads,
    id: Option<String>,
    _mark: Mark,
}

/// Has the reads of one agent's changes end.
struct Quitting<'a>(&'a Reads, String);

impl Drop for Quitting<'_> {
    fn drop(&mut self) {
        let mut doors = lock(&self.0.doors);
        if let Some(at) = doors.quitting.iter().position(|quit| *quit == self.1) {
            doors.quitting.swap_remove(at);
        }
    }
}

impl Reads {
    fn leave(&self, change: impl FnOnce(&mut Doors)) {
        change(&mut lock(&self.doors));
        self.freed.notify_all();
    }

    fn open(self: &Arc<Self>, within: Duration) -> Option<Open> {
        let (mut doors, _) = self
            .freed
            .wait_timeout_while(lock(&self.doors), within, |doors| doors.changing)
            .unwrap_or_else(PoisonError::into_inner);
        if doors.changing {
            return None;
        }
        doors.open += 1;
        Some(Open(Arc::clone(self), None))
    }

    /// Waits for one of the [`AT_ONCE_MAX`] turns, at most `others_within`. Output: the turn,
    /// given back on drop.
    pub(super) fn turn(&self) -> Turn<'_> {
        let (mut doors, _) = self
            .freed
            .wait_timeout_while(lock(&self.doors), self.others_within, |doors| {
                doors.at_git >= AT_ONCE_MAX
            })
            .unwrap_or_else(PoisonError::into_inner);
        doors.at_git += 1;
        Turn(self)
    }

    /// Holds the copies still once no read looks at the one that changes. The reads of others are
    /// waited for at most `others_within`. A read that has not said whose copy it is of counts as
    /// one of this. Input: the agent whose copy changes, or none for all of them. Output: the
    /// hold, after which that agent is read anew, or none while a read of the copy goes on.
    fn tried(&self, id: Option<&str>) -> Option<Changing<'_>> {
        let mut doors = self
            .freed
            .wait_while(lock(&self.doors), |doors| doors.changing)
            .unwrap_or_else(PoisonError::into_inner);
        doors.changing = true;
        (doors, _) = self
            .freed
            .wait_timeout_while(doors, self.others_within, |doors| doors.open > 0)
            .unwrap_or_else(PoisonError::into_inner);
        if doors.pass(id) {
            return Some(Changing {
                reads: self,
                id: id.map(str::to_owned),
                _mark: Mark::new(),
            });
        }
        doors.changing = false;
        self.freed.notify_all();
        None
    }

    /// Waits until no open read can be of an agent's copy. Output: whether none is by then.
    fn passed(&self, id: &str, until: Instant) -> bool {
        let left = until.saturating_duration_since(Instant::now());
        let (doors, _) = self
            .freed
            .wait_timeout_while(lock(&self.doors), left, |doors| !doors.pass(Some(id)))
            .unwrap_or_else(PoisonError::into_inner);
        doors.pass(Some(id))
    }

    /// Waits until no read looks at the copy that changes and lets none start. Only the call that
    /// has the turn asks. Input: the agent whose copy changes, or none for all of them. Output:
    /// the hold, or [`READING`] when a read of the copy has not ended within [`WAIT_MAX`], or any
    /// read for all of them within `others_within`.
    pub(super) fn changing(&self, id: Option<&str>) -> Result<Changing<'_>, Refusal> {
        let until = Instant::now() + WAIT_MAX;
        loop {
            if let Some(changing) = self.tried(id) {
                return Ok(changing);
            }
            if !id.is_some_and(|id| self.passed(id, until)) {
                return Err(failed(READING));
            }
        }
    }

    /// Ends every read of an agent's changes that goes on while the answer is kept.
    fn quitting(&self, id: &str) -> Quitting<'_> {
        lock(&self.doors).quitting.push(id.to_owned());
        Quitting(self, id.to_owned())
    }

    /// Whether no open read can be of an agent's copy.
    pub(super) fn none_of(&self, id: &str) -> bool {
        lock(&self.doors).pass(Some(id))
    }

    fn quits(&self, id: &str) -> bool {
        lock(&self.doors).quitting.iter().any(|quit| quit == id)
    }

    /// The read an asker shares, or a new one it is to start. Inputs: the agent, what is
    /// wanted and whether anew. Output: the read and, for a new one, what the last one found.
    fn shared(&self, id: &str, want: Want, anew: bool) -> (Arc<Reading>, Option<Last>) {
        let mut kept = lock(&self.kept);
        let mut last = Last::default();
        if let Some(at) = kept.iter().position(|(of, _)| of == id) {
            if kept[at].1.serves(want, anew) {
                return (Arc::clone(&kept[at].1), None);
            }
            last.0 = kept.remove(at).and_then(|(_, reading)| reading.whole());
        }
        let reading = Arc::new(Reading::default());
        kept.push_back((id.to_owned(), Arc::clone(&reading)));
        (reading, Some(last))
    }

    /// Keeps the tree a read of an agent's copy gave. Inputs: the agent, the tree and what the copy's
    /// own index was.
    fn shows(&self, id: &str, tree: &str, index: Stamp) {
        let mut shown = lock(&self.shown);
        shown.retain(|shown| shown.id != id);
        if shown.len() == SHOWN_MAX {
            shown.pop_front();
        }
        shown.push_back(Shown {
            id: id.to_owned(),
            tree: tree.to_owned(),
            index,
        });
    }

    /// The tree the owner was last shown of an agent's copy, none when the agent staged something
    /// since. Inputs: the agent and what the copy's own index is.
    pub(super) fn last_shown(&self, id: &str, index: Stamp) -> Option<String> {
        let shown = lock(&self.shown);
        let shown = shown.iter().find(|shown| shown.id == id)?;
        (shown.index == index).then(|| shown.tree.clone())
    }

    /// Drops the oldest ended reads over the bounds, never the newest.
    fn trimmed(&self) {
        let mut kept = lock(&self.kept);
        loop {
            let ended = kept.iter().filter(|(_, reading)| !reading.running());
            let (count, bytes) = ended.fold((0, 0), |(count, bytes), (_, reading)| {
                (count + 1, bytes + reading.bytes())
            });
            if count <= 1 || (count <= KEPT_MAX && bytes <= KEPT_BYTES_MAX) {
                return;
            }
            let oldest = kept.iter().position(|(_, reading)| !reading.running());
            kept.remove(oldest.expect("an ended read is kept"));
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let of = self.1.take();
        self.0.leave(|doors| {
            doors.open -= 1;
            if let Some(at) = of.and_then(|id| doors.of.iter().position(|of| *of == id)) {
                doors.of.swap_remove(at);
            }
        });
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.leave(|doors| doors.at_git -= 1);
    }
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            lock(&self.reads.kept).retain(|(of, _)| of != id);
        }
        self.reads.leave(|doors| doors.changing = false);
    }
}

/// What the read before found, to be found again when the files are still the same.
#[derive(Default)]
struct Last(Option<(Arc<Files>, Arc<Vec<u8>>)>);

/// What a read's thread works with.
struct Reader {
    layout: HostLayout,
    exec: Arc<ExecCaps>,
    runs: Arc<Runs>,
    reads: Arc<Reads>,
    limits: Limits,
    record: Record,
    last: Last,
}

impl Reader {
    fn read(self, mut open: Open, reading: Arc<Reading>) {
        #[cfg(test)]
        let _scope = crate::layout::LayoutScope::enter(&self.layout);
        let ending = Ending(reading);
        open.is_of(&self.record.id);
        let turn = self.reads.turn();
        let quit = || self.reads.quits(&self.record.id);
        let mut git = Git::new(
            &self.layout,
            &self.exec,
            &self.runs,
            &self.record.root,
            RUN_WAIT_MAX,
        );
        git.limits = self.limits;
        git.looks = Some(&self.reads.looks);
        git.quit = Some(&quit);
        let files = self.files(&git);
        let files = files.map_err(|code| if quit() { READING } else { code });
        ending.0.listed(files.clone());
        let patch = files.and_then(|files| match &self.last.0 {
            Some((same, patch)) if Arc::ptr_eq(same, &files) => Ok(Arc::clone(patch)),
            _ => git.patch(&files.from, &files.to).map(Arc::new),
        });
        drop((turn, open));
        ending.0.end(patch);
        self.reads.trimmed();
    }

    /// The files of the change as they are now, or as they were when it was closed.
    fn files(&self, git: &Git<'_>) -> Result<Arc<Files>, &'static str> {
        let record = &self.record;
        let (from, to, tree) = match (&record.accepted, &record.kept) {
            (Some((old, new)), _) => (old.clone(), new.clone(), String::new()),
            (None, Some(kept)) => (record.base.clone(), kept.clone(), String::new()),
            (None, None) => {
                let tree = AgentCaps::staged_copy(git, record)?;
                if let Some(index) = git.index_stamp() {
                    self.reads.shows(&record.id, &tree, index);
                }
                (record.base.clone(), tree.clone(), tree)
            }
        };
        if let Some((last, _)) = &self.last.0
            && (&last.from, &last.to, &last.tree) == (&from, &to, &tree)
        {
            return Ok(Arc::clone(last));
        }
        let listed = git.changed(&from, &to, true)?;
        Ok(Arc::new(Files {
            from,
            to,
            tree,
            listed,
        }))
    }
}

impl AgentCaps {
    /// The turn to change an agent's copy, once no read looks at it. While a read of it goes on
    /// the turn is given up, and while the turn is waited for every copy may be read. Input: the
    /// agent. Output: the turn and the hold on the copies, or [`READING`] when a read of the copy
    /// has not ended within [`WAIT_MAX`].
    pub(super) fn change_of(&self, id: &str) -> Result<(turn::Turn<'_>, Changing<'_>), Refusal> {
        self.not_starting(id)?;
        let mut until = None;
        loop {
            let mut held = self.held();
            if let Some(still) = held.apart(|| self.reads.tried(Some(id))) {
                return Ok((held, still));
            }
            drop(held);
            let until = *until.get_or_insert_with(|| Instant::now() + WAIT_MAX);
            if !self.reads.passed(id, until) {
                return Err(failed(READING));
            }
        }
    }

    /// [`AgentCaps::change_of`] for a decision on an agent's changes, which ends a read of them
    /// that goes on when the owner was shown none. Inputs: the agent and the tree of what was
    /// shown.
    pub(super) fn decision_on(
        &self,
        id: &str,
        shown: &str,
    ) -> Result<(turn::Turn<'_>, Changing<'_>), Refusal> {
        let _quitting = shown.is_empty().then(|| self.reads.quitting(id));
        self.change_of(id)
    }

    /// The record of an agent whose copy may be read, asked with the leave to look at the copies.
    /// Refused with [`READING`] while the copy of an open agent is decided on, or that of a closed
    /// one that is opened again. Of any other closed agent the copy is not read.
    fn readable(&self, id: &str) -> Result<Record, Refusal> {
        let held = self.held.look();
        let record = Self::record(&held, id)?;
        let closed = matches!(record.state, State::Accepted | State::Discarded);
        if (!closed || held.reopens) && held.deciding.as_deref() == Some(id) {
            return Err(failed(READING));
        }
        Ok(record)
    }

    /// What an agent changed since its base, uncommitted files included. Inputs: the agent,
    /// what is wanted, and whether of the files as they are now or as they were last read.
    /// Output: the record and what was read, or [`READING`] while the read goes on.
    pub(super) fn read_change(
        &self,
        id: &str,
        want: Want,
        anew: bool,
    ) -> Result<(Record, Found), Refusal> {
        let deadline = Instant::now() + self.answer_within;
        let left = || deadline.saturating_duration_since(Instant::now());
        self.unlocked_for(id)?;
        let open = self.reads.open(left()).ok_or_else(|| failed(READING))?;
        let record = self.readable(id)?;
        let (reading, new) = self.reads.shared(id, want, anew);
        if let Some(last) = new {
            let reader = Reader {
                layout: self.layout.clone(),
                exec: Arc::clone(&self.exec),
                runs: Arc::clone(&self.runs),
                reads: Arc::clone(&self.reads),
                limits: self.git_limits,
                record: record.clone(),
                last,
            };
            let read = Arc::clone(&reading);
            let started = std::thread::Builder::new()
                .name("agent-changes".into())
                .spawn(move || reader.read(open, read));
            if started.is_err() {
                drop(Ending(Arc::clone(&reading)));
            }
        } else {
            drop(open);
        }
        let found = reading.found(want, left());
        let found = found.map_err(|code| self.unread_by_read(&record, code))?;
        Ok((record, found))
    }
}

/// The change sets of a project as its editor lists them.
pub(crate) mod sets;
#[cfg(test)]
mod tests;
