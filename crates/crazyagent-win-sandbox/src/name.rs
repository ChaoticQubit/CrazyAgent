const NAME_UNITS_MAX: usize = 255;
const FORBIDDEN: [char; 9] = ['/', '\\', ':', '<', '>', '"', '|', '?', '*'];

/// The device names Windows takes with one digit after them, COM and LPT, which a name
/// rule for constants also refuses. Output: the prefixes.
pub const NUMBERED_DEVICES: [&str; 2] = ["COM", "LPT"];

/// The one name rule W1 `rename` and the engine's held names share (V244-N6-W1-SEC-L1):
/// says whether a name is not one plain component on some system, so empty, over 255 UTF-16
/// units, holding a control, a separator, a colon or another character Windows refuses,
/// ending in a dot or a space (`.` and `..` among them), or a device name. Input: the name.
/// Output: true when it is refused.
pub fn refused(text: &str) -> bool {
    text.is_empty()
        || text.encode_utf16().count() > NAME_UNITS_MAX
        || text
            .chars()
            .any(|character| character.is_control() || FORBIDDEN.contains(&character))
        || text.ends_with('.')
        || text.ends_with(' ')
        || kernel_common::windows_device(text)
}

/// Whether two names are the same but for letter case, which tells a name the disk lists in
/// another case from the short name it may have beside it. A letter whose capital is more than
/// one letter only equals itself, as on the disk. Inputs: both names in UTF-16 units. Output:
/// the answer.
pub fn same_in_any_case(one: &[u16], other: &[u16]) -> bool {
    let capital = |unit: &u16| {
        let Some(letter) = char::from_u32(u32::from(*unit)) else {
            return u32::from(*unit);
        };
        let mut capitals = letter.to_uppercase();
        match (capitals.next(), capitals.next()) {
            (Some(capital), None) => u32::from(capital),
            _ => u32::from(letter),
        }
    };
    one.len() == other.len() && one.iter().map(capital).eq(other.iter().map(capital))
}

/// What a link or junction leads to, from the bytes its reparse point holds. Input: the bytes
/// as Windows gives them. Output: the target in UTF-16 units, none for any other reparse
/// point or for bytes that are not whole.
pub fn link_target(data: &[u8]) -> Option<Vec<u16>> {
    const JUNCTION: u32 = 0xa000_0003;
    const LINK: u32 = 0xa000_000c;
    const OFFSETS_AT: usize = 8;
    let tag = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let names_at = match tag {
        JUNCTION => 16,
        LINK => 20,
        _ => return None,
    };
    let half = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let from = names_at + usize::from(half(OFFSETS_AT)?);
    let length = usize::from(half(OFFSETS_AT + 2)?);
    let (units, odd) = data.get(from..from + length)?.as_chunks::<2>();
    let whole = !units.is_empty() && odd.is_empty();
    whole.then(|| units.iter().copied().map(u16::from_le_bytes).collect())
}

/// Where a link or junction leads, in parts that can be opened one in the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leads {
    /// To a place by its whole path: the top of its volume or share as a program opens it, without the last
    /// backslash, the names from there on, and whether what stands there is a junction, which keeps the name it
    /// was reached by.
    Whole {
        top: String,
        names: Vec<Vec<u16>>,
        junction: bool,
    },
    /// From the folder the link is in, or from the top of its volume. A name may be `..`.
    Beside {
        from_top: bool,
        names: Vec<Vec<u16>>,
    },
}

/// Where a link or junction leads ([`Leads`]), from the bytes its reparse point holds. Input: the bytes as
/// Windows gives them. Output: the place, none for any other reparse point, for bytes that are not whole and for
/// a target that is no drive, volume or share or has a part that is no plain name.
pub fn leads(data: &[u8]) -> Option<Leads> {
    const LINK: u32 = 0xa000_000c;
    const FLAGS_AT: usize = 16;
    const RELATIVE: u32 = 1;
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let target = link_target(data)?;
    let link = word(0)? == LINK;
    if link && word(FLAGS_AT)? & RELATIVE != 0 {
        let from_top = target[0] == SEPARATOR;
        let names = parts(&target[usize::from(from_top)..], !from_top)?;
        return Some(Leads::Beside { from_top, names });
    }
    let (tops, rest) = target.split_at_checked(WHOLE.len())?;
    if !same_in_any_case(tops, &units(WHOLE)) {
        return None;
    }
    let begins = |text: &str| {
        let head = rest.get(..text.len())?;
        same_in_any_case(head, &units(text)).then_some(())
    };
    let depth = if begins(r"UNC\").is_some() { 3 } else { 1 };
    let ends = rest
        .iter()
        .enumerate()
        .filter(|(_, unit)| **unit == SEPARATOR);
    let end = ends.map(|(at, _)| at).nth(depth - 1).unwrap_or(rest.len());
    let top = String::from_utf16(&rest[..end]).ok()?;
    let drive = top.len() == 2 && top.as_bytes()[0].is_ascii_alphabetic() && top.ends_with(':');
    let volume = begins("Volume{").is_some() && top.ends_with('}') && !top.contains(':');
    let share = depth == 3 && parts(&rest[..end], false)?.len() == 3;
    if !(drive || volume || share) || (end == rest.len() && !share) {
        return None;
    }
    Some(Leads::Whole {
        top: if drive { top } else { format!(r"\\?\{top}") },
        names: parts(rest.get(end + 1..).unwrap_or_default(), false)?,
        junction: !link,
    })
}

const SEPARATOR: u16 = b'\\' as u16;
/// What a whole path begins with where the system keeps it.
const WHOLE: &str = r"\??\";

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The names of a path, which may end in one separator. Inputs: the path and whether `.` and `..` may be in it;
/// a `.` is left out. Output: the names, none when one is empty or could be read as more than a name.
fn parts(path: &[u16], dots: bool) -> Option<Vec<Vec<u16>>> {
    let path = path.strip_suffix(&[SEPARATOR]).unwrap_or(path);
    if path.is_empty() {
        return Some(Vec::new());
    }
    let mut names = Vec::new();
    for name in path.split(|unit| *unit == SEPARATOR) {
        let plain = |unit: &u16| *unit >= 32 && !units("/:*?\"<>|").contains(unit);
        let (here, up) = (name == units("."), name == units(".."));
        if name.is_empty() || !name.iter().all(plain) || ((here || up) && !dots) {
            return None;
        }
        if !here {
            names.push(name.to_vec());
        }
    }
    Some(names)
}
