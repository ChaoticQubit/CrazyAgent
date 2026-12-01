use super::platform::{
    Held, SourceFolder, Stamp, TargetFolder, is_swapped, open_seen, permission_bits,
    private_folder, stamp, writable_folder,
};
use super::{AddMode, holds_owner_home, owner_home, path_text, real_folder, refused};
use crate::engine::EngineError;
use std::collections::HashMap;
use std::fs;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// How many entries and folder levels a copy, its check or a size read goes through
/// before it stops with `home_copy_too_large`, and whether an add leaves out rebuildable
/// folders still only in iCloud ([`super::icloud::left_behind`], DEC-198).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyBounds {
    pub entries: u64,
    pub depth: usize,
    pub skip_rebuildable: bool,
}

pub const COPY_BOUNDS: CopyBounds = CopyBounds {
    entries: 4_000_000,
    depth: 256,
    skip_rebuildable: false,
};

pub const FORCED_COPY_BOUNDS: CopyBounds = CopyBounds {
    entries: 16_000_000,
    depth: 512,
    skip_rebuildable: false,
};

const ENTRIES_MAX: u64 = COPY_BOUNDS.entries;
const DEPTH_MAX: usize = COPY_BOUNDS.depth;
const CHUNK_BYTES: usize = 64 * 1024;
/// How long before a move's check a source entry may have been modified for its stamp to
/// count as unproven: longer than a coarse clock tick (up to 10 ms on Linux) and than the
/// 2 second modify times of FAT volumes, within which a later same-size write keeps the
/// stamp (DEC-137 G2).
const STAMP_SETTLE: Duration = Duration::from_secs(4);
const DEADLINE_EVERY: u64 = 1024;
const GITDIR_FILE_BYTES_MAX: u64 = 4096;

/// The slot of one step an intake test runs once inside a walk; None runs nothing.
#[cfg(all(test, unix))]
type TestStep = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(all(test, unix))]
thread_local! {
    /// A step an intake test runs once, just before the walk that makes a tree writable first
    /// opens up an entry it listed below the tree's root, standing in for a process that
    /// swaps that folder for a link meanwhile.
    static BEFORE_WRITABLE_FOLDER: TestStep = const { std::cell::RefCell::new(None) };
    /// A step an intake test runs once, just before a refill first opens a folder of its
    /// target below the root, standing in for a process that swaps that folder for a link
    /// meanwhile.
    static BEFORE_REFILL_FOLDER: TestStep = const { std::cell::RefCell::new(None) };
}

/// Runs the test step `step` holds, once. Input: the step's slot.
#[cfg(all(test, unix))]
fn run_step(step: &'static std::thread::LocalKey<TestStep>) {
    if let Some(run) = step.with(|slot| slot.borrow_mut().take()) {
        run();
    }
}

/// What one add, project move, delete or New Project reports while it works and the stop it
/// obeys: whether a project move or a delete still waits for its agents to stop and how many
/// are left, the entries copied and checked so far, whether the checked copy is in place and
/// the old folder being cleared, a delete's Trash moves once it committed to them, a New
/// Project's documents copied and whether its record started, and a stop asked between
/// entries, which ends the work before clearing starts. The gate makes a stop and a delete's
/// or a New Project's commit exclusive: whichever comes first wins.
#[derive(Debug, Default)]
pub struct Tally {
    waiting: AtomicBool,
    agents: AtomicU64,
    copied: AtomicU64,
    checked: AtomicU64,
    clearing: AtomicBool,
    stop: AtomicBool,
    trashing: AtomicBool,
    trash_total: AtomicU64,
    trashed: AtomicU64,
    documents_total: AtomicU64,
    documents_done: AtomicU64,
    recording: AtomicBool,
    gate: std::sync::Mutex<()>,
    landed: std::sync::Mutex<Option<PathBuf>>,
}

impl Tally {
    /// Records the folder an add or a project move lands in, once its work is planned, so
    /// the job can keep a reinstall offer there after its record deleted the add row.
    /// Input: the folder, absolute.
    pub fn land_at(&self, folder: &Path) {
        assert!(folder.is_absolute());
        *self
            .landed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(folder.to_path_buf());
    }

    /// The folder the job's work last planned to land in. Output: the folder, or None for
    /// work that lands nowhere or was never planned.
    pub fn landed_at(&self) -> Option<PathBuf> {
        let landed = self
            .landed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert!(landed.as_deref().is_none_or(Path::is_absolute));
        landed
    }

    /// How many of the project's agents a project move waits for before anything moves,
    /// or None when it does not wait. The count is stored before the wait is marked and
    /// never goes back to 0, so a read during a change never sees a wait for none.
    pub fn waiting_for(&self) -> Option<u64> {
        if !self.waiting.load(Ordering::SeqCst) {
            return None;
        }
        let left = self.agents.load(Ordering::SeqCst);
        assert!(left > 0);
        Some(left)
    }

    /// Whether a project move waits for its agents to stop before anything moves.
    pub fn waiting(&self) -> bool {
        self.waiting_for().is_some()
    }

    /// How many of the project's agents a waiting move waits for, 0 when it does not wait.
    pub fn agents_left(&self) -> u64 {
        self.waiting_for().unwrap_or(0)
    }

    /// Marks the move waiting for `left` agents to stop. Input: the count, above 0.
    pub(super) fn wait_for(&self, left: u64) {
        assert!(left > 0);
        assert!(!self.clearing());
        self.agents.store(left, Ordering::SeqCst);
        self.waiting.store(true, Ordering::SeqCst);
        assert!(self.waiting());
    }

    /// Marks the move done waiting: no agent of the project runs.
    pub(super) fn waited(&self) {
        self.waiting.store(false, Ordering::SeqCst);
        assert!(!self.waiting());
    }

    /// Entries copied so far.
    pub fn copied(&self) -> u64 {
        self.copied.load(Ordering::SeqCst)
    }

    /// Entries checked against the source so far.
    pub fn checked(&self) -> u64 {
        self.checked.load(Ordering::SeqCst)
    }

    /// Whether the copy is in place and checked and the old folder is being cleared.
    pub fn clearing(&self) -> bool {
        self.clearing.load(Ordering::SeqCst)
    }

    /// Whether a stop was asked.
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Marks the checked copy in place and the old folder being cleared.
    pub(crate) fn mark_clearing(&self) {
        let before = self.clearing.swap(true, Ordering::SeqCst);
        assert!(!before, "clearing starts once");
    }

    /// Asks the copy to stop at its next entry. Clearing the old folder never stops, since
    /// the copy it follows is complete and checked, a delete that committed to its Trash
    /// moves refuses the stop, and so does a New Project whose record started. Output:
    /// whether the stop was taken.
    pub fn stop(&self) -> bool {
        let _gate = self.gate();
        if self.trashing.load(Ordering::SeqCst) || self.recording.load(Ordering::SeqCst) {
            assert!(!self.stopped());
            return false;
        }
        self.stop.store(true, Ordering::SeqCst);
        true
    }

    /// The folders a delete moved to the Trash so far and how many it moves, once it
    /// committed to them; None before. Output: (done, total).
    pub fn trashing(&self) -> Option<(u64, u64)> {
        if !self.trashing.load(Ordering::SeqCst) {
            return None;
        }
        let total = self.trash_total.load(Ordering::SeqCst);
        let done = self.trashed.load(Ordering::SeqCst);
        assert!(done <= total);
        Some((done, total))
    }

    /// Commits a delete to its Trash moves, just before the first: from here a stop is
    /// refused. A stop asked first wins and the delete moves nothing. Input: how many folders
    /// it moves. Output: Ok, or `home_add_cancelled` when a stop came first.
    pub(crate) fn commit_trash(&self, total: u64) -> Result<(), EngineError> {
        let _gate = self.gate();
        self.go_on()?;
        let before = self.trashing.load(Ordering::SeqCst);
        assert!(!before, "a delete commits once");
        self.trash_total.store(total, Ordering::SeqCst);
        self.trashing.store(true, Ordering::SeqCst);
        assert_eq!(self.trashing(), Some((0, total)));
        Ok(())
    }

    /// Counts one folder a committed delete moved to the Trash.
    pub(crate) fn trashed_one(&self) {
        assert!(self.trashing.load(Ordering::SeqCst));
        let before = self.trashed.fetch_add(1, Ordering::SeqCst);
        assert!(before < self.trash_total.load(Ordering::SeqCst));
    }

    /// How many documents a New Project copied so far and how many it copies, (0, 0) before
    /// it counted them. Output: (done, total).
    pub fn building(&self) -> (u64, u64) {
        let total = self.documents_total.load(Ordering::SeqCst);
        let done = self.documents_done.load(Ordering::SeqCst);
        assert!(done <= total, "copied {done} of {total} documents");
        (done, total)
    }

    /// Counts the documents a New Project copies, before the first. Input: the count.
    /// Output: Ok, or `home_add_cancelled` once a stop was asked.
    #[cfg(any(unix, test))]
    pub(crate) fn documents(&self, total: u64) -> Result<(), EngineError> {
        self.go_on()?;
        assert_eq!(
            self.documents_done.load(Ordering::SeqCst),
            0,
            "a New Project counts its documents before it copies them"
        );
        self.documents_total.store(total, Ordering::SeqCst);
        assert_eq!(self.building(), (0, total));
        Ok(())
    }

    /// Counts one document a New Project copied.
    #[cfg(any(unix, test))]
    pub(crate) fn document_copied(&self) {
        let total = self.documents_total.load(Ordering::SeqCst);
        let before = self.documents_done.fetch_add(1, Ordering::SeqCst);
        assert!(before < total, "copied past the {total} documents counted");
    }

    /// Commits a New Project to its record, once its folder is built: from here a stop is
    /// refused, so a stop never leaves a project half recorded. A stop asked first wins and
    /// nothing is recorded. Output: Ok, or `home_add_cancelled` when a stop came first.
    pub(crate) fn commit_record(&self) -> Result<(), EngineError> {
        let _gate = self.gate();
        self.go_on()?;
        let before = self.recording.swap(true, Ordering::SeqCst);
        assert!(!before, "a New Project commits to its record once");
        assert!(self.recording());
        Ok(())
    }

    /// Whether a New Project committed to its record.
    pub fn recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    fn gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Ok while no stop was asked, else `home_add_cancelled`, logged without a path.
    pub(super) fn go_on(&self) -> Result<(), EngineError> {
        if !self.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        eprintln!("home_add_cancelled");
        Err(refused("home_add_cancelled"))
    }
}

/// A checked plan to bring one folder into the projects home.
/// Built only by `plan_add`, which refuses unsafe sources and taken names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPlan {
    source: PathBuf,
    destination: PathBuf,
    mode: AddMode,
    bounds: CopyBounds,
}

impl AddPlan {
    pub(super) fn new(
        source: PathBuf,
        destination: PathBuf,
        mode: AddMode,
        bounds: CopyBounds,
    ) -> Self {
        assert!(source.is_absolute() && destination.is_absolute());
        assert_ne!(source, destination);
        assert!(
            [COPY_BOUNDS, FORCED_COPY_BOUNDS]
                .iter()
                .any(|known| (known.entries, known.depth) == (bounds.entries, bounds.depth))
        );
        Self {
            source,
            destination,
            mode,
            bounds,
        }
    }

    /// The real folder being added.
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// Where the folder lands in the projects home.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// Whether the folder moves or is copied.
    pub(super) fn mode(&self) -> AddMode {
        self.mode
    }

    /// Moves or copies the folder into the home. A move is a rename; across
    /// disks, and out of iCloud Drive, whose folders a launchd agent cannot
    /// rename out (EDEADLK), it copies, checks the copy and only then deletes
    /// the source. Output: Ok once the folder is complete at its destination,
    /// or a code (`home_icloud_not_downloaded` for a file still only in
    /// iCloud, `home_permission_denied` when macOS or permissions refuse);
    /// on a failure before the folder is complete the source is left as it was and
    /// no partial folder shows; `home_move_source_left` means the folder landed but
    /// part of the source could not be deleted.
    pub fn run(self) -> Result<(), EngineError> {
        self.run_tallied(&Tally::default())
    }

    /// `run` that reports into a tally and stops when it asks, before clearing.
    /// Input: the tally. Output: as `run`, or `home_add_cancelled` after a stop, with the
    /// source as it was and no partial folder showing.
    pub fn run_tallied(self, tally: &Tally) -> Result<(), EngineError> {
        match self.place(tally)? {
            Placed::Whole => Ok(()),
            Placed::Copied(old) => {
                tally.mark_clearing();
                old.clear()
            }
        }
    }

    /// Puts the folder at its destination and deletes nothing: a rename for a move on
    /// one disk, else a checked copy that leaves the whole source in place for the
    /// caller to clear. Output: whether a source is left to clear, or the refusal code
    /// with the source as it was and no partial folder showing.
    pub(super) fn place(self, tally: &Tally) -> Result<Placed, EngineError> {
        tally.go_on()?;
        if fs::symlink_metadata(&self.destination).is_ok() {
            return Err(refused("home_destination_exists"));
        }
        match self.mode {
            AddMode::Move => match fs::rename(&self.source, &self.destination) {
                Ok(()) => Ok(Placed::Whole),
                Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                    self.place_by_copy(tally)
                }
                Err(e) if e.kind() == std::io::ErrorKind::Deadlock => {
                    eprintln!("home_move_by_copy cause=edeadlk");
                    self.place_by_copy(tally)
                }
                Err(e) => Err(failed_step("rename", &e, "home_move_failed")),
            },
            AddMode::Copy => copy_into(
                &self.source,
                &self.destination,
                Copying::Standalone,
                self.bounds,
                tally,
            )
            .map(|_| Placed::Whole),
        }
    }

    /// The copy a move falls back to across disks and out of iCloud Drive: copies every
    /// entry and checks the copy against the source, which stays whole. Output: the
    /// source to clear, with what the check matched, or the refusal code.
    pub(super) fn place_by_copy(self, tally: &Tally) -> Result<Placed, EngineError> {
        assert_eq!(self.mode, AddMode::Move);
        if fs::symlink_metadata(&self.destination).is_ok() {
            return Err(refused("home_destination_exists"));
        }
        let copied = copy_into(
            &self.source,
            &self.destination,
            Copying::Exact,
            self.bounds,
            tally,
        )?;
        Ok(Placed::Copied(OldSource {
            source: self.source,
            landed: self.destination,
            verified: copied.verified,
            left: copied.left,
            bounds: self.bounds,
        }))
    }
}

/// What placing a folder left behind: nothing (a rename, or a Copy whose source stays on
/// purpose), or the whole source of a move that went by copy, still to be cleared.
#[derive(Debug)]
pub enum Placed {
    Whole,
    Copied(OldSource),
}

/// The source of a move that went by copy: the folder, the copy it landed as, what the
/// check of the copy matched, the rebuildable folders the copy left out, which stay, and the
/// bounds of the walk. Clearing it deletes only what the check matched and what still
/// equals its landed copy.
#[derive(Debug)]
pub struct OldSource {
    source: PathBuf,
    landed: PathBuf,
    verified: Verified,
    left: Vec<PathBuf>,
    bounds: CopyBounds,
}

impl OldSource {
    /// The folder the move left behind.
    pub fn folder(&self) -> &Path {
        &self.source
    }

    /// Deletes the source entries the check matched and that are still as it saw them,
    /// then each folder left empty. Output: Ok once the source is gone, else
    /// `home_move_source_left` with every other entry kept in place.
    pub fn clear(self) -> Result<(), EngineError> {
        assert!(self.source.is_absolute());
        assert!(self.landed.is_absolute());
        make_writable_but(&self.source, &self.left).map_err(|_| source_left(1))?;
        if !self.left.is_empty() {
            eprintln!("home_move_left_out folders={}", self.left.len());
        }
        remove_verified(
            &self.source,
            &self.landed,
            &self.verified,
            self.bounds,
            &self.left,
        )
    }
}

/// A checked plan to move every top-level folder of the projects home to a
/// new home. Built only by `plan_move`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePlan {
    from: PathBuf,
    to: PathBuf,
    folders: Vec<String>,
    engine_root: Option<PathBuf>,
    database: Option<PathBuf>,
}

impl MovePlan {
    pub(super) fn new(from: PathBuf, to: PathBuf, folders: Vec<String>) -> Self {
        assert!(from.is_absolute() && to.is_absolute());
        assert_ne!(from, to);
        Self {
            from,
            to,
            folders,
            engine_root: None,
            database: None,
        }
    }

    /// The plan with the engine data folder its new home was checked against. Input: the
    /// folder. Output: the plan.
    pub(super) fn within(mut self, engine_root: &Path) -> Self {
        self.engine_root = Some(engine_root.to_path_buf());
        self
    }

    /// The plan with the engine database the served move reads its pending row from. Input:
    /// the database path. Output: the plan.
    pub(crate) fn on(mut self, database: &Path) -> Self {
        self.database = Some(database.to_path_buf());
        self
    }

    /// Moves every folder through the projects plugin's home move, the plugin holding only
    /// the pick's id. Input: the pick's id. Output: Ok when all moved, else the refusal
    /// code.
    pub(crate) fn run_by_plugin(self, pick: u64) -> Result<(), EngineError> {
        let (Some(database), Some(engine_root)) = (&self.database, &self.engine_root) else {
            panic!("a served home move plan names its database and engine data folder");
        };
        let unavailable = |_| refused("home_move_failed");
        let db = rusqlite::Connection::open_with_flags(
            database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(unavailable)?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(unavailable)?;
        crate::sdk_fs::move_home(&db, engine_root, pick).map(|_| ())
    }

    /// The new home every folder moves to.
    pub fn destination(&self) -> &Path {
        &self.to
    }

    /// The names of the folders this plan moves.
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    /// Moves each folder in turn, as AddPlan's Move does. When one fails,
    /// the folders already moved are moved back; a folder whose checked copy
    /// landed but whose source could not be fully deleted is first made whole
    /// from that copy. Output: Ok when all moved, the first failure's code when
    /// everything went back (`home_move_failed` for a folder made whole), or
    /// `home_move_partial` when a folder could not be moved back.
    pub fn run(self) -> Result<(), EngineError> {
        let mut moved: Vec<&String> = Vec::with_capacity(self.folders.len());
        for name in &self.folders {
            let step = AddPlan::new(
                self.from.join(name),
                self.to.join(name),
                AddMode::Move,
                COPY_BOUNDS,
            );
            if let Err(mut failure) = step.run() {
                if failure.0 == "home_move_source_left" {
                    failure = match restore(&self.to.join(name), &self.from.join(name)) {
                        Ok(()) => refused("home_move_failed"),
                        Err(_) => refused("home_move_partial"),
                    };
                }
                for back in moved.into_iter().rev() {
                    let undo = AddPlan::new(
                        self.to.join(back),
                        self.from.join(back),
                        AddMode::Move,
                        COPY_BOUNDS,
                    );
                    if undo.run().is_err() {
                        return Err(refused("home_move_partial"));
                    }
                }
                return Err(failure);
            }
            moved.push(name);
        }
        assert_eq!(moved.len(), self.folders.len());
        Ok(())
    }
}

/// Moves a folder by copying it, checking every entry of the copy against the
/// source, and deleting the source only after that check passes.
/// Input: the real source folder and a free destination path. Output: Ok, or
/// `home_copy_unverified` with the source untouched, or `home_move_source_left`
/// when the folder landed but part of the source could not be deleted.
pub fn move_by_copy(source: &Path, destination: &Path) -> Result<(), EngineError> {
    move_within(source, destination, COPY_BOUNDS)
}

/// `move_by_copy` within the given bounds: only source entries the check of the copy
/// matched, and still as it saw them, are removed. Inputs: the source, the destination and
/// the bounds. Output: as `move_by_copy`.
fn move_within(source: &Path, destination: &Path, bounds: CopyBounds) -> Result<(), EngineError> {
    let copied = copy_into(
        source,
        destination,
        Copying::Exact,
        bounds,
        &Tally::default(),
    )?;
    make_writable_but(source, &copied.left).map_err(|_| source_left(1))?;
    remove_verified(source, destination, &copied.verified, bounds, &copied.left)
}

/// The source files and links a move's check found equal in the copy, each under a hash of
/// its path with the stamp it had when checked and whether that stamp is unproven, its
/// modify time being within [`STAMP_SETTLE`] of the check. The move deletes only entries
/// still carrying that stamp, so a file iCloud syncs in or changes after the check stays;
/// an entry with an unproven stamp, or whose change time moved, must also still equal its
/// landed copy. Two paths sharing a hash keep one stamp, so the other entry stays too.
#[derive(Debug, Default)]
struct Verified(HashMap<u64, (Stamp, bool)>);

impl Verified {
    fn key(path: &Path) -> u64 {
        BuildHasherDefault::<DefaultHasher>::default().hash_one(path)
    }

    fn record(&mut self, path: &Path, metadata: &fs::Metadata) {
        assert!(!metadata.is_dir() || metadata.file_type().is_symlink());
        if let Some(checked) = stamp(metadata) {
            let unproven = checked.modified_since(SystemTime::now(), STAMP_SETTLE);
            self.0.insert(Self::key(path), (checked, unproven));
        }
    }

    /// Tells whether a source entry may be deleted: it is still the entry the check stamped,
    /// with its size and modify time ([`Stamp::same_entry`]), and when that stamp is
    /// unproven or the entry's change time moved since, its bytes, or its target for a
    /// link, still equal the landed copy's, read now. Inputs: the entry, its own metadata
    /// with links not followed, the source folder and the landed folder. Output: the
    /// answer; false when anything cannot be read.
    fn removable(
        &self,
        path: &Path,
        metadata: &fs::Metadata,
        source: &Path,
        landed: &Path,
    ) -> bool {
        assert!(!metadata.is_dir() || metadata.file_type().is_symlink());
        assert!(source.is_absolute());
        let Some((checked, unproven)) = self.0.get(&Self::key(path)) else {
            return false;
        };
        let Some(now) = stamp(metadata) else {
            return false;
        };
        if !now.same_entry(checked) {
            return false;
        }
        if !unproven && now == *checked {
            return true;
        }
        let Ok(below) = path.strip_prefix(source) else {
            return false;
        };
        let copy = landed.join(below);
        if metadata.file_type().is_symlink() {
            return fs::read_link(path)
                .is_ok_and(|target| fs::read_link(&copy).is_ok_and(|kept| kept == target));
        }
        fs::symlink_metadata(&copy).is_ok_and(|kept| {
            kept.is_file() && same_bytes((path, metadata), (copy.as_path(), &kept)).unwrap_or(false)
        })
    }
}

/// Deletes the files and links of a moved source that still carry the stamp its check saw
/// ([`Verified::removable`]), then each folder left empty, deepest first. An entry the
/// check never saw or that changed since, such as a file iCloud synced in or one rewritten
/// within the same clock tick, stays with its folders. A rebuildable folder the copy left
/// out stays whole with the folders holding it, not counted as kept. Inputs: the source,
/// the landed copy, what the check matched, the bounds and the folders left out. Output: Ok
/// once the rest is gone, else `home_move_source_left`, logged with the count kept.
fn remove_verified(
    source: &Path,
    landed: &Path,
    verified: &Verified,
    bounds: CopyBounds,
    left: &[PathBuf],
) -> Result<(), EngineError> {
    assert!(source.is_absolute());
    let mut folders = vec![source.to_path_buf()];
    let mut stack = vec![(source.to_path_buf(), 0usize)];
    let mut entries = 0u64;
    let mut kept = 0u64;
    while let Some((folder, depth)) = stack.pop() {
        let Ok(listing) = fs::read_dir(&folder) else {
            kept += 1;
            continue;
        };
        for entry in listing {
            entries += 1;
            if entries > bounds.entries {
                return Err(source_left(kept + 1));
            }
            let Ok(path) = entry.map(|entry| entry.path()) else {
                kept += 1;
                continue;
            };
            if left.contains(&path) {
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                kept += 1;
                continue;
            };
            let inner = metadata.is_dir() && !metadata.file_type().is_symlink();
            if inner && !super::icloud::dataless(&metadata) && depth < bounds.depth {
                folders.push(path.clone());
                stack.push((path, depth + 1));
            } else if inner
                || !verified.removable(&path, &metadata, source, landed)
                || fs::remove_file(&path).is_err()
            {
                kept += 1;
            }
        }
    }
    for folder in folders.iter().rev() {
        let holds_left = left.iter().any(|stays| stays.starts_with(folder));
        if !holds_left && fs::remove_dir(folder).is_err() {
            kept += 1;
        }
    }
    assert!(entries <= bounds.entries);
    assert_eq!(folders.first().map(PathBuf::as_path), Some(source));
    if kept > 0 {
        return Err(source_left(kept));
    }
    Ok(())
}

fn source_left(kept: u64) -> EngineError {
    assert!(kept > 0);
    eprintln!("home_move_source_left kept={kept}");
    refused("home_move_source_left")
}

/// Makes a source whole again after `move_by_copy` landed its checked copy
/// but could not delete all of the source, then removes the copy.
/// Input: the complete copy and what is left of the source. Output: Ok once
/// the source matches the copy again and the copy is gone; otherwise the code
/// of the step that failed, with nothing taken from the source.
pub(super) fn restore(copy: &Path, source: &Path) -> Result<(), EngineError> {
    fill_tree(copy, source)?;
    verify_tree(copy, source)?;
    make_writable(copy)
        .and_then(|()| fs::remove_dir_all(copy))
        .map_err(|_| refused("home_move_partial"))
}

/// Copies back every entry of `copy` missing from `target` without following links, each
/// read through the folder of `copy` it was listed in and made through the folder of
/// `target` opened from its root with no link followed, only where nothing holds its name,
/// then gives each folder of `target` its counterpart's permissions through its own handle
/// (RV-DS241-40, RV-DS241-41, DS-INTAKE). Input: a complete copy and a partly deleted folder
/// it was copied from. Output: Ok, or the refusal codes of `copy_tree`; entries still in
/// `target` are kept for `verify_tree` to compare.
fn fill_tree(copy: &Path, target: &Path) -> Result<(), EngineError> {
    let failed = |e: std::io::Error| copy_failed("refill", &e, false);
    if fs::symlink_metadata(target).is_err() {
        return copy_tree(copy, target);
    }
    let root = fs::symlink_metadata(copy).map_err(failed)?;
    let mut folders = vec![(PathBuf::new(), root.clone())];
    let mut stack = vec![(PathBuf::new(), 0usize, root)];
    let mut entries = 0u64;
    while let Some((below, depth, seen)) = stack.pop() {
        #[cfg(all(test, unix))]
        if depth > 0 {
            run_step(&BEFORE_REFILL_FOLDER);
        }
        let folder = SourceFolder::open(copy, &below, &seen).map_err(failed)?;
        let into = TargetFolder::open(target, &below).map_err(failed)?;
        let from = copy.join(&below);
        for name in folder.names().map_err(failed)? {
            entries += 1;
            if entries > ENTRIES_MAX {
                return Err(refused("home_copy_too_large"));
            }
            let name = name.map_err(failed)?;
            let path = from.join(&name);
            let metadata = fs::symlink_metadata(&path).map_err(failed)?;
            let kind = metadata.file_type();
            let held = into.holds(&name).map_err(failed)?;
            if kind.is_dir() {
                if held == Held::Other {
                    continue;
                }
                if depth + 1 > DEPTH_MAX {
                    return Err(refused("home_copy_too_large"));
                }
                if held == Held::Nothing {
                    into.make_folder(&name).map_err(failed)?;
                }
                folders.push((below.join(&name), metadata.clone()));
                stack.push((below.join(&name), depth + 1, metadata));
            } else if !kind.is_symlink() && !kind.is_file() {
                return Err(refused("home_copy_special_file"));
            } else if held != Held::Nothing {
                continue;
            } else if kind.is_symlink() {
                let link = folder.read_link(&name).map_err(failed)?;
                into.make_link(&name, &path, link).map_err(failed)?;
            } else {
                folder.copy_file(&name, &metadata, &into).map_err(failed)?;
            }
        }
    }
    for (below, wanted) in folders.into_iter().rev() {
        let folder = TargetFolder::open(target, &below).map_err(failed)?;
        if permission_bits(&folder.metadata().map_err(failed)?) != permission_bits(&wanted) {
            folder.set_mode(wanted.permissions()).map_err(failed)?;
        }
    }
    assert!(entries <= ENTRIES_MAX);
    Ok(())
}

/// How `copy_into` copies: every entry, checked against the source afterwards, for a
/// move; or as a standalone repository for a Copy, leaving out the git worktree links
/// that would still tie the copy to the source (see `left_out`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copying {
    Exact,
    Standalone,
}

/// What a copy into the home did: the source entries its check found equal, empty for a
/// Copy, and the rebuildable folders it left out at the source.
#[derive(Debug, Default)]
struct Copied {
    verified: Verified,
    left: Vec<PathBuf>,
}

fn copy_into(
    source: &Path,
    destination: &Path,
    how: Copying,
    bounds: CopyBounds,
    tally: &Tally,
) -> Result<Copied, EngineError> {
    let parent = destination
        .parent()
        .ok_or_else(|| refused("home_copy_failed"))?;
    let mut token = [0u8; 8];
    getrandom::fill(&mut token).map_err(|_| refused("home_copy_failed"))?;
    let staging = parent.join(format!(
        ".crazyagent-adding-{}",
        token.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    let left = std::cell::RefCell::new(Vec::new());
    let look = |path: &Path| fs::symlink_metadata(path);
    let leave = |path: &Path, kind: fs::FileType| {
        let out = kind.is_dir()
            && bounds.skip_rebuildable
            && fs::symlink_metadata(path).is_ok_and(|metadata| {
                super::icloud::left_behind(source, path, &metadata, bounds, &look)
            });
        if out {
            left.borrow_mut().push(path.to_path_buf());
        }
        out
    };
    let result = match how {
        Copying::Exact => copy_entries(source, &staging, &leave, bounds, tally)
            .and_then(|()| verify_within(source, &staging, bounds, tally, &left.borrow())),
        Copying::Standalone => copy_entries(
            source,
            &staging,
            &|path, kind| left_out(source, path, kind) || leave(path, kind),
            bounds,
            tally,
        )
        .map(|()| Verified::default()),
    }
    .and_then(|verified| {
        if fs::symlink_metadata(destination).is_ok() {
            return Err(refused("home_destination_exists"));
        }
        fs::rename(&staging, destination)
            .map(|()| Copied {
                verified,
                left: left.take(),
            })
            .map_err(|e| failed_step("place", &e, "home_copy_failed"))
    });
    if result.is_err() && fs::symlink_metadata(&staging).is_ok() {
        let _ = make_writable(&staging);
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// The owner line for `home_permission_denied` on macOS, where privacy settings or the
/// folder's permissions refuse CrazyAgent.
#[cfg(target_os = "macos")]
pub(super) const PERMISSION_DENIED: &str = "macOS did not let CrazyAgent read or move this folder. Allow CrazyAgent in System Settings > Privacy & Security > Files and Folders, check the folder's permissions, then try again. Nothing was removed.";
/// The owner line for `home_permission_denied` on Linux and Windows, where the folder's
/// permissions refuse CrazyAgent.
#[cfg(not(target_os = "macos"))]
pub(super) const PERMISSION_DENIED: &str = "CrazyAgent couldn't read or move this folder: its permissions don't allow it. Check the folder's owner and permissions, then try again. Nothing was removed.";

/// The refusal for one failed step of an add, logged by step and errno, never by path: a
/// file still only in iCloud (EDEADLK, what macOS answers a launchd agent that may not
/// download it), a folder macOS privacy or its permissions keep CrazyAgent from (EPERM,
/// EACCES), or else the step's own code. Inputs: the step, the error and that code.
/// Output: the refusal.
pub(super) fn failed_step(step: &str, error: &std::io::Error, other: &'static str) -> EngineError {
    assert!(!step.is_empty() && other.starts_with("home_"));
    let code = match error.kind() {
        std::io::ErrorKind::Deadlock => "home_icloud_not_downloaded",
        std::io::ErrorKind::PermissionDenied => "home_permission_denied",
        _ => other,
    };
    let errno = error.raw_os_error().unwrap_or(0);
    eprintln!("home_add_step_failed step={step} code={code} errno={errno}");
    refused(code)
}

/// The refusal for one failed step of a copy or a refill, logged as [`failed_step`] logs:
/// `home_copy_entry_swapped` for an entry replaced or swapped for a link while the walk ran,
/// and for anything a refill met where nothing was; `home_copy_names_fold` for a copy that
/// met a name its target holds already, a second source name the target folds into one by
/// case or normalization; else [`failed_step`]'s code. Inputs: the step, the error and
/// whether a name held already is a fold. Output: the refusal.
fn copy_failed(step: &str, error: &std::io::Error, fold: bool) -> EngineError {
    assert!(!step.is_empty());
    let errno = error.raw_os_error().unwrap_or(0);
    let held = error.kind() == std::io::ErrorKind::AlreadyExists;
    if is_swapped(error) || (held && !fold) {
        eprintln!("home_add_step_failed step={step} code=home_copy_entry_swapped errno={errno}");
        return refused("home_copy_entry_swapped");
    }
    if held {
        eprintln!("home_add_step_failed step={step} code=home_copy_names_fold errno={errno}");
        return refused("home_copy_names_fold");
    }
    failed_step(step, error, "home_copy_failed")
}

/// The refusal for a placeholder an add step met: its data lives only in iCloud, and
/// reading it would fail or fetch it, so nothing of it is copied, checked or deleted.
/// Input: the step. Output: `home_icloud_not_downloaded`, logged by step, never by path.
fn still_in_icloud(step: &str) -> EngineError {
    assert!(!step.is_empty());
    eprintln!("home_add_step_failed step={step} code=home_icloud_not_downloaded cause=dataless");
    refused("home_icloud_not_downloaded")
}

/// The most entries of one folder the staging sweep reads.
const STAGING_SCAN_MAX: usize = 65_536;

/// Removes the staging folders that adds and New Projects cut short by an engine stop left
/// directly in a folder, links never followed. Run at engine start, before any add or New
/// Project plans, so none is live. Input: the folder, the projects home. Output: how many
/// were removed.
pub fn sweep_staging(folder: &Path) -> usize {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.take(STAGING_SCAN_MAX).flatten() {
        if !staging_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let real = fs::symlink_metadata(&path)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if !real {
            continue;
        }
        let _ = make_writable(&path);
        match fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            Err(e) => eprintln!(
                "home_staging_not_removed errno={}",
                e.raw_os_error().unwrap_or(0)
            ),
        }
    }
    assert!(removed <= STAGING_SCAN_MAX);
    removed
}

/// True for a name only the engine gives a staging folder: an add's `.crazyagent-adding-`
/// name, or a New Project's `.crazyagent-new-` followed by the engine's 64-hex id. Input:
/// the entry's name. Output: the answer.
fn staging_name(name: &str) -> bool {
    assert!(!name.is_empty());
    let id = name.strip_prefix(".crazyagent-new-");
    let new = id.is_some_and(crate::engine::owner::is_hex_id);
    assert!(!new || name.len() == ".crazyagent-new-".len() + 64);
    new || name.starts_with(".crazyagent-adding-")
}

/// Where an add an engine stop cut short stands on disk, read without changing anything:
/// `done` once the folder is a real folder at its destination (and, for a move, gone from
/// its old place), `home_move_source_left` for a move that landed while part of the old
/// folder is still there, else `home_add_interrupted`, nothing moved. Inputs: the source,
/// the destination and whether it was a move. Output: the code.
pub fn add_left(source: &Path, destination: &Path, moving: bool) -> &'static str {
    assert!(source.is_absolute() && destination.is_absolute());
    let landed = fs::symlink_metadata(destination)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
    let left = fs::symlink_metadata(source).is_ok();
    match (landed, moving && left) {
        (false, _) => "home_add_interrupted",
        (true, true) => "home_move_source_left",
        (true, false) => "done",
    }
}

/// Lets the owner delete a whole tree: adds owner read, write and search to its root and to
/// each folder below, each changed through its parent's handle and then opened from the root
/// with no link followed, so a folder swapped for a link is left as it is, never walked
/// through (DS-INTAKE). Input: the tree's root. Output: Ok, or the I/O error.
fn make_writable(root: &Path) -> std::io::Result<()> {
    make_writable_but(root, &[])
}

/// [`make_writable`] that leaves the given folders and all below them as they are, the
/// rebuildable folders a move left at its source. Inputs: the tree's root and the folders.
/// Output: Ok, or the I/O error.
fn make_writable_but(root: &Path, left: &[PathBuf]) -> std::io::Result<()> {
    writable_folder(root)?;
    let mut stack = vec![PathBuf::new()];
    while let Some(below) = stack.pop() {
        let folder = match TargetFolder::open(root, &below) {
            Err(error) if is_swapped(&error) && !below.as_os_str().is_empty() => continue,
            opened => opened?,
        };
        for name in folder.names()? {
            let name = name?;
            #[cfg(all(test, unix))]
            run_step(&BEFORE_WRITABLE_FOLDER);
            if left.contains(&root.join(&below).join(&name)) {
                continue;
            }
            if folder.open_up(&name)? {
                stack.push(below.join(name));
            }
        }
    }
    Ok(())
}

/// Copies a folder tree without following links.
/// Input: a real source folder and a target path that does not exist yet.
/// Output: Ok with files, folders and their permissions copied and every
/// symlink recreated as the same symlink, never followed out of the source;
/// `home_copy_special_file` for devices, pipes or sockets, and
/// `home_copy_too_large` past the entry or depth bound.
pub fn copy_tree(source: &Path, target: &Path) -> Result<(), EngineError> {
    copy_entries(
        source,
        target,
        &|_, _| false,
        COPY_BOUNDS,
        &Tally::default(),
    )
}

/// The skip rule of a standalone copy, asked for each entry below the source root.
/// Inputs: the source root, the entry and its type. Output: true for a git folder's
/// `worktrees` admin folder (the main `.git`, a nested repository's or a submodule's)
/// and for a linked worktree checkout: a folder whose `.git` is a link, or a file not
/// pointing relatively inside the source at a git folder other than a worktree admin.
fn left_out(root: &Path, path: &Path, kind: fs::FileType) -> bool {
    if !kind.is_dir() {
        return false;
    }
    if path.file_name() == Some(std::ffi::OsStr::new("worktrees"))
        && path.parent().is_some_and(git_folder)
    {
        return true;
    }
    let link = path.join(".git");
    match fs::symlink_metadata(&link) {
        Err(_) => false,
        Ok(metadata) if metadata.file_type().is_symlink() => true,
        Ok(metadata) if metadata.is_dir() => false,
        Ok(_) => !gitdir_inside(root, path, &link),
    }
}

/// True for a folder holding git's own data, as git itself tells one: a `HEAD` file
/// and `objects` and `refs` folders, none of them links.
fn git_folder(folder: &Path) -> bool {
    let plain = |name: &str, folder_wanted: bool| {
        fs::symlink_metadata(folder.join(name)).is_ok_and(|metadata| {
            !metadata.file_type().is_symlink() && metadata.is_dir() == folder_wanted
        })
    };
    plain("HEAD", false) && plain("objects", true) && plain("refs", true)
}

/// True when the `gitdir:` line of a `.git` file in `folder` is a relative path, its
/// `..` parts leading, that stays inside `root` and does not name a worktree admin
/// folder (`<git folder>/worktrees/<name>`), as a submodule's does. Inputs: the source
/// root, the folder and its `.git` file. Output: false otherwise, or unreadable.
fn gitdir_inside(root: &Path, folder: &Path, file: &Path) -> bool {
    let Some(text) = crate::platform::read_plain_file(file, GITDIR_FILE_BYTES_MAX) else {
        return false;
    };
    let Some(target) = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|target| !target.is_empty())
    else {
        return false;
    };
    let mut resolved = folder.to_path_buf();
    let mut named = false;
    for part in Path::new(target).components() {
        match part {
            std::path::Component::ParentDir if !named => {
                if !resolved.pop() {
                    return false;
                }
            }
            std::path::Component::Normal(name) => {
                named = true;
                resolved.push(name);
            }
            std::path::Component::CurDir => {}
            _ => return false,
        }
    }
    let admin = resolved.parent().is_some_and(|parent| {
        parent.file_name() == Some(std::ffi::OsStr::new("worktrees"))
            && parent.parent().is_some_and(git_folder)
    });
    named && resolved.starts_with(root) && resolved != root && !admin
}

/// Copies a folder tree without following links, leaving out each entry `skip` names.
/// Each source and target folder is opened from its root with no link followed and each
/// entry is read or made through it, so an entry swapped for a link meanwhile is refused,
/// never read or written through (RV-DS241-41, DS-INTAKE), and each entry is made only where
/// nothing holds its name, so a link copied under a name that differs only in case is never
/// written through (RV-DS241-40). Inputs: a real source folder, a target path that does not
/// exist yet, the skip rule and the bounds. Output: as `copy_tree`.
fn copy_entries(
    source: &Path,
    target: &Path,
    skip: &dyn Fn(&Path, fs::FileType) -> bool,
    bounds: CopyBounds,
    tally: &Tally,
) -> Result<(), EngineError> {
    let failed = |e: std::io::Error| copy_failed("copy", &e, true);
    let root = fs::symlink_metadata(source).map_err(failed)?;
    if !root.is_dir() || root.file_type().is_symlink() {
        return Err(refused("home_source_not_folder"));
    }
    if super::icloud::dataless(&root) {
        return Err(still_in_icloud("copy"));
    }
    tally.go_on()?;
    let mut copied = 0u64;
    fs::create_dir(target).map_err(failed)?;
    private_folder(target).map_err(failed)?;
    let mut folders = vec![(PathBuf::new(), root.permissions())];
    let mut stack = vec![(PathBuf::new(), 0usize, root)];
    let mut entries = 0u64;
    while let Some((below, depth, seen)) = stack.pop() {
        let folder = SourceFolder::open(source, &below, &seen).map_err(failed)?;
        let into = TargetFolder::open(target, &below).map_err(failed)?;
        let from = source.join(&below);
        for name in folder.names().map_err(failed)? {
            entries += 1;
            if entries > bounds.entries {
                return Err(refused("home_copy_too_large"));
            }
            tally.go_on()?;
            let name = name.map_err(failed)?;
            let path = from.join(&name);
            let metadata = fs::symlink_metadata(&path).map_err(failed)?;
            let kind = metadata.file_type();
            if skip(&path, kind) {
                continue;
            }
            if super::icloud::dataless(&metadata) {
                return Err(still_in_icloud("copy"));
            }
            if kind.is_symlink() {
                let link = folder.read_link(&name).map_err(failed)?;
                into.make_link(&name, &path, link).map_err(failed)?;
            } else if kind.is_dir() {
                if depth + 1 > bounds.depth {
                    return Err(refused("home_copy_too_large"));
                }
                into.make_folder(&name).map_err(failed)?;
                folders.push((below.join(&name), metadata.permissions()));
                stack.push((below.join(&name), depth + 1, metadata));
            } else if kind.is_file() {
                folder.copy_file(&name, &metadata, &into).map_err(failed)?;
            } else {
                return Err(refused("home_copy_special_file"));
            }
            copied += 1;
            tally.copied.fetch_add(1, Ordering::SeqCst);
        }
    }
    for (below, permissions) in folders.into_iter().rev() {
        TargetFolder::open(target, &below)
            .and_then(|folder| folder.set_mode(permissions))
            .map_err(failed)?;
    }
    assert!(entries <= bounds.entries);
    assert!(copied <= entries);
    Ok(())
}

/// Checks that a copy matches its source entry by entry.
/// Input: the source and the copy. Output: Ok when both hold the same names,
/// kinds, permission bits, symlink targets and file bytes; otherwise
/// `home_copy_unverified`.
pub fn verify_tree(source: &Path, copy: &Path) -> Result<(), EngineError> {
    verify_within(source, copy, COPY_BOUNDS, &Tally::default(), &[]).map(drop)
}

/// `verify_tree` within the given bounds, passing over the rebuildable folders the copy left
/// out. Inputs: the source, the copy, the bounds, the tally and those folders. Output: the
/// source files and links found equal, or the code of `verify_tree`, or
/// `home_icloud_not_downloaded` for a source entry whose data lives only in iCloud.
fn verify_within(
    source: &Path,
    copy: &Path,
    bounds: CopyBounds,
    tally: &Tally,
    skipped: &[PathBuf],
) -> Result<Verified, EngineError> {
    let differs = || refused("home_copy_unverified");
    let mut verified = Verified::default();
    let mut stack = vec![(source.to_path_buf(), copy.to_path_buf(), 0usize)];
    let mut entries = 0u64;
    let mut checked = 0u64;
    while let Some((left, right, depth)) = stack.pop() {
        tally.go_on()?;
        checked += 1;
        tally.checked.fetch_add(1, Ordering::SeqCst);
        let a = fs::symlink_metadata(&left).map_err(|_| differs())?;
        let b = fs::symlink_metadata(&right).map_err(|_| differs())?;
        if super::icloud::dataless(&a) {
            return Err(still_in_icloud("verify"));
        }
        if a.file_type().is_symlink() != b.file_type().is_symlink()
            || a.is_dir() != b.is_dir()
            || a.is_file() != b.is_file()
        {
            return Err(differs());
        }
        if a.file_type().is_symlink() {
            if fs::read_link(&left).ok() != fs::read_link(&right).ok() {
                return Err(differs());
            }
            verified.record(&left, &a);
            continue;
        }
        if permission_bits(&a) != permission_bits(&b) {
            return Err(differs());
        }
        if a.is_file() {
            if a.len() != b.len() || !same_bytes((left.as_path(), &a), (right.as_path(), &b))? {
                return Err(differs());
            }
            verified.record(&left, &a);
            continue;
        }
        if depth > bounds.depth {
            return Err(differs());
        }
        let names = |folder: &Path| -> Result<Vec<std::ffi::OsString>, EngineError> {
            let mut names = Vec::new();
            for entry in fs::read_dir(folder).map_err(|_| differs())? {
                names.push(entry.map_err(|_| differs())?.file_name());
            }
            names.sort();
            Ok(names)
        };
        let mut left_names = names(&left)?;
        left_names.retain(|name| !skipped.contains(&left.join(name)));
        if left_names != names(&right)? {
            return Err(differs());
        }
        for name in left_names {
            entries += 1;
            if entries > bounds.entries {
                return Err(differs());
            }
            stack.push((left.join(&name), right.join(&name), depth + 1));
        }
    }
    assert!(verified.0.len() as u64 <= entries + 1);
    assert_eq!(checked, entries + 1);
    Ok(verified)
}

/// Compares the bytes of a source file and its copy, each opened only as the file its
/// listing showed and never through a link at its path (RV-DS241-41). Inputs: each path
/// with its listed metadata. Output: whether the bytes match, or `home_copy_unverified`.
fn same_bytes(
    left: (&Path, &fs::Metadata),
    right: (&Path, &fs::Metadata),
) -> Result<bool, EngineError> {
    let open = |(path, seen): (&Path, &fs::Metadata)| {
        open_seen(path, seen).map_err(|_| refused("home_copy_unverified"))
    };
    let (mut a, mut b) = (open(left)?, open(right)?);
    let mut first = vec![0u8; CHUNK_BYTES];
    let mut second = vec![0u8; CHUNK_BYTES];
    loop {
        let read = a
            .read(&mut first)
            .map_err(|_| refused("home_copy_unverified"))?;
        if read == 0 {
            let mut probe = [0u8; 1];
            return Ok(b
                .read(&mut probe)
                .map_err(|_| refused("home_copy_unverified"))?
                == 0);
        }
        b.read_exact(&mut second[..read])
            .map_err(|_| refused("home_copy_unverified"))?;
        if first[..read] != second[..read] {
            return Ok(false);
        }
    }
}

/// What `folder_size` found in a folder: the bytes of its files, how many of its entries
/// are placeholders whose data lives only in iCloud, counted without listing a placeholder
/// folder, so a folder inside one counts once, and the rebuildable folders an add leaves
/// out because they still need downloading, counted in neither, the first
/// `SKIPPED_LISTED_MAX` named and the rest counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measured {
    pub bytes: u64,
    pub placeholders: u64,
    pub skipped: super::icloud::SkippedFolders,
}

/// Adds up the bytes of the files in a folder without following links, and counts its
/// iCloud placeholders; a folder that is a placeholder itself counts as one. A rebuildable
/// folder an add would leave out is named with its file count instead (DEC-198).
/// Input: the owner's path text and the time by which to give up. Output: the measure,
/// `folder_size_unsafe` for `/`, the user's home folder or any folder holding it,
/// `folder_size_unreadable`, `folder_size_timeout` or `folder_size_too_large` past the
/// entry bound.
pub fn folder_size(path: &str, deadline: Instant) -> Result<Measured, EngineError> {
    path_text(path, "folder_size_path_invalid")?;
    let root = real_folder(
        Path::new(path),
        "folder_size_unreadable",
        "folder_size_unsafe",
    )?;
    if holds_owner_home(&root, &owner_home()?) {
        return Err(refused("folder_size_unsafe"));
    }
    let top = fs::symlink_metadata(&root).map_err(|_| refused("folder_size_unreadable"))?;
    if super::icloud::dataless(&top) {
        return Ok(Measured {
            bytes: 0,
            placeholders: 1,
            skipped: super::icloud::SkippedFolders::default(),
        });
    }
    let look = |path: &Path| fs::symlink_metadata(path);
    let census_bounds = CopyBounds {
        skip_rebuildable: true,
        ..COPY_BOUNDS
    };
    let mut bytes = 0u64;
    let mut placeholders = 0u64;
    let mut skipped = super::icloud::SkippedFolders::default();
    let mut entries = 0u64;
    let mut stack = vec![root.clone()];
    while let Some(folder) = stack.pop() {
        let listing = fs::read_dir(&folder).map_err(|_| refused("folder_size_unreadable"))?;
        for entry in listing {
            entries += 1;
            if entries > ENTRIES_MAX {
                return Err(refused("folder_size_too_large"));
            }
            if entries.is_multiple_of(DEADLINE_EVERY) && Instant::now() >= deadline {
                return Err(refused("folder_size_timeout"));
            }
            let entry = entry.map_err(|_| refused("folder_size_unreadable"))?;
            let path = entry.path();
            let metadata =
                fs::symlink_metadata(&path).map_err(|_| refused("folder_size_unreadable"))?;
            let placeholder = super::icloud::dataless(&metadata);
            let inner = metadata.is_dir() && !metadata.file_type().is_symlink();
            if inner && super::icloud::rebuildable(&root, &path, &look) {
                let held = match placeholder {
                    true => None,
                    false => Some(
                        super::icloud::census(&path, 0, census_bounds, &look).map_err(|e| {
                            refused(match e.0.as_str() {
                                "home_copy_too_large" => "folder_size_too_large",
                                _ => "folder_size_unreadable",
                            })
                        })?,
                    ),
                };
                entries = entries.saturating_add(held.map_or(0, |held| held.entries));
                if entries > ENTRIES_MAX {
                    return Err(refused("folder_size_too_large"));
                }
                match held {
                    Some(held) if held.placeholders == 0 => {
                        bytes = bytes.saturating_add(held.bytes)
                    }
                    _ => skipped.push(super::icloud::Skipped {
                        path: super::icloud::shown(&root, &path),
                        files: held.map(|held| held.files),
                    }),
                }
                continue;
            }
            if placeholder {
                placeholders += 1;
            }
            if inner && !placeholder {
                stack.push(path);
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    assert!(entries <= ENTRIES_MAX);
    assert!(placeholders + skipped.len() <= entries);
    Ok(Measured {
        bytes,
        placeholders,
        skipped,
    })
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod words_tests;
