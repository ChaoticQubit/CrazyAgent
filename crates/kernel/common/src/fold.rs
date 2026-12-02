/// The code points outside ASCII that a case-insensitive volume folds onto ASCII, with the
/// ASCII they fold onto: on APFS the full case fold of their canonical decomposition, each
/// checked on the volume (probe 2026-10-28), and U+0131 DOTLESS I, which the NTFS upcase
/// table maps to `I`. The one list the landing checks, the name compares and the Seatbelt
/// name spellings share.
pub const ASCII_FOLDS: [(char, &str); 14] = [
    ('\u{DF}', "ss"),
    ('\u{131}', "i"),
    ('\u{17F}', "s"),
    ('\u{37E}', ";"),
    ('\u{1E9E}', "ss"),
    ('\u{1FEF}', "`"),
    ('\u{212A}', "k"),
    ('\u{FB00}', "ff"),
    ('\u{FB01}', "fi"),
    ('\u{FB02}', "fl"),
    ('\u{FB03}', "ffi"),
    ('\u{FB04}', "ffl"),
    ('\u{FB05}', "st"),
    ('\u{FB06}', "st"),
];

/// The code points a case-insensitive HFS+ volume ignores in names (git's
/// `core.protectHFS` list), so `HE\u{200c}AD` opens `HEAD` there: the one list every name
/// compare that must match such a volume leaves out.
pub const HFS_IGNORED: [char; 16] = [
    '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
    '\u{202E}', '\u{206A}', '\u{206B}', '\u{206C}', '\u{206D}', '\u{206E}', '\u{206F}', '\u{FEFF}',
];

/// Folds one path part the way the volume compares names, when the result is ASCII.
/// Input: the part. Output: the part in ASCII lower case with [`ASCII_FOLDS`] applied and
/// the code points HFS+ ignores in names left out
/// ([`HFS_IGNORED`]), or None when a code point
/// stays outside ASCII.
pub fn ascii_fold(part: &str) -> Option<String> {
    let mut folded = String::with_capacity(part.len());
    for point in part.chars() {
        if HFS_IGNORED.contains(&point) {
            continue;
        }
        if point.is_ascii() {
            folded.push(point.to_ascii_lowercase());
        } else {
            let (_, ascii) = ASCII_FOLDS.iter().find(|(from, _)| *from == point)?;
            folded.push_str(ascii);
        }
    }
    assert!(folded.is_ascii());
    Some(folded)
}

/// Tells whether two path parts may name one entry on a volume that folds names, the one
/// name compare of the landing checks: both fold onto the same ASCII name under
/// [`ascii_fold`], or both stay outside ASCII, since the volume may still fold one onto
/// the other. A part that stays outside ASCII never names the entry of one that folds onto
/// ASCII. Inputs: the two parts. Output: true when they may.
pub fn same_name(one: &str, other: &str) -> bool {
    match (ascii_fold(one), ascii_fold(other)) {
        (Some(one), Some(other)) => one == other,
        (None, None) => true,
        _ => false,
    }
}
