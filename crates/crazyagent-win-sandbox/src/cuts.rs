//! What a start and a release write on the list of one path, and what is saved for it first.
use crate::back::Reach;
use crate::dacl::{ALL_APPLICATION_PACKAGES, converge, explicit, reads_root, without, without_any};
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

/// One change of a guarded path: the snapshot to save first and the list to write then, none where it stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub noted: Option<Snapshot>,
    pub wanted: Option<Wanted>,
}

/// What a planned role takes on its path: whether the list changes, and whether that changes what others
/// than the container have there, so that all that lies below has to follow for them, too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Needs {
    pub change: bool,
    pub others: bool,
}

/// What withdrawing a container from a path did: what the shared record keeps for the path (None removes
/// it), and whether the owner's own list was kept because it changed while guarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawal {
    pub snapshot: Option<Snapshot>,
    pub owner_changed: bool,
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
/// snapshot, if any, and the containers whose access is being taken back. Output: the change, whose snapshot
/// is worked out from that list, or why the list is refused.
pub fn cutting(
    role: Role<'_>,
    (path, found): (&str, Found<'_>),
    saved: Option<&Snapshot>,
    leaving: &[Reach<'_>],
) -> Result<Edit, &'static str> {
    let Role { sid, access } = role;
    assert!(access.cuts());
    let target = converge(found.list, sid, access, found.folder)?;
    let rewrite = target.is_some() || !found.cut;
    let target = target.unwrap_or_else(|| found.list.to_vec());
    let noted = snapshot::guard(saved, path, sid, found.cut, found.list, &target, leaving)?;
    Ok(Edit {
        noted: Some(noted),
        wanted: rewrite.then_some(Wanted::Cut(target)),
    })
}

/// The change that gives a root its entries for a role that does not cut. On a root that others guard the
/// container's entries come into what is saved, too ([`snapshot::granted`]). Inputs and output: as
/// [`cutting`].
pub fn giving(
    role: Role<'_>,
    (path, found): (&str, Found<'_>),
    saved: Option<&Snapshot>,
    leaving: &[Reach<'_>],
) -> Result<Edit, &'static str> {
    let Role { sid, access } = role;
    assert!(!access.cuts());
    let target = converge(found.list, sid, access, found.folder)?;
    let noted = match (&target, saved) {
        (Some(target), Some(saved)) => {
            let noted = snapshot::guard(
                Some(saved),
                path,
                sid,
                found.cut,
                found.list,
                target,
                leaving,
            )?;
            Some(snapshot::granted(noted, sid, access, found.folder)?)
        }
        _ => None,
    };
    Ok(Edit {
        noted,
        wanted: target.map(Wanted::Same),
    })
}

/// The change that takes a container off a path the shared record keeps a snapshot for: the last container
/// that guards it brings back the original list and protection unless the owner changed it. Inputs: the
/// container's SID, the path's list, its snapshot, what is taken off that one, this container's first, whether
/// another container still guards the path, and whether this release gave the path its own list back already
/// and finds another one there, which then is the owner's. A path that no guard cut, or that has its own list
/// back already, keeps the list it has but for the container's entries. Output: the change and what the withdrawal did,
/// or why a list is malformed.
pub fn withdrawing(
    sid: &[u8],
    found: Found<'_>,
    saved: &Snapshot,
    gone: &Gone<'_>,
    guarded_by_others: bool,
    given_back: bool,
) -> Result<(Edit, Withdrawal), &'static str> {
    let uncut = !found.cut && !saved.protected && !guarded_by_others;
    if given_back || uncut {
        let edit = Edit {
            noted: None,
            wanted: without(found.list, sid)?.map(Wanted::Same),
        };
        let withdrawal = Withdrawal {
            snapshot: None,
            owner_changed: given_back,
        };
        return Ok((edit, withdrawal));
    }
    let release = snapshot::release(saved, found.list, sid, gone, guarded_by_others)?;
    assert_eq!(guarded_by_others, release.snapshot.is_some());
    let noted = match &release.snapshot {
        Some(snapshot) => Some(snapshot.clone()),
        None => snapshot::without_container(saved, None, gone)?,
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
    Ok((Edit { noted, wanted }, withdrawal))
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
