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

/// Whether a line holds only what its reader sees, left to right.
pub fn plain(line: &str) -> bool {
    !line
        .chars()
        .any(|mark| mark.is_control() || hidden_char(mark) || right_to_left(mark))
}
