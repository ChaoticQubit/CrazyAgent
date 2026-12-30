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

/// Whether a line holds only what its reader sees, left to right.
pub fn plain(line: &str) -> bool {
    !line
        .chars()
        .any(|mark| mark.is_control() || unseen(mark) || right_to_left(mark))
}
