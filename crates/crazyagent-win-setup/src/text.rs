/// Names as the registry holds a list of them: each in UTF-16 with a closing zero, and one more
/// zero at the end. Input: the names, none of them empty or holding a zero. Output: the units.
pub fn to_units(names: &[String]) -> Vec<u16> {
    assert!(
        names
            .iter()
            .all(|name| !name.is_empty() && !name.contains('\0'))
    );
    let mut units: Vec<u16> = names
        .iter()
        .flat_map(|name| name.encode_utf16().chain([0]))
        .collect();
    units.push(0);
    units
}

/// The names in a list as the registry holds it, up to the first empty one. Input: the units.
/// Output: the names, or none when one is not text.
pub fn from_units(units: &[u16]) -> Option<Vec<String>> {
    units
        .split(|unit| *unit == 0)
        .take_while(|name| !name.is_empty())
        .map(|name| String::from_utf16(name).ok())
        .collect()
}

/// An account's identifier as text, `S-1-5-21-...`. Input: its bytes. Output: the text, or none
/// when the bytes are no identifier.
pub fn account(sid: &[u8]) -> Option<String> {
    let (head, parts) = sid.split_at_checked(8)?;
    if head[0] != 1 || parts.len() != 4 * usize::from(head[1]) {
        return None;
    }
    let authority = head[2..]
        .iter()
        .fold(0_u64, |number, byte| number << 8 | u64::from(*byte));
    let mut text = format!("S-1-{authority}");
    for part in parts.as_chunks::<4>().0 {
        text.push_str(&format!("-{}", u32::from_le_bytes(*part)));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_names_reads_back_the_same() {
        for names in [vec![], vec!["a".to_owned()], vec!["a".into(), "ünï".into()]] {
            assert_eq!(from_units(&to_units(&names)), Some(names));
        }
        assert_eq!(from_units(&[]), Some(vec![]));
        assert_eq!(from_units(&[97]), Some(vec!["a".into()]));
        assert_eq!(from_units(&[0xD800, 0, 0]), None);
    }

    #[test]
    fn an_accounts_identifier_reads_as_windows_prints_it() {
        let mut sid = vec![1, 5, 0, 0, 0, 0, 0, 5];
        for part in [21_u32, 1, 2, 3, 1001] {
            sid.extend(part.to_le_bytes());
        }
        assert_eq!(account(&sid).as_deref(), Some("S-1-5-21-1-2-3-1001"));
        assert_eq!(account(&sid[..12]), None);
        assert_eq!(account(&[]), None);
    }
}
