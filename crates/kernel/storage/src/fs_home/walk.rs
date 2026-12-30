use super::copy::{
    CHUNK_BYTES, CopyBounds, CopyProgress, DEPTH_MAX, ENTRIES_MAX, STAGING_SCAN_MAX, STAMP_SETTLE,
    copy_failed, failed_step, source_left, still_in_icloud,
};
use super::platform::{Entry, Held, SourceFolder, Stamp, TargetFolder, Tree, swapped};
use super::refused;
use crate::StorageError;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

#[cfg(test)]
use std::cell::Cell;
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
pub(super) type TestStep = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    pub(super) static BEFORE_WRITABLE_FOLDER: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_REFILL_FOLDER: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_CHECK_ENTRY: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_CLEAR_SOURCE: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_PLACE: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_RESTORE_CLEAR: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_CLAIM_ENTRY: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static AFTER_CLAIM_ENTRY: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static BEFORE_REMOVE_ENTRY: TestStep = const { std::cell::RefCell::new(None) };
    pub(super) static CLOCK_AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Puts this thread's clock back to the wall clock when dropped, so a row that moved it
/// ahead never leaves it moved. A row holds one for as long as it moves the clock.
#[cfg(test)]
pub(super) struct ClockReset;

#[cfg(test)]
impl Drop for ClockReset {
    fn drop(&mut self) {
        CLOCK_AHEAD.with(|ahead| ahead.set(Duration::ZERO));
    }
}

/// The time a check measures a stamp against: the wall clock. Output: the time.
#[cfg(not(test))]
fn clock() -> SystemTime {
    SystemTime::now()
}

/// The time a check measures a stamp against: the wall clock, moved ahead by what a row
/// set on this thread. Output: the time.
#[cfg(test)]
fn clock() -> SystemTime {
    SystemTime::now() + CLOCK_AHEAD.with(Cell::get)
}

/// Runs and clears the step a test set on this thread, saying so on stderr, so a row's
/// output shows the walk reached the step. Input: the step.
#[cfg(test)]
pub(super) fn run_step(step: &'static std::thread::LocalKey<TestStep>) {
    if let Some(run) = step.with(|slot| slot.borrow_mut().take()) {
        eprintln!("walk_test_step_ran");
        run();
    }
}

/// A named entry in an open folder: where a tree is read from or lands, never found by
/// its path again.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Spot<'a> {
    pub(crate) folder: &'a Tree,
    pub(crate) name: &'a OsStr,
}

impl Spot<'_> {
    /// The entry's own stat, a link not followed. Output: it, or the I/O error.
    fn entry(&self) -> std::io::Result<Entry> {
        self.folder.folder().entry(self.name)
    }

    /// Opens the entry as a tree, refusing a link or anything but a folder. Output: the
    /// tree, or the I/O error, [`swapped`] for a link or not a folder.
    fn open(&self) -> std::io::Result<Tree> {
        self.folder.below(self.name)
    }
}

/// How a copy runs: checked against its source, which is cleared after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Copying {
    Exact,
}

/// What a copy proved and left: the checked entries and the folders a hook left out,
/// each by its path below the copied folder.
#[derive(Debug, Default)]
pub(super) struct Copied {
    pub(super) verified: Verified,
    pub(super) left: Vec<PathBuf>,
}

/// A folder's device and inode.
pub(super) type FolderId = (u64, u64);

/// What is told of the folder a copy goes into, by its staging name and id: once it is made,
/// once it is filled, and right before it takes its name. A refusal ends the copy.
pub(super) type Placing<'a> = &'a dyn Fn(&OsStr, FolderId) -> Result<(), StorageError>;

/// What a copy's check matched, by path below the copied folder: the stamp of each entry
/// and of its copy, with whether it changed too recently for the stamp alone to prove it,
/// and the device and inode of each folder and of its copy.
#[derive(Debug, Default)]
pub(super) struct Verified(
    pub(super) HashMap<u64, (Stamp, Stamp, bool)>,
    HashMap<u64, (FolderId, FolderId)>,
);

impl Verified {
    /// The key of a path below the copied folder. Input: the path. Output: its hash.
    fn key(below: &Path) -> u64 {
        BuildHasherDefault::<DefaultHasher>::default().hash_one(below)
    }

    /// Records a checked entry that is not a folder, with its copy. The entry stays unproven
    /// when it or its copy was modified or changed less than the settle window before the
    /// check. Inputs: its path below the copied folder, its stat, its copy's stat and the
    /// time read before the stats.
    fn record(&mut self, below: &Path, entry: &Entry, copy: &Entry, seen: SystemTime) {
        assert!(!entry.is_dir() && !copy.is_dir());
        if let (Some(checked), Some(landed)) = (entry.stamp(), copy.stamp()) {
            let unproven = checked.modified_since(seen, STAMP_SETTLE)
                || landed.modified_since(seen, STAMP_SETTLE);
            self.0.insert(Self::key(below), (checked, landed, unproven));
        }
    }

    /// Records a checked folder and its copy by device and inode, since a folder's times move
    /// with every entry removed from it. Inputs: its path below the copied folder, its stat
    /// and its copy's stat.
    fn folder(&mut self, below: &Path, entry: &Entry, copy: &Entry) {
        if let (Some(checked), Some(landed)) = (entry.id(), copy.id()) {
            self.1.insert(Self::key(below), (checked, landed));
        }
    }

    /// Whether a folder and its copy are still the ones the check recorded. Inputs: its path
    /// below the copied folder, its stat now and its copy's stat now. Output: the answer.
    fn folder_removable(&self, below: &Path, entry: &Entry, copy: Option<&Entry>) -> bool {
        let Some((checked, landed)) = self.1.get(&Self::key(below)) else {
            return false;
        };
        entry.id().as_ref() == Some(checked) && copy.and_then(Entry::id).as_ref() == Some(landed)
    }

    /// Whether the entry `name` in a source folder still has the stamp the check recorded for
    /// it, every field but the change time equal. Inputs: the folder's path below the copied
    /// folder, the name and its stat. Output: the answer.
    fn known(&self, below: &Path, name: &OsStr, entry: &Entry) -> bool {
        let Some((checked, _, _)) = self.0.get(&Self::key(&below.join(name))) else {
            return false;
        };
        entry.stamp().is_some_and(|now| now.same_entry(checked))
    }

    /// Whether the check found the entry at a path below the copied folder too recently
    /// changed for its stamp to prove it. Input: the path. Output: the answer, or None when
    /// the check recorded no such entry.
    #[cfg(test)]
    pub(super) fn unproven(&self, below: &Path) -> Option<bool> {
        self.0
            .get(&Self::key(below))
            .map(|(_, _, unproven)| *unproven)
    }

    /// Whether a claimed entry is still the one the check matched, with its copy still in
    /// place as the check saw it, and, changed too recently to tell by its stamp, still equal
    /// to that copy. Inputs: the folder's path below the copied folder, the name, its stat
    /// before the claim and in the claim folder, the claim folder and the same folder in the
    /// copy when it opened. Output: the answer.
    fn removable(
        &self,
        below: &Path,
        name: &OsStr,
        seen: &Entry,
        claimed: &Entry,
        folder: &TargetFolder,
        copy: Option<&TargetFolder>,
    ) -> bool {
        assert!(!seen.is_dir());
        let Some((checked, landed, unproven)) = self.0.get(&Self::key(&below.join(name))) else {
            return false;
        };
        let (Some(now), Some(taken)) = (seen.stamp(), claimed.stamp()) else {
            return false;
        };
        if !now.same_entry(checked) || !taken.same_entry(&now) {
            return false;
        }
        let Some(copy) = copy else {
            return false;
        };
        let Some(kept) = copy.entry(name).ok().and_then(|kept| kept.stamp()) else {
            return false;
        };
        if !kept.same_entry(landed) {
            return false;
        }
        if !unproven && now == *checked && kept == *landed {
            return true;
        }
        if claimed.is_link() {
            return folder.read_link(name).is_ok_and(|target| {
                copy.read_link(name)
                    .is_ok_and(|kept| kept.as_os_str() == target.as_os_str())
            });
        }
        copy.entry(name).is_ok_and(|kept| {
            kept.is_file()
                && folder
                    .open_file(name, claimed)
                    .and_then(|a| copy.open_file(name, &kept).map(|b| (a, b)))
                    .ok()
                    .is_some_and(|(a, b)| same_bytes(a, b).unwrap_or(false))
        })
    }
}

/// Copies `source` into a held staging folder beside `destination`, `staging` plus a random
/// token, on Windows with the source's access list, checks it, then names it `destination`
/// only if that name then holds the same folder; a failed step removes only the folder it
/// made. Inputs: both spots, the staging prefix, how, the bounds, the tally, the skip test,
/// its record of left-out folders and what is told of the staging folder. Output: what was
/// copied, or the code.
#[allow(clippy::too_many_arguments)]
pub(super) fn copy_into(
    source: Spot<'_>,
    destination: Spot<'_>,
    staging: &str,
    how: Copying,
    bounds: CopyBounds,
    tally: &CopyProgress,
    skip: &dyn Fn(&Path, bool) -> bool,
    left: &std::cell::RefCell<Vec<PathBuf>>,
    placing: Placing<'_>,
) -> Result<Copied, StorageError> {
    assert!(staging.starts_with(super::copy::ADD_STAGING));
    let token = token().ok_or_else(|| refused("home_copy_failed"))?;
    let staging = OsString::from(format!("{staging}{token}"));
    let stage = Spot {
        folder: destination.folder,
        name: &staging,
    };
    let into = destination.folder.folder();
    #[cfg(unix)]
    let made = make_copy_root(source, stage, tally)?;
    #[cfg(windows)]
    let made = make_copy_like(source, stage, tally)?;
    let ours = || made.2.folder().own().ok().and_then(|own| own.id());
    let tell = || {
        ours()
            .ok_or_else(|| refused("home_copy_unverified"))
            .and_then(|id| placing(&staging, id))
    };
    let result = tell()
        .and_then(|()| copy_made(&made, skip, bounds, tally))
        .and_then(|()| tell())
        .and_then(|()| match how {
            Copying::Exact => verify_within(source, stage, bounds, tally, &left.borrow()),
        })
        .and_then(|verified| {
            if matches!(into.holds(destination.name), Ok(Held::Folder | Held::Other)) {
                return Err(refused("home_destination_exists"));
            }
            tell()?;
            #[cfg(test)]
            run_step(&BEFORE_PLACE);
            into.rename(&staging, destination.name).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    refused("home_destination_exists")
                } else {
                    failed_step("place", &e, "home_copy_failed")
                }
            })?;
            let placed = into
                .entry(destination.name)
                .ok()
                .and_then(|entry| entry.id());
            if placed.is_none() || placed != ours() {
                return Err(refused("home_copy_unverified"));
            }
            Ok(Copied {
                verified,
                left: left.take(),
            })
        });
    let held = into
        .entry(&staging)
        .ok()
        .filter(Entry::is_dir)
        .and_then(|entry| entry.id());
    if result.is_err() && held.is_some() && held == ours() {
        let _ = remove_tree(destination.folder, &staging);
    }
    result
}

/// A fresh random token of 16 lowercase hex characters, for a name no other process
/// reaches. Output: it, or None when the system gave no random bytes.
fn token() -> Option<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).ok()?;
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(token.len(), 16);
    Some(token)
}

/// Moves `source` to `destination` by a checked copy: entries a stopped removal left claimed
/// are put back first, then the copy is moved as [`move_unclaimed`] moves it. Inputs: both
/// spots and the staging prefix. Output: Ok, or the code; `home_move_source_left` when part
/// of the source stayed, which, returned before the copy, means nothing was placed, as does
/// any refusal code the put-back returns.
pub(crate) fn move_by_copy(
    source: Spot<'_>,
    destination: Spot<'_>,
    staging: &str,
) -> Result<(), StorageError> {
    unclaim(source)?;
    move_unclaimed(source, destination, staging)
}

/// Moves a source with nothing left claimed by a checked copy: the copy lands in a staging
/// folder named from `staging`, is checked and placed, and each source entry still as the
/// check saw it is removed. Inputs: both spots and the staging prefix. Output: Ok, or the
/// code; `home_move_source_left` only after the copy was placed.
pub(crate) fn move_unclaimed(
    source: Spot<'_>,
    destination: Spot<'_>,
    staging: &str,
) -> Result<(), StorageError> {
    let bounds = super::copy::COPY_BOUNDS;
    let left = std::cell::RefCell::new(Vec::new());
    let skip = |_: &Path, _: bool| false;
    let copied = copy_into(
        source,
        destination,
        staging,
        Copying::Exact,
        bounds,
        &CopyProgress::default(),
        &skip,
        &left,
        &|_, _| Ok(()),
    )?;
    source
        .open()
        .and_then(|root| make_writable_but(&root, &copied.left))
        .map_err(|_| source_left(1))?;
    #[cfg(test)]
    run_step(&BEFORE_CLEAR_SOURCE);
    remove_verified(source, destination, &copied.verified, bounds, &copied.left)
}

/// Copies the folder `source` to the new folder `target`, every entry read and written
/// under its open parent, never through a link. Inputs: both spots, which entries to skip,
/// the bounds and the tally. Output: Ok, or the code.
pub(super) fn copy_entries(
    source: Spot<'_>,
    target: Spot<'_>,
    skip: &dyn Fn(&Path, bool) -> bool,
    bounds: CopyBounds,
    tally: &CopyProgress,
) -> Result<(), StorageError> {
    copy_made(&make_copy_root(source, target, tally)?, skip, bounds, tally)
}

/// Opens the folder `source` for a copy. Inputs: the spot and the tally. Output: its stat
/// and the open folder, or the code.
fn open_copy_source(source: Spot<'_>, tally: &CopyProgress) -> Result<(Entry, Tree), StorageError> {
    let failed = |e: std::io::Error| copy_failed("copy", &e, true);
    let root = source.entry().map_err(failed)?;
    if !root.is_dir() {
        return Err(refused("home_source_not_folder"));
    }
    if root.dataless() {
        return Err(still_in_icloud("copy"));
    }
    tally.go_on()?;
    let from = source.open().map_err(failed)?;
    Ok((root, from))
}

/// Makes the new folder `target` with the access list of the folder `source` for a copy of
/// it and opens both. Inputs: both spots and the tally. Output: the source's stat, the open
/// source and the open new folder, or the code.
#[cfg(windows)]
fn make_copy_like(
    source: Spot<'_>,
    target: Spot<'_>,
    tally: &CopyProgress,
) -> Result<(Entry, Tree, Tree), StorageError> {
    let (root, from) = open_copy_source(source, tally)?;
    let landed = target
        .folder
        .make_like(target.name, source, &from)
        .map_err(|e| copy_failed("copy", &e, true))?;
    Ok((root, from, landed))
}

/// Makes the new folder `target` for a copy of the folder `source` and opens both. Inputs:
/// both spots and the tally. Output: the source's stat, the open source and the open new
/// folder, or the code.
fn make_copy_root(
    source: Spot<'_>,
    target: Spot<'_>,
    tally: &CopyProgress,
) -> Result<(Entry, Tree, Tree), StorageError> {
    let failed = |e: std::io::Error| copy_failed("copy", &e, true);
    let (root, from) = open_copy_source(source, tally)?;
    target
        .folder
        .folder()
        .make_folder(target.name)
        .map_err(failed)?;
    let landed = target.open().map_err(|e| {
        let _ = target.folder.folder().remove_folder(target.name);
        failed(e)
    })?;
    Ok((root, from, landed))
}

/// Copies each entry of an open source into its open new folder, every entry read and
/// written under its open parent, never through a link. Inputs: the source's stat, both
/// open folders, which entries to skip, the bounds and the tally. Output: Ok, or the code.
fn copy_made(
    (root, from, landed): &(Entry, Tree, Tree),
    skip: &dyn Fn(&Path, bool) -> bool,
    bounds: CopyBounds,
    tally: &CopyProgress,
) -> Result<(), StorageError> {
    let failed = |e: std::io::Error| copy_failed("copy", &e, true);
    let root = root.clone();
    let mut copied = 0u64;
    let mut folders = vec![(PathBuf::new(), root.clone())];
    let mut stack = vec![(PathBuf::new(), 0usize, root)];
    let mut entries = 0u64;
    while let Some((below, depth, seen)) = stack.pop() {
        let folder = SourceFolder::open(from, &below, &seen).map_err(failed)?;
        let into = TargetFolder::open(landed, &below).map_err(failed)?;
        for name in folder.names().map_err(failed)? {
            entries += 1;
            if entries > bounds.entries {
                return Err(refused("home_copy_too_large"));
            }
            tally.go_on()?;
            let name = name.map_err(failed)?;
            let entry = folder.entry(&name).map_err(failed)?;
            let inner = below.join(&name);
            if skip(&inner, entry.is_dir()) {
                continue;
            }
            if entry.dataless() {
                return Err(still_in_icloud("copy"));
            }
            if entry.is_link() {
                let link = folder.read_link(&name).map_err(failed)?;
                into.make_link(&name, &from.path().join(&inner), link)
                    .map_err(failed)?;
            } else if entry.is_dir() {
                if depth + 1 > bounds.depth {
                    return Err(refused("home_copy_too_large"));
                }
                into.make_folder(&name).map_err(failed)?;
                folders.push((inner.clone(), entry.clone()));
                stack.push((inner, depth + 1, entry));
            } else if entry.is_file() {
                folder.copy_file(&name, &entry, &into).map_err(failed)?;
            } else {
                return Err(refused("home_copy_special_file"));
            }
            copied += 1;
            tally.copied.fetch_add(1, Ordering::SeqCst);
        }
    }
    for (below, wanted) in folders.into_iter().rev() {
        TargetFolder::open(landed, &below)
            .and_then(|folder| folder.set_mode(&wanted))
            .map_err(failed)?;
    }
    assert!(entries <= bounds.entries);
    assert!(copied <= entries);
    Ok(())
}

/// Checks that `copy` holds exactly what `source` holds, every entry read under its open
/// parent: the same kinds, link targets, permissions and bytes. Inputs: both spots, the
/// bounds, the tally and the source paths a copy left out. Output: the checked entries,
/// or `home_copy_unverified`.
pub(super) fn verify_within(
    source: Spot<'_>,
    copy: Spot<'_>,
    bounds: CopyBounds,
    tally: &CopyProgress,
    skipped: &[PathBuf],
) -> Result<Verified, StorageError> {
    check_within(source, copy, bounds, tally, skipped, true)
}

/// Checks each entry of `source` against its counterpart in `copy`, every entry read under
/// its open parent: the same kinds, link targets and bytes, the permissions a copy takes,
/// and on Windows no named stream in either file. Inputs: both spots, the bounds, the
/// tally, the source paths a copy left out and whether `copy` must hold nothing more.
/// Output: the checked entries, or `home_copy_unverified`.
fn check_within(
    source: Spot<'_>,
    copy: Spot<'_>,
    bounds: CopyBounds,
    tally: &CopyProgress,
    skipped: &[PathBuf],
    exact: bool,
) -> Result<Verified, StorageError> {
    let differs = || refused("home_copy_unverified");
    let a = source.entry().map_err(|_| differs())?;
    let b = copy.entry().map_err(|_| differs())?;
    let mut verified = Verified::default();
    let mut stack = vec![(PathBuf::new(), 0usize, a, b)];
    let mut entries = 0u64;
    let mut checked = 0u64;
    let (mut left_root, mut right_root) = (None, None);
    while let Some((below, depth, a, b)) = stack.pop() {
        tally.go_on()?;
        checked += 1;
        tally.checked.fetch_add(1, Ordering::SeqCst);
        if a.dataless() {
            return Err(still_in_icloud("verify"));
        }
        if !a.same_kind(&b) || !a.copied_to(&b) || depth > bounds.depth {
            return Err(differs());
        }
        if left_root.is_none() {
            left_root = Some(source.open().map_err(|_| differs())?);
            right_root = Some(copy.open().map_err(|_| differs())?);
        }
        let (Some(left_tree), Some(right_tree)) = (&left_root, &right_root) else {
            return Err(differs());
        };
        let left = SourceFolder::open(left_tree, &below, &a).map_err(|_| differs())?;
        let right = SourceFolder::open(right_tree, &below, &b).map_err(|_| differs())?;
        verified.folder(&below, &a, &b);
        let mut left_names = sorted(&left).ok_or_else(differs)?;
        left_names.retain(|name| !skipped.contains(&below.join(name)));
        let mut right_names = sorted(&right).ok_or_else(differs)?;
        if !exact {
            right_names.retain(|name| left_names.binary_search(name).is_ok());
        }
        if left_names != right_names {
            return Err(differs());
        }
        for name in left_names {
            entries += 1;
            if entries > bounds.entries {
                return Err(differs());
            }
            let inner = below.join(&name);
            let seen = clock();
            let a = left.entry(&name).map_err(|_| differs())?;
            let b = right.entry(&name).map_err(|_| differs())?;
            if a.is_dir() {
                stack.push((inner, depth + 1, a, b));
                continue;
            }
            #[cfg(test)]
            run_step(&BEFORE_CHECK_ENTRY);
            tally.go_on()?;
            checked += 1;
            tally.checked.fetch_add(1, Ordering::SeqCst);
            if a.dataless() {
                return Err(still_in_icloud("verify"));
            }
            if !a.same_kind(&b) {
                return Err(differs());
            }
            if a.is_link() {
                match (left.read_link(&name), right.read_link(&name)) {
                    (Ok(first), Ok(second)) if first.as_os_str() == second.as_os_str() => {}
                    _ => return Err(differs()),
                }
                verified.record(&inner, &a, &b, seen);
                continue;
            }
            if !a.is_file() || !a.copied_to(&b) || a.len() != b.len() {
                return Err(differs());
            }
            let first = left.open_file(&name, &a).map_err(|_| differs())?;
            let second = right.open_file(&name, &b).map_err(|_| differs())?;
            #[cfg(windows)]
            for file in [&first, &second] {
                super::platform::no_named_stream(file).map_err(|_| differs())?;
            }
            if !same_bytes(first, second)? {
                return Err(differs());
            }
            verified.record(&inner, &a, &b, seen);
        }
    }
    assert!(verified.0.len() as u64 <= entries + 1);
    assert!(verified.1.len() as u64 <= entries + 1);
    assert_eq!(checked, entries + 1);
    Ok(verified)
}

/// The names in a source folder, sorted. Input: the folder. Output: them, or None when
/// the listing failed.
fn sorted(folder: &SourceFolder) -> Option<Vec<OsString>> {
    let mut names = folder
        .names()
        .ok()?
        .collect::<std::io::Result<Vec<_>>>()
        .ok()?;
    names.sort();
    Some(names)
}

/// Whether two open files hold the same bytes. Inputs: both files. Output: the answer, or
/// `home_copy_unverified` when a read failed.
pub(super) fn same_bytes(mut a: fs::File, mut b: fs::File) -> Result<bool, StorageError> {
    let unverified = |_| refused("home_copy_unverified");
    let mut first = vec![0u8; CHUNK_BYTES];
    let mut second = vec![0u8; CHUNK_BYTES];
    loop {
        let read = a.read(&mut first).map_err(unverified)?;
        if read == 0 {
            let mut probe = [0u8; 1];
            return Ok(b.read(&mut probe).map_err(unverified)? == 0);
        }
        b.read_exact(&mut second[..read]).map_err(unverified)?;
        if first[..read] != second[..read] {
            return Ok(false);
        }
    }
}

/// Clears a moved source once its checked copy is flushed: each matched entry is renamed into
/// a claim folder in its own folder, checked there and unlinked only on a match, else renamed
/// back or, with its name taken, left claimed; each folder still the one checked, with its
/// copy, then goes once empty. Inputs: the source, its copy, the checked entries, the bounds
/// and the left-out folders. Output: Ok once all went, else `home_move_source_left`.
pub(super) fn remove_verified(
    source: Spot<'_>,
    landed: Spot<'_>,
    verified: &Verified,
    bounds: CopyBounds,
    left: &[PathBuf],
) -> Result<(), StorageError> {
    let root = source.open().map_err(|_| source_left(1))?;
    super::flush::flush(landed, bounds).map_err(|_| source_left(1))?;
    let copy = landed.open().ok();
    let claim_name = OsString::from(format!(
        "{CLAIM_PREFIX}{}",
        token().ok_or_else(|| source_left(1))?
    ));
    assert!(claim_shaped(&claim_name));
    let mut folders = vec![PathBuf::new()];
    let mut stack = vec![(PathBuf::new(), 0usize)];
    let mut entries = 0u64;
    let mut kept = 0u64;
    while let Some((below, depth)) = stack.pop() {
        let Ok(folder) = TargetFolder::open(&root, &below) else {
            kept += 1;
            continue;
        };
        let Ok(names) = folder.names().map(Iterator::collect::<Vec<_>>) else {
            kept += 1;
            continue;
        };
        let twin = copy
            .as_ref()
            .and_then(|copy| TargetFolder::open(copy, &below).ok());
        let mut claim: Option<TargetFolder> = None;
        let mut over = false;
        for name in names {
            entries += 1;
            if entries > bounds.entries {
                over = true;
                break;
            }
            let Ok(name) = name else {
                kept += 1;
                continue;
            };
            let inner = below.join(&name);
            if left.contains(&inner) {
                continue;
            }
            let Ok(entry) = folder.entry(&name) else {
                kept += 1;
                continue;
            };
            if entry.is_dir() && !entry.dataless() && depth < bounds.depth {
                folders.push(inner.clone());
                stack.push((inner, depth + 1));
                continue;
            }
            if entry.is_dir() {
                kept += 1;
                continue;
            }
            if !verified.known(&below, &name, &entry) {
                kept += 1;
                continue;
            }
            if claim.is_none() {
                claim = folder.make_folder(&claim_name).ok().and_then(|()| {
                    let opened = TargetFolder::open(&root, &below.join(&claim_name)).ok();
                    if opened.is_none() {
                        let _ = folder.remove_folder(&claim_name);
                    }
                    opened
                });
            }
            let Some(into) = claim.as_ref() else {
                kept += 1;
                continue;
            };
            #[cfg(test)]
            run_step(&BEFORE_CLAIM_ENTRY);
            if folder.rename_to(&name, into, &name).is_err() {
                kept += 1;
                continue;
            }
            #[cfg(test)]
            run_step(&AFTER_CLAIM_ENTRY);
            let matched = into.entry(&name).is_ok_and(|claimed| {
                verified.removable(&below, &name, &entry, &claimed, into, twin.as_ref())
            });
            if matched {
                #[cfg(test)]
                run_step(&BEFORE_REMOVE_ENTRY);
                if into.remove_file(&name).is_ok() {
                    continue;
                }
            }
            kept += 1;
            if into.rename_to(&name, &folder, &name).is_err() {
                eprintln!("home_move_claim_kept");
            }
        }
        if claim.take().is_some() && folder.remove_folder(&claim_name).is_err() {
            kept += 1;
        }
        if over {
            return Err(source_left(kept + 1));
        }
    }
    for below in folders.iter().rev() {
        if left.iter().any(|stays| stays.starts_with(below)) {
            continue;
        }
        let (own, twin) = match (below.parent(), below.file_name()) {
            (Some(up), Some(name)) => (
                TargetFolder::open(&root, up).and_then(|folder| folder.entry(name)),
                copy.as_ref()
                    .ok_or_else(swapped)
                    .and_then(|copy| TargetFolder::open(copy, up))
                    .and_then(|folder| folder.entry(name)),
            ),
            _ => (source.entry(), landed.entry()),
        };
        let checked =
            own.is_ok_and(|own| verified.folder_removable(below, &own, twin.ok().as_ref()));
        if !checked {
            kept += 1;
            continue;
        }
        let removed = match (below.parent(), below.file_name()) {
            (Some(up), Some(name)) => {
                TargetFolder::open(&root, up).and_then(|folder| folder.remove_folder(name))
            }
            _ => source.folder.folder().remove_folder(source.name),
        };
        if removed.is_err() {
            kept += 1;
        }
    }
    assert!(entries <= bounds.entries);
    assert_eq!(folders.first(), Some(&PathBuf::new()));
    if kept > 0 {
        return Err(source_left(kept));
    }
    Ok(())
}

/// Puts a copy back over its source: entries a stopped removal left claimed in the copy are
/// put back first, what the source lacks is copied in, each copy entry is checked against
/// its counterpart there, then each copy entry still as the check saw it is removed. An
/// earlier restore that left part of the copy is finished the same way. Inputs: the copy
/// and the source. Output: Ok, or the code, `home_move_partial` when part of the copy stayed.
pub(crate) fn restore(copy: Spot<'_>, source: Spot<'_>) -> Result<(), StorageError> {
    unclaim(copy).map_err(|_| refused("home_move_partial"))?;
    let bounds = super::copy::COPY_BOUNDS;
    fill_tree(copy, source)?;
    let verified = check_within(copy, source, bounds, &CopyProgress::default(), &[], false)?;
    #[cfg(test)]
    run_step(&BEFORE_RESTORE_CLEAR);
    copy.open()
        .and_then(|root| make_writable_but(&root, &[]))
        .map_err(|_| refused("home_move_partial"))?;
    remove_verified(copy, source, &verified, bounds, &[]).map_err(|_| refused("home_move_partial"))
}

/// Removes `spare` when every entry in it is also in `kept` with the same bytes: entries a
/// stopped removal left claimed on either side are put back first, then only checked entries
/// are unlinked and nothing is written into either folder. Inputs: the folder to remove and
/// the one that stays. Output: Ok once it is gone, else the code, with `kept` untouched.
pub(crate) fn drop_duplicate(spare: Spot<'_>, kept: Spot<'_>) -> Result<(), StorageError> {
    unclaim(spare)?;
    unclaim(kept)?;
    let bounds = super::copy::COPY_BOUNDS;
    let verified = check_within(spare, kept, bounds, &CopyProgress::default(), &[], false)?;
    spare
        .open()
        .and_then(|root| make_writable_but(&root, &[]))
        .map_err(|_| source_left(1))?;
    remove_verified(spare, kept, &verified, bounds, &[])
}

/// Copies into `target` each entry of `copy` it lacks, every entry under its open parent,
/// then gives each folder the copy's permissions. Inputs: the copy and the target. Output:
/// Ok, or the code.
pub(super) fn fill_tree(copy: Spot<'_>, target: Spot<'_>) -> Result<(), StorageError> {
    let failed = |e: std::io::Error| copy_failed("refill", &e, false);
    if !matches!(
        target.folder.folder().holds(target.name),
        Ok(Held::Folder | Held::Other)
    ) {
        return copy_entries(
            copy,
            target,
            &|_, _| false,
            super::copy::COPY_BOUNDS,
            &CopyProgress::default(),
        );
    }
    let root = copy.entry().map_err(failed)?;
    let from = copy.open().map_err(failed)?;
    let landed = target.open().map_err(failed)?;
    let mut folders = vec![(PathBuf::new(), root.clone())];
    let mut stack = vec![(PathBuf::new(), 0usize, root)];
    let mut entries = 0u64;
    while let Some((below, depth, seen)) = stack.pop() {
        #[cfg(all(test, unix))]
        if depth > 0 {
            run_step(&BEFORE_REFILL_FOLDER);
        }
        let folder = SourceFolder::open(&from, &below, &seen).map_err(failed)?;
        let into = TargetFolder::open(&landed, &below).map_err(failed)?;
        for name in folder.names().map_err(failed)? {
            entries += 1;
            if entries > ENTRIES_MAX {
                return Err(refused("home_copy_too_large"));
            }
            let name = name.map_err(failed)?;
            let entry = folder.entry(&name).map_err(failed)?;
            let held = into.holds(&name).map_err(failed)?;
            let inner = below.join(&name);
            if entry.is_dir() {
                if held == Held::Other {
                    continue;
                }
                if depth + 1 > DEPTH_MAX {
                    return Err(refused("home_copy_too_large"));
                }
                if held == Held::Nothing {
                    into.make_folder(&name).map_err(failed)?;
                }
                folders.push((inner.clone(), entry.clone()));
                stack.push((inner, depth + 1, entry));
            } else if !entry.is_link() && !entry.is_file() {
                return Err(refused("home_copy_special_file"));
            } else if held != Held::Nothing {
                continue;
            } else if entry.is_link() {
                let link = folder.read_link(&name).map_err(failed)?;
                into.make_link(&name, &from.path().join(&inner), link)
                    .map_err(failed)?;
            } else {
                folder.copy_file(&name, &entry, &into).map_err(failed)?;
            }
        }
    }
    for (below, wanted) in folders.into_iter().rev() {
        let folder = TargetFolder::open(&landed, &below).map_err(failed)?;
        if !wanted.copied_to(&folder.own().map_err(failed)?) {
            folder.set_mode(&wanted).map_err(failed)?;
        }
    }
    assert!(entries <= ENTRIES_MAX);
    Ok(())
}

/// Adds owner read, write and search to a tree's folders, its root first, skipping the
/// folders a copy left out, each opened under its parent with no link followed. Inputs:
/// the tree and the left-out folders by their path below it. Output: Ok, or the I/O
/// error.
pub(super) fn make_writable_but(root: &Tree, left: &[PathBuf]) -> std::io::Result<()> {
    root.writable()?;
    let mut stack = vec![PathBuf::new()];
    while let Some(below) = stack.pop() {
        let folder = match TargetFolder::open(root, &below) {
            Err(error) if super::platform::is_swapped(&error) && !below.as_os_str().is_empty() => {
                continue;
            }
            opened => opened?,
        };
        for name in folder.names()? {
            let name = name?;
            #[cfg(all(test, unix))]
            run_step(&BEFORE_WRITABLE_FOLDER);
            if left.contains(&below.join(&name)) {
                continue;
            }
            if folder.open_up(&name)? {
                stack.push(below.join(name));
            }
        }
    }
    Ok(())
}

/// Removes the real folder `name` in `parent` and all it holds, every entry under its open
/// parent, never through a link. Inputs: the parent and the name. Output: Ok, or the I/O
/// error, [`swapped`] when `name` is not a real folder.
pub(super) fn remove_tree(parent: &Tree, name: &OsStr) -> std::io::Result<()> {
    if !parent.folder().open_up(name)? {
        return Err(swapped());
    }
    let root = parent.below(name)?;
    let mut folders = vec![PathBuf::new()];
    let mut stack = vec![(PathBuf::new(), 0usize)];
    let mut entries = 0u64;
    while let Some((below, depth)) = stack.pop() {
        let folder = TargetFolder::open(&root, &below)?;
        let names = folder.names()?.collect::<std::io::Result<Vec<_>>>()?;
        for name in names {
            entries += 1;
            if entries > ENTRIES_MAX || depth + 1 > DEPTH_MAX {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            if folder.open_up(&name)? {
                folders.push(below.join(&name));
                stack.push((below.join(name), depth + 1));
            } else {
                folder.remove_file(&name)?;
            }
        }
    }
    for below in folders.iter().rev() {
        match (below.parent(), below.file_name()) {
            (Some(up), Some(name)) => TargetFolder::open(&root, up)?.remove_folder(name)?,
            _ => parent.folder().remove_folder(name)?,
        }
    }
    assert!(entries <= ENTRIES_MAX);
    Ok(())
}

/// Removes the staging folders a stopped copy left in a folder: only entries whose name
/// `wanted` accepts that are real folders, never through a link. Inputs: the open folder
/// and the name test. Output: how many were removed.
pub(crate) fn sweep(folder: &Tree, wanted: &dyn Fn(&str) -> bool) -> usize {
    let Ok(names) = folder.folder().names() else {
        return 0;
    };
    let names: Vec<OsString> = names.take(STAGING_SCAN_MAX).flatten().collect();
    let mut removed = 0;
    for name in names {
        if !wanted(&name.to_string_lossy()) {
            continue;
        }
        match remove_tree(folder, &name) {
            Ok(()) => removed += 1,
            Err(e) if super::platform::is_swapped(&e) => {}
            Err(e) => eprintln!(
                "home_staging_not_removed errno={}",
                e.raw_os_error().unwrap_or(0)
            ),
        }
    }
    assert!(removed <= STAGING_SCAN_MAX);
    removed
}

/// The name prefix of the folder a removal claims an entry into before it unlinks it, inside
/// the folder that held the entry, followed by a random token of 16 lowercase hex.
pub(crate) const CLAIM_PREFIX: &str = ".crazyagent-claim-";

/// Whether a name is a claim folder's: the prefix followed by exactly 16 lowercase hex.
/// Input: the name. Output: the answer.
fn claim_shaped(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(CLAIM_PREFIX))
        .is_some_and(|token| {
            token.len() == 16
                && token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Puts back each entry a stopped removal left claimed below `source`: only real claim-shaped
/// folders, never through a link, each entry renamed one level up without replacing, then
/// the emptied claim folder removed; nothing is unlinked. Input: the source. Output: Ok, also
/// for a source missing or not a folder; on Windows, the code of an entry its listing
/// refuses, such as `home_cloud_not_downloaded`; else `home_move_source_left` for a taken
/// name, any folder or entry it could not read, another open error or a walk past the copy
/// bounds.
pub(crate) fn unclaim(source: Spot<'_>) -> Result<(), StorageError> {
    let root = match source.open() {
        Ok(root) => root,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || super::platform::is_swapped(&error) =>
        {
            return Ok(());
        }
        Err(_) => return Err(source_left(1)),
    };
    let mut stack = vec![(PathBuf::new(), 0usize)];
    let mut entries = 0u64;
    let mut kept = 0u64;
    'walk: while let Some((below, depth)) = stack.pop() {
        let Ok(folder) = TargetFolder::open(&root, &below) else {
            kept += 1;
            continue;
        };
        let Ok(names) = folder.names().map(Iterator::collect::<Vec<_>>) else {
            kept += 1;
            continue;
        };
        for name in names {
            entries += 1;
            if entries > ENTRIES_MAX {
                kept += 1;
                break 'walk;
            }
            #[cfg(windows)]
            if let Err(error) = &name
                && let Some(code) = super::platform::refusal_code(error)
            {
                eprintln!("home_add_step_failed step=unclaim code={code} errno=0");
                return Err(refused(code));
            }
            let Ok(name) = name else {
                kept += 1;
                continue;
            };
            let Ok(held) = folder.holds(&name) else {
                kept += 1;
                continue;
            };
            match held {
                Held::Folder if claim_shaped(&name) => {
                    kept += put_back(&root, &folder, &below, &name);
                }
                Held::Folder if depth < DEPTH_MAX => stack.push((below.join(name), depth + 1)),
                Held::Folder => {
                    kept += 1;
                    break 'walk;
                }
                Held::Nothing | Held::Other => {}
            }
        }
    }
    if kept > 0 {
        return Err(source_left(kept));
    }
    Ok(())
}

/// Puts each entry of one claim folder back into the folder holding it, never over an
/// entry there, then removes the claim folder once empty. Inputs: the tree's root, the
/// open folder, its path below the root and the claim folder's name. Output: how many
/// entries or folders stayed.
fn put_back(root: &Tree, folder: &TargetFolder, below: &Path, name: &OsStr) -> u64 {
    let Ok(claim) = TargetFolder::open(root, &below.join(name)) else {
        return 1;
    };
    let Ok(inner) = claim.names().map(|names| {
        names
            .take(STAGING_SCAN_MAX)
            .collect::<std::io::Result<Vec<_>>>()
    }) else {
        return 1;
    };
    let Ok(inner) = inner else {
        return 1;
    };
    let mut kept = 0u64;
    for entry in inner {
        if claim.rename_to(&entry, folder, &entry).is_err() {
            kept += 1;
        }
    }
    if kept == 0 && folder.remove_folder(name).is_err() {
        kept += 1;
    }
    kept
}

#[cfg(test)]
mod tests;
