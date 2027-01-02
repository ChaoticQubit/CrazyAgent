use super::{ACL_HEADER_BYTES, Span, spans};
use crate::marks;
use std::ops::Range;

/// The access list without anything that names `sid`: entries of every type go, inherited ones, conditional ones and
/// ones a program wrote itself included, but for the one that says a guard wrote the list ([`marks`]), and every other
/// entry is kept byte for byte and in order. Inputs: the access list bytes and the SID. Output: the new list, None when
/// nothing in it names the SID, or the reason it is malformed.
pub fn without_any(acl: &[u8], sid: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    assert!(!sid.is_empty());
    keeping(acl, |span| {
        let entry = &acl[span.range.clone()];
        marks::is(entry) || !entry.windows(sid.len()).any(|bytes| bytes == sid)
    })
}

/// The access list with only the entries `keep` holds on to, in their order and byte for byte,
/// the unused room at the end dropped. Output: the new list, None when every entry stays, or the
/// reason it is malformed.
pub(super) fn keeping(
    acl: &[u8],
    keep: impl Fn(&Span<'_>) -> bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    let spans = spans(acl)?;
    let total = spans.len();
    let kept: Vec<Range<usize>> = spans
        .into_iter()
        .filter(keep)
        .map(|span| span.range)
        .collect();
    if kept.len() == total {
        return Ok(None);
    }
    let body: Vec<u8> = kept
        .iter()
        .flat_map(|range| &acl[range.clone()])
        .copied()
        .collect();
    let size = u16::try_from(ACL_HEADER_BYTES + body.len()).expect("a list only shrinks");
    let count = u16::try_from(kept.len()).expect("a list only shrinks");
    let mut list = Vec::with_capacity(usize::from(size));
    list.extend_from_slice(&acl[..2]);
    list.extend(size.to_le_bytes());
    list.extend(count.to_le_bytes());
    list.extend_from_slice(&acl[6..ACL_HEADER_BYTES]);
    list.extend(body);
    assert_eq!(list.len(), usize::from(size));
    assert!(list.len() < acl.len());
    Ok(Some(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;
    const ALLOWED_IF: u8 = 9;
    const CONTAINER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
    const USERS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];

    fn entry(kind: u8, flags: u8, sid: &[u8], after: &[u8]) -> Vec<u8> {
        let length = u16::try_from(8 + sid.len() + after.len()).unwrap();
        let head = [[kind, flags], length.to_le_bytes()].concat();
        [head.as_slice(), &[0xff, 1, 0x1f, 0], sid, after].concat()
    }

    fn list(entries: &[&[u8]]) -> Vec<u8> {
        let body = entries.concat();
        let size = u16::try_from(8 + body.len()).unwrap();
        let count = u16::try_from(entries.len()).unwrap();
        let head = [[2, 0], size.to_le_bytes(), count.to_le_bytes(), [0, 0]].concat();
        [head, body].concat()
    }

    #[test]
    fn nothing_that_names_a_sid_stays_whatever_the_entry_is() {
        let other = entry(ALLOWED, 0x13, &USERS, &[]);
        let own = [
            entry(ALLOWED, 0x03, &CONTAINER, &[]),
            entry(ALLOWED, 0x13, &CONTAINER, &[]),
            entry(DENIED, 0x10, &CONTAINER, &[]),
            entry(ALLOWED_IF, 0, &CONTAINER, b"artx"),
        ];
        for entry in &own {
            let held = list(&[&other, entry, &other]);
            let left = without_any(&held, &CONTAINER).unwrap();
            assert_eq!(left, Some(list(&[&other, &other])));
        }
        let all: Vec<&[u8]> = own.iter().map(Vec::as_slice).collect();
        let left = without_any(&list(&all), &CONTAINER).unwrap();
        assert_eq!(left, Some(list(&[])));
        let none = list(&[&other]);
        assert_eq!(without_any(&none, &CONTAINER), Ok(None));
        assert!(without_any(&none[..7], &CONTAINER).is_err());
    }
}
