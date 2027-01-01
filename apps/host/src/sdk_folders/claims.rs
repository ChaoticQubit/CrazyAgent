//! What this host does with the kept copies right now: the parts it is writing or deleting,
//! the copies a running import needs and those the owner picked. Its lock is held only to look
//! or to rename, never while a copy is written, read or deleted.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(all(test, unix))]
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{PARTIAL, is_id};

struct Now {
    parts: BTreeSet<PathBuf>,
    needed: BTreeMap<PathBuf, usize>,
    picked: BTreeSet<PathBuf>,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    parts: BTreeSet::new(),
    needed: BTreeMap::new(),
    picked: BTreeSet::new(),
});

static PARTS: AtomicU64 = AtomicU64::new(0);

fn now() -> MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps every copy of this process from getting or losing its name while the output lives.
#[cfg(all(test, unix))]
pub(crate) fn halted() -> impl Sized {
    now()
}

/// A store the next copy into which waits, who is told once it does, and what it then waits for.
#[cfg(all(test, unix))]
type Stop = (PathBuf, mpsc::Sender<()>, mpsc::Receiver<()>);

#[cfg(all(test, unix))]
static STOPS: Mutex<Vec<Stop>> = Mutex::new(Vec::new());

/// Has the next copy into a store wait once it has begun and before any of it is written. Input:
/// the store. Output: what is told when it waits, and what lets it go on once it is dropped.
#[cfg(all(test, unix))]
pub(crate) fn stop_next(store: &Path) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (waits, told) = mpsc::channel();
    let (held, goes_on) = mpsc::channel();
    let mut stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
    stops.push((store.to_owned(), waits, goes_on));
    (told, held)
}

/// Waits where [`stop_next`] asked for it. Input: the store.
#[cfg(all(test, unix))]
fn stop(store: &Path) {
    let mut stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = stops.iter().position(|(of, ..)| of == store);
    let asked = asked.map(|at| stops.remove(at));
    drop(stops);
    if let Some((_, waits, goes_on)) = asked {
        let _ = waits.send(());
        let _ = goes_on.recv();
    }
}

/// A folder of the store under a name of its own that no reader takes for a copy. No sweep
/// touches it while this lives.
pub(crate) struct Part(PathBuf);

impl Part {
    /// A name nothing has yet. Input: the store.
    fn named(store: &Path, now: &mut Now) -> Self {
        let number = PARTS.fetch_add(1, Ordering::Relaxed);
        let part = store.join(format!("{PARTIAL}{}-{number}", std::process::id()));
        assert!(now.parts.insert(part.clone()), "each part has its own name");
        Self(part)
    }

    pub(super) fn new(store: &Path) -> Self {
        let part = Self::named(store, &mut now());
        #[cfg(all(test, unix))]
        stop(store);
        part
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Deletes what is there under this name.
    pub(crate) fn delete(self) -> io::Result<()> {
        delete(&self.0)
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        now().parts.remove(&self.0);
    }
}

fn delete(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path)?.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    }
}

/// Keeps one copy in the store while this lives.
pub(super) struct Claim(PathBuf);

impl Claim {
    /// Claims a copy that may not be there yet. Input: its path.
    pub(super) fn of(copy: PathBuf) -> Self {
        *now().needed.entry(copy.clone()).or_default() += 1;
        Self(copy)
    }

    pub(super) fn copy(&self) -> &Path {
        &self.0
    }

    /// Keeps the copy from every sweep until it is taken out of the store or the host ends,
    /// as nobody can say when the owner adds what they picked.
    pub(super) fn picked(self) {
        now().picked.insert(self.0.clone());
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut now = now();
        let count = now.needed.get_mut(&self.0).expect("a claim is counted");
        *count -= 1;
        if *count == 0 {
            now.needed.remove(&self.0);
        }
    }
}

/// Takes a copy out of the store unless something needs it. Inputs: its path, and how many
/// claims of it are the caller's own. Output: the part it is now, for the caller to delete, or
/// none when another claim keeps it or a caller with claims finds that the owner picked it.
pub(super) fn take_out(copy: &Path, own: usize) -> io::Result<Option<Part>> {
    let now = now();
    match own > 0 && now.picked.contains(copy) {
        true => Ok(None),
        false => renamed(now, copy, own),
    }
}

/// Takes a copy out of the store as [`take_out`] does, but for one the owner picked while this
/// host ran, whose record may still come.
pub(super) fn take_out_unpicked(copy: &Path) -> io::Result<Option<Part>> {
    let now = now();
    match now.picked.contains(copy) {
        true => Ok(None),
        false => renamed(now, copy, 0),
    }
}

fn renamed(mut now: MutexGuard<'static, Now>, copy: &Path, own: usize) -> io::Result<Option<Part>> {
    let needed = now.needed.get(copy).copied().unwrap_or(0);
    assert!(needed >= own, "the caller's own claims are counted");
    if needed > own {
        return Ok(None);
    }
    let part = Part::named(store_of(copy), &mut now);
    let moved = fs::rename(copy, part.path());
    now.picked.remove(copy);
    drop(now);
    moved.map(|()| Some(part))
}

fn store_of(copy: &Path) -> &Path {
    copy.parent().expect("a copy lies in the store")
}

/// Which entry of the disk a path names, none where nothing is.
fn entry(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let found = fs::symlink_metadata(path).ok()?;
        Some((found.dev(), found.ino()))
    }
    #[cfg(not(unix))]
    fs::symlink_metadata(path).ok().map(|_| (0, 0))
}

/// Gives a written part its copy's name. A sound copy another writer put there meanwhile stays,
/// and one that is not sound is replaced. Inputs: the part, the copy's path and what tells a
/// sound copy.
pub(super) fn publish(part: Part, copy: &Path, sound: impl Fn() -> bool) -> io::Result<()> {
    loop {
        let there = entry(copy);
        if there.is_some() && sound() {
            return part.delete();
        }
        let mut now = now();
        if entry(copy) != there {
            continue;
        }
        let old = there.map(|_| Part::named(store_of(copy), &mut now));
        let named = old
            .as_ref()
            .map_or(Ok(()), |old| fs::rename(copy, old.path()))
            .and_then(|()| fs::rename(part.path(), copy));
        drop(now);
        if let Some(old) = old {
            let _ = old.delete();
        }
        return named;
    }
}

/// Whether a name is one a part has, those of a host before parts had numbers included.
fn is_part(name: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix(PARTIAL).is_some_and(|rest| {
        let numbered = rest.split_once('-');
        numbered.is_some_and(|(host, part)| number(host) && number(part))
            || is_id(rest.strip_prefix("old-").unwrap_or(rest))
    })
}

/// Deletes the parts a host that ended left behind, and nothing of another name. Input: the store.
pub(super) fn clear(store: &Path) -> io::Result<()> {
    let names = fs::read_dir(store)?.collect::<io::Result<Vec<_>>>()?;
    let parts = names
        .into_iter()
        .filter(|entry| is_part(&entry.file_name().to_string_lossy()));
    for part in parts {
        if now().parts.contains(&part.path()) {
            continue;
        }
        match delete(&part.path()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}
