//! The entry that lets the owner list a folder whose own list keeps him from it.
use crate::dacl::{ACL_HEADER_BYTES, allowing, list_from, spans};

/// The rights of that entry: to list the folder, to read its attributes and to wait on it.
pub const LISTS: u32 = 0x0010_0081;

fn entry_of(user: &[u8]) -> Vec<u8> {
    allowing(&[user], 0, LISTS).split_off(ACL_HEADER_BYTES)
}

/// The list with one entry before all others that lets the user list the folder, whatever those
/// after it refuse him, and that nothing below inherits. Inputs: the folder's list and the user's
/// SID. Output: the new list, none when it begins with that entry, or why it is malformed or cannot
/// take it.
pub fn let_in(list: &[u8], user: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    if left_out(list, user)?.is_some() {
        return Ok(None);
    }
    let held = spans(list)?;
    let held = held.iter().map(|span| list[span.range.clone()].to_vec());
    let all: Vec<Vec<u8>> = std::iter::once(entry_of(user)).chain(held).collect();
    let longer = list_from(&list[..ACL_HEADER_BYTES], &all)?;
    assert!(left_out(&longer, user)?.is_some(), "it can be taken off");
    Ok(Some(longer))
}

/// The list without the entry [`let_in`] puts there, which is known by being the first one and the
/// same byte for byte; every other entry stays. Inputs: the folder's list and the user's SID. Output:
/// the new list, none when it does not begin with that entry, or why it is malformed.
pub fn left_out(list: &[u8], user: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let held = spans(list)?;
    let Some((first, rest)) = held.split_first() else {
        return Ok(None);
    };
    if list[first.range.clone()] != entry_of(user)[..] {
        return Ok(None);
    }
    let rest: Vec<Vec<u8>> = rest
        .iter()
        .map(|span| list[span.range.clone()].to_vec())
        .collect();
    list_from(&list[..ACL_HEADER_BYTES], &rest).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
    const DENIES_LISTING: [u8; 20] = [1, 0, 20, 0, 1, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];

    /// A list that refuses its owner the listing, as an agent may write one.
    fn shut() -> Vec<u8> {
        let full = allowing(&[&USER], 3, 0x001f_01ff).split_off(ACL_HEADER_BYTES);
        list_from(&[2, 0, 8, 0, 0, 0, 0, 0], &[DENIES_LISTING.to_vec(), full]).unwrap()
    }

    #[test]
    fn the_entry_comes_first_and_taking_it_off_gives_the_same_list() {
        let open = let_in(&shut(), &USER).unwrap().unwrap();
        let first = crate::dacl::entries(&open).unwrap()[0];
        assert!(first.allows && first.flags == 0 && first.mask == LISTS && first.sid == USER);
        assert_eq!(left_out(&open, &USER), Ok(Some(shut())));
    }

    /// A stop leaves the entry; the next one to look adds no second and takes the one off.
    #[test]
    fn an_entry_that_was_left_is_known_again() {
        let open = let_in(&shut(), &USER).unwrap().unwrap();
        assert_eq!(let_in(&open, &USER), Ok(None));
    }

    #[test]
    fn an_entry_of_the_owners_that_is_not_just_that_stays() {
        assert_eq!(left_out(&shut(), &USER), Ok(None));
        for (flags, mask) in [(0, LISTS | 2), (3, LISTS), (0x10, LISTS)] {
            let own = allowing(&[&USER], flags, mask);
            assert_eq!(left_out(&own, &USER), Ok(None), "{flags:x} {mask:x}");
        }
        let empty = list_from(&[2, 0, 8, 0, 0, 0, 0, 0], &[]).unwrap();
        assert_eq!(left_out(&empty, &USER), Ok(None));
        assert!(let_in(&shut()[..9], &USER).is_err());
    }
}
