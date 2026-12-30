use crate::steps::Drive;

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

/// Whether this computer made an account itself, so that it alone knows whether the account is
/// still there; a domain or a Microsoft directory may only be out of reach. Inputs: the
/// account's identifier and the computer's own. Output: the answer.
pub fn made_here(account: &str, computer: &str) -> bool {
    computer.starts_with("S-1-5-21-")
        && account
            .strip_prefix(computer)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|number| number.parse::<u32>().is_ok())
}

/// A drive as the record holds it, its last letter first. Input: the drive. Output: the line.
pub fn to_line(drive: &Drive) -> String {
    format!("{}:{}", drive.letter, drive.volume)
}

/// The drive a line of the record holds. Input: the line. Output: the drive, or none.
pub fn from_line(line: &str) -> Option<Drive> {
    let (letter, volume) = line.split_once(':')?;
    let mut letters = letter.chars();
    let letter = letters.next().filter(char::is_ascii_uppercase)?;
    (letters.next().is_none() && !volume.is_empty()).then(|| Drive {
        volume: volume.into(),
        letter,
    })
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

    #[test]
    fn only_an_account_this_computer_made_itself_is_its_own() {
        let computer = "S-1-5-21-1-2-3";
        assert!(made_here("S-1-5-21-1-2-3-1001", computer));
        for other in [
            "S-1-5-21-1-2-4-1001",
            "S-1-5-21-1-2-31-1001",
            "S-1-12-1-1-2-3-4",
            computer,
        ] {
            assert!(!made_here(other, computer), "{other}");
        }
        assert!(!made_here("-1001", ""));
    }

    #[test]
    fn a_recorded_drive_reads_back_with_its_letter() {
        let drive = Drive {
            volume: "v".into(),
            letter: 'D',
        };
        assert_eq!(to_line(&drive), "D:v");
        assert_eq!(from_line("D:v"), Some(drive));
        for bad in ["", "D", "d:v", "D:", "1:v", "v"] {
            assert_eq!(from_line(bad), None, "{bad}");
        }
    }
}
