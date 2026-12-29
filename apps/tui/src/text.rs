use super::glyphs::{Glyphs, Status};
use super::theme::{Role, Theme};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Display width of one character in terminal cells.
/// Input: the character. Output: 0, 1 or 2 cells as ratatui measures it.
pub fn char_width(character: char) -> usize {
    let mut buffer = [0u8; 4];
    Span::raw(&*character.encode_utf8(&mut buffer)).width()
}

/// Display width of a string in terminal cells.
/// Input: the text. Output: its width as ratatui draws it.
pub fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// Cuts text to a width, ending in the ellipsis glyph when anything was cut.
/// Inputs: text, width in cells and the ellipsis. Output: text no wider than
/// the width.
pub fn cut(text: &str, limit: usize, ellipsis: &str) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    if limit == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let cells = char_width(character);
        if used + cells > limit - 1 {
            break;
        }
        used += cells;
        out.push(character);
    }
    out.push_str(ellipsis);
    out
}

/// Wraps text on spaces to a width; words longer than the width are split.
/// Inputs: text and width. Output: lines no wider than the width, except that a
/// character wider than the width gets a line of its own; explicit newlines start
/// new lines; empty text gives no lines.
pub fn wrap(text: &str, limit: usize) -> Vec<String> {
    assert!(limit > 0);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        for word in paragraph.split(' ') {
            let candidate = if current.is_empty() {
                word.to_owned()
            } else {
                format!("{current} {word}")
            };
            if width(&candidate) <= limit {
                current = candidate;
                continue;
            }
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let mut rest = word;
            while width(rest) > limit {
                let mut used = 0;
                let split = rest
                    .char_indices()
                    .find(|(_, character)| {
                        used += char_width(*character);
                        used > limit
                    })
                    .map_or(rest.len(), |(index, character)| match index {
                        0 => character.len_utf8(),
                        _ => index,
                    });
                assert!(split > 0);
                lines.push(rest[..split].to_owned());
                rest = &rest[split..];
            }
            current = rest.to_owned();
        }
        lines.push(current);
    }
    while lines.last().is_some_and(String::is_empty) && lines.len() > 1 {
        lines.pop();
    }
    if lines.len() == 1 && lines[0].is_empty() {
        lines.clear();
    }
    lines
}

/// Pads or cuts a line to exactly one width.
/// Inputs: the line, the width and the glyph set for the ellipsis. Output: the
/// line with trailing spaces, or cut with an ellipsis when too wide.
pub fn pad(line: Line<'static>, limit: usize, glyphs: &Glyphs) -> Line<'static> {
    let current = line.width();
    if current == limit {
        return line;
    }
    if current < limit {
        let mut spans = line.spans;
        spans.push(Span::raw(" ".repeat(limit - current)));
        return Line::from(spans);
    }
    let mut spans = Vec::new();
    let mut used = 0;
    for span in line.spans {
        let span_width = span.width();
        if used + span_width < limit {
            used += span_width;
            spans.push(span);
            continue;
        }
        let room = limit - used;
        let text = cut(&span.content, room, glyphs.ellipsis);
        used += width(&text);
        spans.push(Span::styled(text, span.style));
        break;
    }
    if used < limit {
        spans.push(Span::raw(" ".repeat(limit - used)));
    }
    Line::from(spans)
}

/// Builds one row with text on the left and text aligned to the right edge.
/// Inputs: total width, left line and right line. Output: a line of exactly
/// that width; the left side is cut first when both do not fit.
pub fn row(
    limit: usize,
    left: Line<'static>,
    right: Line<'static>,
    glyphs: &Glyphs,
) -> Line<'static> {
    let right_width = right.width();
    let left = if left.width() + right_width > limit {
        pad(left, limit.saturating_sub(right_width + 1), glyphs)
    } else {
        left
    };
    let gap = limit.saturating_sub(left.width() + right_width);
    let mut spans = left.spans;
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right.spans);
    pad(Line::from(spans), limit, glyphs)
}

/// Lays out table cells at fixed widths with a gap between them.
/// Inputs: column widths, one line per column and the gap. Output: one line;
/// each cell is padded or cut to its width.
pub fn cells(
    widths: &[usize],
    values: Vec<Line<'static>>,
    gap: usize,
    glyphs: &Glyphs,
) -> Line<'static> {
    assert_eq!(widths.len(), values.len());
    let mut spans = Vec::new();
    let count = widths.len();
    for (index, (limit, value)) in widths.iter().zip(values).enumerate() {
        spans.extend(pad(value, *limit, glyphs).spans);
        if index + 1 < count {
            spans.push(Span::raw(" ".repeat(gap)));
        }
    }
    Line::from(spans)
}

/// Gives every span of a line one style, as selection and backdrop do.
/// Inputs: the line and the style. Output: the same text in that style.
pub fn restyle(line: Line<'static>, style: Style) -> Line<'static> {
    Line::from(
        line.spans
            .into_iter()
            .map(|span| Span::styled(span.content, style))
            .collect::<Vec<_>>(),
    )
}

/// Joins lines of spans into one line.
/// Input: the parts. Output: their spans in order.
pub fn join(parts: impl IntoIterator<Item = Line<'static>>) -> Line<'static> {
    Line::from(
        parts
            .into_iter()
            .flat_map(|line| line.spans)
            .collect::<Vec<_>>(),
    )
}

/// Indents every line by a number of spaces.
/// Inputs: lines and the indent. Output: the indented lines.
pub fn indent(lines: Vec<Line<'static>>, by: usize) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|line| join([Line::raw(" ".repeat(by)), line]))
        .collect()
}

/// A status word with its glyph, in its role's style.
/// Inputs: the word, theme and glyphs. Output: "✓ Signed in" styled; a word
/// with no status kind is shown plain.
pub fn status(word: &str, theme: &Theme, glyphs: &Glyphs) -> Line<'static> {
    match Status::of(word) {
        Some(kind) => Line::from(Span::styled(
            format!("{} {word}", glyphs.status(kind)),
            theme.style(kind.role()),
        )),
        None => Line::raw(word.to_owned()),
    }
}

/// One plain span in a role's style.
/// Inputs: text, role and theme. Output: the styled line.
pub fn styled(text: impl Into<String>, role: Role, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(text.into(), theme.style(role)))
}

/// A list row: focused rows get `> ` and the selection style across the full
/// width, remembered rows in an unfocused list get the dim selection style.
/// Inputs: content, width, whether selected and whether the list has focus.
/// Output: one line of exactly that width.
pub fn list_row(
    content: Line<'static>,
    limit: usize,
    selected: bool,
    focused: bool,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Line<'static> {
    let marker = if selected && focused { "> " } else { "  " };
    let line = pad(join([Line::raw(marker), content]), limit, glyphs);
    match (selected, focused) {
        (true, true) => restyle(line, theme.selection),
        (true, false) => restyle(line, theme.selection_dim),
        _ => line,
    }
}

/// Appends a scrollbar column to list lines.
/// Inputs: lines, total width including the bar, the first thumb row and the
/// thumb size. Output: lines with `█` for the thumb and `│` for the track.
pub fn with_bar(
    lines: Vec<Line<'static>>,
    limit: usize,
    top: usize,
    size: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let thumb = index >= top && index < top + size;
            join([
                pad(line, limit - 1, glyphs),
                Line::from(if thumb {
                    Span::styled(glyphs.thumb, theme.accent)
                } else {
                    Span::styled(glyphs.vline, theme.muted)
                }),
            ])
        })
        .collect()
}

/// Thumb position and size for a list window.
/// Inputs: visible rows, first visible row and total rows. Output: thumb top
/// and size in rows, at least one row.
pub fn thumb(visible: usize, offset: usize, total: usize) -> (usize, usize) {
    if total == 0 || visible == 0 {
        return (0, visible);
    }
    let size = ((visible * visible + total / 2) / total).clamp(1, visible);
    let top = if total <= visible {
        0
    } else {
        (offset * (visible - size) + (total - visible) / 2) / (total - visible)
    };
    (top.min(visible - size), size)
}

/// The code a screen shows in place of a problem that is not a plain engine code.
pub const UNPLAIN_CODE: &str = "engine_error_unplain";

/// The longest problem code a screen shows as it is.
const CODE_BYTES_MAX: usize = 96;

/// Says whether a problem is a plain engine code a screen may show.
/// Input: the problem. Output: true for 1 to 96 lowercase ASCII letters,
/// digits or underscores; anything else may be raw error text.
pub fn plain_code(problem: &str) -> bool {
    !problem.is_empty()
        && problem.len() <= CODE_BYTES_MAX
        && problem
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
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
