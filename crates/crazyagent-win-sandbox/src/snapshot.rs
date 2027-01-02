//! What is known of the guarded paths all agents share, kept in `protected.dacls`, and whose the list on one is.
//!
//! A list on a path is a guard's only when all three hold: the record names the path and the container, the list has
//! the container's entry of [`crate::marks`], and the rest of it is what the record says was written there. That entry
//! is one that denies `WRITE_OWNER` alone (type 1, flags 0, the rights `0x00080000`) to the SID of one container. It
//! stands at the head of the list, nothing inherits it, and each container that guards the path has one. Such entries
//! are compared as a set, all others in their order. Any other list is its owner's. One that still has such an entry
//! of a guard is what the owner made of a guard's list: it stays so, and when the last guard ends only the guards' own
//! entries go and what they narrowed for other packaged programs is whole again. One without any stays as it is but for
//! what lets an agent in that ends, and the log names it.
//!
//! A guard is written to the record first, and then its list with that entry in one write. At the end the path gets
//! its own list back without the entry in one write, and then the record forgets the path. So a path without the entry
//! has nothing of a guard's on it, whatever the record says, wherever a helper was stopped or a write failed.
//!
//! An entry of this kind that was there before the first guard is the owner's and comes back with the list it was
//! found in. It proves nothing of that list, which never counts as a guard's ([`Before`]).
//!
//! A tool that saved a path's whole list while a guard stood and puts just that list back later puts back a guard's:
//! when that guard ends, the path has the list from before it again, which lets in whom its owner took off since.
//!
//! This is the format from version 2.5 on, which the record's first line names ([`HEADER`]).
use crate::back::Reach;
use crate::dacl::{
    INHERITED, SID_BYTES_MAX, entries, explicit, package, spans, without, without_any,
};
use crate::marks;
use crate::others::Standing;
use crate::owned::{self, Entries, holding, with_packages};
use crate::plan::{Access, same};
use crate::profile::check_path;
use crate::ways::{self, joined};

/// The first line of the shared record of guarded paths, naming its format and version.
pub const HEADER: &str = "crazyagent-win-protected 4";
/// The first lines of older records and how many fields their lines have. No list they tell of has an entry of
/// [`crate::marks`], so none of them counts as a guard's ([`decode`]).
const OLDER: [(&str, usize); 3] = [
    ("crazyagent-win-protected 1", 5),
    ("crazyagent-win-protected 2", 6),
    ("crazyagent-win-protected 3", 7),
];
const TOO_LONG: &str = "a guarded path's access list is too long to keep";
/// The most guarded paths one record holds: a few per profile, for every agent on the machine.
pub const PATHS_MAX: usize = 256;
/// The longest access list kept for a guarded path; a path with a longer list is not guarded.
pub const LIST_BYTES_MAX: usize = 8 * 1024;
/// The largest record the helper reads: every path with three lists and, in an older one, a SID of 68 bytes, the
/// longest sizes.
pub const RECORD_BYTES_MAX: usize =
    PATHS_MAX * (6 * LIST_BYTES_MAX + 2 * SID_BYTES_MAX + 1024 + 16);

/// What the boundary keeps for one guarded path, shared by every container that guards it: whether its list was
/// protected and its explicit entries before the first cut, with the allows the packages had from the folder above,
/// which a cut makes explicit and narrows, still told as inherited, the list the boundary writes last, what was there
/// right before that write, and whether the owner changed the list while it was guarded. The packages' allows that are
/// kept are the ones the owner has after such a change ([`owned::packages`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: String,
    pub protected: bool,
    pub original: Vec<u8>,
    pub set: Vec<u8>,
    pub before: Before,
    pub changed: bool,
}

/// What was on a path right before the boundary's last write, until that write is known to be done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Before {
    /// The write is done, or there was nothing to write.
    #[default]
    Written,
    /// The owner's list, or one the owner has take from above again. No guard wrote it, whatever entries it has.
    Owners(Vec<u8>),
    /// A list that takes nothing from above, as a guard wrote it or its owner changed it since.
    Guards(Vec<u8>),
}

impl Before {
    /// Before a write over a list that a guard wrote. Inputs: that list and the one that replaces it.
    fn over(list: Vec<u8>, next: &[u8]) -> Self {
        match list == next {
            true => Self::Written,
            false => Self::Guards(list),
        }
    }

    const fn list(&self) -> Option<&Vec<u8>> {
        match self {
            Self::Owners(list) | Self::Guards(list) => Some(list),
            Self::Written => None,
        }
    }

    /// The same with another list in the place of the one it has.
    fn with(&self, list: Vec<u8>) -> Self {
        match self {
            Self::Written => Self::Written,
            Self::Owners(_) => Self::Owners(list),
            Self::Guards(_) => Self::Guards(list),
        }
    }
}

/// Whose the list on a path is ([`Snapshot::whose`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// It is the one the boundary wrote, or that one without entries of agents whose access is being taken back.
    Guards,
    /// It is one the boundary wrote and its owner changed since, as by another entry or by having the path take from
    /// above again.
    Changed,
    /// It is the owner's: nothing says that a guard of this path wrote it.
    Owners,
}

impl Snapshot {
    /// The lists this names that have entries of [`crate::marks`], each without them and with those apart. Inputs:
    /// whether it is one that no guard wrote, too.
    fn marked(&self, owners: bool) -> Result<Vec<(Vec<u8>, Entries)>, &'static str> {
        let before = self.before.list();
        let before = before.filter(|_| owners || !matches!(self.before, Before::Owners(_)));
        let lists = std::iter::once(&self.set).chain(before);
        let mut all = lists
            .map(|list| marks::split(list))
            .collect::<Result<Vec<_>, _>>()?;
        all.retain(|(_, marks)| !marks.is_empty());
        Ok(all)
    }

    /// The entries of [`crate::marks`] the boundary put on the path. One that was there before is the owner's.
    fn marks(&self) -> Result<Entries, &'static str> {
        let (_, owners) = marks::split(&self.original)?;
        let all = self.marked(true)?;
        let mut all: Entries = all.into_iter().flat_map(|(_, marks)| marks).collect();
        all.retain(|mark| !owners.contains(mark));
        Ok(all)
    }

    /// A list without the entries of [`crate::marks`] the boundary put there, but for those of the containers that
    /// still guard the path. Inputs: the list and, where others guard the path still, the SID of the one that ends,
    /// whose entry stays where it is the only one, so that the list is told as a guard's until the last one ends.
    fn unmarked(&self, list: &[u8], ending: Option<&[u8]>) -> Result<Vec<u8>, &'static str> {
        let mut off = self.marks()?;
        let (rest, mut marks) = marks::split(list)?;
        if let Some(sid) = ending {
            let own = marks::of(sid);
            let others = marks.iter().any(|mark| *mark != own && off.contains(mark));
            off.retain(|mark| others && *mark == own);
        }
        if !marks.iter().any(|mark| off.contains(mark)) {
            return Ok(list.to_vec());
        }
        marks.retain(|mark| !off.contains(mark));
        marks::joined(&rest, &marks)
    }

    /// Whose the list on the path is. Inputs: the list, whether it takes nothing from above and the containers whose
    /// access is being taken back. Output: the answer, or why a list is malformed.
    pub fn whose(&self, list: &[u8], cut: bool, gone: &Gone<'_>) -> Result<Whose, &'static str> {
        let (bare, _) = ways::split(list)?;
        let (rest, here) = marks::split(&bare)?;
        for (known, marks) in self.marked(false)? {
            if cut && marks == here && gone.left_of(&known, &rest)? {
                return Ok(Whose::Guards);
            }
        }
        let ours = self.marks()?;
        Ok(match here.iter().any(|mark| ours.contains(mark)) {
            true => Whose::Changed,
            false => Whose::Owners,
        })
    }

    /// Whether a list is the one the path had before its first guard, but for entries of agents. Inputs: as
    /// [`Self::whose`].
    pub fn as_found(&self, list: &[u8], cut: bool, gone: &Gone<'_>) -> Result<bool, &'static str> {
        let owners = |list: &[u8]| {
            let (mut left, _) = ways::split(&explicit(list)?)?;
            for sid in gone.agents {
                left = without_any(&left, sid)?.unwrap_or(left);
            }
            written(&left)
        };
        Ok(cut == self.protected && owners(list)? == owners(&self.original)?)
    }

    /// The packages' allows as the owner has them, by a list a guard wrote and its owner may have changed since.
    /// Of what guards wrote the one counts that the list came from: it has the same entries of [`crate::marks`].
    fn packages(&self, list: &[u8]) -> Result<Entries, &'static str> {
        let (rest, here) = marks::split(list)?;
        let all = self.marked(true)?;
        let same = all.iter().filter(|(_, marks)| *marks == here);
        let mut known: Vec<&[u8]> = same.map(|(list, _)| &list[..]).collect();
        if known.is_empty() {
            known.extend(all.iter().map(|(list, _)| &list[..]));
        }
        owned::packages(&self.original, &known, &rest)
    }

    /// The snapshot once the owner's change is seen. Input: the list without ways. Output: it marked as changed, with
    /// the packages' allows the owner has now, which may be more than the record keeps ([`Self::kept`]).
    fn seen(&self, list: &[u8]) -> Result<Self, &'static str> {
        Ok(Self {
            original: holding(&self.original, &self.packages(list)?)?,
            changed: true,
            ..self.clone()
        })
    }

    /// The list of the path with what its folder passed on before a guard cut it told as inherited, which that
    /// guard made an entry of the path's own. A path its owner had cut has only entries of its own. Input: the
    /// list, which a guard wrote. Output: the same with the flags it had, or why it is malformed.
    pub fn from_above(&self, list: &[u8]) -> Result<Vec<u8>, &'static str> {
        if self.protected {
            return Ok(list.to_vec());
        }
        let (bare, _) = ways::split(list)?;
        owned::from_above(list, &self.packages(&bare)?)
    }

    /// The snapshot once its list is known to have been on the path.
    pub fn settled(self) -> Self {
        Self {
            before: Before::Written,
            ..self
        }
    }

    /// The snapshot, or the refusal when one of its lists is longer than the record keeps.
    fn kept(self) -> Result<Self, &'static str> {
        let lists = [Some(&self.original), Some(&self.set), self.before.list()];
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
        if saved.protected && !lets_in(&left)? {
            return Ok(self.private.to_vec());
        }
        Ok(left)
    }
}

/// Whether a list holds anything but entries of [`crate::marks`], without which it lets nobody in.
fn lets_in(list: &[u8]) -> Result<bool, &'static str> {
    Ok(!spans(&marks::split(list)?.0)?.is_empty())
}

/// The entries of a list that count: of several that are the same only the first, since the others change
/// nothing and a list may come back without them. Input: the list. Output: those of [`crate::marks`] in one order, and
/// then the others in theirs, or why it is malformed.
fn written(list: &[u8]) -> Result<Entries, &'static str> {
    let (rest, mut kept) = marks::split(list)?;
    for span in spans(&rest)? {
        let entry = rest[span.range].to_vec();
        if !kept.contains(&entry) {
            kept.push(entry);
        }
    }
    Ok(kept)
}

/// The snapshot to save before a container cuts and sets a guarded path, called while the shared lock is held. A path
/// seen for the first time keeps its protection and explicit entries as they are now, less the container's own, such
/// as an older boundary's deny, unless a list that inherits nothing holds only those, which [`release`] replaces, and
/// with what packages inherit there. So does one whose list is its owner's whatever was kept for it
/// ([`Snapshot::whose`]), and one its owner has take from above again, with the packages' allows its owner had and
/// without the boundary's entries. A path that is guarded is marked changed when its owner edited the list. A
/// container's way through the path is no such edit and is never kept ([`ways::split`]). Inputs: the saved snapshot if
/// any, the path, the container SID, whether its list is protected now, its list now, the list about to be written and
/// the containers that are gone. Output: the snapshot, or the refusal when a list, or what the path had with the
/// owner's change, is malformed or longer than the boundary keeps.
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
    let (current, _) = ways::split(current)?;
    let (target, _) = ways::split(target)?;
    let whose = saved.map(|saved| saved.whose(&current, protected, gone));
    let whose = whose.transpose()?.unwrap_or(Whose::Owners);
    let Some(saved) = saved.filter(|_| protected && whose != Whose::Owners) else {
        let owners = match saved.filter(|_| whose != Whose::Owners) {
            Some(saved) => {
                let packages = saved.packages(&current)?;
                with_packages(&saved.unmarked(&current, None)?, &packages, false)?
            }
            None => current.clone(),
        };
        let found = explicit(&owners)?;
        let mut original = match without(&found, sid)? {
            Some(left) if !protected || lets_in(&left)? => left,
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
        let before = match protected && current == target {
            true => Before::Written,
            false => Before::Owners(current),
        };
        return Ok(Snapshot {
            path: path.to_owned(),
            protected,
            original,
            before,
            set: target,
            changed: false,
        });
    };
    assert!(same(&saved.path, path));
    let saved = match whose {
        Whose::Changed => saved.seen(&current)?,
        _ => saved.clone(),
    };
    let noted = Snapshot {
        before: Before::over(current, &target),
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
    let Some(original) = marks::converged(&explicit(&noted.original)?, sid, access, folder)? else {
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
/// original list and protection come back only if the path still holds the boundary's own list ([`Snapshot::whose`])
/// and the owner never changed it; otherwise the owner's list stays with only the boundary's entries taken out and the
/// packages' allows as the owner has them, but for those from above while another container guards a folder around the
/// path. A list that no guard wrote stays as it is but for this container's entries, and nothing is kept for the path.
/// The ways other containers have through the path stay open and count as no change. What is kept for the path names no
/// container that is gone once the list is written. Inputs: the snapshot, the path's list now and whether that takes
/// nothing from above, the container SID, the containers that are gone, this one among them, and how other containers'
/// records still guard the path. Output: the release, or the refusal when a list is malformed or longer than the
/// boundary keeps.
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
    let (bare, _) = ways::split(current)?;
    let seen = match saved.whose(&bare, cut, gone)? {
        Whose::Guards => None,
        Whose::Changed => Some(saved.seen(&bare)?),
        Whose::Owners => {
            return Ok(Release {
                list: without(current, sid)?,
                protected: None,
                snapshot: None,
                owner_changed: false,
            });
        }
    };
    let saved = seen.as_ref().unwrap_or(saved);
    let left = without(current, sid)?;
    let left = left.as_deref().unwrap_or(current);
    let left = saved.unmarked(left, standing.here.then_some(sid))?;
    let original = gone.original(saved)?;
    let changes = |list: Vec<u8>| (list != current).then_some(list);
    if standing.here {
        let (set, _) = ways::split(&left)?;
        let snapshot = Snapshot {
            original,
            before: Before::over(bare, &set),
            set,
            ..saved.clone()
        };
        return Ok(Release {
            snapshot: Some(snapshot.kept()?),
            list: changes(left),
            protected: None,
            owner_changed: false,
        });
    }
    if saved.changed || !cut {
        let (own, ways) = ways::split(&left)?;
        let mut packages = owned::of(&original)?;
        packages.retain(|entry| !standing.around || entry[1] & INHERITED == 0);
        let whole = with_packages(&own, &packages, cut)?;
        return Ok(Release {
            list: match whole == own {
                true => changes(left),
                false => changes(joined(&whole, &ways)?),
            },
            protected: None,
            snapshot: None,
            owner_changed: true,
        });
    }
    let (_, ways) = ways::split(current)?;
    Ok(Release {
        list: Some(joined(&explicit(&original)?, &ways)?),
        protected: Some(saved.protected),
        snapshot: None,
        owner_changed: false,
    })
}

/// The snapshot of a path that only other containers guard, to save before the entries of one that is gone are taken
/// off it: the list the path has now and the one it gets, unless the owner changed it, so that the later release of a
/// container that guards the path does not take the difference for the owner's change, and in any case an original
/// without them. Inputs: the saved snapshot, the path's list now and whether that takes nothing from above, none when
/// it cannot be told, and the containers that are gone, first the one that is taken off the path. Output: the snapshot
/// to save, none when it stays as it is, or why a list is malformed or too long to
/// keep.
pub fn without_container(
    saved: &Snapshot,
    current: Option<(&[u8], bool)>,
    gone: &Gone<'_>,
) -> Result<Option<Snapshot>, &'static str> {
    assert!(!gone.reaches.is_empty(), "one container is taken off");
    let taken_off = Gone {
        reaches: &gone.reaches[..1],
        ..*gone
    };
    let whose = current.map(|(list, cut)| saved.whose(list, cut, gone));
    let (before, set) = match (current, whose.transpose()?) {
        (Some((list, _)), Some(Whose::Guards)) => {
            let (bare, _) = ways::split(list)?;
            match taken_off.taken(&bare)? {
                Some(left) => (Before::Guards(bare), left),
                None => (Before::Written, bare),
            }
        }
        (current, _) => {
            let before = saved.before.list().filter(|_| current.is_some());
            let left = before.map(|before| taken_off.taken(before)).transpose()?;
            let before = left.flatten().map(|left| saved.before.with(left));
            (
                before.unwrap_or_else(|| saved.before.clone()),
                saved.set.clone(),
            )
        }
    };
    let kept = Snapshot {
        original: gone.original(saved)?,
        before,
        set,
        ..saved.clone()
    };
    (kept != *saved).then(|| kept.kept()).transpose()
}

/// Stands in the record for a list that is not there, as nothing waits for a write.
const NONE: &str = "-";
/// Stands in the record before a list that was the owner's.
const OWNERS: char = '=';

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
/// changed flag, original explicit list, last written list and the one found before it in lowercase hex, `-` where that
/// write is done and after a `=` where it was the owner's, and the path last, since a path may hold spaces.
/// Input: the snapshots. Output: the text, or the refusal when there are more than 256 paths.
pub fn encode(snapshots: &[Snapshot]) -> Result<String, &'static str> {
    if snapshots.len() > PATHS_MAX {
        return Err("too many guarded paths to record");
    }
    let mut text = format!("{HEADER}\n");
    for snapshot in snapshots {
        assert_eq!(check_path(&snapshot.path), Ok(()));
        assert!(snapshot.original.len() <= LIST_BYTES_MAX);
        assert!(snapshot.set.len() <= LIST_BYTES_MAX);
        let before = match &snapshot.before {
            Before::Written => NONE.to_owned(),
            Before::Owners(list) => format!("{OWNERS}{}", hex(list)),
            Before::Guards(list) => hex(list),
        };
        assert!(before.len() <= 2 * LIST_BYTES_MAX + 1);
        text.push_str(&format!(
            "{} {} {} {} {} {}\n",
            u8::from(snapshot.protected),
            u8::from(snapshot.changed),
            hex(&snapshot.original),
            hex(&snapshot.set),
            before,
            snapshot.path
        ));
    }
    assert!(text.len() <= RECORD_BYTES_MAX);
    Ok(text)
}

/// A record as it was read: what is kept for the guarded paths, and the paths an older build of the boundary guarded,
/// for which nothing is kept any more.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recorded {
    pub snapshots: Vec<Snapshot>,
    pub older: Vec<String>,
}

/// Reads a record written by [`encode`], refusing anything else rather than guessing what a
/// guarded path held: the header first, flags 0 or 1, well-formed access lists in lowercase
/// hex, plain drive paths, each path once, at most 256 lines. Of a record of an older build only the paths are read:
/// no list it tells of says that a guard wrote it, so each is its owner's and stays as it is. Input: the text. Output:
/// the snapshots and those paths, or the refusal.
pub fn decode(text: &str) -> Result<Recorded, &'static str> {
    if text.len() > RECORD_BYTES_MAX {
        return Err(DAMAGED);
    }
    let body = text.strip_suffix('\n').ok_or(DAMAGED)?;
    let mut lines = body.split('\n');
    let header = lines.next().ok_or(DAMAGED)?;
    let older = OLDER.iter().find(|(known, _)| *known == header);
    if older.is_none() && header != HEADER {
        return Err(DAMAGED);
    }
    let mut read = Recorded::default();
    for line in lines {
        if let Some((_, fields)) = older {
            let path = line.splitn(*fields, ' ').nth(fields - 1).ok_or(DAMAGED)?;
            check_path(path).map_err(|_| DAMAGED)?;
            read.older.push(path.to_owned());
        } else {
            let saved = snapshot(line)?;
            if read
                .snapshots
                .iter()
                .any(|seen| same(&seen.path, &saved.path))
            {
                return Err(DAMAGED);
            }
            read.snapshots.push(saved);
        }
        if read.snapshots.len().max(read.older.len()) > PATHS_MAX {
            return Err(DAMAGED);
        }
    }
    Ok(read)
}

const DAMAGED: &str = "the record of guarded paths is damaged";

/// One line of [`encode`]'s.
fn snapshot(line: &str) -> Result<Snapshot, &'static str> {
    const FIELDS: usize = 6;
    let mut fields = line.splitn(FIELDS, ' ');
    let mut next = || fields.next().ok_or(DAMAGED);
    let list = |text: &str| {
        let list = unhex(text).ok_or(DAMAGED)?;
        entries(&list).map_err(|_| DAMAGED)?;
        Ok::<_, &'static str>(list)
    };
    let protected = flag(next()?).ok_or(DAMAGED)?;
    let changed = flag(next()?).ok_or(DAMAGED)?;
    let (original, set) = (list(next()?)?, list(next()?)?);
    let before = match next()? {
        NONE => Before::Written,
        text => match text.strip_prefix(OWNERS) {
            Some(text) => Before::Owners(list(text)?),
            None => Before::Guards(list(text)?),
        },
    };
    let path = next()?;
    check_path(path).map_err(|_| DAMAGED)?;
    Ok(Snapshot {
        path: path.to_owned(),
        protected,
        original,
        set,
        before,
        changed,
    })
}

#[cfg(test)]
mod tests;
