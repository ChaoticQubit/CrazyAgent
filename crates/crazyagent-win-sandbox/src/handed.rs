//! What a folder hands on to what lies in it: for one agent's container alone, or all of it.
use crate::dacl::{
    ACL_HEADER_BYTES, CREATOR_OWNER, INHERITED, Span, entries, list_from, package, reaches, spans,
    specific,
};

/// The flag of an entry that counts for what lies below alone, and the two that pass an entry on.
const INHERIT_ONLY: u8 = 0x08;
const PASSES_ON: u8 = 0x03;
/// The SID `S-1-3-1` (CREATOR GROUP) as bytes, which an inherited entry turns into the group of whoever
/// creates the child.
const CREATOR_GROUP: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 3, 1, 0, 0, 0];

/// The list of a file or folder once it has from the folder it is in what that one passes on to a
/// container, and nothing else of the container's that was inherited. Every other entry stays byte
/// for byte and in order, also the container's own ones that were not inherited. Where the two lists
/// inherit the same from everybody else, the entries stand where Windows puts them, else before the
/// other inherited ones. Inputs: the list now, the list the folder passes on to a new file or folder
/// there, and the container's SID. Output: the new list, none when it holds just that, or why a list
/// is malformed or too long.
pub fn handed(list: &[u8], passed: &[u8], sid: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    assert!(package(sid), "a container SID is a package SID");
    let (held, given) = (split(list, sid)?, split(passed, sid)?);
    if held.own == given.own {
        return Ok(None);
    }
    let inherited = if held.others == given.others {
        given.inherited
    } else {
        [given.own, held.others].concat()
    };
    let all = [held.explicit, inherited].concat();
    let handed = list_from(&list[..ACL_HEADER_BYTES], &all)?;
    assert_eq!(split(&handed, sid)?.own, split(passed, sid)?.own);
    Ok(Some(handed))
}

/// The list of a file or folder once everything it has from the folder it is in is what that one passes
/// on now, as Windows leaves it after a change above; its own entries stay byte for byte. A list that is
/// not `marked` holds what it inherited as entries of its own, which cannot be told from others: there
/// only the packages' inherited entries follow the folder, in the order of [`handed`], and none comes
/// beside an equal one of the list's own. Inputs: the list now, of something that takes from the folder it
/// is in, the list that one passes on to a new file or folder there, and whether the list says which of its
/// entries were inherited. Output: the new list, none when it stays as it is, or why a list is malformed or
/// too long.
pub fn renewed(list: &[u8], passed: &[u8], marked: bool) -> Result<Option<Vec<u8>>, &'static str> {
    let (held, given) = (flagged(list)?, flagged(passed)?);
    let inherited = if marked {
        given.inherited
    } else {
        let of_package = |entry: &Vec<u8>| sid_of(entry).is_some_and(package);
        let others = |entries: &[Vec<u8>]| -> Vec<Vec<u8>> {
            let others = entries.iter().filter(|entry| !of_package(entry));
            others.cloned().collect()
        };
        let (kept, passes) = (others(&held.inherited), others(&given.inherited));
        let mut inherited = given.inherited;
        inherited.retain(|entry| !copied(&held.explicit, entry));
        if kept != others(&inherited) || passes != others(&inherited) {
            inherited.retain(of_package);
            inherited.extend(kept);
        }
        inherited
    };
    let all = [held.explicit, inherited].concat();
    let renewed = list_from(&list[..ACL_HEADER_BYTES], &all)?;
    let size = usize::from(u16::from_le_bytes([list[2], list[3]]));
    Ok((renewed != list[..size]).then_some(renewed))
}

/// The list a guarded path gets back when it takes from the folder above again. A list that holds all
/// that folder passes on as entries of its own already is one that never said what it inherited: it comes
/// back as it was. Inputs: the entries of its own and the list the folder passes on. Output: the list and
/// whether it says which of its entries were inherited, or why a list is malformed or too long.
pub fn uncut(own: &[u8], passed: &[u8]) -> Result<(Vec<u8>, bool), &'static str> {
    let (own_entries, given) = (flagged(own)?.explicit, flagged(passed)?.inherited);
    if !given.is_empty() && given.iter().all(|entry| copied(&own_entries, entry)) {
        return Ok((list_from(&own[..ACL_HEADER_BYTES], &own_entries)?, false));
    }
    let all = [own_entries, given].concat();
    Ok((list_from(&own[..ACL_HEADER_BYTES], &all)?, true))
}

/// Whether a list lets a container do more than another one does, on the file or folder itself or on what
/// will lie in it, through an entry for itself, for every packaged program or for a capability. Inputs: the
/// list, the other one, the container's SID and whether, of entries that are not for the container alone, only
/// those the list inherited count. Output: the answer, or why a list is malformed.
pub fn beyond(
    list: &[u8],
    other: &[u8],
    sid: &[u8],
    inherited: bool,
) -> Result<bool, &'static str> {
    let rights = |list: &[u8], place: &dyn Fn(u8) -> bool, all: bool| {
        let found = entries(list)?;
        let reaching = found.iter().filter(|entry| {
            let counts = all || entry.flags & INHERITED != 0 || entry.sid == sid;
            entry.allows && counts && place(entry.flags) && reaches(entry.sid, sid)
        });
        Ok::<_, &'static str>(reaching.fold(0, |rights, entry| rights | specific(entry.mask)))
    };
    let (here, below) = (
        |flags: u8| flags & INHERIT_ONLY == 0,
        |flags: u8| flags & PASSES_ON != 0,
    );
    for place in [&here as &dyn Fn(u8) -> bool, &below] {
        if rights(list, place, !inherited)? & !rights(other, place, true)? != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The list of a file or folder below a path whose list a start or a release changed, once it follows the
/// folder it is in. One that takes nothing from above stays. Inputs: the list now, whether it takes nothing
/// from above and whether it says what it inherited, the list the folder passes on, the container's SID and
/// whether what everybody has follows ([`renewed`]) or what the container has alone ([`handed`]). Output: the
/// new list, none when it stays, or why a list is malformed or too long.
pub fn follows(
    list: &[u8],
    (cut, marked): (bool, bool),
    passed: &[u8],
    sid: &[u8],
    whole: bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    match (cut, whole) {
        (true, _) => Ok(None),
        (false, true) => renewed(list, passed, marked),
        (false, false) => handed(list, passed, sid),
    }
}

/// Whether a folder passes an entry on that depends on who owns what lies in it. Input: its list.
pub fn for_creators(list: &[u8]) -> Result<bool, &'static str> {
    let creators = [&CREATOR_OWNER[..], &CREATOR_GROUP[..]];
    Ok(entries(list)?
        .iter()
        .any(|entry| creators.contains(&entry.sid)))
}

/// The entries of a list that were not inherited and those that were.
struct Flagged {
    explicit: Vec<Vec<u8>>,
    inherited: Vec<Vec<u8>>,
}

fn flagged(list: &[u8]) -> Result<Flagged, &'static str> {
    let bytes = |span: Span<'_>| list[span.range].to_vec();
    let all = spans(list)?.into_iter().map(bytes);
    let (inherited, explicit) = all.partition(|entry| entry[1] & INHERITED != 0);
    Ok(Flagged {
        explicit,
        inherited,
    })
}

/// Whether some entries hold one that differs from an inherited one only in that it was not.
fn copied(own: &[Vec<u8>], inherited: &[u8]) -> bool {
    assert_ne!(inherited[1] & INHERITED, 0);
    own.iter().any(|entry| {
        entry[1] == inherited[1] & !INHERITED
            && entry[0] == inherited[0]
            && entry[2..] == inherited[2..]
    })
}

/// The SID of an allow or deny entry.
fn sid_of(entry: &[u8]) -> Option<&[u8]> {
    const SID_AT: usize = 8;
    (entry[0] <= 1).then(|| &entry[SID_AT..])
}

/// A list in parts: what it did not inherit, all it inherited, and the same told apart into one
/// container's entries and everybody else's.
struct Parts {
    explicit: Vec<Vec<u8>>,
    inherited: Vec<Vec<u8>>,
    own: Vec<Vec<u8>>,
    others: Vec<Vec<u8>>,
}

fn split(list: &[u8], sid: &[u8]) -> Result<Parts, &'static str> {
    let spans = spans(list)?;
    let bytes = |span: &Span<'_>| list[span.range.clone()].to_vec();
    let of_sid = |span: &&Span<'_>| span.entry.is_some_and(|entry| entry.sid == sid);
    let (inherited, explicit): (Vec<_>, Vec<_>) = spans
        .iter()
        .partition(|span| list[span.range.start + 1] & INHERITED != 0);
    let (own, others): (Vec<_>, Vec<_>) = inherited.iter().copied().partition(of_sid);
    Ok(Parts {
        explicit: explicit.into_iter().map(bytes).collect(),
        inherited: inherited.into_iter().map(bytes).collect(),
        own: own.into_iter().map(bytes).collect(),
        others: others.into_iter().map(bytes).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::SYSTEM;

    const CONTAINER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 9, 0, 0, 0];
    const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
    const READ: u32 = 0x0012_00a9;
    const MODIFY: u32 = 0x0013_01bf;
    const FULL: u32 = 0x001f_01ff;

    fn entry(flags: u8, mask: u32, sid: &[u8]) -> Vec<u8> {
        let length = u16::try_from(8 + sid.len()).unwrap().to_le_bytes();
        [
            &[0, flags, length[0], length[1]],
            &mask.to_le_bytes()[..],
            sid,
        ]
        .concat()
    }

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        list_from(&[2, 0, 8, 0, 0, 0, 0, 0], entries).unwrap()
    }

    /// The container's entry comes where a new file of the folder has it, between those of others.
    #[test]
    fn a_file_gets_the_entry_where_windows_puts_it() {
        let before = [entry(0x10, FULL, &OWNER), entry(0x10, FULL, &SYSTEM)];
        let own = entry(0x10, MODIFY, &CONTAINER);
        let [first, last] = before.clone();
        let passed = list(&[first, own, last]);
        let after = handed(&list(&before), &passed, &CONTAINER).unwrap();
        assert_eq!(after.as_ref(), Some(&passed));
        assert_eq!(handed(&passed, &passed, &CONTAINER), Ok(None));
    }

    /// What others have on the file, inherited or not, is not the folder's: it all stays, and so does
    /// the container's own entry there, while a stale inherited one goes.
    #[test]
    fn only_what_the_container_inherited_changes() {
        let kept = [
            entry(0, FULL, &OWNER),
            entry(3, MODIFY, &CONTAINER),
            entry(0x13, READ, &OTHER),
            vec![0x2a, 0x10, 4, 0],
        ];
        let [owner, root, other, unknown] = kept.clone();
        let stale = entry(0x13, MODIFY, &CONTAINER);
        let held = list(&[
            owner.clone(),
            root.clone(),
            other.clone(),
            stale,
            unknown.clone(),
        ]);
        let own = entry(0x13, READ, &CONTAINER);
        let passed = list(&[own.clone(), entry(0x13, FULL, &SYSTEM)]);
        let after = handed(&held, &passed, &CONTAINER).unwrap().unwrap();
        assert_eq!(after, list(&[owner, root, own, other, unknown]));

        let nothing = list(&[entry(0x13, FULL, &SYSTEM)]);
        let taken = handed(&after, &nothing, &CONTAINER).unwrap();
        assert_eq!(taken, Some(list(&kept)));
    }

    /// Two agents that hand on to one file in either order leave the entries of both.
    #[test]
    fn two_agents_keep_each_others_entries() {
        let of = |sids: &[&[u8]]| {
            let owner = entry(0x10, FULL, &OWNER);
            let agents = sids.iter().map(|sid| entry(0x10, READ, sid));
            list(&agents.chain([owner]).collect::<Vec<_>>())
        };
        let both = of(&[&CONTAINER, &OTHER]);
        for [one, two] in [[CONTAINER, OTHER], [OTHER, CONTAINER]] {
            let first = handed(&of(&[]), &both, &one).unwrap().unwrap();
            let second = handed(&first, &both, &two).unwrap().unwrap();
            assert_eq!(second.len(), both.len());
            for sid in [one, two] {
                assert_eq!(handed(&second, &both, &sid), Ok(None));
            }
        }
    }

    #[test]
    fn a_broken_list_is_told() {
        let whole = list(&[entry(0x10, FULL, &OWNER)]);
        assert!(handed(&whole[..9], &whole, &CONTAINER).is_err());
        assert!(handed(&whole, &whole[..9], &CONTAINER).is_err());
    }

    /// Everything inherited follows the folder, others' entries too, and the file's own ones stay.
    #[test]
    fn a_marked_list_takes_all_that_its_folder_passes_on_now() {
        let own = [entry(0, FULL, &OWNER), entry(0, READ, &CONTAINER)];
        let held = list(
            &[
                &own[..],
                &[entry(0x10, MODIFY, &OTHER), entry(0x10, MODIFY, &CONTAINER)],
            ]
            .concat(),
        );
        let passed = [entry(0x10, READ, &OTHER), entry(0x10, FULL, &SYSTEM)];
        let wanted = list(&[&own[..], &passed].concat());
        let after = renewed(&held, &list(&passed), true).unwrap();
        assert_eq!(after, Some(wanted.clone()));
        assert_eq!(renewed(&wanted, &list(&passed), true), Ok(None));
        let bare = renewed(&wanted, &list(&[]), true).unwrap();
        assert_eq!(bare, Some(list(&own)), "a folder that passes nothing on");
    }

    /// A list that does not say what it inherited keeps every entry of its own; the packages' inherited
    /// ones follow the folder, none beside its equal, and leave it as it was once the folder passes none.
    #[test]
    fn an_unmarked_list_follows_its_folder_for_packages_alone() {
        let own = [entry(0, FULL, &OWNER), entry(0, READ, &OTHER)];
        let plain = list(&own);
        let passed = [
            entry(0x10, FULL, &OWNER),
            entry(0x10, READ, &OTHER),
            entry(0x10, MODIFY, &CONTAINER),
        ];
        let given = renewed(&plain, &list(&passed), false).unwrap().unwrap();
        assert_eq!(given, list(&[&own[..], &passed[2..]].concat()));
        assert_eq!(renewed(&given, &list(&passed), false), Ok(None));
        let back = renewed(&given, &list(&passed[..2]), false).unwrap();
        assert_eq!(back, Some(plain));
    }

    /// A deny entry somebody else's folder passed on stays where it was against the packages' ones.
    #[test]
    fn an_unmarked_list_keeps_the_order_its_folder_gives() {
        let mut deny = entry(0x10, MODIFY, &OTHER);
        deny[0] = 1;
        let deny_user = {
            let mut deny = entry(0x10, MODIFY, &OWNER);
            deny[0] = 1;
            deny
        };
        let passed = list(&[
            deny_user.clone(),
            deny.clone(),
            entry(0x10, READ, &CONTAINER),
        ]);
        let held = list(&[
            entry(0, FULL, &OWNER),
            deny_user.clone(),
            entry(0x10, READ, &OTHER),
        ]);
        let after = renewed(&held, &passed, false).unwrap();
        let wanted = [
            entry(0, FULL, &OWNER),
            deny_user,
            deny,
            entry(0x10, READ, &CONTAINER),
        ];
        assert_eq!(after, Some(list(&wanted)));
    }

    #[test]
    fn a_guarded_path_gets_back_what_it_had_beside_what_its_folder_passes_on() {
        let inherited = [entry(0x10, FULL, &OWNER), entry(0x10, FULL, &SYSTEM)];
        let passed = list(&inherited);
        let own = [entry(0, READ, &SYSTEM)];
        let marked = list(&[&own[..], &inherited].concat());
        assert_eq!(uncut(&list(&own), &passed), Ok((marked, true)));
        assert_eq!(uncut(&list(&[]), &passed), Ok((passed.clone(), true)));
        let copies = [
            entry(0, FULL, &SYSTEM),
            entry(0, FULL, &OWNER),
            own[0].clone(),
        ];
        assert_eq!(
            uncut(&list(&copies), &passed),
            Ok((list(&copies), false)),
            "a list that never said what it inherited"
        );
        assert_eq!(
            uncut(&list(&copies[..1]), &passed),
            Ok((list(&[&copies[..1], &inherited].concat()), true))
        );
    }

    /// What lets a container do more is told whoever the entry is for that reaches it, and another
    /// container's entry, a deny and the owner's are not.
    #[test]
    fn more_access_than_another_list_gives_is_told() {
        let everyone = crate::dacl::ALL_APPLICATION_PACKAGES;
        let reads = list(&[entry(0x10, READ, &CONTAINER)]);
        for (held, inherited, more) in [
            (vec![entry(0x10, READ, &CONTAINER)], true, false),
            (vec![entry(0x10, MODIFY, &CONTAINER)], true, true),
            (vec![entry(0x10, MODIFY, &everyone)], true, true),
            (vec![entry(0, MODIFY, &everyone)], true, false),
            (vec![entry(0, MODIFY, &everyone)], false, true),
            (vec![entry(0, MODIFY, &CONTAINER)], true, true),
            (vec![entry(0, READ, &CONTAINER)], true, false),
            (vec![entry(0x10, MODIFY, &OTHER)], false, false),
            (vec![entry(0x10, FULL, &OWNER)], false, false),
        ] {
            let told = beyond(&list(&held), &reads, &CONTAINER, inherited);
            assert_eq!(told, Ok(more), "{held:?} {inherited}");
        }
        assert_eq!(beyond(&reads, &list(&[]), &CONTAINER, true), Ok(true));
        let below = list(&[
            entry(0x10, READ, &CONTAINER),
            entry(0x1b, MODIFY, &CONTAINER),
        ]);
        let both = list(&[entry(0x13, MODIFY, &CONTAINER)]);
        assert_eq!(
            beyond(&both, &below, &CONTAINER, true),
            Ok(true),
            "what counts below alone gives nothing on the folder itself"
        );
        assert_eq!(beyond(&below, &both, &CONTAINER, true), Ok(false));
    }

    #[test]
    fn a_folder_that_passes_entries_on_to_whoever_creates_is_known() {
        let of = |sid: &[u8]| for_creators(&list(&[entry(0x0b, FULL, sid)]));
        assert_eq!(of(&CREATOR_OWNER), Ok(true));
        assert_eq!(of(&CREATOR_GROUP), Ok(true));
        assert_eq!(of(&OWNER), Ok(false));
    }
}
