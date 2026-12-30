use super::glyphs::Glyphs;
use super::theme::{Role, Theme};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

mod uneven;
pub use uneven::{Draws, draws_as};

/// The app's own mark on the focused control, drawn as the cursor. It is a control character, so
/// `ui::check` lets no page hold it and [`seen`] writes it out everywhere else.
pub const FOCUS_MARK: char = '\u{1}';

/// Display width of one character in terminal cells.
/// Input: the character. Output: 0, 1 or 2 cells as ratatui measures it.
pub fn char_width(character: char) -> usize {
    let mut buffer = [0u8; 4];
    Span::raw(&*character.encode_utf8(&mut buffer)).width()
}

/// Display width of a string in terminal cells.
/// Input: the text. Output: the cells ratatui fills with it, one drawn character after
/// another, so letters a font could join still count apart.
pub fn width(text: &str) -> usize {
    let span = Span::raw(text);
    if text.is_ascii() {
        return span.width();
    }
    let drawn = span.styled_graphemes(Style::default());
    drawn.map(|one| Span::raw(one.symbol).width()).sum()
}

/// Display width of a line in terminal cells, measured as [`width`] does.
/// Input: the line. Output: its cells.
pub fn line_width(line: &Line<'_>) -> usize {
    line.spans.iter().map(|span| width(&span.content)).sum()
}

/// Shortens text to a width, marking the loss with the ellipsis.
/// Inputs: text, width in cells and the ellipsis. Output: the text itself when it
/// fits, nothing for no width, else its start and the ellipsis.
pub fn cut(text: &str, limit: usize, ellipsis: &str) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    let Some(room) = limit.checked_sub(1) else {
        return String::new();
    };
    let mut cells = 0;
    let end = text.find(|character| {
        cells += char_width(character);
        cells > room
    });
    let mut kept = end.unwrap_or(text.len());
    let mut shown = [&text[..kept], ellipsis].concat();
    while kept > 0 && width(&shown) > limit {
        kept = text[..kept]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at);
        shown = [&text[..kept], ellipsis].concat();
    }
    shown
}

/// The most blanks, and the most line feeds, one run of them is drawn with.
const BLANKS_MAX: usize = 16;
const BLANK_LINES_MAX: usize = 3;
pub const BLANK_MARK: &str = "[blank space]";

/// Shows each long run of blanks short, so it can push no words out of sight. Input: the
/// text. Output: it with such a run as a mark, on its own line when the run broke lines.
pub fn squeeze(text: &str) -> String {
    let blank = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{2800}' | '\u{3164}' | '\u{115f}' | '\u{1160}' | '\u{ffa0}'
            )
    };
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(blank) {
        shown.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = tail.find(|c: char| !blank(c)).unwrap_or(tail.len());
        let run = &tail[..end];
        let feeds = run.matches('\n').count();
        if feeds <= BLANK_LINES_MAX && run.chars().count() - feeds <= BLANKS_MAX {
            shown.push_str(run);
        } else {
            let gap = if feeds == 0 { " " } else { "\n" };
            shown.extend([gap, BLANK_MARK, gap]);
        }
        rest = &tail[end..];
    }
    shown.push_str(rest);
    shown
}

/// The most marks one letter is drawn with; those past them are counted.
pub const MARKS_MAX: usize = 8;
/// The most joiners in one drawn emoji, and the most bytes and cells one drawn character has.
const JOINS_MAX: usize = 3;
const DRAWN_BYTES_MAX: usize = 31;
const DRAWN_CELLS_MAX: usize = 8;
const JOINER: char = '\u{200d}';

/// A text with nothing in it that a terminal would drop, hide or draw over. Input: the text.
/// Output: it, where each hidden character, each one that terminals give different widths, each
/// code point no character has and each one without a width that no visible letter carries is
/// written out as its code; line feeds and tabs stay.
pub fn seen(text: &str) -> String {
    seen_on(text, |_| true)
}

/// [`seen`] for a text whose own syntax is taken out before it is drawn. Inputs: the text
/// and whether a visible letter is still there to carry marks. Output: the text.
pub fn seen_on(text: &str, carries: impl Fn(char) -> bool) -> String {
    seen_as(text, carries, uneven::draws())
}

/// [`seen_on`] for a terminal that draws in a known way.
fn seen_as(text: &str, carries: impl Fn(char) -> bool, draws: Draws) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut drawn_as_one = Vec::new();
    for (at, line) in text.split('\n').enumerate() {
        if at > 0 {
            shown.push('\n');
        }
        if line.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
            shown.push_str(line);
            continue;
        }
        let span = Span::raw(line);
        let mut letters = ::ui::marked(line);
        for drawn in span.styled_graphemes(Style::default()) {
            let count = drawn.symbol.chars().count();
            drawn_as_one.clear();
            drawn_as_one.extend(letters.by_ref().take(count));
            write_seen(&drawn_as_one, &carries, draws, &mut shown);
        }
    }
    shown
}

/// Writes one drawn character so that all of it shows. Inputs: its characters, each with
/// whether it is hidden, whether a letter carries marks, how the terminal draws and the text
/// so far. Output: none.
fn write_seen(
    letters: &[(char, bool)],
    carries: &impl Fn(char) -> bool,
    draws: Draws,
    shown: &mut String,
) {
    let (mut open, mut carried) = (shown.len(), false);
    let (mut marks, mut joins) = (0_usize, 0_usize);
    for (at, &(letter, hidden)) in letters.iter().enumerate() {
        let next = letters.get(at + 1).map(|&(next, _)| next);
        let wide = char_width(letter);
        let drawn = &shown[open..];
        let mut bytes = drawn.len() + letter.len_utf8();
        let whole = if letter == JOINER {
            joins += 1;
            bytes += next.map_or(0, char::len_utf8);
            joins <= JOINS_MAX && bytes <= DRAWN_BYTES_MAX
        } else if wide == 0 {
            true
        } else if drawn.is_empty() {
            !(letter_drops(letter) && shown.chars().next_back().is_none_or(char::is_whitespace))
        } else {
            bytes <= DRAWN_BYTES_MAX
                && width(&[drawn, letter.encode_utf8(&mut [0; 4])].concat()) <= DRAWN_CELLS_MAX
        };
        let bare = wide == 0 && !carried;
        let odd = uneven::unassigned(letter) || uneven::uneven(letter, next, draws);
        if hidden || bare || !whole || odd {
            write_count(marks, shown);
            shown.push_str(&code(letter));
            (open, carried, marks, joins) = (shown.len(), false, 0, 0);
        } else if wide > 0 || letter == JOINER {
            if marks > 0 {
                write_count(marks, shown);
                (open, marks, joins) = (shown.len(), 0, 0);
            }
            shown.push(letter);
            carried = letter == JOINER || (!letter.is_whitespace() && carries(letter));
        } else if marks > 0 || bytes > DRAWN_BYTES_MAX || marks_in(drawn) == MARKS_MAX {
            marks += 1;
        } else {
            shown.push(letter);
        }
    }
    write_count(marks, shown);
}

/// Whether a character with a width is drawn on the one before it, so that it has no place of
/// its own. Input: it. Output: the answer.
fn letter_drops(letter: char) -> bool {
    let pair = String::from_iter(['a', letter]);
    !letter.is_ascii() && Span::raw(pair).styled_graphemes(Style::default()).count() == 1
}

/// How many marks the last letter of a drawn character has. Input: the character so far.
fn marks_in(drawn: &str) -> usize {
    let last = drawn.chars().rev();
    last.take_while(|&one| char_width(one) == 0 && one != JOINER)
        .count()
}

/// Says how many marks one letter had past those drawn. Inputs: how many and the text so
/// far. Output: none.
fn write_count(more: usize, shown: &mut String) {
    if more > 0 {
        shown.push_str(&format!("[+{more} marks]"));
    }
}

/// The code a character is written out as, the same as [`ui::visible_text`] writes.
fn code(letter: char) -> String {
    let point = u32::from(letter);
    if point > 0xffff {
        format!("\\u{{{point:x}}}")
    } else {
        format!("\\u{point:04x}")
    }
}

/// Breaks text into lines no wider than a width, at spaces where it can.
/// Inputs: text and a width above zero. Output: the lines; a newline always
/// breaks, a longer word is split between drawn characters, one wider than the
/// width is shown as `?`, and blank lines at the end are left out.
pub fn wrap(text: &str, limit: usize) -> Vec<String> {
    assert!(limit > 0);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        fill(paragraph, limit, &mut lines);
    }
    let kept = lines.iter().rposition(|line| !line.is_empty());
    lines.truncate(kept.map_or(0, |last| last + 1));
    lines
}

/// Adds the lines of one paragraph, at least one.
/// Inputs: text without newlines, the width and the lines so far. Output: none.
fn fill(paragraph: &str, limit: usize, lines: &mut Vec<String>) {
    let mut open = String::new();
    for word in paragraph.split(' ') {
        if !open.is_empty() {
            let before = open.len();
            open.push(' ');
            open.push_str(word);
            if width(&open) <= limit {
                continue;
            }
            open.truncate(before);
            lines.push(std::mem::take(&mut open));
        }
        open.push_str(shed(word, limit, lines));
    }
    lines.push(open);
}

/// Moves full lines off the front of a word until the rest fits, measuring it once.
/// Inputs: the word, the width and the lines so far. Output: the rest.
fn shed<'word>(word: &'word str, limit: usize, lines: &mut Vec<String>) -> &'word str {
    let span = Span::raw(word);
    let (mut start, mut cells) = (0, 0);
    for drawn in span.styled_graphemes(Style::default()) {
        let at = drawn.symbol.as_ptr() as usize - word.as_ptr() as usize;
        let wide = width(drawn.symbol);
        if cells + wide > limit && at > start {
            lines.push(word[start..at].to_owned());
            (start, cells) = (at, 0);
        }
        if wide > limit {
            lines.push("?".to_owned());
            start = at + drawn.symbol.len();
        } else {
            cells += wide;
        }
    }
    &word[start..]
}

/// Makes a line exactly one width.
/// Inputs: the line, the width and the glyph set for the ellipsis. Output: the
/// line filled with spaces, or cut short when it is too wide.
pub fn pad(mut line: Line<'static>, limit: usize, glyphs: &Glyphs) -> Line<'static> {
    let taken = line_width(&line);
    if taken == limit {
        return line;
    }
    if taken < limit {
        line.spans.push(blank(limit - taken));
        return Line::from(line.spans);
    }
    let mut room = limit;
    let mut kept = Vec::new();
    for span in line.spans {
        let cells = width(&span.content);
        if cells < room {
            room -= cells;
            kept.push(span);
            continue;
        }
        let more = [&*span.content, glyphs.ellipsis].concat();
        let end = cut(&more, room, glyphs.ellipsis);
        room = room.saturating_sub(width(&end));
        kept.push(Span::styled(end, span.style));
        break;
    }
    if room > 0 {
        kept.push(blank(room));
    }
    Line::from(kept)
}

/// A run of spaces. Input: how many. Output: the span.
fn blank(cells: usize) -> Span<'static> {
    Span::raw(" ".repeat(cells))
}

/// Sets one text at the left of a row and one against its right edge.
/// Inputs: total width, left, right and the glyph set. Output: a line of that
/// width; when both do not fit the left one is cut first.
pub fn row(
    limit: usize,
    left: Line<'static>,
    right: Line<'static>,
    glyphs: &Glyphs,
) -> Line<'static> {
    let room = limit.saturating_sub(line_width(&right));
    let left = if line_width(&left) > room {
        pad(left, room.saturating_sub(1), glyphs)
    } else {
        left
    };
    let gap = Line::from(blank(room.saturating_sub(line_width(&left))));
    pad(join([left, gap, right]), limit, glyphs)
}

/// Sets values side by side in columns of fixed widths.
/// Inputs: column widths, one value per column, the gap and the glyph set.
/// Output: one line with each value padded or cut to its column.
pub fn cells(
    widths: &[usize],
    values: Vec<Line<'static>>,
    gap: usize,
    glyphs: &Glyphs,
) -> Line<'static> {
    assert_eq!(widths.len(), values.len());
    let mut spans = Vec::new();
    for (column, (value, &limit)) in values.into_iter().zip(widths).enumerate() {
        if column > 0 {
            spans.push(blank(gap));
        }
        spans.append(&mut pad(value, limit, glyphs).spans);
    }
    Line::from(spans)
}

/// Puts lines one after another on one line.
/// Input: the parts. Output: their spans in order.
pub fn join(parts: impl IntoIterator<Item = Line<'static>>) -> Line<'static> {
    let mut spans = Vec::new();
    for mut part in parts {
        spans.append(&mut part.spans);
    }
    Line::from(spans)
}

/// One plain span in a role's style.
/// Inputs: text, role and theme. Output: the styled line.
pub fn styled(text: impl Into<String>, role: Role, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(text.into(), theme.style(role)))
}

/// Plain text of a line, for tests and copy.
/// Input: the line. Output: its characters without styles.
#[cfg(any(test, feature = "test-support"))]
pub fn plain(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[cfg(test)]
mod tests;
