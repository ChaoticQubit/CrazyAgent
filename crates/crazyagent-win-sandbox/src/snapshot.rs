use crate::back::Reach;
use crate::dacl::{entries, explicit, package, spans, without};
use crate::plan::same;
use crate::profile::check_path;
use crate::ways::{joined, one_container, split};

/// The first line of the shared record of guarded paths, naming its format and version.
pub const HEADER: &str = "crazyagent-win-protected 1";
/// The most guarded paths one record holds: a few per profile, for every agent on the machine.
pub const PATHS_MAX: usize = 256;
/// The longest access list kept for a guarded path; a path with a longer list is not guarded.
pub const LIST_BYTES_MAX: usize = 8 * 1024;
/// The largest record the helper reads: every path with two lists at the longest size.
pub const RECORD_BYTES_MAX: usize = PATHS_MAX * (4 * LIST_BYTES_MAX + 1024 + 16);

/// What the boundary keeps for one guarded path, shared by every container that guards it:
/// whether its list was protected and its explicit entries before the first cut, the list the
/// boundary last wrote, and whether the owner changed the list while it was guarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: String,
    pub protected: bool,
    pub original: Vec<u8>,
    pub set: Vec<u8>,
    pub changed: bool,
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

    /// Whether two lists are the same but for what the containers leave on them, as [`written`] has them.
    fn same_apart(&self, one: &[u8], other: &[u8]) -> Result<bool, &'static str> {
        let left = |list: &[u8]| written(self.taken(list)?.as_deref().unwrap_or(list));
        Ok(left(one)? == left(other)?)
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

/// The entries of a list that count but for those of single containers. A start that was stopped after it saved
/// a list and before it wrote it leaves the two different in nothing else. Input: the list. Output: as
/// [`written`].
fn written_by_others(list: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    const SID_AT: usize = 8;
    let mut kept = written(list)?;
    kept.retain(|entry| entry[0] > 1 || !one_container(&entry[SID_AT..]));
    Ok(kept)
}

/// The snapshot to save before a container cuts and sets a guarded path, called while the
/// shared lock is held. A path seen for the first time keeps its protection and explicit
/// entries as they are now, less the container's own, such as an older boundary's deny, unless a list
/// that inherits nothing holds only those, which [`release`] replaces. A path already guarded is marked
/// changed when its list is neither what the boundary last wrote nor its uncut original, apart from the entries
/// of single containers, as when the owner edited it. A container's way through the path is no
/// such edit and is never kept ([`split`]). Inputs: the saved snapshot if any, the
/// path, the container SID, whether its list is protected now, its list now and the list
/// about to be written. Output: the snapshot, or the refusal when a list is malformed or
/// longer than the boundary keeps.
pub fn guard(
    saved: Option<&Snapshot>,
    path: &str,
    sid: &[u8],
    protected: bool,
    current: &[u8],
    target: &[u8],
) -> Result<Snapshot, &'static str> {
    assert_eq!(check_path(path), Ok(()));
    if current.len() > LIST_BYTES_MAX || target.len() > LIST_BYTES_MAX {
        return Err("a guarded path's access list is too long to keep");
    }
    assert!(package(sid));
    entries(target)?;
    let (current, _) = split(current)?;
    let (target, _) = split(target)?;
    let found = explicit(&current)?;
    let found = match without(&found, sid)? {
        Some(left) if !protected || !spans(&left)?.is_empty() => left,
        _ => found,
    };
    let Some(saved) = saved else {
        return Ok(Snapshot {
            path: path.to_owned(),
            protected,
            original: found,
            set: target,
            changed: false,
        });
    };
    assert!(same(&saved.path, path));
    let uncut = protected == saved.protected && found == saved.original;
    let changed =
        saved.changed || (written_by_others(&current)? != written_by_others(&saved.set)? && !uncut);
    Ok(Snapshot {
        set: target,
        changed,
        ..saved.clone()
    })
}

/// What releasing one container's guard on a path does, called while the shared lock is held.
/// While another container still guards the path, only this container's entries go and the
/// path stays cut. When this was the last guard, the original list and protection come back
/// only if the path still holds what the boundary last wrote, whatever is there or not there any more of
/// the containers that are gone, and the owner never changed it; otherwise the owner's list stays with only this container's entries taken out.
/// The ways other containers have through the path stay open and count as no change. What is kept
/// for the path names no container that is gone. Inputs: the snapshot, the path's list now, the
/// container SID, the containers that are gone, this one among them, and whether another container's
/// record still guards the path. Output: the release, or the refusal for a malformed list.
pub fn release(
    saved: &Snapshot,
    current: &[u8],
    sid: &[u8],
    gone: &Gone<'_>,
    guarded_by_others: bool,
) -> Result<Release, &'static str> {
    assert!(package(sid));
    assert!(gone.reaches.iter().any(|reach| reach.container == sid));
    assert_eq!(check_path(&saved.path), Ok(()));
    let withdrawn = without(current, sid)?;
    let (bare, _) = split(current)?;
    let changed = saved.changed || !gone.same_apart(&bare, &saved.set)?;
    let (set, ways) = split(withdrawn.as_deref().unwrap_or(current))?;
    let original = gone.original(saved)?;
    if guarded_by_others {
        return Ok(Release {
            list: withdrawn,
            protected: None,
            snapshot: Some(Snapshot {
                original,
                set,
                changed,
                ..saved.clone()
            }),
            owner_changed: false,
        });
    }
    if changed {
        return Ok(Release {
            list: withdrawn,
            protected: None,
            snapshot: None,
            owner_changed: true,
        });
    }
    Ok(Release {
        list: Some(joined(&original, &ways)?),
        protected: Some(saved.protected),
        snapshot: None,
        owner_changed: false,
    })
}

/// The snapshot of a path that only other containers guard, once the entries of one that is gone are
/// off it: the list written before as the path has it now, unless the owner changed it, so that the
/// later release of a container that guards the path does not take the difference for the owner's
/// change, and in any case an original without them. Inputs: the saved snapshot, the path's list
/// now, none when it cannot be told, and the containers that are gone. Output: the snapshot to save,
/// none when it stays as it is, or why a list is malformed.
pub fn without_container(
    saved: &Snapshot,
    current: Option<&[u8]>,
    gone: &Gone<'_>,
) -> Result<Option<Snapshot>, &'static str> {
    let bare = current.map(split).transpose()?.map(|(bare, _)| bare);
    let set = match bare {
        Some(bare) if gone.same_apart(&bare, &saved.set)? => bare,
        _ => saved.set.clone(),
    };
    let kept = Snapshot {
        original: gone.original(saved)?,
        set,
        ..saved.clone()
    };
    Ok((kept != *saved).then_some(kept))
}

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
/// changed flag, original explicit list and last written list in lowercase hex, and the path
/// last, since a path may hold spaces. Input: the snapshots. Output: the text, or the refusal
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
        text.push_str(&format!(
            "{} {} {} {} {}\n",
            u8::from(snapshot.protected),
            u8::from(snapshot.changed),
            hex(&snapshot.original),
            hex(&snapshot.set),
            snapshot.path
        ));
    }
    assert!(text.len() <= RECORD_BYTES_MAX);
    Ok(text)
}

/// Reads a record written by [`encode`], refusing anything else rather than guessing what a
/// guarded path held: the header first, flags 0 or 1, well-formed access lists in lowercase
/// hex, plain drive paths, each path once, at most 256 lines. Input: the text. Output: the
/// snapshots, or the refusal.
pub fn decode(text: &str) -> Result<Vec<Snapshot>, &'static str> {
    const DAMAGED: &str = "the record of guarded paths is damaged";
    if text.len() > RECORD_BYTES_MAX {
        return Err(DAMAGED);
    }
    let body = text.strip_suffix('\n').ok_or(DAMAGED)?;
    let mut lines = body.split('\n');
    if lines.next() != Some(HEADER) {
        return Err(DAMAGED);
    }
    let mut snapshots: Vec<Snapshot> = Vec::new();
    for line in lines {
        let mut fields = line.splitn(5, ' ');
        let mut next = || fields.next().ok_or(DAMAGED);
        let protected = flag(next()?).ok_or(DAMAGED)?;
        let changed = flag(next()?).ok_or(DAMAGED)?;
        let original = unhex(next()?).ok_or(DAMAGED)?;
        let set = unhex(next()?).ok_or(DAMAGED)?;
        let path = next()?;
        check_path(path).map_err(|_| DAMAGED)?;
        entries(&original).map_err(|_| DAMAGED)?;
        entries(&set).map_err(|_| DAMAGED)?;
        if snapshots.len() == PATHS_MAX || snapshots.iter().any(|seen| same(&seen.path, path)) {
            return Err(DAMAGED);
        }
        snapshots.push(Snapshot {
            path: path.to_owned(),
            protected,
            original,
            set,
            changed,
        });
    }
    assert!(snapshots.len() <= PATHS_MAX);
    Ok(snapshots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::{converge, with_allow, without_any};
    use crate::places::CAPABILITY;
    use crate::plan::{Access, MODIFY};
    use crate::ways::WAY_RIGHTS;

    const HOOKS: &str = r"C:\Users\mira\Projects\shop\.git\hooks";
    const CONTAINER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const TEAMMATE: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
    const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const FULL: u32 = 0x001f_01ff;
    const PRIVATE: [u8; 8] = [2, 0, 8, 0, 0, 0, 0, 0];
    const GONE_CONTAINER: Gone<'_> = gone(&[reach(&CONTAINER)]);
    const GONE_TEAMMATE: Gone<'_> = gone(&[reach(&TEAMMATE)]);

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
                changed: false,
            }
        );
        let again = guard(Some(&snapshot), HOOKS, &CONTAINER, true, &cut(), &cut()).unwrap();
        assert_eq!(
            again, snapshot,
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
        assert_eq!(again, first, "nobody edited the list");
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
            ..first.clone()
        };
        let text = encode(&[first.clone(), second.clone()]).unwrap();
        assert!(text.starts_with("crazyagent-win-protected 1\n"));
        assert!(text.ends_with(" C:\\Users\\mira\\Projects\\shop\\my context\n"));
        assert_eq!(decode(&text).unwrap(), [first.clone(), second]);
        assert_eq!(decode(&encode(&[]).unwrap()).unwrap(), []);
        let good = encode(std::slice::from_ref(&first)).unwrap();
        for bad in [
            String::new(),
            good.replace(HEADER, "crazyagent-win-protected 2"),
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
}
