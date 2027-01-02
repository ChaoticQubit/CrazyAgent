use super::*;
use crate::cuts::{Edit, Found, Role, Wanted, cutting, giving, withdrawing};
use crate::dacl::{ALL_APPLICATION_PACKAGES, with_allow, without_any};
use crate::marks::converged as converge;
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
    super::guard(
        saved,
        path,
        sid,
        protected,
        current,
        target,
        &Gone::default(),
    )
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
        agents: &[&CONTAINER, &TEAMMATE, &THIRD],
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

/// A list without any entry of one container's, also the one that says it guards the path.
fn off(list: &[u8], sid: &[u8]) -> Vec<u8> {
    let mut all = written(list).unwrap();
    all.retain(|entry| entry[8..] != *sid);
    acl(&all)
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
            before: Before::Owners(uncut()),
            changed: false,
        }
    );
    let again = guard(Some(&snapshot), HOOKS, &CONTAINER, true, &cut(), &cut()).unwrap();
    assert_eq!(
        again,
        snapshot.clone().settled(),
        "a path still at what was written stays unchanged"
    );
    let interrupted = guard(Some(&snapshot), HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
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
    let edited = acl(&[marks::of(&CONTAINER), ace(0, 0x3, 0x001f_01ff, &OWNER)]);
    let marked = guard(Some(&snapshot), HOOKS, &CONTAINER, true, &edited, &cut()).unwrap();
    assert!(marked.changed);
    assert_eq!(marked.set, cut());
    let kept = guard(Some(&marked), HOOKS, &CONTAINER, true, &cut(), &cut()).unwrap();
    assert!(
        kept.changed,
        "the mark stays after the boundary writes again"
    );
    let released = release(&kept, (&cut(), true), &CONTAINER, &GONE_CONTAINER, false).unwrap();
    assert_eq!(
        released,
        Release {
            list: Some(off(&cut(), &CONTAINER)),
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
        release(
            &snapshot,
            (&cut(), true),
            &CONTAINER,
            &GONE_CONTAINER,
            false
        )
        .unwrap(),
        Release {
            list: Some(acl(&[ace(0, 0, 0x2, &OWNER)])),
            protected: Some(false),
            snapshot: None,
            owner_changed: false,
        }
    );
    let owners = ace(0, 0x3, 0x001f_01ff, &OWNER);
    for (marks, left) in [
        (
            vec![marks::of(&CONTAINER)],
            Some(acl(std::slice::from_ref(&owners))),
        ),
        (vec![], None),
    ] {
        let edited = acl(&[marks, vec![owners.clone()]].concat());
        let last = release(
            &snapshot,
            (&edited, true),
            &CONTAINER,
            &GONE_CONTAINER,
            false,
        );
        let last = last.unwrap();
        assert_eq!(last.owner_changed, left.is_some());
        assert_eq!((last.list, last.protected), (left, None));
    }
}

/// Whatever the record says of a path, its list is a guard's only with that guard's entry on it, where the record
/// names that one, and where the rest is what was written.
#[test]
fn a_list_is_a_guards_by_its_entry_the_record_and_the_rest() {
    let saved = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
    let bare = marks::split(&cut()).unwrap().0;
    let with = |marks: &[&[u8]], more: Vec<Vec<u8>>| {
        let marks: Vec<_> = marks.iter().map(|sid| marks::of(sid)).collect();
        acl(&[marks, more, written(&bare).unwrap()].concat())
    };
    let edit = vec![ace(0, 0, 0x2, &TEAMMATE)];
    for (list, cut, whose) in [
        (with(&[&CONTAINER], vec![]), true, Whose::Guards),
        (with(&[&CONTAINER], vec![]), false, Whose::Changed),
        (with(&[&CONTAINER], edit.clone()), true, Whose::Changed),
        (with(&[&CONTAINER, &TEAMMATE], vec![]), true, Whose::Changed),
        (with(&[&TEAMMATE], vec![]), true, Whose::Owners),
        (with(&[], vec![]), true, Whose::Owners),
        (with(&[], edit), true, Whose::Owners),
        (uncut(), false, Whose::Owners),
    ] {
        assert_eq!(
            saved.whose(&list, cut, &Gone::default()),
            Ok(whose),
            "{list:02x?} {cut}"
        );
    }
    let both = Snapshot {
        set: with(&[&CONTAINER, &TEAMMATE], vec![]),
        ..saved
    };
    let other_order = with(&[&TEAMMATE, &CONTAINER], vec![]);
    assert_eq!(
        both.whose(&other_order, true, &Gone::default()),
        Ok(Whose::Guards)
    );
    assert_eq!(
        both.whose(&cut(), true, &Gone::default()),
        Ok(Whose::Changed)
    );
}

/// The path had the very entry a guard writes before any came, as a folder that was guarded elsewhere and moved here
/// has: it is there again when the guard ends, and the path is as closed as it was.
#[test]
fn an_entry_like_a_guards_that_was_there_comes_back_as_it_was() {
    let rest = ace(0, 3, FULL, &OWNER);
    for sid in [CONTAINER, TEAMMATE] {
        for protected in [true, false] {
            let found = acl(&[marks::of(&sid), rest.clone(), ace(0, 3, MODIFY, &OTHER)]);
            for access in [Access::ReadOnly, Access::Hidden] {
                let (saved, set) = start(access, (&found, protected), None).unwrap();
                let (_, mark) = marks::split(&set).unwrap();
                assert!(mark.contains(&marks::of(&sid)) && mark.contains(&marks::of(&CONTAINER)));
                let last = end(&saved, &set).unwrap().1;
                assert_eq!(last, found, "{access:?} {protected}");
                let again = end(&saved, &last).unwrap().1;
                assert_eq!(again, found, "{access:?} {protected}: a stopped release");
            }
        }
    }
}

/// Two agents guard a path, and a program kept the second one from writing there, so that only the first one's entry
/// says that the list is a guard's. That one ends first and leaves its entry, and the last one to end opens the path.
#[test]
fn the_last_entry_of_a_guard_stays_until_no_guard_is_left() {
    let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
    let both = converge(&cut(), &TEAMMATE, Access::ReadOnly, true)
        .unwrap()
        .unwrap();
    let unwritten = guard(
        Some(&first.settled()),
        HOOKS,
        &TEAMMATE,
        true,
        &cut(),
        &both,
    )
    .unwrap();
    let released = release(
        &unwritten,
        (&cut(), true),
        &CONTAINER,
        &GONE_CONTAINER,
        true,
    )
    .unwrap();
    let left = released.list.unwrap();
    assert_eq!(marks::split(&left).unwrap().1, [marks::of(&CONTAINER)]);
    assert_eq!(without_any(&left, &CONTAINER), Ok(None));
    let saved = released.snapshot.unwrap();
    let last = release(&saved, (&left, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
    assert_eq!(
        (last.list, last.protected),
        (Some(acl(&[ace(0, 0, 0x2, &OWNER)])), Some(false))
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
    let released = release(&shared, (&both, true), &CONTAINER, &GONE_CONTAINER, true).unwrap();
    let left = off(&both, &CONTAINER);
    assert_eq!(released.list, Some(left.clone()));
    assert_eq!(released.protected, None, "the path stays cut");
    assert!(!released.owner_changed);
    let kept = released.snapshot.unwrap();
    assert_eq!(kept.set, left);
    assert_eq!(kept.original, first.original);
    assert_eq!(
        release(&kept, (&left, true), &TEAMMATE, &GONE_TEAMMATE, false)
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
    assert_eq!(again, first.clone().settled(), "nobody edited the list");
    let original = acl(&[ace(0, 0, 0x2, &OWNER)]);
    let released = release(&first, (&opened, true), &CONTAINER, &GONE_CONTAINER, false).unwrap();
    assert!(!released.owner_changed);
    assert_eq!(released.list, Some(way(&original)), "the way stays open");
    let held = way(&uncut());
    let target = way(&cut());
    let late = guard(None, HOOKS, &CONTAINER, false, &held, &target).unwrap();
    assert_eq!(late, first, "a way is never kept to come back");
    let closed = release(&late, (&cut(), true), &CONTAINER, &GONE_CONTAINER, false).unwrap();
    assert_eq!(closed.list, Some(original));
}

#[test]
fn a_record_written_reads_back_the_same_and_damage_is_refused() {
    let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
    let second = Snapshot {
        path: r"C:\Users\mira\Projects\shop\my context".into(),
        protected: true,
        changed: true,
        before: Before::Guards(cut()),
        ..first.clone()
    };
    let text = encode(&[first.clone(), second.clone()]).unwrap();
    assert!(text.starts_with("crazyagent-win-protected 4\n"));
    assert!(text.ends_with(" C:\\Users\\mira\\Projects\\shop\\my context\n"));
    let read = decode(&text).unwrap();
    assert_eq!(
        (read.snapshots, read.older),
        (vec![first.clone(), second], vec![])
    );
    assert_eq!(decode(&encode(&[]).unwrap()), Ok(Recorded::default()));
    let good = encode(std::slice::from_ref(&first)).unwrap();
    for bad in [
        String::new(),
        good.replace(HEADER, "crazyagent-win-protected 5"),
        good.replacen(&hex(&uncut()), "", 1),
        good.replacen(&hex(&uncut()), &hex(&OWNER), 1),
        good.replacen("\n0 0 ", "\n2 0 ", 1),
        good.replacen(" =", " ==", 1),
        good.replacen(&format!(" ={} ", hex(&uncut())), " = ", 1),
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
    assert_eq!(decode(&text).unwrap().snapshots, full);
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

/// A record of an older build is read for the paths it names alone, and one that names none is damaged.
#[test]
fn an_older_record_names_its_paths_and_keeps_nothing() {
    const SPACED: &str = r"C:\Users\mira\Projects\shop\my context";
    let list = hex(&uncut());
    for (version, rest) in [(1, ""), (2, " -"), (3, " - -")] {
        let line = |path: &str| format!("0 1 {list} {list}{rest} {path}\n");
        let header = format!("crazyagent-win-protected {version}\n");
        let read = decode(&format!("{header}{}{}", line(HOOKS), line(SPACED))).unwrap();
        assert_eq!(
            (read.snapshots, read.older),
            (vec![], vec![HOOKS.into(), SPACED.into()])
        );
        assert_eq!(decode(&header), Ok(Recorded::default()));
        for bad in [format!("0 1 {list}\n"), line("shop"), "\n".into()] {
            assert!(
                decode(&format!("{header}{bad}")).is_err(),
                "{version} {bad:?}"
            );
        }
    }
}

/// The owner makes the list of a path two containers guard longer than the record keeps, or a program writes
/// one of its entries many times: taking one container off is refused before that list is saved.
#[test]
fn a_list_that_grew_too_long_while_guarded_is_refused_and_not_saved() {
    let marks = [&CONTAINER, &TEAMMATE].map(|sid| marks::of(sid));
    let guards = [
        ace(0, 3, READ_EXECUTE, &CONTAINER),
        ace(0, 3, READ_EXECUTE, &TEAMMATE),
    ];
    let both = acl(&[&marks[..], &[ace(0, 3, FULL, &OWNER)], &guards].concat());
    let saved = guard(None, HOOKS, &CONTAINER, true, &uncut(), &both)
        .unwrap()
        .settled();
    let grown = |more: &dyn Fn(u8) -> Vec<u8>| {
        let more = (0..=u8::MAX).chain(0..=u8::MAX).map(more);
        let list = marks.iter().cloned().chain(more).chain(guards.clone());
        let list = acl(&list.collect::<Vec<_>>());
        assert!(list.len() > LIST_BYTES_MAX);
        list
    };
    let edited = grown(&|one| ace(0, 3, u32::from(one) + 1, &OWNER));
    let repeated = grown(&|_| ace(0, 3, FULL, &OWNER));
    for list in [&edited, &repeated] {
        let release = release(&saved, (list, true), &CONTAINER, &GONE_CONTAINER, true);
        assert_eq!(release.map(|_| ()), Err(TOO_LONG));
        let last = super::release(&saved, (list, true), &CONTAINER, &GONE_CONTAINER, false);
        assert!(last.is_ok(), "the last guard keeps nothing: {last:?}");
    }
    let kept = without_container(&saved, Some((&edited, true)), &GONE_CONTAINER).unwrap();
    assert!(kept.is_none_or(|kept| kept.set.len() < LIST_BYTES_MAX));
    let repeats = without_container(&saved, Some((&repeated, true)), &GONE_CONTAINER);
    assert_eq!(repeats.map(|_| ()), Err(TOO_LONG));
}

/// A teammate guards a path this container only has an entry on. Once that entry is off, the
/// teammate's release gives the path its own list back; an owner's change is still seen.
#[test]
fn a_container_that_goes_first_leaves_the_others_guard_whole() {
    let before = acl(&[ace(0, 0x13, 0x001f_01ff, &OWNER)]);
    let reads = ace(0, 3, 0x0012_00a9, &CONTAINER);
    let guards = ace(0, 3, 0x0012_00a9, &TEAMMATE);
    let own = ace(0, 3, 0x001f_01ff, &OWNER);
    let mark = marks::of(&TEAMMATE);
    let set = acl(&[mark.clone(), own.clone(), reads, guards.clone()]);
    let saved = guard(None, HOOKS, &TEAMMATE, false, &before, &set).unwrap();
    let now = without(&set, &CONTAINER).unwrap().unwrap();
    let stale = release(&saved, (&now, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
    assert!(stale.owner_changed, "what an old snapshot leads to");

    let kept = without_container(&saved, Some((&now, true)), &GONE_CONTAINER)
        .unwrap()
        .unwrap();
    assert_eq!(
        without_container(&kept, Some((&now, true)), &GONE_CONTAINER),
        Ok(None)
    );
    let freed = release(&kept, (&now, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
    assert_eq!((freed.protected, freed.owner_changed), (Some(false), false));
    assert_eq!(freed.list, Some(saved.original.clone()));

    let changed = acl(&[mark, own, guards, ace(0, 0, 0x2, &OWNER)]);
    assert_eq!(
        without_container(&saved, Some((&changed, true)), &GONE_CONTAINER),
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
    let first = guard(None, HOOKS, &TEAMMATE, false, &found, &now).unwrap();
    let mut saved = first.settled();
    if both {
        let set = converge(&now, &CONTAINER, role, true).unwrap();
        let set = set.unwrap_or(now.clone());
        let beside = guard(Some(&saved), HOOKS, &CONTAINER, true, &now, &set).unwrap();
        saved = beside.settled();
        let first = release(&saved, (&set, true), &CONTAINER, &GONE_CONTAINER, true).unwrap();
        now = first.list.unwrap_or(set);
        saved = first.snapshot.unwrap().settled();
    }
    let reach = reach(&CONTAINER);
    for walked in [whole, true] {
        let off = if walked {
            reach.without(&now, 1)
        } else {
            without_any(&now, &CONTAINER)
        };
        now = off.unwrap().unwrap_or(now);
        let kept = without_container(&saved, Some((&now, true)), &GONE_CONTAINER).unwrap();
        saved = kept.unwrap_or(saved).settled();
    }
    release(&saved, (&now, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap()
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
    let last = release(
        &saved,
        (&saved.set, true),
        &CONTAINER,
        &GONE_CONTAINER,
        false,
    )
    .unwrap();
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
    let edited = acl(&[marks::of(&CONTAINER), ace(0, 3, FULL, &OWNER)]);
    for current in [None, Some((&edited[..], true))] {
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

/// A guard could not write the list it noted, and the owner closed the path, where a container can read by what came
/// from above. The list has no entry of a guard's, so it is the owner's and stays closed once both are gone.
#[test]
fn a_list_its_owner_closed_beside_a_guard_that_was_never_written_stays_closed() {
    let owner = ace(0, 3, FULL, &OWNER);
    let reads = |flags, sid: &[u8]| ace(0, flags, READ_EXECUTE, sid);
    let open = acl(&[owner.clone(), reads(0x13, &CONTAINER)]);
    let closed = acl(&[owner.clone(), reads(3, &CONTAINER)]);
    let set = converge(&open, &TEAMMATE, Access::ReadOnly, true);
    let saved = guard(None, HOOKS, &TEAMMATE, false, &open, &set.unwrap().unwrap()).unwrap();
    assert_eq!(saved.before, Before::Owners(open));
    let both = [reach(&CONTAINER), reach(&TEAMMATE)];
    let gone = gone(&both);
    assert_eq!(saved.whose(&closed, true, &gone), Ok(Whose::Owners));
    assert_eq!(saved.as_found(&closed, true, &gone), Ok(false));
    let less = without_container(&saved, Some((&closed, true)), &gone);
    let less = less.unwrap().expect("the one that is gone is kept no more");
    assert_eq!(
        (less.original, less.set),
        (acl(&[owner]), saved.set.clone())
    );
    let last = release(&saved, (&closed, true), &TEAMMATE, &gone, false).unwrap();
    assert_eq!(
        (last.list, last.protected, last.snapshot),
        (None, None, None)
    );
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
        ..Gone::default()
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
        let last = release(&saved, (&saved.set, true), &CONTAINER, &gone, false).unwrap();
        assert_eq!(last.list.as_ref(), Some(wanted));
    }
    let own = guard(None, HOOKS, &CONTAINER, true, &only, &cut()).unwrap();
    let last = release(&own, (&cut(), true), &CONTAINER, &gone, false).unwrap();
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
    let saved = guard(None, HOOKS, &CONTAINER, false, &found, &set);
    let saved = saved.unwrap().settled();
    let both = [reach(&CONTAINER), reach(&TEAMMATE)];
    for (gone, left) in [
        (gone(&both), vec![own.clone()]),
        (GONE_CONTAINER, vec![own, other]),
    ] {
        let last = release(&saved, (&set, true), &CONTAINER, &gone, false).unwrap();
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
    let last = release(&saved, (&held, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
    assert!(!last.owner_changed);
    assert_eq!(last.protected, Some(false));
    let beside = guard(Some(&saved), HOOKS, &CONTAINER, true, &held, &held).unwrap();
    assert!(!beside.changed, "nor for an agent that guards it, too");
    entries.reverse();
    let moved = acl(&entries);
    let last = release(&saved, (&moved, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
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
    let last = release(&saved, (&held, true), &TEAMMATE, &gone, false).unwrap();
    assert!(!last.owner_changed);
    assert_eq!(last.protected, Some(false));
    let list = last.list.unwrap();
    assert_eq!(without_any(&list, &CONTAINER).unwrap(), None);
    let alone = release(&saved, (&held, true), &TEAMMATE, &GONE_TEAMMATE, false).unwrap();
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
        let edited = acl(&[marks::of(&CONTAINER), entry]);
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
        self.saved = self.saved.take().map(Snapshot::settled);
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
        let gone = gone(&leaving);
        let role = Role {
            sid,
            access: if guards { self.role } else { Access::Modify },
        };
        let decides = if guards { cutting } else { giving };
        let at = (HOOKS, found(&self.list, self.protected));
        let Edit { noted, wanted, .. } = decides(role, at, self.saved.as_ref(), &gone).unwrap();
        let target = left(wanted, &self.list);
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
        if !self.guards.contains(&sid) {
            let saved = self.saved.as_ref();
            let current = Some((&self.list[..], self.protected));
            let noted = saved.and_then(|saved| without_container(saved, current, &gone).unwrap());
            let left = reaches[0].without(&self.list, 1).unwrap();
            let done = self.writes(noted, left.map(|left| (left, None)), stop);
            if done {
                self.settle();
            }
            return done;
        }
        let standing = Standing::from(self.guards.len() > 1);
        let at = found(&self.list, self.protected);
        let (edit, did) = withdrawing(sid, at, self.saved.as_ref(), &gone, standing).unwrap();
        let wanted = edit.wanted.map(|wanted| match wanted {
            Wanted::Same(list) => (list, None),
            Wanted::Cut(list) => (list, Some(true)),
            Wanted::Own(list) => (list, Some(false)),
        });
        let done = self.writes(edit.noted, wanted, stop);
        if done {
            self.saved = did.snapshot.map(Snapshot::settled);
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
                let mut all: Vec<_> = held.map(|span| place.list[span.range].to_vec()).collect();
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

/// The owner's list had the entry of another container before the first guard, whose write failed, and the owner closes
/// the path without a change of its entries: that entry proves nothing, and the path stays closed. The list the guard
/// was to write is its own where it is on the path.
#[test]
fn an_entry_from_before_the_first_guard_does_not_say_that_a_guard_wrote_the_list() {
    let owners = acl(&[
        marks::of(&TEAMMATE),
        ace(0, 3, FULL, &OWNER),
        ace(0, 3, READ_EXECUTE, &OTHER),
    ]);
    for access in [Access::ReadOnly, Access::Hidden] {
        let set = converge(&owners, &CONTAINER, access, true);
        let set = set.unwrap().unwrap();
        let saved = guard(None, HOOKS, &CONTAINER, false, &owners, &set).unwrap();
        let whose = |list: &[u8]| saved.whose(list, true, &GONE_CONTAINER);
        assert_eq!(whose(&set), Ok(Whose::Guards), "{access:?}");
        assert_eq!(whose(&owners), Ok(Whose::Owners), "{access:?}");
        let last = release(&saved, (&owners, true), &CONTAINER, &GONE_CONTAINER, false);
        let last = last.unwrap();
        assert_eq!((last.list, last.protected), (None, None), "{access:?}");
    }
}

/// The path had the container's own entry and just the list its first guard wants, which then only has the path take
/// nothing from above. The path is that guard's as soon as it does, whoever brought that about.
#[test]
fn a_path_with_the_list_and_entry_of_its_first_guard_is_that_guards_once_it_is_cut() {
    let open = acl(&[marks::of(&CONTAINER), ace(0, 3, FULL, &OWNER)]);
    let saved = guard(None, HOOKS, &CONTAINER, false, &open, &open).unwrap();
    for saved in [saved.clone(), saved.settled()] {
        assert_eq!(saved.whose(&open, true, &GONE_CONTAINER), Ok(Whose::Guards));
        assert_ne!(
            saved.whose(&open, false, &GONE_CONTAINER),
            Ok(Whose::Guards)
        );
    }
}

/// The owner has a guarded path take from above again, and then something more is noted there: another guard whose
/// write fails, or a grant. The owner closes the path without a change of its entries, and it stays closed.
#[test]
fn a_path_its_owner_opened_and_closed_again_stays_closed() {
    let first = guard(None, HOOKS, &CONTAINER, false, &uncut(), &cut()).unwrap();
    let first = first.settled();
    let set = converge(&cut(), &TEAMMATE, Access::Hidden, true);
    let failed = guard(
        Some(&first),
        HOOKS,
        &TEAMMATE,
        false,
        &cut(),
        &set.unwrap().unwrap(),
    );
    let role = Role {
        sid: &THIRD,
        access: Access::Modify,
    };
    let opened = cut();
    let at = (HOOKS, found(&opened, false));
    let edit = giving(role, at, Some(&first), &Gone::default()).unwrap();
    let granted = left(edit.wanted, &cut());
    let both = [reach(&CONTAINER), reach(&TEAMMATE)];
    for (saved, closed) in [(failed.unwrap(), cut()), (edit.noted.unwrap(), granted)] {
        let last = release(&saved, (&closed, true), &CONTAINER, &gone(&both), false);
        assert_eq!(last.unwrap().protected, None, "{saved:?}");
    }
}

/// The owner has a guarded path take from above again, a guard is noted there whose write fails, and he closes the
/// path. A packaged program he takes off, as he opens the path or as he closes it, stays off after the last release,
/// and the path stays closed.
#[test]
fn whom_the_owner_takes_off_around_a_failed_write_stays_off() {
    let all = acl(&[
        ace(0, 3, FULL, &OWNER),
        ace(0, 3, READ_EXECUTE, &OTHER),
        marks::of(&CONTAINER),
    ]);
    let less = off(&all, &OTHER);
    let found = off(&all, &CONTAINER);
    let cases = [Access::ReadOnly, Access::Hidden]
        .into_iter()
        .flat_map(|next| {
            [
                (Access::ReadOnly, next, &less),
                (Access::ReadOnly, next, &all),
                (Access::Hidden, next, &all),
            ]
        });
    for (first, next, opened) in cases {
        let wants =
            |list: &[u8], sid: &[u8], access| converge(list, sid, access, true).unwrap().unwrap();
        let set = wants(&found, &CONTAINER, first);
        let saved = guard(None, HOOKS, &CONTAINER, false, &found, &set);
        let saved = saved.unwrap().settled();
        let set = wants(opened, &TEAMMATE, next);
        let failed = guard(Some(&saved), HOOKS, &TEAMMATE, false, opened, &set);
        let both = [reach(&CONTAINER), reach(&TEAMMATE)];
        let last = release(
            &failed.unwrap(),
            (&less, true),
            &CONTAINER,
            &gone(&both),
            false,
        );
        let last = last.unwrap();
        let left = last.list.unwrap_or_else(|| less.clone());
        let named = left.windows(OTHER.len()).any(|bytes| bytes == OTHER);
        assert!(!named, "{first:?} {next:?} lets it in again");
        assert_eq!(last.protected, None, "{first:?} {next:?}");
    }
}

/// An entry of an agent that is being released may be gone at any time; one more of them is not the
/// helper's.
#[test]
fn an_entry_that_is_going_may_be_gone_and_none_may_be_new() {
    let (saved, set) = guarded_beside_two_entries();
    let saved = saved.settled();
    let leaving = [reach(&CONTAINER)];
    let changed = |list: &[u8], leaving: &[Reach<'_>]| {
        let again = super::guard(
            Some(&saved),
            HOOKS,
            &TEAMMATE,
            true,
            list,
            list,
            &gone(leaving),
        );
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

const TOO_LONG: &str = "a guarded path's access list is too long to keep";
const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 98, 0, 0, 0, 1, 0, 0, 0];

/// Allows that differ: each for a packaged program of its own, or for the owner with rights of its own.
fn allows(count: u32, packages: bool) -> Vec<Vec<u8>> {
    let one = |number: u32| {
        let mut sid = OTHER;
        sid[16..].copy_from_slice(&(number + 2).to_le_bytes());
        match packages {
            true => ace(0, 3, MODIFY, &sid),
            false => ace(0, 3, number + 1, &OWNER),
        }
    };
    (0..count).map(one).collect()
}

const fn found(list: &[u8], cut: bool) -> Found<'_> {
    Found {
        list,
        cut,
        folder: true,
    }
}

/// [`CONTAINER`] starts with a role that guards a path, or is the last one that is released from it. Output: the
/// snapshot then and the entries the path has, or the refusal, which changes neither.
fn start(
    access: Access,
    (list, cut): (&[u8], bool),
    saved: Option<&Snapshot>,
) -> Result<(Snapshot, Vec<u8>), &'static str> {
    let role = Role {
        sid: &CONTAINER,
        access,
    };
    let edit = cutting(role, (HOOKS, found(list, cut)), saved, &Gone::default())?;
    let noted = edit.noted.expect("a guard keeps a snapshot").settled();
    Ok((noted, left(edit.wanted, list)))
}

fn end(saved: &Snapshot, list: &[u8]) -> Result<(Snapshot, Vec<u8>), &'static str> {
    let alone = Standing::default();
    let at = found(list, true);
    let (edit, _) = withdrawing(&CONTAINER, at, Some(saved), &GONE_CONTAINER, alone)?;
    Ok((
        edit.noted.unwrap_or_else(|| saved.clone()),
        left(edit.wanted, list),
    ))
}

fn left(wanted: Option<Wanted>, before: &[u8]) -> Vec<u8> {
    match wanted {
        None => before.to_vec(),
        Some(Wanted::Same(list) | Wanted::Cut(list) | Wanted::Own(list)) => list,
    }
}

/// The owner takes a packaged program off a guarded path and lets so many others in that the record cannot keep
/// what the path had with them. Nobody starts or ends there beside another guard then, and nothing is written. The
/// last release leaves the path as the owner made it: the one that was taken off stays off, and the others keep all
/// their rights.
#[test]
fn what_the_owner_changed_is_never_forgotten_for_a_list_too_long_to_keep() {
    let other = ace(0, 3, MODIFY, &OTHER);
    let before = acl(&[allows(230, false), vec![other.clone()]].concat());
    for access in [Access::ReadOnly, Access::Hidden] {
        let (saved, set) = start(access, (&before, true), None).unwrap();
        let guard = written(&set).unwrap();
        let guard = guard.into_iter().filter(|entry| entry[8..] == CONTAINER);
        let owners = allows(180, true);
        let changed = acl(&owners.iter().cloned().chain(guard).collect::<Vec<_>>());
        assert!(before.len().max(changed.len()) < LIST_BYTES_MAX);

        let again = start(access, (&changed, true), Some(&saved));
        let refused = again.as_ref().err().copied();
        let (saved, list) = again.unwrap_or((saved, changed.clone()));
        let (_, last) = end(&saved, &list).unwrap();
        let last = written(&last).unwrap();
        assert!(!last.contains(&other), "{access:?}: it was taken off");
        assert!(last == owners, "{access:?}: the others have fewer rights");
        assert_eq!(refused, Some(TOO_LONG), "{access:?}");
        let beside = release(&saved, (&changed, true), &CONTAINER, &GONE_CONTAINER, true);
        assert_eq!(beside.map(|_| ()), Err(TOO_LONG), "{access:?}");
    }
}

/// The owner makes the list of a guarded path too long to keep. The last release keeps nothing for the path and ends
/// all the same: whom the guard had taken off is let in again, and whom the owner took off is not.
#[test]
fn a_last_release_ends_on_a_list_too_long_to_keep() {
    let other = ace(0, 3, MODIFY, &OTHER);
    let own = [ace(0, 3, FULL, &OWNER), other.clone()];
    for (access, shown) in [(Access::Hidden, false), (Access::ReadOnly, true)] {
        let (saved, set) = start(access, (&acl(&own), true), None).unwrap();
        for takes_off in [false, true] {
            let mut grown = [allows(420, false), written(&set).unwrap()].concat();
            grown.retain(|entry| !takes_off || entry[8..] != OTHER);
            let grown = acl(&grown);
            assert!(grown.len() > LIST_BYTES_MAX);
            let last = written(&end(&saved, &grown).unwrap().1).unwrap();
            assert_eq!(
                last.contains(&other),
                !(shown && takes_off),
                "{access:?} {takes_off}"
            );
            assert!(!last.iter().any(|entry| entry[8..] == CONTAINER));
        }
    }
}
