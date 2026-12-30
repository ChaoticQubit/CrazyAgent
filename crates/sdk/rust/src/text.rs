use alloc::string::String;

/// Characters a reader cannot see or that reorder what is read.
fn unseen(mark: char) -> bool {
    matches!(
        mark,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'
            | '\u{1160}'
            | '\u{17b4}'
            | '\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffc}'
            | '\u{13430}'..='\u{13442}'
            | '\u{16fe4}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d159}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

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
    text.chars().any(|mark| {
        let control = mark.is_control() && !matches!(mark, '\n' | '\r' | '\t');
        control || (unseen(mark) && !matches!(mark, '\u{200d}' | '\u{fe0f}'))
    })
}

/// Whether a character only looks like a space, so two words read alike and are not.
fn blank(mark: char) -> bool {
    mark.is_whitespace() && mark != ' ' && !mark.is_control() && !unseen(mark)
}

/// Whether a line holds only what its reader sees, left to right, with plain spaces and no
/// letter piled with marks.
pub fn plain(line: &str) -> bool {
    if crate::marks::piled(line) {
        return false;
    }
    !line
        .chars()
        .any(|mark| mark.is_control() || unseen(mark) || blank(mark) || right_to_left(mark))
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
