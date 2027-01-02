use crate::back::Reach;
use crate::dacl::{INHERITED, converge, entries, explicit, package, spans, without, without_any};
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
/// The most guarded paths one record holds: a few per profile, for every agent on the machine.
pub const PATHS_MAX: usize = 256;
/// The longest access list kept for a guarded path; a path with a longer list is not guarded.
pub const LIST_BYTES_MAX: usize = 8 * 1024;
/// The largest record the helper reads: every path with three lists and a SID of 68 bytes, the longest sizes.
pub const RECORD_BYTES_MAX: usize = PATHS_MAX * (6 * LIST_BYTES_MAX + 2 * 68 + 1024 + 16);

/// What the boundary keeps for one guarded path, shared by every container that guards it:
/// whether its list was protected and its explicit entries before the first cut, with the allows the packages
/// had from the folder above, which a cut makes explicit and narrows, still told as inherited, the list the
/// boundary writes last, the one it found right before that write until the write is known to be done, and
/// whether the owner changed the list while it was guarded. A list on the path is the boundary's own when it is
/// one of those two, or one of them without entries of agents whose access is being taken back. Every other
/// difference is the owner's change, whoever the entry is for; the packages' allows that are kept are the ones the
/// owner has after it ([`owned::packages`]).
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

impl Snapshot {
    /// Whether a list is the boundary's own ([`Snapshot`]). Inputs: the list without ways and the containers
    /// whose access is being taken back. Output: the answer, or why a list is malformed.
    fn wrote(&self, list: &[u8], gone: &Gone<'_>) -> Result<bool, &'static str> {
        if let Some(sid) = &self.back {
            return self.guards(list, gone, sid);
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
    fn guards(&self, list: &[u8], gone: &Gone<'_>, sid: &[u8]) -> Result<bool, &'static str> {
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
    fn packages(&self, list: &[u8], cut: bool) -> Result<Entries, &'static str> {
        let back = self.back.is_some() && (!cut || self.protected);
        if back && !owned::tells(&self.set, &self.original, list)? {
            return owned::packages(&self.original, &[&self.original], list);
        }
        let mut written = vec![&self.set[..]];
        written.extend(self.before.as_deref());
        if !cut {
            written.push(&self.original);
        }
        owned::packages(&self.original, &written, list)
    }

    /// The snapshot once the owner's change is seen. Inputs: as [`Self::packages`]. Output: it marked as changed,
    /// with the packages' allows the owner has now, unless those are more than the boundary keeps.
    fn seen(&self, list: &[u8], cut: bool) -> Result<Self, &'static str> {
        let original = holding(&self.original, &self.packages(list, cut)?)?;
        let fits = original.len() <= LIST_BYTES_MAX;
        Ok(Self {
            original: if fits {
                original
            } else {
                self.original.clone()
            },
            changed: true,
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
        owned::from_above(list, &self.packages(&bare, true)?)
    }

    /// The snapshot, or the refusal when one of its lists is longer than the record keeps.
    fn kept(self) -> Result<Self, &'static str> {
        let lists = [Some(&self.original), Some(&self.set), self.before.as_ref()];
        if lists
            .into_iter()
            .flatten()
            .any(|list| list.len() > LIST_BYTES_MAX)
        {
            return Err("a guarded path's access list is too long to keep");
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

/// Containers whose entries are taken back, each with whether its agent could write at the path, and
/// the list the path gets where its own one held nothing else.
#[derive(Debug, Clone, Copy)]
pub struct Gone<'a> {
    pub reaches: &'a [Reach<'a>],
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

/// The snapshot to save before a container cuts and sets a guarded path, called while the
/// shared lock is held. A path seen for the first time keeps its protection and explicit
/// entries as they are now, less the container's own, such as an older boundary's deny, unless a list
/// that inherits nothing holds only those, which [`release`] replaces, and with what packages inherit there. One
/// that takes from above again counts as seen for the first time, with the packages' allows its owner had. A path already guarded is marked
/// changed when its list is neither the boundary's own ([`Snapshot`]) nor its uncut original, as when the
/// owner edited it. A container's way through the path is no
/// such edit and is never kept ([`split`]). That a release began to give the path back stays noted while the path
/// takes nothing from above, and a caller that cuts it takes that off. Inputs: the saved snapshot if any, the
/// path, the container SID, whether its list is protected now, its list now, the list
/// about to be written and the other containers whose access is being taken back. Output: the snapshot, or the
/// refusal when a list is malformed or longer than the boundary keeps.
pub fn guard(
    saved: Option<&Snapshot>,
    path: &str,
    sid: &[u8],
    protected: bool,
    current: &[u8],
    target: &[u8],
    leaving: &[Reach<'_>],
) -> Result<Snapshot, &'static str> {
    assert_eq!(check_path(path), Ok(()));
    if current.len() > LIST_BYTES_MAX || target.len() > LIST_BYTES_MAX {
        return Err("a guarded path's access list is too long to keep");
    }
    assert!(package(sid));
    entries(target)?;
    let (current, _) = split(current)?;
    let (target, _) = split(target)?;
    let Some(saved) = saved.filter(|_| protected) else {
        let owners = match saved {
            Some(saved) => with_packages(&current, &saved.packages(&current, false)?, false)?,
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
            return Err("a guarded path's access list is too long to keep");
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
    let gone = Gone {
        reaches: leaving,
        private: &[],
    };
    let uncut = protected == saved.protected && explicit(&current)? == explicit(&saved.original)?;
    let saved = if uncut || saved.wrote(&current, &gone)? {
        saved.clone()
    } else {
        saved.seen(&current, protected)?
    };
    Ok(Snapshot {
        before: (current != target).then_some(current),
        set: target,
        ..saved
    })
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

/// What releasing one container's guard on a path does, called while the shared lock is held.
/// While another container still guards the path, only this container's entries go and the
/// path stays cut. When this was the last guard, the original list and protection come back
/// only if the path still holds the boundary's own list ([`Snapshot`]) and the owner never changed it; otherwise
/// the owner's list stays with only this container's entries taken out and the packages' allows as the owner has
/// them, but for those from above while another container guards a folder around the path.
/// The ways other containers have through the path stay open and count as no change. What is kept
/// for the path names no container that is gone once the list is written. Inputs: the snapshot, the path's list
/// now, the container SID, the containers that are gone, this one among them, and how other containers'
/// records still guard the path. Output: the release, or the refusal when a list is malformed or longer than the
/// boundary keeps.
pub fn release(
    saved: &Snapshot,
    current: &[u8],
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
        true => saved.wrote(&bare, gone)?,
        false => saved.guards(&bare, gone, sid)?,
    };
    let seen = match ours {
        true => None,
        false => Some(saved.seen(&bare, true)?),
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
    if saved.changed {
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
/// released. Output: the snapshot, none when it stays as it is or the owner's list is longer than the boundary
/// keeps, or why one is malformed.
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
        return Ok(None);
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
    let kept = holding(&saved.original, &saved.packages(&bare, false)?)?;
    let kept = gone.taken(&kept)?.unwrap_or(kept);
    let whole = with_packages(&bare, &owned::of(&kept)?, false)?;
    (whole != bare).then(|| joined(&whole, &ways)).transpose()
}

/// The snapshot of a path that only other containers guard, to save before the entries of one that is gone
/// are taken off it: the list the path has now and the one it gets, unless the owner changed it, so that the
/// later release of a container that guards the path does not take the difference for the owner's
/// change, and in any case an original without them. Inputs: the saved snapshot, the path's list
/// now, none when it cannot be told, and the containers that are gone, first the one that is taken off the
/// path. Output: the snapshot to save, none when it stays as it is, or why a list is malformed or too long to keep.
pub fn without_container(
    saved: &Snapshot,
    current: Option<&[u8]>,
    gone: &Gone<'_>,
) -> Result<Option<Snapshot>, &'static str> {
    assert!(!gone.reaches.is_empty(), "one container is taken off");
    let bare = current.map(split).transpose()?.map(|(bare, _)| bare);
    let taken_off = Gone {
        reaches: &gone.reaches[..1],
        ..*gone
    };
    let (before, set) = match bare {
        Some(bare) if saved.wrote(&bare, gone)? => match taken_off.taken(&bare)? {
            Some(left) => (Some(bare), left),
            None => (None, bare),
        },
        _ => (saved.before.clone(), saved.set.clone()),
    };
    let kept = Snapshot {
        original: gone.original(saved)?,
        before,
        set,
        ..saved.clone()
    };
    (kept != *saved).then(|| kept.kept()).transpose()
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
        assert!(back.is_none_or(|sid| sid.is_empty() || package(sid)));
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
/// hex, plain drive paths, each path once, at most 256 lines. Of the older records the first has no list found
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
            .is_some_and(|sid| !sid.is_empty() && !package(sid))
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
mod tests {
    use super::*;
    use crate::dacl::{ALL_APPLICATION_PACKAGES, with_allow, without_any};
    use crate::places::CAPABILITY;
    use crate::plan::{MODIFY, READ_EXECUTE};
    use crate::ways::WAY_RIGHTS;

    const HOOKS: &str = r"C:\Users\mira\Projects\shop\.git\hooks";
    const CONTAINER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const TEAMMATE: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
    const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const FULL: u32 = 0x001f_01ff;
    const PRIVATE: [u8; 8] = [2, 0, 8, 0, 0, 0, 0, 0];
    const GONE_CONTAINER: Gone<'_> = gone(&[reach(&CONTAINER)]);
    const GONE_TEAMMATE: Gone<'_> = gone(&[reach(&TEAMMATE)]);

    /// [`super::guard`] with no other container whose access is being taken back.
    fn guard(
        saved: Option<&Snapshot>,
        path: &str,
        sid: &[u8],
        protected: bool,
        current: &[u8],
        target: &[u8],
    ) -> Result<Snapshot, &'static str> {
        super::guard(saved, path, sid, protected, current, target, &[])
    }

    /// A snapshot once its list is known to be on the path.
    fn settled(snapshot: Snapshot) -> Snapshot {
        Snapshot {
            before: None,
            ..snapshot
        }
    }

    const fn reach(container: &[u8]) -> Reach<'_> {
        Reach {
            container,
            wrote: true,
            own: false,
        }
    }

    const fn gone<'a>(reaches: &'a [Reach<'a>]) -> Gone<'a> {
        Gone {
            reaches,
            private: &PRIVATE,
        }
    }

    fn ace(kind: u8, flags: u8, mask: u32, sid: &[u8]) -> Vec<u8> {
        let length = (8 + sid.len()) as u16;
        let mut bytes = vec![kind, flags];
        bytes.extend(length.to_le_bytes());
        bytes.extend(mask.to_le_bytes());
        bytes.extend(sid);
        bytes
    }

    fn acl(aces: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = aces.concat();
        let mut bytes = vec![2, 0];
        bytes.extend(((8 + body.len()) as u16).to_le_bytes());
        bytes.extend((aces.len() as u16).to_le_bytes());
        bytes.extend([0, 0]);
        bytes.extend(body);
        bytes
    }

    fn uncut() -> Vec<u8> {
        acl(&[
            ace(0, 0, 0x2, &OWNER),
            ace(0, 0x13, 0x001f_01ff, &OWNER),
            ace(0, 0x13, 0x0013_01bf, &CONTAINER),
        ])
    }

    fn cut() -> Vec<u8> {
        converge(&uncut(), &CONTAINER, Access::ReadOnly, true)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_first_guard_keeps_the_explicit_entries_and_protection_it_found() {
        let snapshot = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        assert_eq!(
            snapshot,
            Snapshot {
                path: HOOKS.into(),
                protected: false,
                original: acl(&[ace(0, 0, 0x2, &OWNER)]),
                set: cut(),
                before: Some(uncut()),
                changed: false,
                back: None,
            }
        );
        let again = guard(Some(&snapshot), HOOKS, &CONTAINER, true, &cut(), &cut()).unwrap();
        assert_eq!(
            again,
            settled(snapshot.clone()),
            "a path still at what was written stays unchanged"
        );
        let interrupted =
            guard(Some(&snapshot), HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let mut older = uncut();
        older.splice(8..8, ace(1, 0, 0x000d_0156, &CONTAINER));
        older[4] += 1;
        let size = u16::try_from(older.len()).unwrap();
        older[2..4].copy_from_slice(&size.to_le_bytes());
        assert_eq!(
            guard(None, HOOKS, &CONTAINER, false, &older, &cut())
                .unwrap()
                .original,
            snapshot.original,
            "an older boundary's own deny is not kept to come back at release"
        );
        assert!(
            !interrupted.changed,
            "a launch stopped before its cut finds the uncut original, not an owner edit"
        );
    }

    #[test]
    fn an_owner_edit_while_guarded_is_remembered_until_release() {
        let snapshot = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let edited = acl(&[ace(0, 0x3, 0x001f_01ff, &OWNER)]);
        let marked = guard(Some(&snapshot), HOOKS, &CONTAINER, true, &edited, &cut()).unwrap();
        assert!(marked.changed);
        assert_eq!(marked.set, cut());
        let kept = guard(Some(&marked), HOOKS, &CONTAINER, true, &cut(), &cut()).unwrap();
        assert!(
            kept.changed,
            "the mark stays after the boundary writes again"
        );
        let released = release(&kept, &cut(), &CONTAINER, &GONE_CONTAINER, false).unwrap();
        assert_eq!(
            released,
            Release {
                list: without(&cut(), &CONTAINER).unwrap(),
                protected: None,
                snapshot: None,
                owner_changed: true,
            },
            "D3: the owner's list stays and only the container's entries go"
        );
    }

    #[test]
    fn the_last_release_restores_an_untouched_path() {
        let snapshot = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        assert_eq!(
            release(&snapshot, &cut(), &CONTAINER, &GONE_CONTAINER, false).unwrap(),
            Release {
                list: Some(acl(&[ace(0, 0, 0x2, &OWNER)])),
                protected: Some(false),
                snapshot: None,
                owner_changed: false,
            }
        );
        let edited = acl(&[ace(0, 0x3, 0x001f_01ff, &OWNER)]);
        let after_edit = release(&snapshot, &edited, &CONTAINER, &GONE_CONTAINER, false).unwrap();
        assert!(after_edit.owner_changed);
        assert_eq!(
            after_edit.list, None,
            "an edit without the container's entry is left alone"
        );
    }

    #[test]
    fn a_release_while_a_teammate_guards_takes_only_its_own_entries() {
        let both = converge(&cut(), &TEAMMATE, Access::ReadOnly, true)
            .unwrap()
            .unwrap();
        let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let shared = guard(Some(&first), HOOKS, &TEAMMATE, true, &cut(), &both).unwrap();
        assert!(!shared.changed);
        let released = release(&shared, &both, &CONTAINER, &GONE_CONTAINER, true).unwrap();
        let left = without(&both, &CONTAINER).unwrap().unwrap();
        assert_eq!(released.list, Some(left.clone()));
        assert_eq!(released.protected, None, "the path stays cut");
        assert!(!released.owner_changed);
        let kept = released.snapshot.unwrap();
        assert_eq!(kept.set, left);
        assert_eq!(kept.original, first.original);
        assert_eq!(
            release(&kept, &left, &TEAMMATE, &GONE_TEAMMATE, false)
                .unwrap()
                .protected,
            Some(false),
            "the teammate's last release restores the path"
        );
    }

    #[test]
    fn a_teammates_way_through_a_guarded_path_is_no_change_and_outlives_the_release() {
        let way = |list: &[u8]| with_allow(list, &TEAMMATE, WAY_RIGHTS).unwrap().unwrap();
        let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let opened = way(&cut());
        let again = guard(Some(&first), HOOKS, &CONTAINER, true, &opened, &opened).unwrap();
        assert_eq!(again, settled(first.clone()), "nobody edited the list");
        let original = acl(&[ace(0, 0, 0x2, &OWNER)]);
        let released = release(&first, &opened, &CONTAINER, &GONE_CONTAINER, false).unwrap();
        assert!(!released.owner_changed);
        assert_eq!(released.list, Some(way(&original)), "the way stays open");
        let held = way(&uncut());
        let target = way(&cut());
        let late = guard(None, HOOKS, &CONTAINER, false, &held, &target).unwrap();
        assert_eq!(late, first, "a way is never kept to come back");
        let closed = release(&late, &cut(), &CONTAINER, &GONE_CONTAINER, false).unwrap();
        assert_eq!(closed.list, Some(original));
    }

    #[test]
    fn a_record_written_reads_back_the_same_and_damage_is_refused() {
        let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let second = Snapshot {
            path: r"C:\Users\mira\Projects\shop\my context".into(),
            protected: true,
            changed: true,
            back: Some(CONTAINER.to_vec()),
            ..first.clone()
        };
        let text = encode(&[first.clone(), second.clone()]).unwrap();
        assert!(text.starts_with("crazyagent-win-protected 3\n"));
        assert!(text.ends_with(" C:\\Users\\mira\\Projects\\shop\\my context\n"));
        assert_eq!(decode(&text).unwrap(), [first.clone(), second]);
        assert_eq!(decode(&encode(&[]).unwrap()).unwrap(), []);
        let good = encode(std::slice::from_ref(&first)).unwrap();
        for bad in [
            String::new(),
            good.replace(HEADER, "crazyagent-win-protected 4"),
            good.replace(HEADER, HEADER_TWO),
            good.replace(HEADER, HEADER_ONE),
            good.replacen(" - C:", &format!(" {} C:", hex(&OWNER)), 1),
            good.replacen(&hex(&uncut()), "", 1),
            good.replacen("\n0 0 ", "\n2 0 ", 1),
            good.replacen("\n0 0 ", "\n0 x ", 1),
            good.replace(HOOKS, r"Projects\shop\.git\hooks"),
            good.replace('\n', "\r\n"),
            format!("{good}\n"),
            good.replacen(&hex(&first.set), &hex(&first.set).to_uppercase(), 1),
            good.replacen(&hex(&first.set), &hex(&first.set)[..10], 1),
            good.replacen(&hex(&first.set), "0", 1),
            format!(
                "{good}{}\n",
                good.lines()
                    .nth(1)
                    .unwrap()
                    .replace(HOOKS, &HOOKS.to_uppercase())
            ),
        ] {
            assert!(decode(&bad).is_err(), "{bad:?}");
        }
        assert!(decode(&"x".repeat(RECORD_BYTES_MAX + 1)).is_err());
        let older = good.replace(HEADER, "crazyagent-win-protected 1").replacen(
            &format!("{} - C:", hex(&uncut())),
            "C:",
            1,
        );
        assert_eq!(decode(&older).unwrap(), [settled(first.clone())]);
        let many: Vec<Snapshot> = (0..=PATHS_MAX)
            .map(|n| Snapshot {
                path: format!(r"C:\p{n}"),
                ..first.clone()
            })
            .collect();
        assert!(encode(&many).is_err());
        assert!(encode(&many[..PATHS_MAX]).is_ok());
    }

    #[test]
    fn the_shared_record_refuses_a_guarded_path_past_its_cap_with_its_reason() {
        let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let full: Vec<Snapshot> = (0..PATHS_MAX)
            .map(|n| Snapshot {
                path: format!(r"C:\p{n}"),
                ..first.clone()
            })
            .collect();
        let text = encode(&full).unwrap();
        assert_eq!(decode(&text).unwrap(), full);
        let mut over = full.clone();
        over.push(Snapshot {
            path: format!(r"C:\p{PATHS_MAX}"),
            ..first.clone()
        });
        assert_eq!(
            encode(&over),
            Err("too many guarded paths to record"),
            "the launch that would guard one more path stops with this reason"
        );
        let extra = text.lines().nth(1).unwrap().replace(r"C:\p0", r"C:\q");
        assert!(
            decode(&format!("{text}{extra}\n")).is_err(),
            "a record past the cap reads as damaged"
        );
    }

    #[test]
    fn a_list_longer_than_the_record_keeps_is_not_guarded() {
        let long: Vec<Vec<u8>> = (0..=(LIST_BYTES_MAX / 20))
            .map(|_| ace(0, 0, 1, &OWNER))
            .collect();
        let list = acl(&long);
        assert!(list.len() > LIST_BYTES_MAX);
        assert!(guard(None, HOOKS, &CONTAINER, false, &list, &cut()).is_err());
        assert!(guard(None, HOOKS, &CONTAINER, false, &uncut(), &list).is_err());
    }

    /// The owner makes the list of a path two containers guard longer than the record keeps, or a program writes
    /// one of its entries many times: taking one container off is refused before that list is saved.
    #[test]
    fn a_list_that_grew_too_long_while_guarded_is_refused_and_not_saved() {
        const TOO_LONG: Result<(), &str> = Err("a guarded path's access list is too long to keep");
        let both = acl(&[
            ace(0, 3, FULL, &OWNER),
            ace(0, 3, READ_EXECUTE, &CONTAINER),
            ace(0, 3, READ_EXECUTE, &TEAMMATE),
        ]);
        let saved = settled(guard(None, HOOKS, &CONTAINER, true, &cut(), &both).unwrap());
        let grown = |more: &dyn Fn(u8) -> Vec<u8>| {
            let more = (0..=u8::MAX).chain(0..=u8::MAX).map(more);
            let last = [
                ace(0, 3, READ_EXECUTE, &CONTAINER),
                ace(0, 3, READ_EXECUTE, &TEAMMATE),
            ];
            let list = acl(&more.chain(last).collect::<Vec<_>>());
            assert!(list.len() > LIST_BYTES_MAX);
            list
        };
        let edited = grown(&|one| ace(0, 3, u32::from(one) + 1, &OWNER));
        let repeated = grown(&|_| ace(0, 3, FULL, &OWNER));
        for list in [&edited, &repeated] {
            let release = release(&saved, list, &CONTAINER, &GONE_CONTAINER, true);
            assert_eq!(release.map(|_| ()), TOO_LONG);
            let last = super::release(&saved, list, &CONTAINER, &GONE_CONTAINER, false);
            assert!(last.is_ok(), "the last guard keeps nothing: {last:?}");
        }
        let kept = without_container(&saved, Some(&edited), &GONE_CONTAINER).unwrap();
        assert!(kept.is_none_or(|kept| kept.set.len() < LIST_BYTES_MAX));
        let repeats = without_container(&saved, Some(&repeated), &GONE_CONTAINER);
        assert_eq!(repeats.map(|_| ()), TOO_LONG);
    }

    /// A teammate guards a path this container only has an entry on. Once that entry is off, the
    /// teammate's release gives the path its own list back; an owner's change is still seen.
    #[test]
    fn a_container_that_goes_first_leaves_the_others_guard_whole() {
        let before = acl(&[ace(0, 0x13, 0x001f_01ff, &OWNER)]);
        let reads = ace(0, 3, 0x0012_00a9, &CONTAINER);
        let guards = ace(0, 3, 0x0012_00a9, &TEAMMATE);
        let own = ace(0, 3, 0x001f_01ff, &OWNER);
        let set = acl(&[own.clone(), reads, guards.clone()]);
        let saved = guard(None, HOOKS, &TEAMMATE, false, &before, &set).unwrap();
        let now = without(&set, &CONTAINER).unwrap().unwrap();
        let stale = release(&saved, &now, &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
        assert!(stale.owner_changed, "what an old snapshot leads to");

        let kept = without_container(&saved, Some(&now), &GONE_CONTAINER)
            .unwrap()
            .unwrap();
        assert_eq!(
            without_container(&kept, Some(&now), &GONE_CONTAINER),
            Ok(None)
        );
        let freed = release(&kept, &now, &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
        assert_eq!((freed.protected, freed.owner_changed), (Some(false), false));
        assert_eq!(freed.list, Some(saved.original.clone()));

        let changed = acl(&[own, guards, ace(0, 0, 0x2, &OWNER)]);
        assert_eq!(
            without_container(&saved, Some(&changed), &GONE_CONTAINER),
            Ok(None)
        );
    }

    /// One agent made a folder with an entry on it, a second one guards it, the first is released and
    /// then the second. Inputs: the entry, the second one's role, whether the first one's entries were
    /// off the list when its release looked first and whether the first one guards the folder, too.
    /// Output: the second release.
    fn one_after_the_other(entry: &[u8], role: Access, whole: bool, both: bool) -> Release {
        let own = ace(0, 3, FULL, &OWNER);
        let found = acl(&[own, entry.to_vec(), ace(0, 0x13, MODIFY, &CONTAINER)]);
        let mut now = converge(&found, &TEAMMATE, role, true).unwrap().unwrap();
        let mut saved = guard(None, HOOKS, &TEAMMATE, false, &found, &now).unwrap();
        if both {
            let set = converge(&now, &CONTAINER, role, true).unwrap();
            let set = set.unwrap_or(now.clone());
            saved = guard(Some(&saved), HOOKS, &CONTAINER, true, &now, &set).unwrap();
            let first = release(&saved, &set, &CONTAINER, &GONE_CONTAINER, true).unwrap();
            now = first.list.unwrap_or(set);
            saved = first.snapshot.unwrap();
        }
        let reach = reach(&CONTAINER);
        for walked in [whole, true] {
            let off = if walked {
                reach.without(&now, 1)
            } else {
                without_any(&now, &CONTAINER)
            };
            now = off.unwrap().unwrap_or(now);
            let kept = without_container(&saved, Some(&now), &GONE_CONTAINER).unwrap();
            saved = kept.unwrap_or(saved);
        }
        release(&saved, &now, &TEAMMATE, &GONE_TEAMMATE, false).unwrap()
    }

    #[test]
    fn a_released_containers_entry_never_comes_back_with_the_list_it_was_found_in() {
        let wrote_itself = [
            &[9, 0, 32, 0][..],
            &MODIFY.to_le_bytes(),
            &CONTAINER,
            b"artx",
        ];
        let left = [
            ace(0, 3, FULL, &CONTAINER),
            ace(0, 3, FULL, &CAPABILITY),
            ace(0, 0, 0x2, &CONTAINER),
        ];
        let before = Release {
            list: Some(acl(&[ace(0, 3, FULL, &OWNER)])),
            protected: Some(false),
            snapshot: None,
            owner_changed: false,
        };
        for entry in &left {
            for role in [
                Access::ReadOnly,
                Access::Hidden,
                Access::Anchor,
                Access::KeepEntries,
            ] {
                for (whole, both) in [(true, false), (false, false), (true, true), (false, true)] {
                    let last = one_after_the_other(entry, role, whole, both);
                    assert_eq!(last, before, "{entry:x?} {role:?} {whole} {both}");
                }
            }
        }
        let odd = acl(&[wrote_itself.concat(), ace(0, 3, FULL, &OWNER)]);
        let saved = Snapshot {
            original: odd,
            ..guard(None, HOOKS, &TEAMMATE, false, &uncut(), &cut()).unwrap()
        };
        let last = release(&saved, &saved.set, &CONTAINER, &GONE_CONTAINER, false).unwrap();
        assert_eq!(last.list, before.list, "also one a program wrote itself");
    }

    /// Everybody else's entries stay byte for byte and in order, also the one all agents carry where the
    /// agent that is gone could not write, and the list of a path that cannot be read is no reason to
    /// keep the entry.
    #[test]
    fn what_is_kept_for_a_path_loses_nothing_but_the_entries_of_the_one_that_is_gone() {
        let others = [
            ace(1, 0, 0x2, &OWNER),
            ace(0, 3, FULL, &OWNER),
            ace(0, 3, MODIFY, &TEAMMATE),
            ace(0, 0, 0x1, &CAPABILITY),
            vec![0x2a, 0, 4, 0],
        ];
        let mut all = others.to_vec();
        all.insert(2, ace(0, 3, FULL, &CONTAINER));
        let saved = Snapshot {
            original: acl(&all),
            ..guard(None, HOOKS, &TEAMMATE, false, &uncut(), &cut()).unwrap()
        };
        let read_only = [Reach {
            wrote: false,
            ..reach(&CONTAINER)
        }];
        let edited = acl(&[ace(0, 3, FULL, &OWNER)]);
        for current in [None, Some(&edited[..])] {
            let kept = without_container(&saved, current, &gone(&read_only)).unwrap();
            let kept = kept.unwrap();
            assert_eq!(kept.original, acl(&others));
            assert_eq!((kept.set, kept.changed), (saved.set.clone(), false));
        }
        let wrote = without_container(&saved, None, &GONE_CONTAINER).unwrap();
        let without_capability = [&others[..3], &others[4..]].concat();
        assert_eq!(wrote.unwrap().original, acl(&without_capability));
        let none = Snapshot {
            original: acl(&others[..3]),
            ..saved
        };
        assert_eq!(without_container(&none, None, &GONE_CONTAINER), Ok(None));
    }

    /// A list that inherits nothing and let only the agent in that is gone becomes the private one. One
    /// that inherits, or that was empty before, stays what it is.
    #[test]
    fn a_list_that_held_only_what_is_gone_never_becomes_one_that_lets_nobody_in() {
        let only = acl(&[ace(0, 3, FULL, &CONTAINER)]);
        let private = crate::private::list(&OWNER, true);
        let gone = Gone {
            reaches: &[reach(&CONTAINER)],
            private: &private,
        };
        let first = guard(None, HOOKS, &TEAMMATE, true, &only, &cut()).unwrap();
        for (protected, original, wanted) in [
            (true, &only, &private),
            (false, &only, &acl(&[])),
            (true, &acl(&[]), &acl(&[])),
        ] {
            let saved = Snapshot {
                protected,
                original: original.clone(),
                ..first.clone()
            };
            let kept = without_container(&saved, None, &gone).unwrap();
            assert_eq!(&kept.unwrap_or(saved.clone()).original, wanted);
            let last = release(&saved, &saved.set, &CONTAINER, &gone, false).unwrap();
            assert_eq!(last.list.as_ref(), Some(wanted));
        }
        let own = guard(None, HOOKS, &CONTAINER, true, &only, &cut()).unwrap();
        let last = release(&own, &cut(), &CONTAINER, &gone, false).unwrap();
        assert_eq!((last.list, last.protected), (Some(private), Some(true)));
    }

    /// Another agent whose access is being taken back at that moment comes back with no list, and one
    /// that is there does.
    #[test]
    fn a_last_release_puts_nobody_back_who_is_being_released_beside_it() {
        let own = ace(0, 3, FULL, &OWNER);
        let other = ace(0, 3, FULL, &TEAMMATE);
        let found = acl(&[own.clone(), other.clone()]);
        let set = converge(&found, &CONTAINER, Access::Hidden, true);
        let set = set.unwrap().unwrap();
        let saved = guard(None, HOOKS, &CONTAINER, false, &found, &set).unwrap();
        let both = [reach(&CONTAINER), reach(&TEAMMATE)];
        for (gone, left) in [
            (gone(&both), vec![own.clone()]),
            (GONE_CONTAINER, vec![own, other]),
        ] {
            let last = release(&saved, &set, &CONTAINER, &gone, false).unwrap();
            assert_eq!(last.list, Some(acl(&left)));
        }
    }

    /// A folder as another agent's entry of its own, one it inherited and everybody else's leave it, and
    /// the one guard on it. Output: the saved list and the folder's, the guard of TEAMMATE in place.
    fn guarded_beside_two_entries() -> (Snapshot, Vec<u8>) {
        let found = acl(&[
            ace(0, 3, FULL, &CONTAINER),
            ace(0, 0x13, MODIFY, &CONTAINER),
            ace(0, 0x13, FULL, &OWNER),
        ]);
        let now = converge(&found, &TEAMMATE, Access::ReadOnly, true);
        let now = now.unwrap().unwrap();
        let saved = guard(None, HOOKS, &TEAMMATE, false, &found, &now).unwrap();
        (saved, now)
    }

    /// A list that holds one of two entries that are the same once both are narrowed is no change.
    #[test]
    fn a_list_without_a_repeated_entry_is_still_the_one_that_was_set() {
        let (saved, set) = guarded_beside_two_entries();
        let mut entries: Vec<Vec<u8>> = Vec::new();
        for span in spans(&set).unwrap() {
            let bytes = set[span.range].to_vec();
            if !entries.contains(&bytes) {
                entries.push(bytes);
            }
        }
        assert!(
            entries.len() < spans(&set).unwrap().len(),
            "two are the same"
        );
        let held = acl(&entries);
        let last = release(&saved, &held, &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
        assert!(!last.owner_changed);
        assert_eq!(last.protected, Some(false));
        let beside = guard(Some(&saved), HOOKS, &CONTAINER, true, &held, &held).unwrap();
        assert!(!beside.changed, "nor for an agent that guards it, too");
        entries.reverse();
        let moved = acl(&entries);
        let last = release(&saved, &moved, &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
        assert!(last.owner_changed, "another order is a change");
    }

    /// The release of the other agent is still going on: it took its entry off the folder, and has not
    /// seen to the saved list yet.
    #[test]
    fn what_a_release_takes_off_beside_the_last_guard_is_not_the_owners_change() {
        let (saved, set) = guarded_beside_two_entries();
        let held = reach(&CONTAINER).without(&set, 1).unwrap().unwrap();
        let both = [reach(&TEAMMATE), reach(&CONTAINER)];
        let gone = Gone {
            reaches: &both,
            ..GONE_TEAMMATE
        };
        let last = release(&saved, &held, &TEAMMATE, &gone, false).unwrap();
        assert!(!last.owner_changed);
        assert_eq!(last.protected, Some(false));
        let list = last.list.unwrap();
        assert_eq!(without_any(&list, &CONTAINER).unwrap(), None);
        let alone = release(&saved, &held, &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
        assert!(alone.owner_changed, "nobody is known to have taken it off");
    }

    /// A start that guards a path beside a teammate is stopped after it saved the list and before it wrote it:
    /// neither its next start nor another teammate's takes that for the owner's change, so the last release
    /// still gives the path back. What the owner changes is seen all the same.
    #[test]
    fn a_start_stopped_before_it_wrote_its_list_is_not_the_owners_change() {
        const THIRD: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0];
        let beside = |sid: &[u8]| {
            let list = converge(&cut(), sid, Access::ReadOnly, true);
            list.unwrap().unwrap()
        };
        let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
        let both = beside(&TEAMMATE);
        let stopped = guard(Some(&first), HOOKS, &TEAMMATE, true, &cut(), &both).unwrap();
        for sid in [TEAMMATE, THIRD] {
            let next = guard(Some(&stopped), HOOKS, &sid, true, &cut(), &beside(&sid)).unwrap();
            assert!(!next.changed, "{sid:?}");
        }
        for entry in [
            ace(0, 0, 0x2, &OWNER),
            ace(0, 0, 0x2, &crate::dacl::ALL_APPLICATION_PACKAGES),
        ] {
            let edited = acl(&[entry]);
            let next = guard(Some(&stopped), HOOKS, &TEAMMATE, true, &edited, &both).unwrap();
            assert!(next.changed);
        }
    }

    const THIRD: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 6, 0, 0, 0, 5, 0, 0, 0];

    /// Where the helper is stopped: nowhere, with what it is about to write saved, or with that written and not
    /// yet noted.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Stop {
        Never,
        Saved,
        Wrote,
    }

    /// What the helper does at one path: an agent that guards it starts, one that writes in it starts, or an
    /// agent is released.
    #[derive(Debug, Clone, Copy)]
    enum Act {
        Guards(&'static [u8]),
        Writes(&'static [u8]),
        Ends(&'static [u8]),
    }

    /// One path as it is on disk, and what the record has for it, changed in the order the helper does it.
    struct Place {
        list: Vec<u8>,
        protected: bool,
        role: Access,
        saved: Option<Snapshot>,
        guards: Vec<&'static [u8]>,
        leaving: Vec<&'static [u8]>,
    }

    impl Place {
        fn found(role: Access) -> Self {
            Self {
                list: Self::uncut(),
                protected: false,
                role,
                saved: None,
                guards: Vec::new(),
                leaving: Vec::new(),
            }
        }

        fn uncut() -> Vec<u8> {
            acl(&[ace(0, 3, READ_EXECUTE, &OWNER), ace(0, 0x13, FULL, &OWNER)])
        }

        fn reads(sid: &'static [u8]) -> Reach<'static> {
            Reach {
                wrote: false,
                ..reach(sid)
            }
        }

        /// Saves a snapshot and then writes a list as far as the helper gets, cut from what is above, open to it
        /// again or as the path was. Output: whether it goes on.
        fn writes(
            &mut self,
            noted: Option<Snapshot>,
            list: Option<(Vec<u8>, Option<bool>)>,
            stop: Stop,
        ) -> bool {
            self.saved = noted.or(self.saved.take());
            if stop == Stop::Saved {
                return false;
            }
            if let Some((mut list, protected)) = list {
                if protected == Some(false) {
                    let mut all: Vec<Vec<u8>> = Vec::new();
                    all.extend(
                        spans(&list)
                            .unwrap()
                            .iter()
                            .map(|span| list[span.range.clone()].to_vec()),
                    );
                    all.push(ace(0, 0x13, FULL, &OWNER));
                    list = acl(&all);
                }
                (self.list, self.protected) = (list, protected.unwrap_or(self.protected));
            }
            stop == Stop::Never
        }

        fn settle(&mut self) {
            self.saved = self.saved.take().map(settled);
        }

        fn does(&mut self, act: Act, stop: Stop) {
            let done = match act {
                Act::Guards(sid) | Act::Writes(sid) => {
                    self.leaving.retain(|other| *other != sid);
                    self.starts(sid, matches!(act, Act::Guards(_)), stop)
                }
                Act::Ends(sid) => {
                    self.leaving.retain(|other| *other != sid);
                    self.leaving.insert(0, sid);
                    self.ends(sid, stop)
                }
            };
            if done && let Act::Ends(sid) = act {
                self.leaving.retain(|other| *other != sid);
                self.guards.retain(|other| *other != sid);
            }
        }

        fn starts(&mut self, sid: &'static [u8], guards: bool, stop: Stop) -> bool {
            let leaving: Vec<_> = self.leaving.iter().map(|sid| Self::reads(sid)).collect();
            let role = if guards { self.role } else { Access::Modify };
            let target = converge(&self.list, sid, role, true).unwrap();
            let target = target.unwrap_or_else(|| self.list.clone());
            let noted = (guards || self.saved.is_some()).then(|| {
                let (saved, cut, list) = (self.saved.as_ref(), self.protected, &self.list);
                let noted = super::guard(saved, HOOKS, sid, cut, list, &target, &leaving).unwrap();
                match guards {
                    true => noted,
                    false => granted(noted, sid, role, true).unwrap(),
                }
            });
            if guards && !self.guards.contains(&sid) {
                self.guards.push(sid);
            }
            let done = self.writes(noted, Some((target, guards.then_some(true))), stop);
            if done {
                self.settle();
            }
            done
        }

        fn ends(&mut self, sid: &'static [u8], stop: Stop) -> bool {
            let reaches: Vec<_> = self.leaving.iter().map(|sid| Self::reads(sid)).collect();
            let gone = gone(&reaches);
            let Some(saved) = self.saved.clone() else {
                let left = without(&self.list, sid).unwrap();
                return self.writes(None, left.map(|left| (left, None)), stop);
            };
            if !self.guards.contains(&sid) {
                let noted = without_container(&saved, Some(&self.list), &gone).unwrap();
                let left = reaches[0].without(&self.list, 1).unwrap();
                let done = self.writes(noted, left.map(|left| (left, None)), stop);
                if done {
                    self.settle();
                }
                return done;
            }
            let others = self.guards.len() > 1;
            let last = release(&saved, &self.list, sid, &gone, others).unwrap();
            let noted = match &last.snapshot {
                Some(snapshot) => Some(snapshot.clone()),
                None => without_container(&saved, None, &gone).unwrap(),
            };
            let done = self.writes(noted, last.list.map(|list| (list, last.protected)), stop);
            if done {
                self.saved = last.snapshot.map(settled);
            }
            done
        }

        fn has(&self, entry: &[u8]) -> bool {
            let spans = spans(&self.list).unwrap();
            spans
                .iter()
                .any(|span| &self.list[span.range.clone()] == entry)
        }
    }

    const STOPS: [Stop; 3] = [Stop::Never, Stop::Saved, Stop::Wrote];
    const ACTS: [Act; 5] = [
        Act::Guards(&CONTAINER),
        Act::Guards(&TEAMMATE),
        Act::Writes(&THIRD),
        Act::Ends(&TEAMMATE),
        Act::Ends(&THIRD),
    ];
    const LAST: [[Act; 3]; 2] = [
        [
            Act::Ends(&THIRD),
            Act::Ends(&TEAMMATE),
            Act::Ends(&CONTAINER),
        ],
        [
            Act::Ends(&CONTAINER),
            Act::Ends(&TEAMMATE),
            Act::Ends(&THIRD),
        ],
    ];

    fn steps() -> impl Iterator<Item = (Act, Stop)> + Clone {
        ACTS.into_iter()
            .flat_map(|act| STOPS.map(|stop| (act, stop)))
    }

    /// What the owner adds or takes away stays so whatever the helper does before and after it, and wherever it
    /// is stopped: for an account, a group, a container without a record, one with a record, all packages and
    /// capabilities. An allow for a package stays as far as the role lets others in, here to read.
    #[test]
    fn an_owners_entry_of_any_kind_outlives_every_start_stop_and_release() {
        const USER: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 9, 0, 0, 0];
        const GROUP: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 34, 2, 0, 0];
        const STRANGER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 5, 0, 0, 0, 5, 0, 0, 0];
        const RECORDED: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0];
        const INTERNET: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 1, 0, 0, 0];
        let accounts: [(&[u8], bool); 7] = [
            (&USER, false),
            (&GROUP, false),
            (&STRANGER, true),
            (&RECORDED, true),
            (&ALL_APPLICATION_PACKAGES, true),
            (&CAPABILITY, true),
            (&INTERNET, true),
        ];
        for role in [Access::ReadOnly, Access::Hidden] {
            for (sid, packaged) in accounts {
                for kind in [0, 1] {
                    if role == Access::Hidden && packaged && kind == 0 {
                        continue;
                    }
                    let entry = ace(kind, 3, READ_EXECUTE, sid);
                    each_way(
                        role,
                        |place| {
                            let held = spans(&place.list).unwrap().into_iter();
                            let mut all = vec![entry.clone()];
                            all.extend(held.map(|span| place.list[span.range].to_vec()));
                            place.list = acl(&all);
                        },
                        |place, steps| assert!(place.has(&entry), "{role:?} {entry:x?} {steps:?}"),
                    );
                }
            }
            let entry = ace(0, 3, READ_EXECUTE, &OWNER);
            each_way(
                role,
                |place| {
                    let held = spans(&place.list).unwrap().into_iter();
                    let mut all: Vec<_> =
                        held.map(|span| place.list[span.range].to_vec()).collect();
                    all.retain(|held| *held != entry);
                    place.list = acl(&all);
                },
                |place, steps| assert!(!place.has(&entry), "{role:?} taken away {steps:?}"),
            );
        }
    }

    /// One guard starts, two more steps follow, and the last guard ends, with the owner's change after any of the
    /// first three. Inputs: the guard's role, the change and what holds at the end.
    fn each_way(role: Access, change: impl Fn(&mut Place), holds: impl Fn(&Place, &[(Act, Stop)])) {
        for (first, second) in steps().flat_map(|one| steps().map(move |two| (one, two))) {
            for (at, last) in (0..3).flat_map(|at| LAST.map(|last| (at, last))) {
                let mut place = Place::found(role);
                let begins = (Act::Guards(&CONTAINER), Stop::Never);
                let mut done = vec![begins, first, second];
                done.extend(last.map(|act| (act, Stop::Never)));
                for (n, (act, stop)) in done.iter().enumerate() {
                    place.does(*act, *stop);
                    if n == at {
                        change(&mut place);
                    }
                }
                holds(&place, &done);
            }
        }
    }

    /// Nothing the helper leaves behind when it is stopped is taken for the owner's change: the path ends as it
    /// was found, whatever was stopped in between.
    #[test]
    fn a_path_nobody_changed_comes_back_whatever_was_stopped() {
        for role in [Access::ReadOnly, Access::Hidden] {
            let two = steps().flat_map(|one| steps().map(move |two| [one, two]));
            for (done, last) in two.flat_map(|two| {
                steps().flat_map(move |three| LAST.map(|last| ([two[0], two[1], three], last)))
            }) {
                let mut place = Place::found(role);
                for (act, stop) in done {
                    place.does(act, stop);
                }
                for act in last {
                    place.does(act, Stop::Never);
                }
                let whole = (place.list, place.protected, place.saved);
                assert_eq!(whole, (Place::uncut(), false, None), "{role:?} {done:?}");
            }
        }
    }

    /// An agent that was granted a folder others guard keeps its own access when the last guard ends.
    #[test]
    fn a_grant_on_a_guarded_path_outlives_the_guards() {
        for stop in STOPS {
            let mut place = Place::found(Access::Hidden);
            place.does(Act::Guards(&CONTAINER), Stop::Never);
            place.does(Act::Writes(&THIRD), stop);
            place.does(Act::Writes(&THIRD), Stop::Never);
            place.does(Act::Ends(&CONTAINER), Stop::Never);
            let wanted = converge(&Place::uncut(), &THIRD, Access::Modify, true);
            assert_eq!(place.list, wanted.unwrap().unwrap(), "{stop:?}");
            assert!(!place.protected && place.saved.is_none());
        }
    }

    /// An entry of an agent that is being released may be gone at any time; one more of them is not the
    /// helper's.
    #[test]
    fn an_entry_that_is_going_may_be_gone_and_none_may_be_new() {
        let (saved, set) = guarded_beside_two_entries();
        let saved = settled(saved);
        let leaving = [reach(&CONTAINER)];
        let changed = |list: &[u8], leaving: &[Reach<'_>]| {
            let again = super::guard(Some(&saved), HOOKS, &TEAMMATE, true, list, list, leaving);
            again.unwrap().changed
        };
        let fewer = without(&set, &CONTAINER).unwrap().unwrap();
        assert!(!changed(&fewer, &leaving));
        assert!(changed(&fewer, &[]), "nobody is going");
        let mut more: Vec<_> = spans(&set)
            .unwrap()
            .into_iter()
            .map(|span| set[span.range].to_vec())
            .collect();
        more.insert(0, ace(1, 3, MODIFY, &CONTAINER));
        assert!(changed(&acl(&more), &leaving));
    }
}
