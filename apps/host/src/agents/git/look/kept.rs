use std::collections::{BTreeSet, VecDeque};
use std::hash::{BuildHasher as _, RandomState};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use kernel_storage::folder::{Below, Stood};
use landing::{Lease, Verb};

use super::super::{FAILED, Git};
use super::names::{self, Name};
use super::unborn::{Now, now};
use super::{Look, Part};
#[cfg(test)]
use crate::layout::LayoutScope;

/// The most bytes the kept looks of all copies take together. One that is larger is not kept.
const BYTES_MAX: usize = 128 << 20;

/// The most copies whose last look is kept.
const COPIES_MAX: usize = 256;

/// A look that staged the whole of a copy.
pub(super) struct Kept {
    /// The agent whose copy it was at.
    id: String,
    /// What the copy's own index was as it began, in one number.
    own: u64,
    /// The index it staged.
    index: Vec<Part>,
    /// The paths that index holds and the copy's own does not, and those it is without, sorted.
    more: Vec<Name>,
    less: Vec<Name>,
    /// The folders it looked into as repositories without a commit.
    unborn: BTreeSet<Vec<u8>>,
}

impl Kept {
    fn bytes(&self) -> usize {
        let parts = self.index.iter().map(|part| part.bytes.len());
        let names = self.more.iter().chain(&self.less).map(Name::bytes);
        let folders = self.unborn.iter().map(Vec::len);
        parts.chain(names).chain(folders).sum()
    }
}

/// The last look at each agent's copy, held by this host alone and gone with it, the one kept last at
/// the end. The oldest go first once they take more than [`BYTES_MAX`] or are more than
/// [`COPIES_MAX`], and the next look at such a copy stages all of it again.
#[derive(Default)]
pub(crate) struct Looks {
    kept: Mutex<VecDeque<Arc<Kept>>>,
    /// Makes the numbers of the copies' own indexes, which nobody can choose one for.
    by: RandomState,
}

impl Looks {
    fn kept(&self) -> MutexGuard<'_, VecDeque<Arc<Kept>>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of an index and of how it is read. Input: the files.
    fn number(&self, own: &[Part]) -> u64 {
        let files: Vec<_> = own.iter().map(|part| (&part.name, &part.bytes)).collect();
        self.by.hash_one(files)
    }

    /// The last look at a copy, none once its own index is another one. Inputs: the agent and that
    /// index.
    fn of(&self, id: &str, own: &[Part]) -> Option<Arc<Kept>> {
        let last = self.kept().iter().find(|kept| kept.id == id).cloned()?;
        (last.own == self.number(own)).then_some(last)
    }

    /// Drops the look at an agent's copy. Input: the agent.
    pub(crate) fn forget(&self, id: &str) {
        self.kept().retain(|kept| kept.id != id);
    }

    /// Keeps a look in the place of the last one at that copy, but none that is larger than all may be
    /// together.
    fn keep(&self, look: Arc<Kept>) {
        if look.bytes() > BYTES_MAX {
            return;
        }
        let mut kept = self.kept();
        kept.retain(|other| other.id != look.id);
        kept.push_back(look);
        let mut bytes: usize = kept.iter().map(|kept| kept.bytes()).sum();
        while bytes > BYTES_MAX || kept.len() > COPIES_MAX {
            let oldest = kept.pop_front().expect("there is more than nothing");
            bytes -= oldest.bytes();
        }
    }

    /// The bytes that are kept and the copies they are of.
    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize) {
        let kept = self.kept();
        (kept.iter().map(|kept| kept.bytes()).sum(), kept.len())
    }
}

/// The names of a sorted list that another one does not have.
fn without(names: &[Name], other: &[Name]) -> Vec<Name> {
    let has = |name: &&Name| {
        let at = |of: &Name| of.path.cmp(&name.path);
        other.binary_search_by(at).is_err()
    };
    names.iter().filter(has).cloned().collect()
}

/// The agent an admin folder is of.
fn agent(gitdir: &Path) -> Option<&str> {
    gitdir.file_name()?.to_str()
}

/// Whether a file stands again that the copy's own index holds and the last look does not. Inputs:
/// that look and the lease of the copy. Output: yes also where the copy cannot be read.
fn is_back(last: &Kept, lease: &Lease) -> bool {
    if last.less.is_empty() {
        return false;
    }
    let Ok(copy) = Below::open(&lease.path) else {
        return true;
    };
    last.less.iter().any(|name| match copy.stood(&name.path) {
        Ok(Stood::Nothing) => false,
        Ok(Stood::Folder(_)) => name.is_link,
        _ => true,
    })
}

/// Whether every file the last look added to the copy's own index that still stands is one git lists
/// as new. Inputs: that look, the list and the lease of the copy.
fn all_new(last: &Kept, listed: &[u8], lease: &Lease) -> bool {
    let mut new: Vec<&[u8]> = listed.split(|byte| *byte == 0).collect();
    new.sort_unstable();
    let is_new = |name: &Name| match name.is_link {
        true => new
            .binary_search(&&[&name.path[..], b"/"].concat()[..])
            .is_ok(),
        false => new.binary_search(&&name.path[..]).is_ok(),
    };
    let mut unlike = last.more.iter().filter(|name| !is_new(name)).peekable();
    if unlike.peek().is_none() {
        return true;
    }
    let Ok(copy) = Below::open(&lease.path) else {
        return false;
    };
    unlike.all(|name| matches!(copy.stood(&name.path), Ok(Stood::Nothing)))
}

/// The folders the last look looked into as repositories without a commit and in which such a one
/// still is. Inputs: that look and the lease of the copy. Output: them, none where one may have a
/// commit by now or cannot be looked at.
fn still_unborn(last: &Kept, lease: &Lease) -> Option<BTreeSet<Vec<u8>>> {
    if last.unborn.is_empty() {
        return Some(BTreeSet::new());
    }
    let copy = Below::open(&lease.path).ok()?;
    let mut still = BTreeSet::new();
    for folder in &last.unborn {
        match now(&copy, folder) {
            Ok(Now::Plain) => {}
            Ok(Now::Unborn) => drop(still.insert(folder.clone())),
            Ok(Now::Other) | Err(_) => return None,
        }
    }
    Some(still)
}

impl Git<'_> {
    /// Stages an agent's copy, with a look that begins with the index the last one staged, so that
    /// git reads no file again that did not change since. It begins with the copy's own index where
    /// that is another one by now, where a file it holds and the last look had lost is back, and where a
    /// repository that had no commit may have one. A look that goes on is left as it is. Another git
    /// meanwhile lists the files that a look which begins with the copy's own index would stage as new.
    /// Inputs: the lease of the copy and what stages it. Output: what that gave, or the failure, with
    /// [`Git::locked`] set while another git holds the index, also where a file of the last look would
    /// not be staged as it was, since git ignores it now, has it under another name or takes its folder
    /// for a repository.
    pub(crate) fn look_again<T>(
        &self,
        lease: &Lease,
        stage: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let Some((last, anew)) = self.look_on(lease)? else {
            return stage();
        };
        let (layout, exec, runs, root) = (self.layout, self.exec, self.runs, self.root);
        let (wait_max, limits, until) = (self.wait_max, self.limits, self.until.get());
        let over = AtomicBool::new(false);
        let listed = || {
            #[cfg(test)]
            let _scope = LayoutScope::enter(layout);
            let quit = || over.load(Ordering::Relaxed);
            let mut git = Git::new(layout, exec, runs, root, wait_max);
            git.limits = limits;
            git.until.set(until);
            git.quit = Some(&quit);
            let unborn = anew.unborn.clone();
            git.look.replace(Some(anew));
            git.looks_into(lease, &unborn)?;
            let lease = lease.clone();
            git.output(&Verb::Untracked { lease })
        };
        thread::scope(|scope| {
            let listed = thread::Builder::new().spawn_scoped(scope, listed);
            let staged = stage();
            over.store(staged.is_err(), Ordering::Relaxed);
            let new = listed.ok().and_then(|listed| listed.join().ok()?.ok());
            let staged = staged?;
            let same = new.is_some_and(|new| all_new(&last, &new, lease));
            same.then_some(staged).ok_or(FAILED)
        })
    }

    /// Begins a look with the last one, unless one goes on. Input: the lease of the copy. Output: the
    /// last look and one that begins with the copy's own index, where these may not stage the same.
    fn look_on(&self, lease: &Lease) -> Result<Option<(Arc<Kept>, Look)>, &'static str> {
        let looks = self.looks.filter(|_| self.is_of_agent(&lease.gitdir));
        let Some(looks) = looks else {
            return Ok(None);
        };
        if !self.look_begun(&lease.gitdir)? {
            return Ok(None);
        }
        let mut look = self.look.borrow_mut();
        let look = look.as_mut().expect("a look has begun");
        let last = agent(&lease.gitdir).and_then(|id| looks.of(id, &look.own));
        let Some(last) = last.filter(|last| !is_back(last, lease)) else {
            return Ok(None);
        };
        let Some(unborn) = still_unborn(&last, lease) else {
            return Ok(None);
        };
        let anew = Look {
            of: look.of.clone(),
            own: look.own.clone(),
            parts: look.own.clone(),
            unborn: unborn.clone(),
            from: None,
        };
        look.unborn = unborn;
        look.parts.retain(|part| !part.is_index());
        look.parts.extend(last.index.iter().cloned());
        look.from = Some(Arc::clone(&last));
        Ok((!last.more.is_empty()).then_some((last, anew)))
    }

    /// Drops the last look at a copy when the look that goes on began with it and failed, as it does
    /// once git has dropped an object of it. Output: whether the copy can be staged again from its own
    /// index, no where the time was over or another git held that index.
    pub(crate) fn look_forgotten(&self) -> bool {
        let began = |look: &mut Look| look.from.is_some();
        if self.cut() || self.locked() {
            return false;
        }
        let look = self.look.borrow_mut().take_if(began);
        let last = look.and_then(|look| look.from);
        if let (Some(looks), Some(last)) = (self.looks, &last) {
            looks.forget(&last.id);
        }
        last.is_some()
    }

    /// Keeps the index of a look for the next one, once it holds the whole copy. Input: the tree git
    /// wrote from it.
    pub(crate) fn look_ended(&self, tree: &str) {
        let mut look = self.look.borrow_mut();
        let (Some(looks), Some(look)) = (self.looks, look.as_mut()) else {
            return;
        };
        if let Some(kept) = look.ended(looks, tree.len() / 2) {
            let kept = Arc::new(kept);
            look.from = Some(Arc::clone(&kept));
            looks.keep(kept);
        }
    }
}

impl Look {
    /// This look as it is kept, none where the names its indexes hold cannot be told. Inputs: the
    /// kept looks and the bytes an object id takes.
    fn ended(&self, looks: &Looks, id: usize) -> Option<Kept> {
        let index = || self.parts.iter().filter(|part| part.is_index());
        let bytes: usize = index().map(|part| part.bytes.len()).sum();
        if bytes > BYTES_MAX {
            return None;
        }
        let same = |last: &&Arc<Kept>| {
            last.index.len() == index().count()
                && index().all(|part| {
                    let as_was = |had: &Part| Arc::ptr_eq(&had.bytes, &part.bytes);
                    last.index.iter().any(as_was)
                })
        };
        let (own, more, less) = match self.from.as_ref().filter(same) {
            Some(last) => (last.own, last.more.clone(), last.less.clone()),
            None => {
                let (now, own) = (names::held(&self.parts, id)?, names::held(&self.own, id)?);
                let (more, less) = (without(&now, &own), without(&own, &now));
                (looks.number(&self.own), more, less)
            }
        };
        Some(Kept {
            id: agent(&self.of)?.to_owned(),
            own,
            index: index().cloned().collect(),
            more,
            less,
            unborn: self.unborn.clone(),
        })
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
