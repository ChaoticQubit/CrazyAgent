use ratatui::text::Span;

use super::*;

fn locale<'a>(all: &'a str, ctype: &'a str, lang: &'a str) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        let value = match name {
            "LC_ALL" => all,
            "LC_CTYPE" => ctype,
            "LANG" => lang,
            _ => return None,
        };
        (value != "-").then(|| value.to_owned())
    }
}

#[test]
fn the_first_set_locale_variable_decides_the_glyph_set() {
    for (all, ctype, lang, unicode) in [
        ("-", "-", "-", false),
        ("-", "-", "fr_FR.UTF-8", true),
        ("-", "-", "x.Utf8", true),
        ("-", "C", "fr_FR.UTF-8", false),
        ("C", "x.utf8", "x.utf8", false),
        ("", "", "x.utf-8", true),
        ("x.UTF8", "C", "C", true),
        ("-", "-", "utf_8", false),
    ] {
        let seen = unicode_locale(locale(all, ctype, lang));
        assert_eq!(seen, unicode, "{all} {ctype} {lang}");
        assert_eq!(Glyphs::detect(locale(all, ctype, lang)).ascii, !unicode);
    }
}

#[test]
fn every_glyph_is_one_cell_and_the_fallback_is_ascii() {
    for set in [&UNICODE, &ASCII] {
        for glyph in [
            set.status(Status::Active),
            set.hline,
            set.vline,
            set.tee,
            set.heavy,
            set.top_left,
            set.top_right,
            set.bottom_left,
            set.bottom_right,
            set.dot,
            set.bar,
            set.thumb,
            set.ellipsis,
            set.left,
            set.right,
            set.up,
            set.down,
        ] {
            assert_eq!(Span::raw(glyph).width(), 1, "{glyph:?}");
            assert_eq!(glyph.is_ascii(), set.ascii, "{glyph:?}");
        }
    }
}
