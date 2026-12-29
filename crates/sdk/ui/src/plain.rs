use core::fmt::Write as _;

use crate::{DiffKind, DiffLine, TEXT_BYTES_MAX, is_bidi_control, is_refused_control};

/// The columns between two tab stops in [`plain_text`].
const TAB_COLUMNS: usize = 4;

/// Builds one diff line from a patch line's raw bytes: invalid UTF-8 and each line feed become
/// U+FFFD, then the text goes through [`plain_text`]. Over [`TEXT_BYTES_MAX`], the line shows
/// the longest run of whole input characters that fits, so no escape is split: a binary search,
/// then the 2 counts past it. Inputs: the kind, the bytes after the line's mark and whether they
/// were already cut. Output: the line, clipped when either cut happened.
pub fn diff_line(kind: DiffKind, raw: &[u8], clipped: bool) -> DiffLine {
    let characters: Vec<char> = String::from_utf8_lossy(raw)
        .chars()
        .map(|c| if c == '\n' { '\u{fffd}' } else { c })
        .collect();
    let shown = |count: usize| plain_text(&characters[..count].iter().collect::<String>());
    let mut low = characters.len();
    if shown(low).len() > TEXT_BYTES_MAX {
        let mut high = low;
        low = 0;
        while low + 1 < high {
            let middle = low + (high - low) / 2;
            if shown(middle).len() <= TEXT_BYTES_MAX {
                low = middle;
            } else {
                high = middle;
            }
        }
        if let Some(past) = [high + 2, high + 1]
            .into_iter()
            .find(|&count| count <= characters.len() && shown(count).len() <= TEXT_BYTES_MAX)
        {
            low = past;
        }
    }
    let text = shown(low);
    assert!(text.len() <= TEXT_BYTES_MAX);
    assert!(!text.contains('\n'));
    assert!(
        !text
            .chars()
            .any(|c| is_refused_control(c) || is_bidi_control(c))
    );
    DiffLine {
        kind,
        text,
        clipped: clipped || low < characters.len(),
    }
}

/// The one escape every plugin text goes through before a client draws it. Each control other
/// than a newline or tab, and each direction control, becomes U+FFFD; every other character a
/// reviewer cannot see is shown as its [`visible_text`] escape; then each tab becomes spaces to
/// the next 4-column stop, counted in code points since the last newline. Input: raw text.
/// Output: text that passes the text rule apart from its byte bound.
pub fn plain_text(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if (c != '\t' && is_refused_control(c)) || is_bidi_control(c) {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect();
    let visible = visible_text(&replaced);
    let mut out = String::with_capacity(visible.len());
    let mut column = 0_usize;
    for c in visible.chars() {
        match c {
            '\n' => {
                out.push('\n');
                column = 0;
            }
            '\t' => {
                let spaces = TAB_COLUMNS - column % TAB_COLUMNS;
                out.push_str(&" ".repeat(spaces));
                column += spaces;
            }
            other => {
                out.push(other);
                column += 1;
            }
        }
    }
    assert!(!out.chars().any(is_refused_control));
    assert!(!out.chars().any(is_bidi_control));
    assert!(!hidden_text(&out));
    out
}

/// Every character of the text with whether it is one [`hidden_text`] finds.
fn marked(text: &str) -> impl Iterator<Item = (char, bool)> + '_ {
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
/// than line breaks and tabs, bidi marks, zero-width, tag and other default-ignorable code
/// points, and line or paragraph separators. One emoji selector or joiner inside an emoji
/// stays allowed. Input: the text. Output: true when the text holds any other one.
pub fn hidden_text(text: &str) -> bool {
    text.chars().any(hidden_char) && marked(text).any(|(_, hidden)| hidden)
}

/// Takes out every character [`hidden_text`] finds; line breaks, tabs and an emoji
/// selector or joiner inside an emoji stay. Input: the text. Output: the text without them.
pub fn without_hidden(text: &str) -> String {
    if !hidden_text(text) {
        return text.to_owned();
    }
    let out: String = marked(text)
        .filter_map(|(c, hidden)| (!hidden).then_some(c))
        .collect();
    assert!(out.len() < text.len());
    assert!(!hidden_text(&out));
    out
}

/// Shows every character hidden_text finds as a visible escape, `\uXXXX` or `\u{XXXXX}`,
/// the same form the desktop shows. Input: the text. Output: the text with those characters
/// escaped; line breaks, tabs and an emoji selector or joiner inside an emoji stay as they are.
pub fn visible_text(text: &str) -> String {
    if !hidden_text(text) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 16);
    for (c, hidden) in marked(text) {
        let point = u32::from(c);
        let written = if !hidden {
            out.write_char(c)
        } else if point > 0xffff {
            write!(out, "\\u{{{point:x}}}")
        } else {
            write!(out, "\\u{point:04x}")
        };
        written.expect("a string takes any write");
    }
    assert!(!hidden_text(&out));
    out
}

pub fn hidden_char(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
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
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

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
