use std::collections::VecDeque;
use std::hash::{BuildHasher as _, RandomState};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kernel_storage::folder::{Below, Stood};
use landing::{Lease, Verb};

use super::super::Git;
use super::names::{self, Name};
use super::{Look, Part};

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
}

impl Kept {
    fn bytes(&self) -> usize {
        let parts = self.index.iter().map(|part| part.bytes.len());
        let names = self.more.iter().chain(&self.less).map(Name::bytes);
        parts.chain(names).sum()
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

impl Git<'_> {
    /// Begins the look at an agent's copy with the index the last one staged, so that git reads no
    /// file again that did not change since. It begins with the copy's own index where that is another
    /// one by now, and where a file of the last look would not be staged as it was, since git ignores
    /// it now, has it under another name or takes its folder for a repository. Does nothing for a
    /// look that goes on. Input: the lease of the copy. Output: done, or the failure of a copy whose
    /// own index cannot be read, with [`Git::locked`] set while another git holds it.
    pub(crate) fn look_again(&self, lease: &Lease) -> Result<(), &'static str> {
        let Some(looks) = self.looks.filter(|_| self.is_of_agent(&lease.gitdir)) else {
            return Ok(());
        };
        if !self.look_begun(&lease.gitdir)? {
            return Ok(());
        }
        let last = {
            let look = self.look.borrow();
            let own = &look.as_ref().expect("a look has begun").own;
            agent(&lease.gitdir).and_then(|id| looks.of(id, own))
        };
        let Some(last) = last.filter(|last| self.stages_as(last, lease)) else {
            return Ok(());
        };
        if let Some(look) = self.look.borrow_mut().as_mut() {
            look.parts.retain(|part| !part.is_index());
            look.parts.extend(last.index.iter().cloned());
            look.from = Some(last);
        }
        Ok(())
    }

    /// Whether a look that begins with the copy's own index would hold the same names as the last one
    /// for every file that still stands. Inputs: the last look and the lease of the copy.
    fn stages_as(&self, last: &Kept, lease: &Lease) -> bool {
        let Ok(copy) = Below::open(&lease.path) else {
            return false;
        };
        let back = |name: &Name| match copy.stood(&name.path) {
            Ok(Stood::Nothing) => false,
            Ok(Stood::Folder(_)) => name.is_link,
            _ => true,
        };
        if last.less.iter().any(back) {
            return false;
        }
        if last.more.is_empty() {
            return true;
        }
        let lease = lease.clone();
        let Ok(out) = self.output(&Verb::Untracked { lease }) else {
            return false;
        };
        let mut new: Vec<&[u8]> = out.split(|byte| *byte == 0).collect();
        new.sort_unstable();
        let is_new = |name: &Name| match name.is_link {
            true => new
                .binary_search(&&[&name.path[..], b"/"].concat()[..])
                .is_ok(),
            false => new.binary_search(&&name.path[..]).is_ok(),
        };
        let mut unlike = last.more.iter().filter(|name| !is_new(name));
        unlike.all(|name| matches!(copy.stood(&name.path), Ok(Stood::Nothing)))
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
        })
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
