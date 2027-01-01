use glyphon::{FontSystem, Weight};

/// Where the characters Unicode 16 presents as emoji by default begin and end: the first of each
/// run of them, then the first after it, in order.
const BY_DEFAULT: [u32; 160] = [
    0x231a, 0x231c, 0x23e9, 0x23ed, 0x23f0, 0x23f1, 0x23f3, 0x23f4, 0x25fd, 0x25ff, 0x2614, 0x2616,
    0x2648, 0x2654, 0x267f, 0x2680, 0x2693, 0x2694, 0x26a1, 0x26a2, 0x26aa, 0x26ac, 0x26bd, 0x26bf,
    0x26c4, 0x26c6, 0x26ce, 0x26cf, 0x26d4, 0x26d5, 0x26ea, 0x26eb, 0x26f2, 0x26f4, 0x26f5, 0x26f6,
    0x26fa, 0x26fb, 0x26fd, 0x26fe, 0x2705, 0x2706, 0x270a, 0x270c, 0x2728, 0x2729, 0x274c, 0x274d,
    0x274e, 0x274f, 0x2753, 0x2756, 0x2757, 0x2758, 0x2795, 0x2798, 0x27b0, 0x27b1, 0x27bf, 0x27c0,
    0x2b1b, 0x2b1d, 0x2b50, 0x2b51, 0x2b55, 0x2b56, 0x1f004, 0x1f005, 0x1f0cf, 0x1f0d0, 0x1f18e,
    0x1f18f, 0x1f191, 0x1f19b, 0x1f1e6, 0x1f200, 0x1f201, 0x1f202, 0x1f21a, 0x1f21b, 0x1f22f,
    0x1f230, 0x1f232, 0x1f237, 0x1f238, 0x1f23b, 0x1f250, 0x1f252, 0x1f300, 0x1f321, 0x1f32d,
    0x1f336, 0x1f337, 0x1f37d, 0x1f37e, 0x1f394, 0x1f3a0, 0x1f3cb, 0x1f3cf, 0x1f3d4, 0x1f3e0,
    0x1f3f1, 0x1f3f4, 0x1f3f5, 0x1f3f8, 0x1f43f, 0x1f440, 0x1f441, 0x1f442, 0x1f4fd, 0x1f4ff,
    0x1f53e, 0x1f54b, 0x1f54f, 0x1f550, 0x1f568, 0x1f57a, 0x1f57b, 0x1f595, 0x1f597, 0x1f5a4,
    0x1f5a5, 0x1f5fb, 0x1f650, 0x1f680, 0x1f6c6, 0x1f6cc, 0x1f6cd, 0x1f6d0, 0x1f6d3, 0x1f6d5,
    0x1f6d8, 0x1f6dc, 0x1f6e0, 0x1f6eb, 0x1f6ed, 0x1f6f4, 0x1f6fd, 0x1f7e0, 0x1f7ec, 0x1f7f0,
    0x1f7f1, 0x1f90c, 0x1f93b, 0x1f93c, 0x1f946, 0x1f947, 0x1fa00, 0x1fa70, 0x1fa7d, 0x1fa80,
    0x1fa8a, 0x1fa8f, 0x1fac7, 0x1face, 0x1fadd, 0x1fadf, 0x1faea, 0x1faf0, 0x1faf9,
];

/// A font whose colour pictures the renderer draws. Its weight is the one it is asked for with, as
/// no other finds it.
pub struct Font {
    pub family: String,
    pub weight: Weight,
}

/// Whether a cell asks for a colour emoji: its character is one by default, or U+FE0F after it
/// makes it one, and no U+FE0E asks for the plain glyph. Input: the character and those of no
/// width after it. Output: the answer.
pub fn asked(cell: &str) -> bool {
    if cell.is_ascii() {
        return false;
    }
    let mut after = cell.chars();
    let first = after.next().map_or(0, u32::from);
    match after.find(|c| matches!(c, '\u{fe0e}' | '\u{fe0f}')) {
        Some(ask) => ask == '\u{fe0f}',
        None => BY_DEFAULT.partition_point(|at| *at <= first) % 2 == 1,
    }
}

/// The colour emoji font among those loaded: one with pictures, or with layers of the first kind,
/// as the renderer draws nothing for a font with only the second. Input: the fonts. Output: the
/// font, or none.
pub fn font(fonts: &mut FontSystem) -> Option<Font> {
    let named = fonts.db().faces();
    let named = named.filter(|face| face.post_script_name.contains("Emoji"));
    let ids: Vec<_> = named.map(|face| face.id).collect();
    let drawn = ids.into_iter().find(|id| {
        fonts.get_font(*id).is_some_and(|font| {
            let tables = font.rustybuzz().tables();
            let layers = tables.colr.is_some_and(|layers| layers.is_simple());
            layers || tables.cbdt.is_some() || tables.sbix.is_some()
        })
    })?;
    let face = fonts.db().face(drawn)?;
    Some(Font {
        family: face.families.first()?.0.clone(),
        weight: Weight(face.weight.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_asks_for_colour_as_unicode_says() {
        assert!(BY_DEFAULT.is_sorted_by(|one, next| one < next));
        let counted = BY_DEFAULT.chunks(2).map(|run| run[1] - run[0]);
        assert_eq!(counted.sum::<u32>(), 1_212, "as many as Unicode 16 names");
        for colour in [
            "\u{1f600}",
            "\u{1f680}",
            "\u{231a}",
            "\u{231b}",
            "\u{2705}",
            "\u{1faf8}",
            "\u{263a}\u{fe0f}",
            "1\u{fe0f}\u{20e3}",
            "\u{1f44d}\u{1f3fd}",
        ] {
            assert!(asked(colour), "{colour:?}");
        }
        for plain in [
            "",
            "a",
            "1",
            "\u{231c}",
            "\u{23fa}",
            "\u{263a}",
            "\u{2714}",
            "\u{4e2d}",
            "\u{2588}",
            "\u{1faf9}",
            "\u{1f600}\u{fe0e}",
            "\u{263a}\u{fe0e}",
        ] {
            assert!(!asked(plain), "{plain:?}");
        }
    }

    #[test]
    fn no_font_is_asked_when_none_has_pictures() {
        let mut fonts = crate::render::load_fallbacks(&[]);
        assert!(font(&mut fonts).is_none());
    }
}
