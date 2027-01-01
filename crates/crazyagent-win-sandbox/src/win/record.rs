use super::turn::{Queue, Turn};
use super::ways::Walk;
use super::{BoundaryError, Words, acl, container, failing, left};
use crate::grants::{self, RECORD_BYTES_MAX};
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

const STAYS: &str = "a folder still lets this agent in";
/// How a helper ends that a test stops between two grants.
const STOPPED_EXIT: i32 = 86;
const AT_ONCE: Duration = Duration::ZERO;
const STARTING: &str = "another launch of this agent is still setting its access";
pub(super) const RUN_ENDS: Duration = Duration::from_millis(200);
/// How long a helper that was killed may take to be gone.
pub(super) const KILLED_ENDS: Duration = Duration::from_secs(2);
const SHARED_LOCK: &str = "protected.lock";
const SHARED_RECORD: &str = "protected.dacls";
const FOLDER_ITEMS_MAX: usize = 4096;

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
    /// withdraw, and lists only the new one once every entry is in place. Guarded paths change under
    /// the shared lock. Inputs: the container SID, the plan, the folders on the way, this run and the
    /// queue. Output: Ok, or the refusal or failed step, with the record kept for the next launch.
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
        let (through, failed) = shared.withdraw_all(container, &before, &planned, &others);
        failed
            .or(cleared(container, &through))
            .map_or(Ok(()), Err)?;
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
        for ace in aces {
            shared.apply(container, ace)?;
            if ace.access.writes_below() && failing("stopped") {
                std::process::exit(STOPPED_EXIT);
            }
        }
        drop(shared);
        planned.extend(left);
        self.save(planned)?;
        assert!(self.entries.len() >= aces.len() + opening.len());
        Ok(())
    }

    /// Takes back every recorded entry, a guarded path through its snapshot, and every entry that
    /// names the container below the folders it could write in, looks that no recorded path names it
    /// any more, then deletes the container and, last, the record and the files beside it, all before
    /// another start of the agent gets its lock. One that fails is said in the helper's log and does
    /// not stop the rest. Inputs: the container SID, how long to give a helper that ends right now and
    /// the queue. Output: Ok, or `Running` with nothing changed while a helper runs the agent, or the
    /// first refusal or failed step, with the record kept for a retry.
    pub(super) fn release(
        self,
        container: &Words,
        ends: Duration,
        queue: &Queue,
    ) -> Result<(), BoundaryError> {
        if self.runs(ends) {
            return Err(BoundaryError::Running);
        }
        let mut shared = Shared::open(&self.folder, queue)?;
        let others = Others::read(&self.folder, &self.path);
        let (through, mut failed) = shared.withdraw_all(container, &self.entries, &[], &others);
        let mut walk = Walk::new(container);
        for path in grants::passed(&self.entries, &[]) {
            if let Err(error) = walk.close(path) {
                failed = failed.or(Some(kept(path, error)));
            }
        }
        drop(shared);
        failed = failed.or(cleared(container, &through));
        for path in grants::withdrawn(&self.entries, &[]) {
            match acl::names(container, path) {
                Ok(false) => {}
                Ok(true) => failed = failed.or(Some(kept(path, BoundaryError::Refused(STAYS)))),
                Err(error) => failed = failed.or(Some(kept(path, error))),
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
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
    for item in listing.take(FOLDER_ITEMS_MAX).flatten() {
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

/// The container a record's file name carries, none for another file.
fn recorded(name: &OsStr) -> Option<&str> {
    let name = name.to_str()?.strip_prefix("container-")?;
    let name = name.strip_suffix(".grants")?;
    check_container(name).is_ok().then_some(name)
}

/// Releases every recorded container that no helper runs or starts an agent in right now. Inputs: the
/// grants folder and the queue. Output: how many failed, each named in the log with its record kept,
/// or the refusal of the folder.
pub(super) fn release_left(folder: &Path, queue: &Queue) -> Result<usize, BoundaryError> {
    let listing = fs::read_dir(folder)
        .map_err(|_| BoundaryError::Refused("the grants folder cannot be read"))?;
    let mut failed = 0;
    for item in listing.take(FOLDER_ITEMS_MAX).flatten() {
        let name = item.file_name();
        let Some(name) = recorded(&name) else {
            continue;
        };
        let released = Record::locked(folder.to_owned(), name, &Wait::lasting(AT_ONCE))
            .and_then(|record| record.release(&container::sid(name)?, AT_ONCE, queue));
        match released {
            Ok(()) | Err(BoundaryError::Running | BoundaryError::Refused(STARTING)) => {}
            Err(error) => {
                failed += 1;
                say(format_args!(
                    "crazyagent-win-boundary: {name} keeps the access of an agent that ended; it is \
                     taken back later ({error:?})"
                ));
            }
        }
    }
    Ok(failed)
}

/// Says in the helper's log that a path still lets the agent in. Inputs: the path and why. Output:
/// the same reason.
fn kept(path: &str, error: BoundaryError) -> BoundaryError {
    say(format_args!(
        "crazyagent-win-boundary: {path} still lets this agent in ({error:?})"
    ));
    error
}

/// Takes the container off folders and all that lies below them ([`left::clear`]), going on past
/// what fails and naming it in the helper's log. Inputs: the container SID and the folders. Output:
/// the first failure, if any.
fn cleared(container: &Words, folders: &[&str]) -> Option<BoundaryError> {
    let mut walk = Walk::new(container);
    let mut failed = None;
    for folder in folders {
        let error = match left::clear(&mut walk, folder, container) {
            Ok(left) => left.first.map(|(path, why)| {
                say(format_args!(
                    "crazyagent-win-boundary: {} files and folders in {folder} still let this agent \
                     in, the first is {path} ({why})",
                    left.count
                ));
                BoundaryError::Refused(STAYS)
            }),
            Err(error) => Some(kept(folder, error)),
        };
        failed = failed.or(error);
    }
    failed
}

/// Closes ways, going on past one that fails. Inputs: the walk and the folders. Output: the ways
/// that are still open, each of which the helper's log names.
fn close(walk: &mut Walk, paths: &[&str]) -> Vec<Ace> {
    let mut left = Vec::new();
    for path in paths {
        if let Err(error) = walk.close(path) {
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

    /// Takes the container off every recorded path the plan does not keep, going on past one that
    /// fails. Inputs: the container SID, the recorded entries, the plan and the other records.
    /// Output: the folders below which an entry of the container may still be, each outside the
    /// others, and the first failure, if any. A folder with a guarded path in it that failed is left
    /// out, so that path keeps the list its snapshot knows.
    fn withdraw_all<'a>(
        &mut self,
        container: &Words,
        recorded: &'a [Ace],
        planned: &[Ace],
        others: &Others,
    ) -> (Vec<&'a str>, Option<BoundaryError>) {
        let mut through: Vec<&str> = Vec::new();
        let mut guarded: Vec<&str> = Vec::new();
        let mut failed = None;
        for path in grants::withdrawn(recorded, planned) {
            let had = |wanted: &dyn Fn(Access) -> bool| {
                let roles = recorded.iter().filter(|entry| same(&entry.path, path));
                roles.into_iter().any(|entry| wanted(entry.access))
            };
            let reads = had(&|access| access == Access::ReadExecute);
            let below = had(&Access::writes_below)
                || (reads && acl::part_done(container, path).unwrap_or(false));
            if let Err(error) = self.withdraw(container, path, others.guard(path)) {
                failed = failed.or(Some(kept(path, error)));
                if self.find(path).is_some() {
                    guarded.push(path);
                }
            }
            if below {
                through.push(path);
            }
        }
        let all = through.clone();
        through.retain(|folder| {
            let inner = |other: &&str| within(folder, other) && !same(folder, other);
            !all.iter().any(inner) && !guarded.iter().any(|path| within(path, folder))
        });
        (through, failed)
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
        for (index, item) in listing.enumerate() {
            let Ok(item) = item else {
                return Self::All;
            };
            if index == FOLDER_ITEMS_MAX {
                return Self::All;
            }
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("container-") || !name.ends_with(".grants") || path == own {
                continue;
            }
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Self::All,
            };
            let read = text(file, RECORD_BYTES_MAX).ok();
            let Some(entries) = read.and_then(|text| grants::decode(&text).ok()) else {
                return Self::All;
            };
            let guarded = entries.into_iter().filter(|entry| entry.access.cuts());
            paths.extend(guarded.map(|entry| entry.path));
        }
        assert!(paths.len() <= FOLDER_ITEMS_MAX * grants::ENTRIES_MAX);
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
