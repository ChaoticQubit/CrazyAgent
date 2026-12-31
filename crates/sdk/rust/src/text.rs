use alloc::string::String;

use crate::hidden::hidden_char;

/// Letters of right-to-left scripts, which reorder the text around them.
fn right_to_left(mark: char) -> bool {
    matches!(
        mark,
        '\u{0590}'..='\u{08ff}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{fefe}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}'
    )
}

/// Whether a text holds what its reader cannot see. The joiner and selector an emoji
/// is written with, tabs and line ends stay.
pub fn hides(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.chars()
        .any(|mark| hidden_char(mark) && !matches!(mark, '\r' | '\u{200d}' | '\u{fe0f}'))
}

/// Whether a character only looks like a space, so two words read alike and are not.
fn blank(mark: char) -> bool {
    mark.is_whitespace() && mark != ' ' && !mark.is_control() && !hidden_char(mark)
}

/// Whether a line holds only what its reader sees, left to right, with plain spaces and no
/// letter piled with marks.
pub fn plain(line: &str) -> bool {
    if crate::marks::piled(line) {
        return false;
    }
    !line
        .chars()
        .any(|mark| mark.is_control() || hidden_char(mark) || blank(mark) || right_to_left(mark))
}

/// A text as an owner is shown it: each blank that only looks like a space written as its code,
/// such as `\u{a0}`. Everything else stays, so [`plain`] still finds what hides.
pub fn coded(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for mark in text.chars() {
        match blank(mark) {
            true => shown.extend(mark.escape_unicode()),
            false => shown.push(mark),
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use alloc::format;

    use super::*;

    const BLANKS: [char; 17] = [
        '\u{a0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}',
        '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{202f}',
        '\u{205f}', '\u{3000}', '\u{2800}',
    ];

    #[test]
    fn a_blank_that_is_no_space_is_not_plain() {
        for blank in BLANKS {
            assert!(!plain(&format!("echo{blank}x")), "{blank:?}");
        }
        assert!(plain("echo x"));
    }

    #[test]
    fn a_letter_piled_with_marks_is_not_plain_and_accents_are() {
        assert!(!plain(&format!("echo done_{}", "\u{320}".repeat(500))));
        assert!(!plain(&format!("echo done_{}", "\u{94d}".repeat(500))));
        for line in [
            "cafe\u{301}",
            "\u{915}\u{94d}\u{937}\u{93f}",
            "\u{d55c}\u{ae00}",
            "\u{1f600}",
        ] {
            assert!(plain(line), "{line:?}");
        }
    }

    #[test]
    fn a_text_may_hold_such_a_blank_and_shows_its_code() {
        assert!(!hides("12\u{a0}km\u{3000}x"));
        assert_eq!(coded("12\u{a0}km\u{3000}x y"), "12\\u{a0}km\\u{3000}x y");
        for hidden in ["a\u{200b}", "a\u{2028}", "a\u{2800}", "a\u{85}", "a\t"] {
            assert_eq!(coded(hidden), hidden, "only blanks are written out");
            assert!(!plain(&coded(hidden)));
        }
    }
}
