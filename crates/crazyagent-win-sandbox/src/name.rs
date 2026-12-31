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
