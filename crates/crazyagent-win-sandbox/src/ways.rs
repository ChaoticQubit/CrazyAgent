use crate::dacl::{
    ACL_HEADER_BYTES, ADMINISTRATORS, ALL_APPLICATION_PACKAGES, CREATOR_OWNER, DRIVE_ROOT_RIGHTS,
    OWNER_RIGHTS, SYSTEM, TRUSTED_INSTALLER, entries, holds_allow, list_from, package, spans,
    specific, with_allow, without_allow,
};
use crate::plan::READ_EXECUTE;

/// The rights a container needs on a folder it only passes through: seeing that the folder is
/// there and its dates, and waiting on it. No names in it, no contents, no change.
pub const WAY_RIGHTS: u32 = DRIVE_ROOT_RIGHTS;

const APP_CONTAINER: u32 = 2;
const WELL_KNOWN_PARTS: u8 = 2;
const APPLIES_BELOW_ONLY: u8 = 0x08;
const WRITE_DAC: u32 = 0x0004_0000;
/// The type of an entry that allows under a condition. Its SID is where a plain one has it.
const CONDITIONAL_ALLOW: u8 = 9;
/// The types of the entries that allow and that [`spans`] does not read: compound, object, conditional and
/// conditional object ones.
const UNREAD_ALLOWS: [u8; 4] = [4, 5, CONDITIONAL_ALLOW, 11];
/// The bytes of a SID that say whether it is for a package or a capability.
const SID_KIND_BYTES: usize = 12;

/// Whether an agent may change a file, folder or link, or, in a folder, make, delete and rename what lies in
/// it, by any entry for a packaged program or a capability. An entry that allows under a condition counts as if
/// the condition held, and one that allows in another form as if it were for an agent. A list that is missing or
/// broken lets it. Input: the list, none when it has none.
pub fn open_to_agents(list: Option<&[u8]>) -> bool {
    let Some((list, Ok(found))) = list.map(|list| (list, spans(list))) else {
        return true;
    };
    let more = |flags: u8, mask: u32| {
        flags & APPLIES_BELOW_ONLY == 0 && specific(mask) & !READ_EXECUTE != 0
    };
    found.iter().any(|span| match span.entry {
        Some(entry) => entry.allows && package(entry.sid) && more(entry.flags, entry.mask),
        None => {
            let entry = &list[span.range.clone()];
            let (kind, flags) = (entry[0], entry[1]);
            let Some((mask, sid)) = entry[4..].split_first_chunk() else {
                return UNREAD_ALLOWS.contains(&kind);
            };
            let others = kind == CONDITIONAL_ALLOW && sid.len() >= SID_KIND_BYTES && !package(sid);
            UNREAD_ALLOWS.contains(&kind) && !others && more(flags, u32::from_le_bytes(*mask))
        }
    })
}

/// Whether every packaged program passes a folder already, so no container needs an entry of its own
/// there. Input: the folder's list.
pub fn everyones(list: &[u8]) -> bool {
    holds_allow(list, &ALL_APPLICATION_PACKAGES, WAY_RIGHTS)
}

/// The list with the one entry that lets a container pass through a folder, on the folder itself
/// and inherited by nothing. Inputs: the folder's list and the container's SID. Output: the new
/// list, none when every packaged program or this container passes already, or why the list
/// cannot be read or take the entry.
pub fn opened(list: &[u8], container: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    assert!(one_container(container), "a way is for one container");
    if everyones(list) {
        return Ok(None);
    }
    with_allow(list, container, WAY_RIGHTS)
}

/// The list without the entry [`opened`] adds and nothing else changed. Inputs: the folder's list
/// and the container's SID. Output: the new list, none when it holds no such entry, or why it
/// cannot be read.
pub fn closed(list: &[u8], container: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    assert!(one_container(container), "a way is for one container");
    without_allow(list, container, WAY_RIGHTS)
}

/// Splits a list into what its owner and the grants put there and the entries [`opened`] added for
/// any container. Input: the list. Output: the list without those entries and without unused room
/// at its end, and those entries, both in their order, or why the list is malformed.
pub fn split(list: &[u8]) -> Result<(Vec<u8>, Vec<Vec<u8>>), &'static str> {
    let mut kept = Vec::new();
    let mut ways = Vec::new();
    for span in spans(list)? {
        let bytes = list[span.range.clone()].to_vec();
        let way = span.entry.is_some_and(|entry| {
            entry.allows && entry.flags == 0 && entry.mask == WAY_RIGHTS && one_container(entry.sid)
        });
        if way {
            ways.push(bytes);
        } else {
            kept.push(bytes);
        }
    }
    let bare = list_from(&list[..ACL_HEADER_BYTES], &kept)?;
    assert!(bare.len() <= list.len());
    Ok((bare, ways))
}

/// A list of explicit entries with the entries [`split`] took from another one after them. Inputs:
/// the list, which holds no inherited entry, and the entries. Output: the new list, or the reason
/// it is malformed or too long.
pub fn joined(explicit: &[u8], ways: &[Vec<u8>]) -> Result<Vec<u8>, &'static str> {
    let mut all: Vec<Vec<u8>> = spans(explicit)?
        .into_iter()
        .map(|span| explicit[span.range].to_vec())
        .collect();
    all.extend_from_slice(ways);
    list_from(&explicit[..ACL_HEADER_BYTES], &all)
}

/// Whether only Windows and the computer's administrators may change a folder's list, which makes
/// it no folder of the user, also when the user happens to run as an administrator. Inputs: the
/// folder's owner and list. Output: the answer, or why the list is malformed.
pub fn left_to_administrators(owner: &[u8], list: &[u8]) -> Result<bool, &'static str> {
    let system = [
        &SYSTEM[..],
        &ADMINISTRATORS[..],
        &TRUSTED_INSTALLER[..],
        &CREATOR_OWNER[..],
        &OWNER_RIGHTS[..],
    ];
    let another = entries(list)?.iter().any(|entry| {
        entry.allows
            && entry.flags & APPLIES_BELOW_ONLY == 0
            && specific(entry.mask) & WRITE_DAC != 0
            && !system.contains(&entry.sid)
    });
    Ok(system.contains(&owner) && !another)
}

/// Whether a SID names one app container, not a group of them such as ALL APPLICATION PACKAGES
/// and not a capability.
pub(crate) fn one_container(sid: &[u8]) -> bool {
    package(sid) && sid[1] > WELL_KNOWN_PARTS && sid[8..12] == APP_CONTAINER.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::allowing;

    const AGENT: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const TEAMMATE: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
    const USER: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 0, 0, 0];
    const FULL: u32 = 0x001F_01FF;
    const READ: u32 = 0x0012_00A9;
    const INHERITED: u8 = 0x13;

    /// One list from several, each entry as it was.
    fn list(parts: &[(&[u8], u8, u32)]) -> Vec<u8> {
        let aces: Vec<Vec<u8>> = parts
            .iter()
            .map(|(sid, flags, mask)| allowing(&[sid], *flags, *mask)[ACL_HEADER_BYTES..].to_vec())
            .collect();
        list_from(&[2, 0, 0, 0, 0, 0, 0, 0], &aces).unwrap()
    }

    fn folder() -> Vec<u8> {
        list(&[
            (&USER, 0, READ),
            (&SYSTEM, INHERITED, FULL),
            (&USER, INHERITED, FULL),
        ])
    }

    #[test]
    fn a_way_is_one_entry_on_the_folder_itself_and_closing_it_gives_the_list_back() {
        let open = opened(&folder(), &AGENT).unwrap().unwrap();
        let found = entries(&open).unwrap();
        assert_eq!(found.len(), 4);
        let way = found[1];
        assert_eq!(
            (way.allows, way.flags, way.mask, way.sid),
            (true, 0, 0x0010_0080, &AGENT[..])
        );
        assert_eq!(opened(&open, &AGENT), Ok(None), "a second start");
        let both = opened(&open, &TEAMMATE).unwrap().unwrap();
        let left = closed(&both, &AGENT).unwrap().unwrap();
        assert_eq!(left, opened(&folder(), &TEAMMATE).unwrap().unwrap());
        assert_eq!(closed(&left, &TEAMMATE).unwrap().unwrap(), folder());
        assert_eq!(closed(&folder(), &AGENT), Ok(None));
    }

    #[test]
    fn a_folder_every_packaged_program_passes_needs_no_entry() {
        let programs = list(&[(&ALL_APPLICATION_PACKAGES, 0, READ)]);
        assert_eq!(opened(&programs, &AGENT), Ok(None));
        assert!(everyones(&programs));
        let ours = opened(&folder(), &AGENT).unwrap().unwrap();
        assert!(!everyones(&ours), "one container's way is to be closed");
        let below = list(&[(&ALL_APPLICATION_PACKAGES, 0x0B, READ)]);
        assert!(opened(&below, &AGENT).unwrap().is_some());
    }

    #[test]
    fn only_entries_like_ours_are_split_off_and_they_come_back_at_the_end() {
        let lookalikes = [
            (&AGENT[..], 0x03, WAY_RIGHTS),
            (&AGENT[..], 0, READ),
            (&USER[..], 0, WAY_RIGHTS),
            (&ALL_APPLICATION_PACKAGES[..], 0, WAY_RIGHTS),
            (&crate::places::CAPABILITY[..], 0, WAY_RIGHTS),
        ];
        let plain = list(&lookalikes);
        assert_eq!(split(&plain), Ok((plain.clone(), Vec::new())));
        let mut open = with_allow(&plain, &TEAMMATE, WAY_RIGHTS).unwrap().unwrap();
        let (bare, ways) = split(&open).unwrap();
        assert_eq!((bare.clone(), ways.len()), (plain, 1));
        assert_eq!(joined(&bare, &ways), Ok(open.clone()));
        open[10] = 0xFF;
        assert!(split(&open).is_err());
        assert!(joined(&open, &ways).is_err());
    }

    #[test]
    fn a_folder_only_administrators_may_change_is_not_the_users_own() {
        let system = list(&[
            (&SYSTEM, 0, FULL),
            (&ADMINISTRATORS, 0, FULL),
            (&CREATOR_OWNER, 0x0B, FULL),
            (&USER, 0, READ),
        ]);
        for owner in [&SYSTEM[..], &ADMINISTRATORS, &TRUSTED_INSTALLER] {
            assert_eq!(left_to_administrators(owner, &system), Ok(true));
            assert_eq!(left_to_administrators(owner, &folder()), Ok(false));
        }
        assert_eq!(left_to_administrators(&USER, &system), Ok(false));
        let below = list(&[(&USER, 0x0B, FULL)]);
        assert_eq!(left_to_administrators(&SYSTEM, &below), Ok(true));
        assert!(left_to_administrators(&SYSTEM, &[0; 4]).is_err());
    }

    /// A link counts as an agent's own where one may make it, and not in folders agents only read or pass.
    #[test]
    fn what_an_agent_may_change_is_told_from_what_it_reads() {
        const MODIFY: u32 = 0x0013_01bf;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const INTERNET: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 1, 0, 0, 0];
        for (sid, flags, mask, open) in [
            (&USER[..], 0x03, FULL, false),
            (&AGENT[..], 0x03, READ, false),
            (&AGENT[..], 0, WAY_RIGHTS, false),
            (&ALL_APPLICATION_PACKAGES[..], INHERITED, READ, false),
            (&AGENT[..], 0x0b, MODIFY, false),
            (&AGENT[..], INHERITED, MODIFY, true),
            (&AGENT[..], 0, 0x2, true),
            (&ALL_APPLICATION_PACKAGES[..], 0, GENERIC_WRITE, true),
            (&INTERNET[..], 0, MODIFY, true),
        ] {
            let list = list(&[(&USER, 0, FULL), (sid, flags, mask)]);
            assert_eq!(open_to_agents(Some(&list)), open, "{sid:?} {mask:x}");
        }
        assert!(open_to_agents(None));
        assert!(open_to_agents(Some(&folder()[..9])));
    }

    /// An entry that allows under a condition, or in another form that is not read here, counts as if it held.
    #[test]
    fn an_entry_that_may_let_an_agent_change_something_counts() {
        const CONDITION: [u8; 8] = *b"artx\xfb\0\0\0";
        let with = |entry: Vec<u8>| list_from(&[2, 0, 0, 0, 0, 0, 0, 0], &[entry]).unwrap();
        for (kind, sid, flags, mask, open) in [
            (9, &AGENT[..], 0, FULL, true),
            (9, &AGENT[..], INHERITED, 0x2, true),
            (9, &ALL_APPLICATION_PACKAGES[..], 0, 0x1000_0000, true),
            (9, &crate::places::CAPABILITY[..], 0, FULL, true),
            (9, &AGENT[..], 0, READ, false),
            (9, &AGENT[..], 0x0b, FULL, false),
            (9, &USER[..], 0, FULL, false),
            (4, &AGENT[..], 0, FULL, true),
            (5, &AGENT[..], 0, FULL, true),
            (11, &AGENT[..], 0, FULL, true),
            (11, &AGENT[..], 0, READ, false),
            (6, &AGENT[..], 0, FULL, false),
            (10, &AGENT[..], 0, FULL, false),
            (0x12, &AGENT[..], 0, FULL, false),
        ] {
            let mut entry = allowing(&[sid], flags, mask)[ACL_HEADER_BYTES..].to_vec();
            entry.extend(CONDITION);
            entry[0] = kind;
            entry[2] = u8::try_from(entry.len()).unwrap();
            let list = with(entry);
            assert_eq!(
                open_to_agents(Some(&list)),
                open,
                "an entry of type {kind} for {sid:?} with {mask:x}"
            );
        }
        for (kind, open) in [(9, true), (11, true), (10, false)] {
            assert_eq!(open_to_agents(Some(&with(vec![kind, 0, 4, 0]))), open);
        }
    }
}
