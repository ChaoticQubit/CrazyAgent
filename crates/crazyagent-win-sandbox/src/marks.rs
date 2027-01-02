//! The entry by which an access list says that a guard wrote it.
//!
//! It is an entry that denies `WRITE_OWNER`, and nothing else, to the container of an agent that guards the path: type
//! 1, flags 0, so that nothing inherits it, the rights `0x00080000`, and the SID of that one container. It stands at
//! the head of the list, and there is one for each container that guards the path. It gives nobody anything. It takes
//! nothing either, also where Windows counts a deny for a container: no role gives an agent that right
//! ([`crate::plan::Access::rights`]), and no open to read, write, run, list or wait asks for it.
//!
//! It proves nothing alone, since whoever may write a list can copy it and a folder that is moved keeps its list. The
//! record of guarded paths says whether a list with it is a guard's ([`crate::snapshot`]). So nothing but what reads
//! that record takes it off a list again.
use crate::dacl::{self, ACL_HEADER_BYTES, ace_bytes, list_from, spans};
use crate::plan::{Access, MODIFY};
use crate::ways::one_container;

/// The right the entry denies: `WRITE_OWNER`, by which a program makes another account the owner.
pub const RIGHTS: u32 = 0x0008_0000;
const _: () = assert!(RIGHTS & MODIFY == 0, "no role gives what the entry denies");
const DENIED: u8 = 1;
const SID_AT: usize = 8;

/// The entry of one container. Input: its SID. Output: the entry's bytes.
pub fn of(sid: &[u8]) -> Vec<u8> {
    assert!(one_container(sid), "a guard is one container's");
    ace_bytes(DENIED, 0, RIGHTS, sid)
}

/// Whether an entry is one of these, whoever put it there. Input: the whole entry.
pub fn is(entry: &[u8]) -> bool {
    entry.len() > SID_AT && one_container(&entry[SID_AT..]) && entry == of(&entry[SID_AT..])
}

/// Splits a list into these entries and all others. Input: the list. Output: the list without them, its other entries
/// byte for byte and in order, and each of them once, in an order that does not depend on the list's, or why the list
/// is malformed.
pub fn split(list: &[u8]) -> Result<(Vec<u8>, Vec<Vec<u8>>), &'static str> {
    let entries = spans(list)?
        .into_iter()
        .map(|span| list[span.range].to_vec());
    let (mut marks, rest): (Vec<_>, Vec<_>) = entries.partition(|entry| is(entry));
    marks.sort();
    marks.dedup();
    Ok((list_from(&list[..ACL_HEADER_BYTES], &rest)?, marks))
}

/// A list with some of these entries at its head. Inputs: a list that has none and the entries. Output: the list, or
/// why it is malformed or too long.
pub fn joined(rest: &[u8], marks: &[Vec<u8>]) -> Result<Vec<u8>, &'static str> {
    assert!(marks.iter().all(|entry| is(entry)));
    let mut all = marks.to_vec();
    all.extend(
        spans(rest)?
            .into_iter()
            .map(|span| rest[span.range].to_vec()),
    );
    list_from(&rest[..ACL_HEADER_BYTES], &all)
}

/// The list a path must hold for a container's role on it ([`dacl::converge`]), with the container's entry of this
/// kind where the role guards the path. Those that are there stay. Inputs: the list now, the container's SID, the role
/// and whether the path is a folder. Output: the new list, none when the path holds it, or why the list is refused.
pub fn converged(
    list: &[u8],
    sid: &[u8],
    access: Access,
    folder: bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    let (rest, mut marks) = split(list)?;
    let wanted = dacl::converge(&rest, sid, access, folder)?;
    let marked = !access.cuts() || marks.contains(&of(sid));
    if wanted.is_none() && marked {
        return Ok(None);
    }
    if !marked {
        marks.push(of(sid));
        marks.sort();
    }
    Ok(Some(joined(&wanted.unwrap_or(rest), &marks)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dacl::{entries, without, without_any};

    const ONE: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
    const OWNER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const FULL: u32 = 0x001f_01ff;

    fn list(entries: &[Vec<u8>]) -> Vec<u8> {
        list_from(&[2, 0, 8, 0, 0, 0, 0, 0], entries).unwrap()
    }

    fn owners() -> Vec<u8> {
        ace_bytes(0, 3, FULL, &OWNER)
    }

    /// The entry as it is on the disk from version 2.5 on.
    #[test]
    fn the_entry_denies_one_container_a_right_no_role_gives_and_nothing_inherits_it() {
        let bytes = [&[1, 0, 28, 0, 0, 0, 8, 0][..], &ONE].concat();
        assert_eq!(of(&ONE), bytes);
        assert!(is(&bytes));
        for (at, value) in [(0, 0), (1, 3), (1, 0x10), (4, 1), (6, 0x10), (16, 3)] {
            let mut other = bytes.clone();
            other[at] = value;
            assert!(!is(&other), "byte {at} is {value}");
        }
        assert!(!is(&bytes[..8]) && !is(&bytes[..4]));
    }

    /// A program of the owner's may write the entries in another order.
    #[test]
    fn the_entries_are_told_apart_in_any_order_and_count_once() {
        let [one, other] = [&ONE, &OTHER].map(|sid| of(sid));
        let orders = [
            vec![one.clone(), other.clone(), owners()],
            vec![other.clone(), one.clone(), owners()],
            vec![one.clone(), owners(), other.clone(), one.clone()],
        ];
        for entries in orders {
            let split = split(&list(&entries)).unwrap();
            assert_eq!(split, (list(&[owners()]), vec![one.clone(), other.clone()]));
        }
        assert!(split(&[2, 0, 8]).is_err());
    }

    /// Each guard puts its own one at the head and leaves that of the others; a role that guards nothing puts none.
    #[test]
    fn a_guard_marks_its_list_once() {
        let first = converged(&list(&[owners()]), &ONE, Access::Hidden, true)
            .unwrap()
            .unwrap();
        assert_eq!(first, list(&[of(&ONE), owners()]));
        assert_eq!(converged(&first, &ONE, Access::Hidden, true), Ok(None));
        let both = converged(&first, &OTHER, Access::Hidden, true)
            .unwrap()
            .unwrap();
        assert_eq!(both, list(&[of(&ONE), of(&OTHER), owners()]));
        let written = converged(&first, &ONE, Access::Modify, true)
            .unwrap()
            .unwrap();
        assert_eq!(split(&written).unwrap().1, [of(&ONE)]);
        let allowed = entries(&written)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.allows);
        assert!(
            allowed.clone().any(|entry| entry.sid == ONE),
            "it may write there"
        );
    }

    /// What takes a container's entries off a list leaves this one, which may be its owner's own.
    #[test]
    fn taking_a_container_off_a_list_leaves_the_entry() {
        let held = list(&[of(&ONE), ace_bytes(0, 3, FULL, &ONE), owners()]);
        let left = Ok(Some(list(&[of(&ONE), owners()])));
        assert_eq!(without(&held, &ONE), left);
        assert_eq!(without_any(&held, &ONE), left);
        assert_eq!(without_any(&list(&[of(&ONE)]), &ONE), Ok(None));
        let denied = list(&[ace_bytes(1, 0, FULL, &ONE), owners()]);
        assert_eq!(without_any(&denied, &ONE), Ok(Some(list(&[owners()]))));
    }
}
