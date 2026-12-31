//! The characters no reader can see, one list for every check of them.

/// Every character of the text with whether it is one [`hidden_text`] finds.
pub fn marked(text: &str) -> impl Iterator<Item = (char, bool)> + '_ {
    let mut before = [None; 2];
    let mut rest = text.chars().peekable();
    core::iter::from_fn(move || {
        let c = rest.next()?;
        let hidden = hidden_char(c) && !joins_emoji(before, c, rest.peek().copied());
        before = [Some(c), before[0]];
        Some((c, hidden))
    })
}

/// Finds characters a reviewer cannot see or that reorder what they see: controls other
/// than line breaks and tabs, bidi marks, zero-width, tag, hieroglyph format and other
/// default-ignorable code points, line or paragraph separators, and the private use character
/// U+E000, which no font agrees on. One emoji selector or joiner inside an emoji stays allowed. Input: the text. Output: true when the text holds
/// any other one.
pub fn hidden_text(text: &str) -> bool {
    text.chars().any(hidden_char) && marked(text).any(|(_, hidden)| hidden)
}

/// Whether one character is hidden, wherever it stands. Input: it. Output: the answer.
pub fn hidden_char(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || c == '\u{e000}'
        || matches!(
            c,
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

/// The code points an emoji starts from.
fn emoji_base(c: char) -> bool {
    matches!(
        c,
        '\u{00a9}'
            | '\u{00ae}'
            | '\u{203c}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{21aa}'
            | '\u{231a}'..='\u{23ff}'
            | '\u{24c2}'
            | '\u{25aa}'..='\u{27bf}'
            | '\u{2934}'
            | '\u{2935}'
            | '\u{2b05}'..='\u{2b55}'
            | '\u{3030}'
            | '\u{303d}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1f000}'..='\u{1faff}'
    )
}

/// Whether a hidden character is the selector right after an emoji, or the joiner between
/// two. Inputs: the two characters before it, the nearer first, itself and the one after.
fn joins_emoji([near, far]: [Option<char>; 2], c: char, after: Option<char>) -> bool {
    let base = |found: Option<char>| found.is_some_and(emoji_base);
    match c {
        '\u{fe0e}' | '\u{fe0f}' => base(near) && !matches!(after, Some('\u{fe00}'..='\u{fe0f}')),
        '\u{200d}' => base(if near == Some('\u{fe0f}') { far } else { near }) && base(after),
        _ => false,
    }
}
