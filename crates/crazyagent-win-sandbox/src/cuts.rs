//! What a start and a release write on the list of one path, and what is saved for it first.
use crate::dacl::{ALL_APPLICATION_PACKAGES, converge, explicit, reads_root, without, without_any};
use crate::handed::beyond;
use crate::others::Standing;
use crate::places::same_entries;
use crate::plan::{Access, same};
use crate::snapshot::{self, Gone, Snapshot};

/// The list of a path as it is on the disk, whether it takes nothing from the folder above and whether the
/// path is a folder.
#[derive(Debug, Clone, Copy)]
pub struct Found<'a> {
    pub list: &'a [u8],
    pub cut: bool,
    pub folder: bool,
}

/// An agent's container and its role on a path.
#[derive(Debug, Clone, Copy)]
pub struct Role<'a> {
    pub sid: &'a [u8],
    pub access: Access,
}

/// The list a path is to have: its entries, and whether it takes from the folder above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// The list as it is given, inheriting as the one before it did.
    Same(Vec<u8>),
    /// The list as it is given, which takes nothing from the folder above.
    Cut(Vec<u8>),
    /// These entries and what the folder above passes on when it is written.
    Own(Vec<u8>),
}

/// One change of a guarded path: the snapshot to save first and the list to write then, none where it stays, and
/// whether nobody can tell if the owner or a helper that was stopped made the list it has now, which then counts as
/// the owner's ([`Snapshot::unclear`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub noted: Option<Snapshot>,
    pub wanted: Option<Wanted>,
    pub unclear: bool,
}

/// What a planned role takes on its path: whether the list changes, and whether that changes what others
/// than the container have there, so that all that lies below has to follow for them, too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Needs {
    pub change: bool,
    pub others: bool,
}

impl Needs {
    /// Whether a root that holds a guard is to lose, for others, what goes beyond its role. Nothing brings that
    /// back: a root takes from the folder above and keeps no snapshot. Input: the role.
    pub fn narrows_a_root(self, access: Access) -> bool {
        self.change && self.others && access.narrows_others() && !access.cuts()
    }
}

/// What the helper's log says of a root a start narrowed for others ([`Needs::narrows_a_root`]). Input: the root.
/// Output: one line that names it.
pub fn narrowed(root: &str) -> String {
    format!(
        "other packaged programs can do no more than change files in {root} from now on, since this agent protects \
         something in there; that stays so when the agent has ended"
    )
}

/// What the helper's log says where nobody can tell who made the list on a path ([`Snapshot::unclear`]). Input: the
/// path. Output: one line that names it.
pub fn left_as_found(path: &str) -> String {
    format!(
        "the access list of {path} stays as it is now, since nobody can tell whether its owner changed it or a helper \
         that was stopped did; look at who may open it, and have it inherit from its folder again if it should"
    )
}

/// What withdrawing a container from a path did: what the shared record keeps for the path (None removes
/// it), and whether the owner's own list was kept because it changed while guarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawal {
    pub snapshot: Option<Snapshot>,
    pub owner_changed: bool,
}

/// What a change of a path that is tried several times goes by: its snapshot as it was when this helper wrote the
/// list last. What a try noted counts only once that try wrote its list: where others changed the path before it
/// could, the next try sees what they made of it, and where the last one failed, what it noted is undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tries {
    known: Option<Snapshot>,
    noted: Option<Snapshot>,
    found: Option<(Vec<u8>, bool)>,
    writes: u32,
}

impl Tries {
    /// Before the first try. Input: the saved snapshot, if any.
    pub fn of(saved: Option<&Snapshot>) -> Self {
        Self {
            known: saved.cloned(),
            noted: None,
            found: None,
            writes: 0,
        }
    }

    /// The snapshot the next try goes by. Inputs: the list it finds and how many tries wrote one so far.
    pub fn known(&mut self, found: Found<'_>, writes: u32) -> Option<&Snapshot> {
        self.found = Some((found.list.to_vec(), found.cut));
        if writes > self.writes {
            self.known = self.noted.take().map(Snapshot::settled);
            self.writes = writes;
        }
        self.known.as_ref()
    }

    /// Takes down what a try notes before it writes. Input: its snapshot, none when it notes nothing. Output: the
    /// snapshot to save, which is the one this try went by where only one before it, that wrote nothing, noted
    /// something.
    pub fn note(&mut self, noted: Option<Snapshot>) -> Option<Snapshot> {
        let unwritten = std::mem::replace(&mut self.noted, noted.clone()).is_some();
        noted.or_else(|| self.known.clone().filter(|_| unwritten))
    }

    /// What to save once the last try failed: the snapshot it went by, when the path still has the list it found, so
    /// that the one it did not write is never taken for the boundary's. Input: the list on the path now and whether it
    /// takes nothing from above. Output: that snapshot, none when there was none, or nothing at all when what the
    /// try noted stays.
    pub fn undone(self, now: (Vec<u8>, bool)) -> Option<Option<Snapshot>> {
        (self.found == Some(now)).then_some(self.known)
    }
}

/// What the container's role on one path needs, from the path's list now: a guarded path or
/// anchored folder is cut, every other package narrowed. A read root every package already reads
/// ([`reads_root`]) is left alone unless it holds an entry of the container's own. Inputs: the role and the
/// path's list. Output: what it needs, or why the list is refused.
pub fn needs(role: Role<'_>, found: Found<'_>) -> Result<Needs, &'static str> {
    let Role { sid, access } = role;
    if access == Access::ReadExecute
        && reads_root(found.list, &ALL_APPLICATION_PACKAGES, found.folder)
        && without(found.list, sid)?.is_none()
    {
        return Ok(Needs::default());
    }
    let Some(target) = converge(found.list, sid, access, found.folder)? else {
        let change = access.cuts() && !found.cut;
        return Ok(Needs {
            change,
            others: change,
        });
    };
    let others = |list: &[u8]| {
        let others = without(list, sid)?;
        Ok::<_, &'static str>(others.unwrap_or_else(|| list.to_vec()))
    };
    let alone = !access.cuts() && same_entries(&others(found.list)?, &others(&target)?);
    Ok(Needs {
        change: true,
        others: !alone,
    })
}

/// The change that cuts a path for a role that guards it. Inputs: the role, the path by name and its list, its
/// snapshot, if any, and the containers that are gone. Output: the change, whose snapshot
/// is worked out from that list, or why the list is refused.
pub fn cutting(
    role: Role<'_>,
    (path, found): (&str, Found<'_>),
    saved: Option<&Snapshot>,
    gone: &Gone<'_>,
) -> Result<Edit, &'static str> {
    let Role { sid, access } = role;
    assert!(access.cuts());
    let target = converge(found.list, sid, access, found.folder)?;
    let rewrite = target.is_some() || !found.cut;
    let target = target.unwrap_or_else(|| found.list.to_vec());
    let noted = snapshot::guard(saved, path, sid, found.cut, found.list, &target, gone)?;
    let noted = Snapshot {
        back: None,
        ..noted
    };
    Ok(Edit {
        noted: Some(noted),
        wanted: rewrite.then_some(Wanted::Cut(target)),
        unclear: unclear(saved, found, gone)?,
    })
}

/// Whether nobody can tell who made the list a guard or a root finds ([`Snapshot::unclear`]).
fn unclear(
    saved: Option<&Snapshot>,
    found: Found<'_>,
    gone: &Gone<'_>,
) -> Result<bool, &'static str> {
    saved.map_or(Ok(false), |saved| {
        saved.unclear(found.list, found.cut, gone)
    })
}

/// The change that gives a root its entries for a role that does not cut. On a root that others guard the
/// container's entries come into what is saved, too ([`snapshot::granted`]). Inputs and output: as
/// [`cutting`].
pub fn giving(
    role: Role<'_>,
    (path, found): (&str, Found<'_>),
    saved: Option<&Snapshot>,
    gone: &Gone<'_>,
) -> Result<Edit, &'static str> {
    let Role { sid, access } = role;
    assert!(!access.cuts());
    let target = converge(found.list, sid, access, found.folder)?;
    let noted = match (&target, saved) {
        (Some(target), Some(saved)) => {
            let noted =
                snapshot::guard(Some(saved), path, sid, found.cut, found.list, target, gone)?;
            Some(snapshot::granted(noted, sid, access, found.folder)?)
        }
        _ => None,
    };
    Ok(Edit {
        unclear: noted.is_some() && unclear(saved, found, gone)?,
        noted,
        wanted: target.map(Wanted::Same),
    })
}

/// The change that takes a container off a path the shared record keeps a snapshot for: the last container
/// that guards it brings back the original list and protection unless the owner changed it. Inputs: the
/// container's SID, the path's list, its snapshot, what is taken off that one, this container's first, how
/// other containers still guard the path, and whether this release gave the path its own list back already
/// and finds another one there, which then is the owner's. A path that no guard cut, or that has its own list
/// back already, keeps the list it has but for the container's entries, and where others opened it, with the
/// packages' allows its owner has. Output: the change and what the withdrawal did,
/// or why a list is malformed or too long to keep ([`snapshot::handing_back`]).
pub fn withdrawing(
    sid: &[u8],
    found: Found<'_>,
    saved: &Snapshot,
    gone: &Gone<'_>,
    standing: Standing,
    given_back: bool,
) -> Result<(Edit, Withdrawal), &'static str> {
    let uncut = !found.cut && !standing.here;
    if given_back || uncut {
        let left = without(found.list, sid)?;
        let list = left.as_deref().unwrap_or(found.list);
        let wanted = match given_back {
            true => left,
            false => snapshot::opened(saved, list, gone)?.or(left),
        };
        let edit = Edit {
            noted: None,
            wanted: wanted.map(Wanted::Same),
            unclear: uncut && saved.unclear(found.list, false, gone)?,
        };
        let withdrawal = Withdrawal {
            snapshot: None,
            owner_changed: given_back,
        };
        return Ok((edit, withdrawal));
    }
    let release = snapshot::release(saved, (found.list, found.cut), sid, gone, standing)?;
    assert_eq!(standing.here, release.snapshot.is_some());
    let noted = match (&release.snapshot, &release.list) {
        (Some(snapshot), _) => Some(snapshot.clone()),
        (None, None) => None,
        (None, Some(wanted)) => {
            let changed = release.owner_changed.then_some((&wanted[..], found.cut));
            snapshot::handing_back(saved, found.list, changed, gone)?
        }
    };
    let wanted = release.list.map(|list| match release.protected {
        None => Wanted::Same(list),
        Some(true) => Wanted::Cut(list),
        Some(false) => Wanted::Own(list),
    });
    let withdrawal = Withdrawal {
        snapshot: release.snapshot,
        owner_changed: release.owner_changed,
    };
    let edit = Edit {
        noted,
        wanted,
        unclear: saved.unclear(found.list, found.cut, gone)?,
    };
    Ok((edit, withdrawal))
}

/// Whether a path still names a container once its guard there is taken back. What a path takes from the
/// folder above leaves with that folder, so it counts only where the path takes nothing from there and the
/// plan keeps no folder around it. Inputs: the container's SID, the path's list and whether the plan keeps
/// one. Output: the answer, or why the list is malformed.
pub fn stays(sid: &[u8], found: Found<'_>, kept_around: bool) -> Result<bool, &'static str> {
    if found.cut && !kept_around {
        return Ok(without_any(found.list, sid)?.is_some());
    }
    Ok(without_any(&explicit(found.list)?, sid)?.is_some())
}

/// Whether a read root or something below it may hold an entry of a container: one it names is, and so is any
/// other that some packaged program could not read already, since a grant that was stopped before its end is
/// below the root before it is on it. Inputs: the root's list, the container's SID and whether the root is a
/// folder. Output: the answer, or why the list is malformed.
pub fn may_name(list: &[u8], sid: &[u8], folder: bool) -> Result<bool, &'static str> {
    Ok(without_any(list, sid)?.is_some() || !reads_root(list, &ALL_APPLICATION_PACKAGES, folder))
}

/// Whether something below a guarded path lets the container do more than its folder passes on, through an entry
/// for itself or one it did not get from its owner there: inherited from above, or made explicit when another
/// guard cut it ([`Snapshot::from_above`]). Inputs: its list, whether that takes nothing from above and whether it
/// says what it inherited, the list its folder passes on, the container's SID and what finds its snapshot, asked
/// only for a cut one that lets the container do more by any entry. Output: the answer, yes where the
/// snapshot cannot be told, or why a list is malformed.
pub fn lets_more(
    list: &[u8],
    (cut, marked): (bool, bool),
    passed: &[u8],
    sid: &[u8],
    saved: impl FnOnce() -> Result<Option<Snapshot>, ()>,
) -> Result<bool, &'static str> {
    if beyond(list, passed, sid, cut || marked)? {
        return Ok(true);
    }
    if !cut || !beyond(list, passed, sid, false)? {
        return Ok(false);
    }
    match saved() {
        Ok(None) => Ok(false),
        Ok(Some(saved)) => beyond(&saved.from_above(list)?, passed, sid, true),
        Err(()) => Ok(true),
    }
}

/// What something below a guarded path lets the container do beyond what its folder passes on ([`lets_more`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lets {
    NoMore,
    More,
    /// More, by nothing but an entry from above that another agent's guard made one of the path's own.
    MoreByAGuard,
}

/// [`lets_more`] with the cause. Inputs: as there. Output: the answer, or why a list is malformed.
pub fn lets(
    list: &[u8],
    how: (bool, bool),
    passed: &[u8],
    sid: &[u8],
    saved: impl FnOnce() -> Result<Option<Snapshot>, ()>,
) -> Result<Lets, &'static str> {
    let mut guarded = false;
    let more = lets_more(list, how, passed, sid, || {
        let saved = saved()?;
        guarded = saved.as_ref().is_some_and(|saved| saved.back.is_none());
        Ok(saved)
    })?;
    Ok(match (more, guarded) {
        (false, _) => Lets::NoMore,
        (true, false) => Lets::More,
        (true, true) => Lets::MoreByAGuard,
    })
}

/// What keeps an agent from starting when another one guards something inside a folder this one may only read or
/// is kept out of ([`Lets::MoreByAGuard`]), and what helps. The folder comes last, so that a long one cuts nothing
/// else off. Input: the folder. Output: the words, on one line.
pub fn beside_a_guard(folder: &str) -> String {
    format!(
        "another agent of this project protects something inside a folder that this agent may not change, and \
         there this agent could still do more than it may. End the other agent and start this one again. To run \
         both, start this one first and then the other one. The folder is {folder}"
    )
}

/// The snapshots of the guarded paths all helpers share, each path once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshots(Vec<Snapshot>);

impl Snapshots {
    /// The snapshots [`snapshot::decode`] read.
    pub fn of(snapshots: Vec<Snapshot>) -> Self {
        assert!(snapshots.len() <= snapshot::PATHS_MAX);
        Self(snapshots)
    }

    /// All of them, as [`snapshot::encode`] takes them.
    pub fn all(&self) -> &[Snapshot] {
        &self.0
    }

    /// The snapshot of a path, if there is one.
    pub fn find(&self, path: &str) -> Option<&Snapshot> {
        self.0.iter().find(|saved| same(&saved.path, path))
    }

    /// Puts what is kept for a path in place, None removing it. Output: whether that changed anything.
    pub fn keep(&mut self, path: &str, snapshot: Option<Snapshot>) -> bool {
        let at = self.0.iter().position(|saved| same(&saved.path, path));
        let before = self.0.len();
        match (at, snapshot) {
            (Some(at), Some(snapshot)) if self.0[at] == snapshot => return false,
            (Some(at), Some(snapshot)) => self.0[at] = snapshot,
            (Some(at), None) => {
                self.0.remove(at);
            }
            (None, Some(snapshot)) => self.0.push(snapshot),
            (None, None) => return false,
        }
        assert!(self.0.len().abs_diff(before) <= 1);
        true
    }

    /// Forgets what some paths had before the list that is on them now. Input: the paths. Output: whether
    /// that changed anything.
    pub fn settle(&mut self, written: &[String]) -> bool {
        let mut settled = false;
        for path in written {
            let mut saved = self.0.iter_mut();
            if let Some(saved) = saved.find(|saved| same(&saved.path, path)) {
                settled |= saved.before.take().is_some();
            }
        }
        settled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::back::Reach;
    use crate::dacl::{entries, list_from};
    use crate::plan::{MODIFY, READ_EXECUTE};

    const PATH: &str = r"C:\mira\shop\keys";
    const GUARD: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
    const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const USER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 4, 0, 0, 0];
    const FULL: u32 = 0x001f_01ff;
    const ABOVE: u8 = 0x10;
    const ALONE: Standing = Standing {
        here: false,
        around: false,
    };

    fn allow(flags: u8, mask: u32, sid: &[u8]) -> Vec<u8> {
        let length = u16::try_from(8 + sid.len()).unwrap().to_le_bytes();
        let head = [0, flags, length[0], length[1]];
        [&head, &mask.to_le_bytes()[..], sid].concat()
    }

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        list_from(&[2, 0, 8, 0, 0, 0, 0, 0], entries).unwrap()
    }

    const fn at(list: &[u8], cut: bool) -> Found<'_> {
        Found {
            list,
            cut,
            folder: true,
        }
    }

    /// One agent guards a path. Inputs: its role and the list. Output: the snapshot and the list then.
    fn guarded(access: Access, found: &[u8]) -> (Snapshot, Vec<u8>) {
        let role = Role {
            sid: &GUARD,
            access,
        };
        let edit = cutting(role, (PATH, at(found, false)), None, &Gone::default()).unwrap();
        let Some(Wanted::Cut(set)) = edit.wanted else {
            panic!("{edit:?}");
        };
        (edit.noted.unwrap().settled(), set)
    }

    fn ended(saved: &Snapshot, found: Found<'_>, standing: Standing) -> (Edit, Withdrawal) {
        let gone = Gone {
            reaches: &[Reach {
                container: &GUARD,
                wrote: false,
                own: false,
            }],
            ..Gone::default()
        };
        withdrawing(&GUARD, found, saved, &gone, standing, false).unwrap()
    }

    /// What the owner lets another container do, every packaged program, or one with a capability is whole again
    /// when the last guard of a path its owner changed ends, also what the guard had taken off.
    #[test]
    fn a_change_of_the_owners_keeps_what_others_were_let_in_for() {
        const ABLE: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 78, 0, 0, 0];
        for sid in [&OTHER[..], &ALL_APPLICATION_PACKAGES, &ABLE] {
            for flags in [3, 3 | ABOVE] {
                let found = list(&[allow(3, FULL, &OWNER), allow(flags, MODIFY, sid)]);
                for access in [Access::ReadOnly, Access::Hidden] {
                    let (saved, mut set) = guarded(access, &found);
                    set = list(&[vec![allow(0, READ_EXECUTE, &USER)], all(&set)].concat());
                    let (edit, did) = ended(&saved, at(&set, true), ALONE);
                    assert!(did.owner_changed);
                    let own = [
                        allow(0, READ_EXECUTE, &USER),
                        allow(3, FULL, &OWNER),
                        allow(3, MODIFY, sid),
                    ];
                    assert_eq!(edit.wanted, Some(Wanted::Same(list(&own))), "{access:?}");
                }
            }
        }
    }

    /// A release gave a path its list back and was stopped before it noted that. What the owner takes off the path
    /// then stays off when the release is finished, also where the owner had changed a path that was only read.
    #[test]
    fn what_its_owner_takes_off_after_a_stopped_release_stays_off() {
        let others = allow(3, MODIFY, &OTHER);
        let found = list(&[allow(3, FULL, &OWNER), others.clone()]);
        let cases = [
            (Access::ReadOnly, false),
            (Access::ReadOnly, true),
            (Access::Hidden, false),
        ];
        for (access, changed) in cases {
            let (saved, set) = guarded(access, &found);
            let more = changed.then(|| allow(0, READ_EXECUTE, &USER));
            let set = list(&[more.into_iter().collect(), all(&set)].concat());
            let (edit, did) = ended(&saved, at(&set, true), ALONE);
            assert_eq!(did.owner_changed, changed);
            let saved = edit.noted.unwrap_or(saved);
            let (back, cut) = match edit.wanted {
                Some(Wanted::Same(back) | Wanted::Cut(back)) => (back, true),
                Some(Wanted::Own(back)) => (back, false),
                None => panic!("{access:?} {changed}"),
            };
            let mut left = all(&back);
            left.retain(|entry| *entry != others);
            assert_eq!(left.len() + 1, all(&back).len(), "{access:?} {changed}");
            let left = list(&left);
            let (edit, _) = ended(&saved, at(&left, cut), ALONE);
            let last = match edit.wanted {
                None => left,
                Some(Wanted::Same(last) | Wanted::Own(last) | Wanted::Cut(last)) => last,
            };
            assert!(!all(&last).contains(&others), "{access:?} {changed}");
        }
    }

    /// A release was stopped before it gave a path its list back, and its owner lets the path take from above again:
    /// what the guard had narrowed is whole all the same.
    #[test]
    fn what_a_guard_narrowed_is_whole_where_its_owner_opens_the_path_after_a_stopped_release() {
        let others = allow(3, MODIFY, &OTHER);
        let found = list(&[allow(3, FULL, &OWNER), others.clone()]);
        let (saved, set) = guarded(Access::ReadOnly, &found);
        let (edit, _) = ended(&saved, at(&set, true), ALONE);
        let (edit, _) = ended(&edit.noted.unwrap(), at(&set, false), ALONE);
        let Some(Wanted::Same(last)) = edit.wanted else {
            panic!("{edit:?}");
        };
        assert_eq!(all(&last), [allow(3, FULL, &OWNER), others]);
    }

    /// What a folder another agent still hides passed on once does not come back on a path in it.
    #[test]
    fn nothing_from_above_comes_back_while_the_folder_around_is_guarded() {
        let own = allow(3, MODIFY, &OTHER);
        let above = allow(3 | ABOVE, MODIFY, &ALL_APPLICATION_PACKAGES);
        let found = list(&[allow(3, FULL, &OWNER), own.clone(), above]);
        let (saved, set) = guarded(Access::Hidden, &found);
        let set = list(&[vec![allow(0, READ_EXECUTE, &USER)], all(&set)].concat());
        let around = Standing {
            here: false,
            around: true,
        };
        let (edit, _) = ended(&saved, at(&set, true), around);
        let left = [allow(0, READ_EXECUTE, &USER), allow(3, FULL, &OWNER), own];
        assert_eq!(edit.wanted, Some(Wanted::Same(list(&left))));
    }

    /// A release gave the path its list back and was stopped before it noted that; then the owner cut the path.
    #[test]
    fn a_path_its_owner_cut_after_a_stopped_release_stays_cut() {
        let found = list(&[allow(3, FULL, &USER), allow(3 | ABOVE, FULL, &OWNER)]);
        let (saved, set) = guarded(Access::ReadOnly, &found);
        let (edit, _) = ended(&saved, at(&set, true), ALONE);
        assert!(matches!(edit.wanted, Some(Wanted::Own(_))));
        let saved = edit.noted.unwrap_or(saved);
        let closed = list(&[allow(3, FULL, &USER), allow(3, FULL, &OWNER)]);
        let (edit, did) = ended(&saved, at(&closed, true), ALONE);
        assert_eq!(edit.wanted, None);
        assert!(did.owner_changed && did.snapshot.is_none());
    }

    /// A guard made an entry from above one of the path's own: an agent that is kept out of the folder above gets
    /// in by it. By an entry its owner made there it was let in, and where nobody can tell, it counts as not.
    #[test]
    fn an_entry_a_guard_made_explicit_counts_as_from_above() {
        let lets = |flags| allow(flags, READ_EXECUTE, &ALL_APPLICATION_PACKAGES);
        let nothing = list(&[allow(3 | ABOVE, FULL, &OWNER)]);
        for (flags, more) in [(3 | ABOVE, true), (3, false)] {
            let found = list(&[allow(3, FULL, &OWNER), lets(flags)]);
            let (saved, set) = guarded(Access::ReadOnly, &found);
            let asked = |saved| lets_more(&set, (true, true), &nothing, &OTHER, || saved);
            assert_eq!(asked(Ok(Some(saved))), Ok(more));
            assert_eq!(asked(Ok(None)), Ok(false), "no guard cut it");
            assert_eq!(asked(Err(())), Ok(true));
        }
        let none = list(&[allow(3, FULL, &OWNER)]);
        let asked = lets_more(&none, (true, true), &nothing, &OTHER, || {
            unreachable!("nothing to ask for")
        });
        assert_eq!(asked, Ok(false));
    }

    /// Only an entry from above that a guard made one of the path's own is told as that: not one for the agent itself,
    /// nor one on a path whose snapshot cannot be read or whose last guard has ended.
    #[test]
    fn what_lets_an_agent_do_more_is_told_apart() {
        let above = allow(3 | ABOVE, READ_EXECUTE, &ALL_APPLICATION_PACKAGES);
        let nothing = list(&[allow(3 | ABOVE, FULL, &OWNER)]);
        let found = list(&[allow(3, FULL, &OWNER), above.clone()]);
        let (saved, set) = guarded(Access::ReadOnly, &found);
        let own = list(&[all(&set), vec![allow(3, MODIFY, &OTHER)]].concat());
        let ended = Snapshot {
            back: Some(GUARD.to_vec()),
            ..saved.clone()
        };
        let asked = |list: &[u8], cut, saved| lets(list, (cut, true), &nothing, &OTHER, || saved);
        for (list, cut, saved, told) in [
            (&set, true, Ok(Some(saved.clone())), Lets::MoreByAGuard),
            (&set, true, Ok(Some(ended)), Lets::More),
            (&set, true, Ok(None), Lets::NoMore),
            (&set, true, Err(()), Lets::More),
            (&own, true, Ok(Some(saved.clone())), Lets::More),
            (&found, false, Ok(Some(saved)), Lets::More),
        ] {
            assert_eq!(asked(list, cut, saved), Ok(told));
        }
    }

    /// The host keeps 1024 bytes of what a helper says for a refused start: one line of plain words, with a long
    /// folder in it, and with the longest one all but the end of that.
    #[test]
    fn what_helps_beside_a_guard_is_told_whole() {
        const KEPT: usize = 1024 - "agent not started: ".len();
        let long = format!(r"C:\{}", "a".repeat(600));
        let told = beside_a_guard(&long);
        assert!(
            told.len() <= KEPT && told.ends_with(&long),
            "{}",
            told.len()
        );
        for words in [
            "another agent of this project",
            "End the other agent",
            "start this one first",
        ] {
            assert!(told.contains(words), "{words}");
        }
        let words = beside_a_guard("");
        assert!(words.len() <= KEPT / 2 && words.chars().all(|c| c.is_ascii() && !c.is_control()));
        assert!(!words.contains('-') && !words.contains("  "));
    }

    /// A root that holds a guard is told once: at the start that takes something from others there, and not where
    /// they have no more than its role, for a root without a guard, or for a path that is guarded itself.
    #[test]
    fn a_root_is_told_where_it_is_narrowed_for_others() {
        let found = |mask| list(&[allow(3, FULL, &OWNER), allow(3, mask, &OTHER)]);
        let narrows = |list: &[u8], access| {
            let role = Role {
                sid: &GUARD,
                access,
            };
            needs(role, at(list, false)).unwrap().narrows_a_root(access)
        };
        for access in [Access::RootAnchor, Access::RootKeep] {
            assert!(narrows(&found(FULL), access), "{access:?}");
            assert!(!narrows(&found(READ_EXECUTE), access), "{access:?}");
            let given = converge(&found(FULL), &GUARD, access, true);
            assert!(!narrows(&given.unwrap().unwrap(), access), "the next start");
        }
        for access in [Access::Modify, Access::ReadOnly, Access::Anchor] {
            assert!(!narrows(&found(FULL), access), "{access:?}");
        }
        let told = narrowed(r"C:\mira\shop");
        assert!(told.contains(r"change files in C:\mira\shop from now on") && !told.contains('\n'));
    }

    /// Others change a path while an agent is given it: what a try noted counts for the next one and stays saved
    /// only when it wrote its list.
    #[test]
    fn what_a_try_noted_counts_once_it_wrote() {
        let snapshot = |changed| {
            let (saved, _) = guarded(Access::ReadOnly, &list(&[allow(3, FULL, &OWNER)]));
            Snapshot { changed, ..saved }
        };
        let (first, second) = (snapshot(false), snapshot(true));
        let owners = list(&[allow(3, FULL, &OWNER)]);
        let there = at(&owners, false);
        let mut tries = Tries::of(None);
        assert_eq!(tries.known(there, 0), None);
        assert_eq!(tries.note(Some(first.clone())), Some(first.clone()));
        assert_eq!(tries.known(there, 0), None, "it did not write");
        assert_eq!(tries.note(Some(first.clone())), Some(first.clone()));
        assert_eq!(tries.known(there, 1), Some(&first));
        assert_eq!(tries.note(Some(second.clone())), Some(second.clone()));
        assert_eq!(tries.known(there, 1), Some(&first), "it did not write");
        assert_eq!(tries.note(None), Some(first.clone()), "the older one again");
        assert_eq!(tries.note(None), None, "that one is saved");
        assert_eq!(tries.note(Some(second.clone())), Some(second.clone()));
        assert_eq!(tries.known(there, 2), Some(&second));
        assert_eq!(tries.note(None), None);
    }

    /// A change of a path failed: what it noted is undone when the path still has the list it found. It stays when the
    /// path has another list, since that one may be the list it noted.
    #[test]
    fn what_a_failed_try_noted_is_undone_where_it_wrote_nothing() {
        let found = list(&[allow(3, FULL, &OWNER)]);
        let (noted, set) = guarded(Access::ReadOnly, &found);
        for saved in [
            None,
            Some(Snapshot {
                changed: true,
                ..noted.clone()
            }),
        ] {
            let mut tries = Tries::of(saved.as_ref());
            tries.known(at(&found, false), 0);
            tries.note(Some(noted.clone()));
            let undone = |now| tries.clone().undone(now);
            assert_eq!(undone((found.clone(), false)), Some(saved));
            for now in [(set.clone(), true), (found.clone(), true)] {
                assert_eq!(undone(now), None);
            }
        }
    }

    /// An entry that gives no more than a root's role leaves, on the root and below it, stays one entry.
    #[test]
    fn an_entry_a_root_does_not_narrow_stays_as_it_is() {
        let lets = allow(3, READ_EXECUTE, &OTHER);
        let found = list(std::slice::from_ref(&lets));
        for access in [Access::RootAnchor, Access::RootKeep] {
            let given = converge(&found, &GUARD, access, true).unwrap().unwrap();
            assert!(all(&given).contains(&lets), "{access:?}");
            assert_eq!(entries(&given).unwrap().len(), 3);
        }
    }

    fn all(list: &[u8]) -> Vec<Vec<u8>> {
        let spans = crate::dacl::spans(list).unwrap().into_iter();
        spans.map(|span| list[span.range].to_vec()).collect()
    }
}
