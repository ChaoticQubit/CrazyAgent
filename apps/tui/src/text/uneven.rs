//! The characters terminals give different widths, and how this terminal draws the rest.

use std::sync::OnceLock;

use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory;

use super::{char_width, width};

/// What terminals draw in different ways by their settings and age.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draws {
    /// Whether the characters Unicode calls ambiguous, such as Greek letters, accents and
    /// lines, take one cell. Where they do not, only plain ASCII is sure to take one.
    pub narrow: bool,
    /// Whether joined emoji, skin tones, flags and Hangul parts are drawn as one.
    pub joined: bool,
}

impl Draws {
    /// A terminal that draws every character as wide as this app counts it.
    pub const AS_COUNTED: Self = Self {
        narrow: true,
        joined: true,
    };
}

static DRAWS: OnceLock<Draws> = OnceLock::new();

/// Sets how this terminal draws, once, before anything is drawn. Input: what it was found to do.
pub fn draws_as(draws: Draws) {
    let _ = DRAWS.set(draws);
}

/// How this terminal draws: what [`draws_as`] was told, or as this app counts.
pub(super) fn draws() -> Draws {
    DRAWS.get().copied().unwrap_or(Draws::AS_COUNTED)
}

/// Whether a terminal may draw a character in other cells than this app counts, so that it is
/// written out as its code. Inputs: it, the one after it and how this terminal draws.
pub(super) fn uneven(c: char, next: Option<char>, draws: Draws) -> bool {
    if c.is_ascii() {
        return false;
    }
    let at = UNEVEN.partition_point(|&(_, last)| last < c);
    let listed = UNEVEN.get(at).is_some_and(|&(first, _)| first <= c);
    let part = matches!(
        c,
        '\u{200d}'
            | '\u{1160}'..='\u{11ff}'
            | '\u{1f1e6}'..='\u{1f1ff}'
            | '\u{1f3fb}'..='\u{1f3ff}'
    );
    let wider = listed || (!draws.narrow && char_width(c) == 1);
    (wider && !next.is_some_and(|next| as_emoji(c, next))) || (part && !draws.joined)
}

/// Whether no character has this code point, so that each terminal draws it as it likes. Input:
/// it. Output: the answer.
pub(super) fn unassigned(c: char) -> bool {
    CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::Unassigned
}

/// Whether the character after a narrow one makes it an emoji of two cells everywhere.
fn as_emoji(c: char, next: char) -> bool {
    matches!(next, '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
        && width(&String::from_iter([c, next])) == 2
}

/// The characters that terminals draw wider than this app counts them, on the letter before them
/// or not at all where none stands there, as ranges in order.
const UNEVEN: [(char, char); 92] = [
    ('\u{05c8}', '\u{05c9}'),
    ('\u{0600}', '\u{0604}'),
    ('\u{06dd}', '\u{06dd}'),
    ('\u{0897}', '\u{0897}'),
    ('\u{0b53}', '\u{0b54}'),
    ('\u{0d4e}', '\u{0d4e}'),
    ('\u{102b}', '\u{102c}'),
    ('\u{1038}', '\u{1038}'),
    ('\u{1062}', '\u{1064}'),
    ('\u{1067}', '\u{106d}'),
    ('\u{1083}', '\u{1083}'),
    ('\u{1087}', '\u{108c}'),
    ('\u{108f}', '\u{108f}'),
    ('\u{109a}', '\u{109c}'),
    ('\u{1a61}', '\u{1a61}'),
    ('\u{1a63}', '\u{1a64}'),
    ('\u{1acf}', '\u{1af0}'),
    ('\u{261d}', '\u{261d}'),
    ('\u{2630}', '\u{2637}'),
    ('\u{268a}', '\u{268f}'),
    ('\u{26f9}', '\u{26f9}'),
    ('\u{270c}', '\u{270d}'),
    ('\u{2d7f}', '\u{2d7f}'),
    ('\u{302e}', '\u{302f}'),
    ('\u{31e4}', '\u{31e5}'),
    ('\u{4dc0}', '\u{4dff}'),
    ('\u{a8fa}', '\u{a8fa}'),
    ('\u{aa7b}', '\u{aa7b}'),
    ('\u{aa7d}', '\u{aa7d}'),
    ('\u{d7b0}', '\u{d7c6}'),
    ('\u{d7cb}', '\u{d7fb}'),
    ('\u{ff9e}', '\u{ff9f}'),
    ('\u{10d69}', '\u{10d6d}'),
    ('\u{10ecb}', '\u{10ecf}'),
    ('\u{10ef0}', '\u{10efc}'),
    ('\u{110bd}', '\u{110bd}'),
    ('\u{110cd}', '\u{110cd}'),
    ('\u{111c2}', '\u{111c3}'),
    ('\u{113bb}', '\u{113c0}'),
    ('\u{113ce}', '\u{113ce}'),
    ('\u{113d0}', '\u{113d0}'),
    ('\u{113d2}', '\u{113d2}'),
    ('\u{113e1}', '\u{113e2}'),
    ('\u{11720}', '\u{11721}'),
    ('\u{1193f}', '\u{1193f}'),
    ('\u{11941}', '\u{11941}'),
    ('\u{11a3a}', '\u{11a3a}'),
    ('\u{11a84}', '\u{11a89}'),
    ('\u{11b60}', '\u{11b60}'),
    ('\u{11b62}', '\u{11b64}'),
    ('\u{11b66}', '\u{11b66}'),
    ('\u{11d46}', '\u{11d46}'),
    ('\u{11df0}', '\u{11df0}'),
    ('\u{11f02}', '\u{11f02}'),
    ('\u{11f5a}', '\u{11f5a}'),
    ('\u{1611e}', '\u{16129}'),
    ('\u{1612d}', '\u{1612f}'),
    ('\u{16ff2}', '\u{16ff6}'),
    ('\u{187f8}', '\u{187ff}'),
    ('\u{18cd6}', '\u{18cda}'),
    ('\u{18cff}', '\u{18cff}'),
    ('\u{18d09}', '\u{18d20}'),
    ('\u{18d80}', '\u{18df2}'),
    ('\u{18e00}', '\u{19191}'),
    ('\u{191a0}', '\u{191d2}'),
    ('\u{1b123}', '\u{1b128}'),
    ('\u{1b168}', '\u{1b168}'),
    ('\u{1d127}', '\u{1d128}'),
    ('\u{1d250}', '\u{1d252}'),
    ('\u{1d25b}', '\u{1d25c}'),
    ('\u{1d25f}', '\u{1d25f}'),
    ('\u{1d280}', '\u{1d281}'),
    ('\u{1d300}', '\u{1d356}'),
    ('\u{1d360}', '\u{1d376}'),
    ('\u{1e5ee}', '\u{1e5ef}'),
    ('\u{1e6e3}', '\u{1e6e3}'),
    ('\u{1e6e6}', '\u{1e6e6}'),
    ('\u{1e6ee}', '\u{1e6ef}'),
    ('\u{1e6f5}', '\u{1e6f5}'),
    ('\u{1f1ae}', '\u{1f1ae}'),
    ('\u{1f3cb}', '\u{1f3cc}'),
    ('\u{1f574}', '\u{1f575}'),
    ('\u{1f590}', '\u{1f590}'),
    ('\u{1f6d8}', '\u{1f6d9}'),
    ('\u{1f7da}', '\u{1f7da}'),
    ('\u{1fa7d}', '\u{1fa7f}'),
    ('\u{1fa89}', '\u{1fa8f}'),
    ('\u{1fabe}', '\u{1fabe}'),
    ('\u{1fac6}', '\u{1facd}'),
    ('\u{1fadc}', '\u{1fadf}'),
    ('\u{1fae9}', '\u{1faef}'),
    ('\u{1faf9}', '\u{1faff}'),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_character_is_found_and_none_beside_a_range() {
        assert!(UNEVEN.windows(2).all(|two| two[0].1 < two[1].0));
        let uneven = |c| uneven(c, None, Draws::AS_COUNTED);
        for (first, last) in UNEVEN {
            assert!((first..=last).all(uneven), "{first:?}");
        }
        let count = ('\0'..=char::MAX).filter(|&c| uneven(c)).count();
        let listed = UNEVEN.map(|(first, last)| (first..=last).count());
        assert_eq!(count, listed.iter().sum::<usize>());
    }
}
