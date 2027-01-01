use super::turn::{Files, Queue, Turn};
use super::walk::Stopped;
use super::ways::Walk;
use super::{BoundaryError, Words, acl, container, failing, given, left};
use crate::back::{Root, walks};
use crate::grants::{self, RECORD_BYTES_MAX};
use crate::order::{Step, steps};
use crate::plan::{Access, Ace, same, within};
use crate::profile::check_container;
use crate::say::say;
use crate::snapshot::{self, Snapshot};
use crate::wait::Wait;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const STAYS: &str = "its access list still names the agent";
const AWAY: &str = "its drive is not there";
/// How a helper ends that a test stops between two changes.
pub(super) const STOPPED_EXIT: i32 = 86;
const AT_ONCE: Duration = Duration::ZERO;
const STARTING: &str = "another launch of this agent is still setting its access";
pub(super) const RUN_ENDS: Duration = Duration::from_millis(200);
/// How long a helper that was killed may take to be gone.
pub(super) const KILLED_ENDS: Duration = Duration::from_secs(2);
const SHARED_LOCK: &str = "protected.lock";
const SHARED_RECORD: &str = "protected.dacls";
/// The most records one look at the grants folder goes through.
const RECORDS_MAX: usize = 4096;

/// The access entries the boundary has put on paths for one container, read from its record
/// in the grants folder and held under that container's lock, so two launches of one agent
/// never interleave their changes.
pub(super) struct Record {
    folder: PathBuf,
    container: String,
    path: PathBuf,
    entries: Vec<Ace>,
    _lock: File,
}

impl Record {
    /// Takes the container's lock, waiting as long as the queue does for another launch of the
    /// same agent to finish setting its access, then reads its record; a missing record is empty.
    /// The grants folder must be a plain folder, not a link or junction. Inputs: the grants
    /// folder, the container name and the queue. Output: the record, or the refusal.
    pub(super) fn open(
        folder: &str,
        container: &str,
        queue: &Queue,
    ) -> Result<Self, BoundaryError> {
        Self::locked(folder.into(), container, &queue.wait)
    }

    /// The work of [`Self::open`], waiting for the lock as long as `wait` lasts.
    fn locked(folder: PathBuf, container: &str, wait: &Wait) -> Result<Self, BoundaryError> {
        let meta = fs::symlink_metadata(&folder)
            .map_err(|_| BoundaryError::Refused("the grants folder cannot be read"))?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(BoundaryError::Refused(
                "the grants folder is not a plain folder",
            ));
        }
        let lock = lock(
            &folder.join(format!("container-{container}.lock")),
            STARTING,
            wait,
        )?;
        let path = folder.join(format!("container-{container}.grants"));
        let entries = match File::open(&path) {
            Ok(file) => {
                let text = text(file, RECORD_BYTES_MAX).map_err(|_| {
                    BoundaryError::Refused("the record of granted paths cannot be read")
                })?;
                grants::decode(&text).map_err(BoundaryError::Refused)?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(_) => {
                return Err(BoundaryError::Refused(
                    "the record of granted paths cannot be read",
                ));
            }
        };
        Ok(Self {
            folder,
            container: container.to_owned(),
            path,
            entries,
            _lock: lock,
        })
    }

    /// Marks that this helper runs the agent, for as long as the mark is kept or until the helper
    /// is killed, after it looked whether another one does. Output: the mark, or the refusal.
    pub(super) fn begin(&self) -> Result<Run, BoundaryError> {
        let beside = self.runs(AT_ONCE);
        let mark = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(self.marks())
            .map_err(|_| BoundaryError::Refused("the grants folder cannot be written"))?;
        Ok(Run {
            folder: self.folder.clone(),
            container: self.container.clone(),
            mark,
            beside,
        })
    }

    fn marks(&self) -> PathBuf {
        self.folder
            .join(format!("container-{}.runs", self.container))
    }

    /// Whether a helper runs this agent now: its mark keeps the file from being opened alone.
    /// Input: how long to give one that ends right now.
    fn runs(&self, ends: Duration) -> bool {
        lock(&self.marks(), "", &Wait::lasting(ends)).is_err()
    }

    /// Takes back every way recorded for the container, unless a helper still runs the agent, and
    /// keeps the ones that failed in the record, saying so in the helper's log. Inputs: the
    /// container SID, how long to give a helper that ends right now, and the queue. Output: Ok, or
    /// the refusal.
    fn close_ways(
        &mut self,
        container: &Words,
        ends: Duration,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        if grants::passed(&self.entries, &[]).is_empty() || self.runs(ends) {
            return Ok(());
        }
        let turn = queue.take()?;
        let left = close(
            &mut Walk::new(container),
            &grants::passed(&self.entries, &[]),
        );
        drop(turn);
        let granted = self
            .entries
            .iter()
            .filter(|entry| entry.access != Access::Pass);
        let kept = granted.cloned().chain(left).collect();
        self.save(kept)
    }

    /// Takes back what the recorded profile granted and the plan does not, opens the ways, then
    /// applies the plan in its order, guarded paths first (DEC-193 D1). Beside another run of the
    /// agent it closes no way; the end of the last run does. Every folder on the way is looked at
    /// before anything changes, and only those not open to every packaged program count as ways. The
    /// record first lists both plans, so a launch interrupted at any step still knows every path to
    /// withdraw, and lists only the new one once every entry is in place, with what is on a drive that
    /// is not there. The shared lock and the turn are held for what agents share: the guarded paths, the
    /// ways, the other records and each root's own list, guarded paths first. They are never held while
    /// this launch goes through its folders, to take back or to hand a root's entry on, which it does
    /// one file at a time beside other launches ([`Files::alone`]). A root is marked in the record
    /// before its list changes and until all below it has its entry ([`grants::begun`]), so a launch
    /// after a stop hands it on again. Inputs: the container SID, the plan, the folders on the way, this
    /// run and the queue. Output: Ok, or the refusal or failed step, with the record kept for the next
    /// launch.
    pub(super) fn reconcile(
        mut self,
        container: &Words,
        aces: &[Ace],
        ways: &[Ace],
        run: &Run,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        let mut shared = Shared::open(&self.folder, queue)?;
        let mut walk = Walk::new(container);
        let mut opening = Vec::new();
        for way in ways {
            if let Some(held) = walk.needs(&way.path)? {
                opening.push((way, held));
            }
        }
        let mut planned = aces.to_vec();
        planned.extend(opening.iter().map(|(way, _)| (*way).clone()));
        let before = self.entries.clone();
        self.save(grants::union(&before, &planned))?;
        let others = Others::read(&self.folder, &self.path);
        let back = shared.withdraw_all(container, &before, &planned, &others);
        self.save(grants::taken_back(&before, &planned, &back.undone()))?;
        back.left.answer()?;
        if !back.roots.is_empty() {
            drop(shared);
            let files = queue.files()?;
            let mut left = Tally::default();
            for walk in back.walks() {
                cleared(container, &walk, &files, &mut left);
            }
            left.answer()?;
            shared = Shared::open(&self.folder, queue)?;
            shared.unnamed(container, &back.walked(), &back.failed);
        }
        let left = if run.beside {
            grants::left_to_others(&before, &planned)
        } else {
            close(&mut walk, &grants::passed(&before, &planned))
        };
        for (way, held) in &opening {
            walk.open(&way.path, held)?;
        }
        if run.beside {
            keep_open(&mut walk, &left);
        }
        let (cuts, roots): (Vec<&Ace>, Vec<&Ace>) = aces.iter().partition(|ace| ace.access.cuts());
        for ace in cuts {
            shared.apply(container, ace)?;
        }
        let steps = roots
            .iter()
            .map(|ace| acl::role(container, ace, None))
            .collect::<Result<Vec<_>, _>>()?;
        let handed: Vec<Root<'_>> = roots
            .iter()
            .zip(&steps)
            .filter(|(ace, step)| step.alone || grants::unfinished(&before, &ace.path))
            .map(|(ace, _)| Root {
                path: &ace.path,
                wrote: ace.access.writes_below(),
            })
            .collect();
        let marked: Vec<&str> = handed.iter().map(|root| root.path).collect();
        self.save(grants::begun(&self.entries, &marked))?;
        for (ace, step) in roots.iter().zip(&steps) {
            if step.alone {
                acl::give(container, ace)?;
            } else {
                shared.apply(container, ace)?;
            }
            if ace.access.writes_below() && failing("stopped") {
                std::process::exit(STOPPED_EXIT);
            }
        }
        drop(shared);
        if !handed.is_empty() {
            let files = queue.files()?;
            for walk in walks(&handed, &[]) {
                given::hand_on(container, &walk, &files)?;
            }
        }
        planned.extend(left);
        self.save(grants::union(
            &planned,
            &grants::undone(&before, &back.away),
        ))?;
        assert!(self.entries.len() >= aces.len() + opening.len());
        Ok(())
    }

    /// Takes back every recorded entry, a guarded path through its snapshot, and every entry that
    /// names the container below the folders it was granted, then deletes the container and, last, the
    /// record and the files beside it. This container's lock is held to the end, so a start of the same
    /// agent comes after it; the lock every agent shares is held only for the guarded paths and the
    /// ways, never while the folders are gone through. The record is written again after each part,
    /// with what is still to do and nothing else, so neither a failure nor a stop makes the next
    /// release do a part twice, and a guarded path that is done guards nothing for others. One that
    /// fails is said in the helper's log and does not stop the rest. Inputs: the container SID, how
    /// long to give a helper that ends right now and the queue. Output: Ok, or `Running` with nothing
    /// changed while a helper runs the agent, or what is left, in the record for a retry.
    pub(super) fn release(
        mut self,
        container: &Words,
        ends: Duration,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        if self.runs(ends) {
            return Err(BoundaryError::Running);
        }
        let recorded = self.entries.clone();
        let mut shared = Shared::open(&self.folder, queue)?;
        let others = Others::read(&self.folder, &self.path);
        let mut back = shared.withdraw_all(container, &recorded, &[], &others);
        let ways = close(&mut Walk::new(container), &grants::passed(&recorded, &[]));
        let mut left = std::mem::take(&mut back.left);
        for way in &ways {
            left.add(1, &way.path, acl::away(&way.path));
        }
        let mut undone = back.undone();
        undone.extend(ways.iter().map(|way| way.path.as_str()));
        self.save(grants::undone(&recorded, &undone))?;
        drop(shared);
        let files = queue.files()?;
        for walk in back.walks() {
            let done = cleared(container, &walk, &files, &mut left);
            undone.retain(|path| !done.iter().any(|root| same(root, path)));
            self.save(grants::undone(&recorded, &undone))?;
        }
        let walked = back.walked();
        if !walked.is_empty() {
            match Shared::open(&self.folder, queue) {
                Ok(mut shared) => shared.unnamed(container, &walked, &back.failed),
                Err(error) => say(format_args!(
                    "crazyagent-win-boundary: saved lists may still name this agent ({error:?})"
                )),
            }
        }
        left.answer()?;
        assert!(undone.is_empty(), "what is left is told");
        container::delete(&self.container)?;
        let _ = fs::remove_file(self.marks());
        if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(BoundaryError::Refused(
                "the record of granted paths cannot be removed",
            ));
        }
        let lock = self.lock_file();
        drop(self);
        let _ = fs::remove_file(lock);
        Ok(())
    }

    fn lock_file(&self) -> PathBuf {
        self.folder
            .join(format!("container-{}.lock", self.container))
    }

    /// Replaces the record with `entries` in one step; the ones it holds already are not written
    /// again.
    fn save(&mut self, entries: Vec<Ace>) -> Result<(), BoundaryError> {
        if entries == self.entries {
            return Ok(());
        }
        let text = grants::encode(&entries).map_err(BoundaryError::Refused)?;
        if !replace(&self.path, "grants-new", &text) {
            return Err(BoundaryError::Refused(
                "the record of granted paths cannot be written",
            ));
        }
        self.entries = entries;
        Ok(())
    }
}

/// One helper's run of an agent. While it lives, no other helper takes the agent's ways back.
/// `beside` says that another run of the same agent was there when this one began.
pub(super) struct Run {
    folder: PathBuf,
    container: String,
    mark: File,
    beside: bool,
}

impl Run {
    /// Ends the run and takes the agent's ways back, unless another helper still runs the agent. A
    /// failure is said in the helper's log and changes nothing for the agent, which has ended; the
    /// record keeps what is left for the next start. Inputs: the container SID and the queue.
    pub(super) fn end(self, container: &Words, queue: &Queue) {
        drop(self.mark);
        let closed = Record::locked(self.folder, &self.container, &queue.wait)
            .and_then(|mut record| record.close_ways(container, RUN_ENDS, queue));
        if let Err(error) = closed {
            say(format_args!(
                "crazyagent-win-boundary: the folders above this agent's files still let it pass; \
                 the next start takes that back ({error:?})"
            ));
        }
    }
}

/// Takes back the ways of every other agent whose helper was killed before it could. An agent that
/// runs or starts right now is passed over, and so is one whose record cannot be read; the next
/// start looks again. However many there are, it waits no longer in all than the queue does. Inputs:
/// the grants folder, the container that is about to start and the queue.
pub(super) fn sweep(folder: &str, own: &str, queue: &Queue) {
    let folder = Path::new(folder);
    let Ok(listing) = fs::read_dir(folder) else {
        return;
    };
    for item in records(listing) {
        let name = item.file_name();
        let Some(name) = recorded(&name).filter(|name| *name != own) else {
            continue;
        };
        let text = File::open(item.path()).and_then(|file| text(file, RECORD_BYTES_MAX));
        let entries = text.ok().and_then(|text| grants::decode(&text).ok());
        if entries.is_none_or(|entries| grants::passed(&entries, &[]).is_empty()) {
            continue;
        }
        let _ = Record::locked(folder.to_owned(), name, &Wait::lasting(AT_ONCE))
            .and_then(|mut record| record.close_ways(&container::sid(name)?, AT_ONCE, queue));
    }
}

/// The records in a listing of the grants folder, at most [`RECORDS_MAX`] of them, however many other
/// files lie between.
fn records(listing: fs::ReadDir) -> impl Iterator<Item = fs::DirEntry> {
    let record = |item: &fs::DirEntry| recorded(&item.file_name()).is_some();
    listing.flatten().filter(record).take(RECORDS_MAX)
}

/// The container a record's file name carries, none for another file.
fn recorded(name: &OsStr) -> Option<&str> {
    let name = name.to_str()?.strip_prefix("container-")?;
    let name = name.strip_suffix(".grants")?;
    check_container(name).is_ok().then_some(name)
}

/// Releases every recorded container that no helper runs or starts an agent in right now. Inputs: the
/// grants folder and the queue. Output: the containers that could not be released and why, each named
/// in the log with its record kept, or the refusal of the folder.
pub(super) fn release_left(
    folder: &Path,
    queue: &Queue,
) -> Result<Vec<(String, BoundaryError)>, BoundaryError> {
    let listing = fs::read_dir(folder)
        .map_err(|_| BoundaryError::Refused("the grants folder cannot be read"))?;
    let mut failed = Vec::new();
    for item in records(listing) {
        let name = item.file_name();
        let Some(name) = recorded(&name) else {
            continue;
        };
        let released = Record::locked(folder.to_owned(), name, &Wait::lasting(AT_ONCE))
            .and_then(|record| record.release(&container::sid(name)?, AT_ONCE, queue));
        match released {
            Ok(()) | Err(BoundaryError::Running | BoundaryError::Refused(STARTING)) => {}
            Err(error) => {
                say(format_args!(
                    "crazyagent-win-boundary: {name} keeps the access of an agent that ended; it is \
                     taken back later ({error:?})"
                ));
                failed.push((name.to_owned(), error));
            }
        }
    }
    Ok(failed)
}

/// Says in the helper's log that a path still lets the agent in. Inputs: the path and why.
fn kept(path: &str, error: &BoundaryError) {
    say(format_args!(
        "crazyagent-win-boundary: {path} still lets this agent in ({error:?})"
    ));
}

/// How many files and folders still let an agent in, the first of them, and whether all of it is on
/// drives that are not there.
#[derive(Default)]
struct Tally {
    count: usize,
    first: Option<String>,
    here: bool,
}

impl Tally {
    /// Counts some more. Inputs: how many, the first of them and whether its drive is not there.
    fn add(&mut self, count: usize, first: &str, away: bool) {
        assert!(count > 0);
        self.count += count;
        self.here |= !away;
        self.first.get_or_insert_with(|| first.to_owned());
    }

    /// Output: Ok when nothing is left, else what is.
    fn answer(&self) -> Result<(), BoundaryError> {
        let Some(first) = self.first.clone() else {
            return Ok(());
        };
        Err(BoundaryError::Stays {
            count: self.count,
            first,
            away: !self.here,
        })
    }
}

/// Takes the container off the roots of one walk and all that lies below them ([`left::clear`]),
/// going on past what fails and naming it in the helper's log. Inputs: the container SID, the roots,
/// the places of single files and the tally of what is left. Output: the roots that are done.
fn cleared<'a>(
    container: &Words,
    roots: &[Root<'a>],
    files: &Files,
    tally: &mut Tally,
) -> Vec<&'a str> {
    let mut done = Vec::new();
    let cleared = left::clear(roots, container, files);
    if cleared.shared > 0 {
        say(format_args!(
            "crazyagent-win-boundary: {} files and folders in {} let every packaged program in; \
             that stays, since their owner may have wanted it",
            cleared.shared, roots[0].path
        ));
    }
    for (root, left) in roots.iter().zip(cleared.left) {
        let Some((path, why)) = left.first else {
            done.push(root.path);
            continue;
        };
        say(format_args!(
            "crazyagent-win-boundary: {} files and folders in {} still let this agent in, the \
             first is {path} ({why})",
            left.count, root.path
        ));
        tally.add(left.count, &path, matches!(why, Stopped::Away));
    }
    assert!(done.len() <= roots.len());
    done
}

/// What one withdrawal leaves to do: the roots still to be gone through, the paths that failed, whose
/// lists stay as their snapshots know them, the ones on a drive that is not there, and the tally of
/// what failed.
#[derive(Default)]
struct Back<'a> {
    roots: Vec<Root<'a>>,
    failed: Vec<&'a str>,
    away: Vec<&'a str>,
    left: Tally,
}

impl<'a> Back<'a> {
    /// The walks that go through the roots, none around a path that failed.
    fn walks(&self) -> Vec<Vec<Root<'a>>> {
        walks(&self.roots, &self.failed)
    }

    /// The roots of those walks.
    fn walked(&self) -> Vec<&'a str> {
        let walks = self.walks();
        walks.iter().flatten().map(|root| root.path).collect()
    }

    /// Every path that is not done yet.
    fn undone(&self) -> Vec<&'a str> {
        let roots = self.roots.iter().map(|root| root.path);
        roots
            .chain(self.failed.iter().copied())
            .chain(self.away.iter().copied())
            .collect()
    }
}

/// Closes ways, going on past one that fails. Inputs: the walk and the folders. Output: the ways
/// that are still open, each of which the helper's log names.
fn close(walk: &mut Walk, paths: &[&str]) -> Vec<Ace> {
    let mut left = Vec::new();
    for path in paths {
        let closed = if acl::away(path) {
            Err(BoundaryError::Refused(AWAY))
        } else {
            walk.close(path)
        };
        if let Err(error) = closed {
            say(format_args!(
                "crazyagent-win-boundary: {path} still lets an agent pass ({error:?})"
            ));
            left.push(Ace {
                path: (*path).to_owned(),
                access: Access::Pass,
            });
        }
    }
    assert!(left.len() <= paths.len());
    left
}

/// Opens again the ways of the runs beside this one, which taking back a grant on the same folder
/// may have closed. One that cannot be opened is named in the helper's log and stops nothing.
/// Inputs: the walk and the ways.
fn keep_open(walk: &mut Walk, ways: &[Ace]) {
    for Ace { path, .. } in ways {
        let opened = walk
            .needs(path)
            .and_then(|held| held.map_or(Ok(()), |held| walk.open(path, &held)));
        if let Err(error) = opened {
            say(format_args!(
                "crazyagent-win-boundary: another run of this agent may no longer pass {path} \
                 ({error:?})"
            ));
        }
    }
}

/// The snapshots of guarded paths every container on the machine shares, read and written
/// under the shared lock, which a launch takes after its container's lock (DEC-193 D2).
struct Shared {
    path: PathBuf,
    snapshots: Vec<Snapshot>,
    _turn: Turn,
    _lock: File,
}

impl Shared {
    /// Takes the shared lock and this helper's [`Turn`], waiting for both no longer than the queue
    /// does, then reads the shared record; a missing record is empty. Inputs: the grants folder and
    /// the queue. Output: the record, or the refusal.
    fn open(folder: &Path, queue: &Queue) -> Result<Self, BoundaryError> {
        const UNREADABLE: &str = "the record of guarded paths cannot be read";
        let lock = lock(
            &folder.join(SHARED_LOCK),
            "another agent's launch is still setting access on guarded paths",
            &queue.wait,
        )?;
        let turn = queue.take()?;
        let path = folder.join(SHARED_RECORD);
        let snapshots = match File::open(&path) {
            Ok(file) => {
                let text = text(file, snapshot::RECORD_BYTES_MAX)
                    .map_err(|_| BoundaryError::Refused(UNREADABLE))?;
                snapshot::decode(&text).map_err(BoundaryError::Refused)?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(BoundaryError::Refused(UNREADABLE)),
        };
        assert!(snapshots.len() <= snapshot::PATHS_MAX);
        Ok(Self {
            path,
            snapshots,
            _turn: turn,
            _lock: lock,
        })
    }

    /// Applies one planned role, saving a guarded path's snapshot before its list changes, so
    /// a launch stopped between the two still knows the original.
    fn apply(&mut self, container: &Words, ace: &Ace) -> Result<(), BoundaryError> {
        let step = acl::role(container, ace, self.find(&ace.path))?;
        let cut = ace.access.cuts();
        assert!(!cut || step.snapshot.is_some() || step.change.is_none());
        if let Some(snapshot) = step.snapshot {
            self.keep(&ace.path, Some(snapshot))?;
        }
        if let Some(change) = &step.change {
            acl::write(change)?;
        }
        Ok(())
    }

    /// Takes the container off every recorded guarded path the plan does not keep, in the order of
    /// [`steps`], and looks right after that it is gone, going on past one that fails; below a folder
    /// the plan keeps, which passes its own entry on, only the path's own entries count. The roots are
    /// only named: taking an entry off one of them with all that is below it would have every other
    /// launch wait. Inputs: the container SID, the recorded entries, the plan and the other records.
    /// Output: what is left to do; of a release, which plans nothing, a path on a drive that is not
    /// there counts as left.
    fn withdraw_all<'a>(
        &mut self,
        container: &Words,
        recorded: &'a [Ace],
        planned: &[Ace],
        others: &Others,
    ) -> Back<'a> {
        let mut back = Back::default();
        let (away, here): (Vec<&str>, Vec<&str>) = grants::withdrawn(recorded, planned)
            .into_iter()
            .partition(|path| acl::away(path));
        if planned.is_empty() {
            for path in &away {
                kept(path, &BoundaryError::Refused(AWAY));
                back.left.add(1, path, true);
            }
        }
        back.away = away;
        let had = |path: &str, wanted: fn(Access) -> bool| {
            let mut roles = recorded.iter().filter(|entry| same(&entry.path, path));
            roles.any(|entry| wanted(entry.access))
        };
        let wrote = |path: &str| had(path, |access| access.writes_below());
        let read = |path: &str| had(path, |access| access == Access::ReadExecute);
        let guards: Vec<&str> = here
            .iter()
            .copied()
            .filter(|path| had(path, |access| access.cuts()) || self.find(path).is_some())
            .collect();
        let roots: Vec<&str> = here
            .iter()
            .copied()
            .filter(|path| wrote(path) || read(path))
            .collect();
        let through: Vec<_> = here
            .iter()
            .map(|path| match wrote(path) {
                false if read(path) => acl::granted(container, path),
                wrote => Ok(wrote),
            })
            .collect();
        for step in steps(&roots, &guards) {
            let (path, done) = match step {
                Step::Folder(path) => {
                    if let Err(why) = left::alone(path, container) {
                        say(format_args!(
                            "crazyagent-win-boundary: {path} may still name this agent ({why})"
                        ));
                    }
                    continue;
                }
                Step::Guard(path) => (path, self.guard_back(container, path, planned, others)),
            };
            if let Err(error) = done {
                kept(path, &error);
                back.left.add(1, path, false);
                back.failed.push(path);
            }
        }
        self.unnamed(container, &roots, &guards);
        for (path, through) in here.into_iter().zip(through) {
            if back.failed.iter().any(|failed| same(failed, path)) {
                continue;
            }
            let wrote = wrote(path);
            match through {
                Ok(true) => back.roots.push(Root { path, wrote }),
                Ok(false) => {}
                Err(error) => {
                    kept(path, &error);
                    back.left.add(1, path, false);
                    back.failed.push(path);
                }
            }
        }
        back
    }

    /// Takes the container off the paths in some roots that only other containers guard, and saves
    /// their snapshots without it, so the release of such a container does not take that for the
    /// owner's change ([`snapshot::without_container`]). It is done before the roots are gone through
    /// and again after that, since another launch may have cut a path meanwhile that still had what it
    /// inherited of this container. One that fails is named in the helper's log: its entry goes later
    /// with all others in the root, and its snapshot stays as it is. Inputs: the container SID, the
    /// roots and the paths left out.
    fn unnamed(&mut self, container: &Words, roots: &[&str], guards: &[&str]) {
        let theirs = |path: &str| {
            roots.iter().any(|root| within(path, root))
                && !guards.iter().any(|guard| same(guard, path))
        };
        let saved = self.snapshots.iter().filter(|saved| theirs(&saved.path));
        for saved in saved.cloned().collect::<Vec<_>>() {
            let path = &saved.path;
            if let Err(why) = left::alone(path, container) {
                say(format_args!(
                    "crazyagent-win-boundary: {path} may still name this agent ({why})"
                ));
                continue;
            }
            let without = acl::list_of(path).and_then(|list| {
                let list =
                    list.map(|list| snapshot::without_container(&saved, &list, &container.bytes()));
                list.transpose().map_err(BoundaryError::Refused)
            });
            let kept = without.and_then(|without| match without.flatten() {
                Some(snapshot) => self.keep(path, Some(snapshot)),
                None => Ok(()),
            });
            if let Err(error) = kept {
                say(format_args!(
                    "crazyagent-win-boundary: the saved list of {path} may still name this agent \
                     ({error:?})"
                ));
            }
        }
    }

    /// One guarded path of [`Self::withdraw_all`]. Output: Ok once the path no longer names the
    /// container, or why it may.
    fn guard_back(
        &mut self,
        container: &Words,
        path: &str,
        planned: &[Ace],
        others: &Others,
    ) -> Result<(), BoundaryError> {
        self.withdraw(container, path, others.guard(path))?;
        let passed_on = planned.iter().any(|ace| {
            let above = within(path, &ace.path) && !same(path, &ace.path);
            above && ace.access != Access::Pass
        });
        if acl::names(container, path, !passed_on)? {
            return Err(BoundaryError::Refused(STAYS));
        }
        Ok(())
    }

    /// Takes the container off one path, then updates the path's snapshot, so a launch stopped
    /// between the two finds the path as released and its snapshot as it was. When the owner
    /// changed a guarded path's list, it says so on standard error, the helper's log.
    fn withdraw(
        &mut self,
        container: &Words,
        path: &str,
        guarded_by_others: bool,
    ) -> Result<(), BoundaryError> {
        let saved = self.find(path).cloned();
        let withdrawal = acl::withdrawal(container, path, saved.as_ref(), guarded_by_others)?;
        assert!(saved.is_some() || withdrawal.snapshot.is_none());
        if let Some(change) = &withdrawal.change {
            acl::write(change)?;
        }
        if withdrawal.owner_changed {
            say(format_args!(
                "crazyagent-win-boundary: the access list of {path} changed while it was \
                 guarded; it stays as changed, without this agent's entries"
            ));
        }
        if saved.is_some() {
            self.keep(path, withdrawal.snapshot)?;
        }
        Ok(())
    }

    fn find(&self, path: &str) -> Option<&Snapshot> {
        self.snapshots.iter().find(|saved| same(&saved.path, path))
    }

    /// Puts what the shared record keeps for `path` in place, None removing it, and writes
    /// the record in one step when that changed it.
    fn keep(&mut self, path: &str, snapshot: Option<Snapshot>) -> Result<(), BoundaryError> {
        let at = self
            .snapshots
            .iter()
            .position(|saved| same(&saved.path, path));
        let before = self.snapshots.len();
        match (at, snapshot) {
            (Some(at), Some(snapshot)) if self.snapshots[at] == snapshot => return Ok(()),
            (Some(at), Some(snapshot)) => self.snapshots[at] = snapshot,
            (Some(at), None) => {
                self.snapshots.remove(at);
            }
            (None, Some(snapshot)) => self.snapshots.push(snapshot),
            (None, None) => return Ok(()),
        }
        assert!(self.snapshots.len().abs_diff(before) <= 1);
        let text = snapshot::encode(&self.snapshots).map_err(BoundaryError::Refused)?;
        if !replace(&self.path, "dacls-new", &text) {
            return Err(BoundaryError::Refused(
                "the record of guarded paths cannot be written",
            ));
        }
        Ok(())
    }
}

/// The guarded paths the other containers' records name, or every path when one of them, or
/// the folder, cannot be read, so a release never brings back an original list another
/// container may still rely on.
enum Others {
    Paths(Vec<String>),
    All,
}

impl Others {
    /// Reads every other container's record in the grants folder, keeping the paths a role
    /// that cuts names; a record removed meanwhile was released and guards nothing. Inputs:
    /// the grants folder and this container's record. Output: the paths.
    fn read(folder: &Path, own: &Path) -> Self {
        let Ok(listing) = fs::read_dir(folder) else {
            return Self::All;
        };
        let mut paths: Vec<String> = Vec::new();
        let mut read = 0;
        for item in listing {
            let Ok(item) = item else {
                return Self::All;
            };
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("container-") || !name.ends_with(".grants") || path == own {
                continue;
            }
            if read == RECORDS_MAX {
                return Self::All;
            }
            read += 1;
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Self::All,
            };
            let text = text(file, RECORD_BYTES_MAX).ok();
            let Some(entries) = text.and_then(|text| grants::decode(&text).ok()) else {
                return Self::All;
            };
            let guarded = entries.into_iter().filter(|entry| entry.access.cuts());
            paths.extend(guarded.map(|entry| entry.path));
        }
        assert!(paths.len() <= RECORDS_MAX * grants::ENTRIES_MAX);
        Self::Paths(paths)
    }

    /// Whether another container still guards `path`.
    fn guard(&self, path: &str) -> bool {
        match self {
            Self::All => true,
            Self::Paths(paths) => paths.iter().any(|guarded| same(guarded, path)),
        }
    }
}

/// Opens the lock file with no sharing, which only one launch can hold at a time, and asks again
/// while another launch holds it. Inputs: the lock file, the refusal when it stays busy and how
/// long to wait. Output: the held lock, or the refusal.
fn lock(path: &Path, busy: &'static str, wait: &Wait) -> Result<File, BoundaryError> {
    let held = wait.answer(|| {
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path);
        match opened {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(None),
            Err(_) => Err(BoundaryError::Refused(
                "the grants folder cannot be written",
            )),
        }
    })?;
    held.ok_or(BoundaryError::Refused(busy))
}

/// Reads a record's text, at most one byte past its size limit so a longer one is refused
/// when decoded. Inputs: the open file and the limit. Output: the text, or the read error.
fn text(file: File, max: usize) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    assert!(bytes.len() <= max + 1);
    String::from_utf8(bytes).map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
}

/// Replaces a record with `text` in one step: written beside it under the `staging`
/// extension, flushed to disk, then renamed over it, so a crash leaves the old record or the
/// new one, never a mix. Inputs: the record, the staging extension and the text. Output:
/// whether it was written.
fn replace(path: &Path, staging: &str, text: &str) -> bool {
    let staging = path.with_extension(staging);
    assert_ne!(staging, path);
    let written = File::create(&staging)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staging, path));
    if written.is_err() {
        let _ = fs::remove_file(&staging);
    }
    written.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Several agents whose helpers were killed are found while another helper has the turn.
    #[test]
    fn many_killed_agents_make_a_start_wait_once() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(r"AppData\Local")).unwrap();
        let grants = tempfile::tempdir().unwrap();
        let way = Ace {
            path: r"C:\crazyagent-no-such-folder\work".into(),
            access: Access::Pass,
        };
        let records = [0, 1, 2, 3].map(|agent| {
            let name = format!("container-crazyagent.test.swept.{agent}.grants");
            let path = grants.path().join(name);
            fs::write(&path, grants::encode(std::slice::from_ref(&way)).unwrap()).unwrap();
            path
        });
        let left = || {
            records.each_ref().map(|path| {
                let text = fs::read_to_string(path).unwrap();
                grants::decode(&text).unwrap().len()
            })
        };
        let queue = |time| Queue::below(home.path().to_owned(), time);
        let sweeps = |time| {
            let begun = Instant::now();
            let folder = grants.path().to_str().unwrap();
            sweep(folder, "crazyagent.test.swept.own", &queue(time));
            begun.elapsed()
        };

        let turn = queue(Duration::from_secs(60)).take().unwrap();
        let time = Duration::from_secs(1);
        let taken = sweeps(time);
        assert!(taken >= time && taken < time * 2, "{taken:?}");
        assert_eq!(left(), [1; 4]);
        drop(turn);
        sweeps(Duration::from_secs(60));
        assert_eq!(left(), [0; 4]);
    }
}
