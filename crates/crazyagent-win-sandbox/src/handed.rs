//! What a folder hands on to what lies in it, for one agent's container alone.
use crate::dacl::{ACL_HEADER_BYTES, INHERITED, Span, list_from, package, spans};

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
}
