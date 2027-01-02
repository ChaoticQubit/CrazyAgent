use crate::back::Reach;
use crate::dacl::{
    ACL_HEADER_BYTES, INHERITED, SID_BYTES_MAX, converge, entries, explicit, list_from, package,
    spans, without, without_any,
};
use crate::others::Standing;
use crate::owned::{self, Entries, holding, with_packages};
use crate::plan::{Access, same};
use crate::profile::check_path;
use crate::ways::{joined, split};

/// The first line of the shared record of guarded paths, naming its format and version.
pub const HEADER: &str = "crazyagent-win-protected 3";
/// The first lines of older records, which are read still ([`decode`]).
const HEADER_TWO: &str = "crazyagent-win-protected 2";
const HEADER_ONE: &str = "crazyagent-win-protected 1";
const TOO_LONG: &str = "a guarded path's access list is too long to keep";
/// The most guarded paths one record holds: a few per profile, for every agent on the machine.
pub const PATHS_MAX: usize = 256;
/// The longest access list kept for a guarded path; a path with a longer list is not guarded.
pub const LIST_BYTES_MAX: usize = 8 * 1024;
/// The largest record the helper reads: every path with three lists and a SID of 68 bytes, the longest sizes.
pub const RECORD_BYTES_MAX: usize =
    PATHS_MAX * (6 * LIST_BYTES_MAX + 2 * SID_BYTES_MAX + 1024 + 16);

/// What the boundary keeps for one guarded path, shared by every container that guards it:
/// whether its list was protected and its explicit entries before the first cut, with the allows the packages
/// had from the folder above, which a cut makes explicit and narrows, still told as inherited, the list the
/// boundary writes last, the one it found right before that write until the write is known to be done, and
/// whether the owner changed the list while it was guarded. A list on the path is the boundary's own when it is
/// one of those two, or one of them without entries of agents whose access is being taken back. Every other
/// difference is the owner's change, whoever the entry is for; the packages' allows that are kept are the ones the
/// owner has after it ([`owned::packages`]). Where nobody can tell whether the owner made a list or a helper that was
/// stopped did, it is the owner's ([`Snapshot::unclear`]).
///
/// `back` names the container whose release, the last one, began to give the path its own list back, until another
/// guard cuts it. The path has either list then, and only one that names that container as it was written is the
/// boundary's own. It is empty where an older record does not say which container it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: String,
    pub protected: bool,
    pub original: Vec<u8>,
    pub set: Vec<u8>,
    pub before: Option<Vec<u8>>,
    pub changed: bool,
    pub back: Option<Vec<u8>>,
}

/// The entries of a list that are for one container alone, or why it is malformed.
fn naming(list: &[u8], sid: &[u8]) -> Result<Entries, &'static str> {
    let mut all = written(list)?;
    all.retain(|entry| entry[0] <= 1 && entry[8..] == *sid);
    Ok(all)
}

/// A list as it is once its path takes nothing from above any more: what the folder above passed on is its own.
fn closed(list: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut own = written(list)?;
    for entry in &mut own {
        entry[1] &= !INHERITED;
    }
    list_from(&list[..ACL_HEADER_BYTES], &own)
}

/// What the owner made the list on a path from ([`Snapshot::origin`]).
struct Origin {
    /// The list it had, as one that takes nothing from above.
    list: Vec<u8>,
    /// Whether the path took from above then, so that it is its owner who closed it.
    open: bool,
    unclear: bool,
}

impl Snapshot {
    /// The list the boundary wrote or the path had without that write, whichever the one on a path that takes nothing
    /// from above came from. A helper that was stopped between its snapshot and its list leaves two the path may
    /// have had, and the owner may have changed either. An entry for a packaged program that only one of them has
    /// tells which. Where none does and the owner could have made the list out of the other one, by closing the path
    /// or taking such an entry off, nobody can tell, and it counts as made by the owner. Inputs: the list without
    /// ways and the containers whose access is being taken back. Output: what it came from, or why a list is
    /// malformed.
    fn origin(&self, list: &[u8], gone: &Gone<'_>) -> Result<Origin, &'static str> {
        let set = Origin {
            list: closed(&self.set)?,
            open: self.before.is_none() && explicit(&self.set)? != self.set,
            unclear: false,
        };
        let (other, open) = match (&self.back, &self.before) {
            (Some(_), _) => (&self.original, !self.protected),
            (None, Some(before)) => {
                let passed_on = explicit(before)? != *before;
                let first = !self.protected && *before == self.original;
                (before, passed_on || first)
            }
            (None, None) => return Ok(set),
        };
        let (made, _) = owned::apart(list, &set.list, &closed(other)?)?;
        if !made.is_empty() {
            return Ok(set);
        }
        let other = closed(gone.taken(other)?.as_deref().unwrap_or(other))?;
        let (kept, taken) = owned::apart(list, &other, &set.list)?;
        let closed_since = kept.is_empty() && open && gone.left_of(&set.list, list)?;
        let mut owners = owned::of(&closed(&self.original)?)?;
        owners.retain(|entry| !gone.agents.contains(&&entry[8..]));
        let unclear = closed_since || owned::lacks(&taken, &owners, list)?;
        if kept.is_empty() && !unclear {
            return Ok(set);
        }
        Ok(Origin {
            list: other,
            open,
            unclear,
        })
    }

    /// Whether nobody can tell if the owner or a helper that was stopped made the list on a path ([`Self::origin`]),
    /// or on one that takes from above again, whether the owner took a packaged program off it or a guard did. Inputs:
    /// the list, whether it takes nothing from above and the containers whose access is being taken back. Output: the
    /// answer, or why a list is malformed.
    pub fn unclear(&self, list: &[u8], cut: bool, gone: &Gone<'_>) -> Result<bool, &'static str> {
        let (bare, _) = split(list)?;
        if cut {
            return Ok(self.origin(&bare, gone)?.unclear);
        }
        let own = owned::of(&explicit(&self.original)?)?;
        let lacks = own.iter().any(|entry| {
            !spans(&bare).is_ok_and(|all| all.into_iter().any(|span| bare[span.range] == entry[..]))
        });
        Ok(self.back.is_some() && lacks && !owned::tells(&self.set, &self.original, &bare)?)
    }

    /// Whether a list is the boundary's own ([`Snapshot`]). Inputs: the list without ways, whether it takes nothing
    /// from above and the containers whose access is being taken back. Output: the answer, no where nobody can tell,
    /// or why a list is malformed.
    fn wrote(&self, (list, cut): (&[u8], bool), gone: &Gone<'_>) -> Result<bool, &'static str> {
        if let Some(sid) = &self.back {
            return self.guards((list, cut), gone, sid);
        }
        if self.unclear(list, cut, gone)? {
            return Ok(false);
        }
        for known in std::iter::once(&self.set).chain(&self.before) {
            if gone.left_of(known, list)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a list is the boundary's own at the release of the last container that guards the path: it names that
    /// one just as it did when it was written, and the one whose release began to give the path back. The list the
    /// path gets back does not, and one that takes nothing from above and looks like it is the owner's, who cut the
    /// path since. Inputs: as [`Self::wrote`] and the container's SID.
    fn guards(
        &self,
        (list, cut): (&[u8], bool),
        gone: &Gone<'_>,
        sid: &[u8],
    ) -> Result<bool, &'static str> {
        if self.unclear(list, cut, gone)? {
            return Ok(false);
        }
        let of = |list: &[u8]| -> Result<[Entries; 2], &'static str> {
            let back = self.back.as_deref().unwrap_or(sid);
            Ok([naming(list, sid)?, naming(list, back)?])
        };
        let here = of(list)?;
        for known in std::iter::once(&self.set).chain(&self.before) {
            if of(known)? == here && gone.left_of(known, list)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The packages' allows as the owner has them, by the list on the path. Inputs: the list without ways and
    /// whether it takes nothing from above; one that does may be what the path got back, and one that could be
    /// either is that once a release began to give it back ([`handing_back`]).
    fn packages(&self, list: &[u8], cut: bool, gone: &Gone<'_>) -> Result<Entries, &'static str> {
        if cut {
            let from = self.origin(list, gone)?.list;
            return owned::packages(&self.original, &[&from], list);
        }
        if self.back.is_some() && !owned::tells(&self.set, &self.original, list)? {
            return owned::packages(&self.original, &[&self.original], list);
        }
        let mut known = vec![&self.set[..], &self.original];
        known.extend(self.before.as_deref());
        owned::packages(&self.original, &known, list)
    }

    /// The snapshot once the owner's change is seen. Inputs: as [`Self::packages`]. Output: it marked as changed,
    /// with the packages' allows the owner has now, which may be more than the record keeps ([`Self::kept`]). A path
    /// that took from above until its owner closed it is as one that is seen for the first time.
    fn seen(&self, list: &[u8], cut: bool, gone: &Gone<'_>) -> Result<Self, &'static str> {
        let from = cut.then(|| self.origin(list, gone)).transpose()?;
        if from.as_ref().is_some_and(|from| from.open) {
            let packages = self.packages(list, cut, gone)?;
            return Ok(Self {
                protected: true,
                original: with_packages(&explicit(list)?, &packages, true)?,
                changed: false,
                back: None,
                ..self.clone()
            });
        }
        let unclear = from.is_some_and(|from| from.unclear);
        Ok(Self {
            original: holding(&self.original, &self.packages(list, cut, gone)?)?,
            changed: true,
            back: self.back.clone().filter(|_| !unclear),
            ..self.clone()
        })
    }

    /// The list of the path with what its folder passed on before a guard cut it told as inherited, which that
    /// guard made an entry of the path's own. A path its owner had cut has only entries of its own. Input: the
    /// list. Output: the same with the flags it had, or why it is malformed.
    pub fn from_above(&self, list: &[u8]) -> Result<Vec<u8>, &'static str> {
        if self.protected {
            return Ok(list.to_vec());
        }
        let (bare, _) = split(list)?;
        owned::from_above(list, &self.packages(&bare, true, &Gone::default())?)
    }

    /// The snapshot once its list is known to have been on the path.
    pub fn settled(self) -> Self {
        Self {
            before: None,
            ..self
        }
    }

    /// The snapshot, or the refusal when one of its lists is longer than the record keeps.
    fn kept(self) -> Result<Self, &'static str> {
        let lists = [Some(&self.original), Some(&self.set), self.before.as_ref()];
        if lists
            .into_iter()
            .flatten()
            .any(|list| list.len() > LIST_BYTES_MAX)
        {
            return Err(TOO_LONG);
        }
        Ok(self)
    }
}

/// What releasing a guarded path does: the list to write (None leaves it), the protection to
/// put back (None keeps the current one), the snapshot to keep (None removes its line), and
/// whether the owner's own list was kept, for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub list: Option<Vec<u8>>,
    pub protected: Option<bool>,
    pub snapshot: Option<Snapshot>,
    pub owner_changed: bool,
}

/// Containers whose entries are taken back, each with whether its agent could write at the path, the containers of
/// every recorded agent, whose entries are no owner's, and the list the path gets where its own one held nothing
/// else.
#[derive(Debug, Clone, Copy, Default)]
pub struct Gone<'a> {
    pub reaches: &'a [Reach<'a>],
    pub agents: &'a [&'a [u8]],
    pub private: &'a [u8],
}

impl Gone<'_> {
    /// A list without what the containers leave on it. Output: the new list, none when it holds
    /// nothing of theirs, or why it is malformed.
    fn taken(&self, list: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        let mut left = None;
        for reach in self.reaches {
            assert!(!reach.own, "a guarded path is nobody's own folder");
            let held = left.as_deref().unwrap_or(list);
            if let Some(fewer) = reach.without(held, 1)? {
                left = Some(fewer);
            }
        }
        Ok(left)
    }

    /// Whether a list is what is left of another one, as [`written`] has them: the same, or without some of what
    /// the containers leave there. One with an entry the other does not have is not, also where that entry is
    /// for one of the containers.
    fn left_of(&self, whole: &[u8], list: &[u8]) -> Result<bool, &'static str> {
        let others = |list: &[u8]| written(self.taken(list)?.as_deref().unwrap_or(list));
        let known = written(whole)?;
        let more = written(list)?.iter().any(|entry| !known.contains(entry));
        Ok(!more && others(whole)? == others(list)?)
    }

    /// The list a path gets back at its last release, without what the containers leave on it. One
    /// that inherits nothing and held only that is the private one, so the path never ends with a list
    /// that lets nobody in.
    fn original(&self, saved: &Snapshot) -> Result<Vec<u8>, &'static str> {
        let Some(left) = self.taken(&saved.original)? else {
            return Ok(saved.original.clone());
        };
        if saved.protected && spans(&left)?.is_empty() {
            return Ok(self.private.to_vec());
        }
        Ok(left)
    }
}

/// The entries of a list that count: of several that are the same only the first, since the others change
/// nothing and a list may come back without them. Input: the list. Output: them in their order, or why it is malformed.
fn written(list: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut kept: Vec<Vec<u8>> = Vec::new();
    for span in spans(list)? {
        let entry = list[span.range].to_vec();
        if !kept.contains(&entry) {
            kept.push(entry);
        }
    }
    Ok(kept)
}

/// The snapshot to save before a container cuts and sets a guarded path, called while the shared lock is held. A path
/// seen for the first time keeps its protection and explicit entries as they are now, less the container's own, such
/// as an older boundary's deny, unless a list that inherits nothing holds only those, which [`release`] replaces, and
/// with what packages inherit there. One that takes from above again counts as seen for the first time, with the
/// packages' allows its owner had. A path already guarded is marked changed when its list is neither the boundary's
/// own ([`Snapshot`]) nor its uncut original, as when the owner edited it. A container's way through the path is no
/// such edit and is never kept ([`split`]). That a release began to give the path back stays noted while the path
/// takes nothing from above, and a caller that cuts it takes that off. Inputs: the saved snapshot if any, the path,
/// the container SID, whether its list is protected now, its list now, the list about to be written and the containers
/// that are gone. Output: the snapshot, or the refusal when a list, or what the path had with the owner's change, is
/// malformed or longer than the boundary keeps.
pub fn guard(
    saved: Option<&Snapshot>,
    path: &str,
    sid: &[u8],
    protected: bool,
    current: &[u8],
    target: &[u8],
    gone: &Gone<'_>,
) -> Result<Snapshot, &'static str> {
    assert_eq!(check_path(path), Ok(()));
    if current.len() > LIST_BYTES_MAX || target.len() > LIST_BYTES_MAX {
        return Err(TOO_LONG);
    }
    assert!(package(sid));
    entries(target)?;
    let (current, _) = split(current)?;
    let (target, _) = split(target)?;
    let Some(saved) = saved.filter(|_| protected) else {
        let owners = match saved {
            Some(saved) => {
                let packages = saved.packages(&current, false, &Gone::default())?;
                with_packages(&current, &packages, false)?
            }
            None => current.clone(),
        };
        let found = explicit(&owners)?;
        let mut original = match without(&found, sid)? {
            Some(left) if !protected || !spans(&left)?.is_empty() => left,
            _ => found,
        };
        let others = without_any(&owners, sid)?.unwrap_or(owners);
        let all = owned::of(&others)?;
        if all.iter().any(|entry| entry[1] & INHERITED != 0) {
            original = holding(&original, &all)?;
        }
        if original.len() > LIST_BYTES_MAX {
            return Err(TOO_LONG);
        }
        return Ok(Snapshot {
            path: path.to_owned(),
            protected,
            original,
            before: (current != target).then_some(current),
            set: target,
            changed: false,
            back: None,
        });
    };
    assert!(same(&saved.path, path));
    let uncut = protected == saved.protected && explicit(&current)? == explicit(&saved.original)?;
    let saved = if uncut || saved.wrote((&current, protected), gone)? {
        saved.clone()
    } else {
        saved.seen(&current, protected, gone)?
    };
    let noted = Snapshot {
        before: (current != target).then_some(current),
        set: target,
        ..saved
    };
    noted.kept()
}

/// The snapshot to save before a container gets a folder granted that only others guard: the one [`guard`]
/// gives for that write, with the container's entries in the original, too, so that it keeps its access when
/// the guards end. Inputs: that snapshot, the container SID, a role that does not cut and whether the path is a
/// folder. Output: the snapshot, or why the original cannot take the entries.
pub fn granted(
    noted: Snapshot,
    sid: &[u8],
    access: Access,
    folder: bool,
) -> Result<Snapshot, &'static str> {
    assert!(!access.cuts(), "a role that cuts is a guard");
    let Some(original) = converge(&explicit(&noted.original)?, sid, access, folder)? else {
        return Ok(noted);
    };
    let mut all = owned::of(&noted.original)?;
    all.retain(|entry| entry[1] & INHERITED != 0);
    let original = match all.is_empty() {
        true => original,
        false => holding(&original, &[owned::of(&original)?, all].concat())?,
    };
    Snapshot { original, ..noted }.kept()
}

/// What releasing one container's guard on a path does, called while the shared lock is held. While another container
/// still guards the path, only this container's entries go and the path stays cut. When this was the last guard, the
/// original list and protection come back only if the path still holds the boundary's own list ([`Snapshot`]) or has
/// its own one back already, and the owner never changed it; otherwise the owner's list stays with only this
/// container's entries taken out and the packages' allows as the owner has them, but for those from above while
/// another container guards a folder around the path. The ways other containers have through the path stay open and
/// count as no change. What is kept for the path names no container that is gone once the list is written. Inputs: the
/// snapshot, the path's list now and whether that takes nothing from above, the container SID, the containers that are
/// gone, this one among them, and how other containers' records still guard the path. Output: the release, or the
/// refusal when a list is malformed or longer than the boundary keeps.
pub fn release(
    saved: &Snapshot,
    (current, cut): (&[u8], bool),
    sid: &[u8],
    gone: &Gone<'_>,
    standing: impl Into<Standing>,
) -> Result<Release, &'static str> {
    let standing = standing.into();
    assert!(package(sid));
    assert!(gone.reaches.iter().any(|reach| reach.container == sid));
    assert_eq!(check_path(&saved.path), Ok(()));
    let withdrawn = without(current, sid)?;
    let (bare, _) = split(current)?;
    let ours = match standing.here {
        true => saved.wrote((&bare, cut), gone)?,
        false => saved.guards((&bare, cut), gone, sid)?,
    };
    let uncut =
        cut == saved.protected && gone.left_of(&explicit(&saved.original)?, &explicit(&bare)?)?;
    let seen = match ours || uncut {
        true => None,
        false => Some(saved.seen(&bare, cut, gone)?),
    };
    let saved = seen.as_ref().unwrap_or(saved);
    let (set, ways) = split(withdrawn.as_deref().unwrap_or(current))?;
    let original = gone.original(saved)?;
    if standing.here {
        let snapshot = Snapshot {
            original,
            before: withdrawn.is_some().then_some(bare),
            set,
            ..saved.clone()
        };
        return Ok(Release {
            snapshot: Some(snapshot.kept()?),
            list: withdrawn,
            protected: None,
            owner_changed: false,
        });
    }
    if saved.changed || seen.is_some() {
        let mut packages = owned::of(&original)?;
        packages.retain(|entry| !standing.around || entry[1] & INHERITED == 0);
        let whole = with_packages(&set, &packages, true)?;
        let list = match whole == set {
            true => withdrawn,
            false => Some(joined(&whole, &ways)?),
        };
        return Ok(Release {
            list,
            protected: None,
            snapshot: None,
            owner_changed: true,
        });
    }
    Ok(Release {
        list: Some(joined(&explicit(&original)?, &ways)?),
        protected: Some(saved.protected),
        snapshot: None,
        owner_changed: false,
    })
}

/// What to save before the last release of a path gives it its own list back, so that one that is stopped then is
/// gone on with from that list, whatever other agents do in between: the list on the path, the one it gets and
/// whose release it is. Inputs: the saved snapshot, the list on the path, where the owner changed it the one the
/// path gets and whether that takes nothing from above, and the containers that are gone, first the one that is
/// released. Output: the snapshot, none when it stays as it is or when the owner's list is longer than the boundary
/// keeps and the saved one lets no packaged program in, or the refusal when one is malformed or when that list is
/// too long and a release gone on with from the saved one could let in again whom the owner took off since.
pub fn handing_back(
    saved: &Snapshot,
    current: &[u8],
    changed: Option<(&[u8], bool)>,
    gone: &Gone<'_>,
) -> Result<Option<Snapshot>, &'static str> {
    let (bare, _) = split(current)?;
    let (original, protected) = match changed {
        None => (gone.original(saved)?, saved.protected),
        Some((wanted, cut)) => {
            let own = explicit(&split(wanted)?.0)?;
            (gone.taken(&own)?.unwrap_or(own), cut)
        }
    };
    if bare.len().max(original.len()) > LIST_BYTES_MAX {
        let lets_in = !owned::of(&saved.original)?.is_empty();
        return if lets_in { Err(TOO_LONG) } else { Ok(None) };
    }
    let back = match &saved.back {
        Some(back) if !naming(&bare, back)?.is_empty() => back,
        _ => gone.reaches[0].container,
    };
    let kept = Snapshot {
        path: saved.path.clone(),
        protected,
        original,
        before: None,
        set: bare,
        changed: saved.changed || changed.is_some(),
        back: Some(back.to_vec()),
    };
    Ok((kept != *saved).then_some(kept))
}

/// The list of a path that takes from above though the boundary had cut it, with the packages' allows as its owner
/// has them. Inputs: the snapshot, the list and the containers that are gone. Output: the list, none when it stays
/// as it is, or why it is malformed.
pub fn opened(
    saved: &Snapshot,
    list: &[u8],
    gone: &Gone<'_>,
) -> Result<Option<Vec<u8>>, &'static str> {
    let (bare, ways) = split(list)?;
    let kept = holding(&saved.original, &saved.packages(&bare, false, gone)?)?;
    let kept = gone.taken(&kept)?.unwrap_or(kept);
    let whole = with_packages(&bare, &owned::of(&kept)?, false)?;
    (whole != bare).then(|| joined(&whole, &ways)).transpose()
}

/// The snapshot of a path that only other containers guard, to save before the entries of one that is gone are taken
/// off it: the list the path has now and the one it gets, unless the owner changed it, so that the later release of a
/// container that guards the path does not take the difference for the owner's change, and in any case an original
/// without them. A list of which nobody can tell who made it counts as the owner's change. Inputs: the saved snapshot,
/// the path's list now and whether that takes nothing from above, none when it cannot be told, and the containers that
/// are gone, first the one that is taken off the path. Output: the snapshot to save, none when it stays as it is, or
/// why a list is malformed or too long to keep.
pub fn without_container(
    saved: &Snapshot,
    current: Option<(&[u8], bool)>,
    gone: &Gone<'_>,
) -> Result<Option<Snapshot>, &'static str> {
    assert!(!gone.reaches.is_empty(), "one container is taken off");
    let bare = current.map(|(list, cut)| Ok::<_, &'static str>((split(list)?.0, cut)));
    let bare = bare.transpose()?;
    let unclear = bare
        .as_ref()
        .map(|(bare, cut)| saved.unclear(bare, *cut, gone));
    let unclear = unclear.transpose()?.unwrap_or(false);
    let seen = match &bare {
        Some((bare, cut)) if unclear => Some(saved.seen(bare, *cut, gone)?),
        _ => None,
    };
    let taken_off = Gone {
        reaches: &gone.reaches[..1],
        ..*gone
    };
    let (before, set) = match bare {
        Some((bare, cut)) if unclear || saved.wrote((&bare, cut), gone)? => {
            match taken_off.taken(&bare)? {
                Some(left) => (Some(bare), left),
                None => (None, bare),
            }
        }
        bare => {
            let before = saved.before.as_ref().filter(|_| bare.is_some());
            let left = before.map(|before| taken_off.taken(before)).transpose()?;
            (left.flatten().or(saved.before.clone()), saved.set.clone())
        }
    };
    let noted = seen.as_ref().unwrap_or(saved);
    let kept = Snapshot {
        original: gone.original(noted)?,
        before,
        set,
        ..noted.clone()
    };
    (kept != *saved).then(|| kept.kept()).transpose()
}

/// Whether the list on a path is the boundary's own, so that what the path had before may be forgotten once
/// containers that are gone are taken off it. Another list is the owner's, and what a stopped helper saved tells
/// what the owner changed still, unless nobody can tell who made it: [`without_container`] has it as the owner's then.
/// Inputs: the saved snapshot, the list and whether it takes nothing from above, and the containers that are gone.
/// Output: the answer, or why a list is malformed.
pub fn settles(
    saved: &Snapshot,
    (list, cut): (&[u8], bool),
    gone: &Gone<'_>,
) -> Result<bool, &'static str> {
    Ok(saved.unclear(list, cut, gone)? || saved.wrote((&split(list)?.0, cut), gone)?)
}

/// Stands in the record for a list that is not there.
const NONE: &str = "-";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || text.len() > 2 * LIST_BYTES_MAX {
        return None;
    }
    let digit = |unit: u8| match unit {
        b'0'..=b'9' => Some(unit - b'0'),
        b'a'..=b'f' => Some(unit - b'a' + 10),
        _ => None,
    };
    text.as_bytes()
        .chunks(2)
        .map(|pair| Some((digit(pair[0])? << 4) | digit(pair[1])?))
        .collect()
}

/// Whether bytes are one whole SID of a packaged program, no longer than Windows has them.
fn container(sid: &[u8]) -> bool {
    package(sid) && sid.len() == 8 + 4 * usize::from(sid[1]) && sid.len() <= SID_BYTES_MAX
}

fn flag(word: &str) -> Option<bool> {
    match word {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// Writes the shared record as text: the header, then one line per path with its protection,
/// changed flag, original explicit list, last written list, the one found before it and the container that is giving
/// the path back in lowercase hex, `-` for none, and the path last, since a path may hold spaces. Input: the snapshots. Output: the text, or the refusal
/// when there are more than 256 paths.
pub fn encode(snapshots: &[Snapshot]) -> Result<String, &'static str> {
    if snapshots.len() > PATHS_MAX {
        return Err("too many guarded paths to record");
    }
    let mut text = format!("{HEADER}\n");
    for snapshot in snapshots {
        assert_eq!(check_path(&snapshot.path), Ok(()));
        assert!(snapshot.original.len() <= LIST_BYTES_MAX);
        assert!(snapshot.set.len() <= LIST_BYTES_MAX);
        let (before, back) = (snapshot.before.as_deref(), snapshot.back.as_deref());
        assert!(before.is_none_or(|before| before.len() <= LIST_BYTES_MAX));
        assert!(back.is_none_or(|sid| sid.is_empty() || container(sid)));
        text.push_str(&format!(
            "{} {} {} {} {} {} {}\n",
            u8::from(snapshot.protected),
            u8::from(snapshot.changed),
            hex(&snapshot.original),
            hex(&snapshot.set),
            before.map_or_else(|| NONE.to_owned(), hex),
            back.map_or_else(|| NONE.to_owned(), hex),
            snapshot.path
        ));
    }
    assert!(text.len() <= RECORD_BYTES_MAX);
    Ok(text)
}

/// Reads a record written by [`encode`], refusing anything else rather than guessing what a
/// guarded path held: the header first, flags 0 or 1, well-formed access lists in lowercase
/// hex, plain drive paths, whole SIDs, each path once, at most 256 lines. Of the older records the first has no list found
/// before a write, and the second says that a path is given back by naming the same list twice. Input: the text.
/// Output: the snapshots, or the refusal.
pub fn decode(text: &str) -> Result<Vec<Snapshot>, &'static str> {
    const DAMAGED: &str = "the record of guarded paths is damaged";
    if text.len() > RECORD_BYTES_MAX {
        return Err(DAMAGED);
    }
    let body = text.strip_suffix('\n').ok_or(DAMAGED)?;
    let mut lines = body.split('\n');
    let fields_each = match lines.next() {
        Some(HEADER) => 7,
        Some(HEADER_TWO) => 6,
        Some(HEADER_ONE) => 5,
        _ => return Err(DAMAGED),
    };
    let mut snapshots: Vec<Snapshot> = Vec::new();
    for line in lines {
        let mut fields = line.splitn(fields_each, ' ');
        let mut next = || fields.next().ok_or(DAMAGED);
        let protected = flag(next()?).ok_or(DAMAGED)?;
        let changed = flag(next()?).ok_or(DAMAGED)?;
        let original = unhex(next()?).ok_or(DAMAGED)?;
        let set = unhex(next()?).ok_or(DAMAGED)?;
        let mut kept = |there: bool| match there.then(&mut next).transpose()? {
            None | Some(NONE) => Ok(None),
            Some(text) => unhex(text).map(Some).ok_or(DAMAGED),
        };
        let (before, back) = (kept(fields_each > 5)?, kept(fields_each > 6)?);
        let twice = fields_each == 6 && before.as_ref() == Some(&set);
        let back = back.or(twice.then(Vec::new));
        let path = next()?;
        check_path(path).map_err(|_| DAMAGED)?;
        entries(&original).map_err(|_| DAMAGED)?;
        entries(&set).map_err(|_| DAMAGED)?;
        if let Some(before) = &before {
            entries(before).map_err(|_| DAMAGED)?;
        }
        if back
            .as_ref()
            .is_some_and(|sid| !sid.is_empty() && !container(sid))
        {
            return Err(DAMAGED);
        }
        if snapshots.len() == PATHS_MAX || snapshots.iter().any(|seen| same(&seen.path, path)) {
            return Err(DAMAGED);
        }
        snapshots.push(Snapshot {
            path: path.to_owned(),
            protected,
            original,
            set,
            before,
            changed,
            back,
        });
    }
    assert!(snapshots.len() <= PATHS_MAX);
    Ok(snapshots)
}

#[cfg(test)]
mod tests;
