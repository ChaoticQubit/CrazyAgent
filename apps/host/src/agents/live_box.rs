//! Reads the input box a harness keeps at the end of its own screen: whether it is there to
//! take a message, and whether it already holds text. A question, a picker and a panel of
//! either harness stand where the box was, so a screen that shows the box hides none of them.
//! A list of commands or files is drawn above a box that stays.

/// The screen the output is drawn on to be read, larger than any view, so a view's own size
/// wraps nothing on it.
pub(super) const ROWS: u16 = 200;
const COLS: u16 = 500;

/// The rows at the end of a screen that hold Codex's lines under its input box, a long model
/// and folder line wrapped.
const CODEX_FOOT_ROWS: usize = 4;
/// Claude Code's line under its input box, idle and at work, without its spaces.
const BROKEN_FOOTERS: [&str; 2] = [
    "bypasspermissionson(shift+tabtocycle)",
    "bypasspermissionson(shift+tabtocycle)\u{b7}esctointerrupt",
];
/// What Claude Code shows for a while in place of that line once it has folded a paste, and
/// how the folded paste begins in the box.
const FOLDED_FOOTER: &str = "paste again to expand";
const FOLDED: &str = "[Pasted text #";

/// What Claude Code shows in place of that line in shell mode, which a message that begins
/// with [`SHELL_MARK`] turns on in either harness, along with that mark in the box.
const SHELL_FOOTER: &str = "! for shell mode";
pub(super) const SHELL_MARK: char = '!';

const CLAUDE_MARKS: [char; 2] = ['\u{276f}', '>'];
const CODEX_MARK: char = '\u{203a}';

/// What an input box holds. The program's own faint words in an empty box are nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Holds {
    Nothing,
    Text,
}

/// A terminal's output drawn on a screen to be read, with faint text shown as underlined,
/// since the screen keeps no faintness, and no other underline.
pub(super) struct Drawn {
    screen: vt100::Parser,
    /// The start of an escape sequence whose end was not printed yet.
    rest: Vec<u8>,
}

impl Drawn {
    /// Input: the output so far.
    pub(super) fn new(output: &[u8]) -> Self {
        let mut drawn = Self {
            screen: vt100::Parser::new(ROWS, COLS, 0),
            rest: Vec::new(),
        };
        drawn.add(output);
        drawn
    }

    /// Draws what was printed next, in whatever pieces it comes. Input: the output.
    pub(super) fn add(&mut self, output: &[u8]) {
        self.rest.extend(output);
        let whole = unfinished(&self.rest).unwrap_or(self.rest.len());
        let rest = self.rest.split_off(whole);
        let output = std::mem::replace(&mut self.rest, rest);
        self.screen.process(&faint_underlined(&output));
    }

    pub(super) fn screen(&self) -> &vt100::Screen {
        self.screen.screen()
    }
}

/// Where an escape sequence that the output ends inside of begins, if it ends in one.
fn unfinished(output: &[u8]) -> Option<usize> {
    let start = output.iter().rposition(|byte| *byte == b'\x1b')?;
    let ended = match &output[start + 1..] {
        [] => false,
        [b'[', rest @ ..] => rest.iter().any(|byte| (b'@'..=b'~').contains(byte)),
        _ => true,
    };
    (!ended).then_some(start)
}

/// The output with every colour sequence that turns faintness on or off turning an underline
/// on or off instead, and every other underline taken out.
fn faint_underlined(output: &[u8]) -> Vec<u8> {
    let mut drawn = Vec::with_capacity(output.len());
    let mut left = output;
    while let Some(start) = left.windows(2).position(|at| at == b"\x1b[") {
        let (before, sequence) = left.split_at(start);
        drawn.extend(before);
        let end = sequence[2..]
            .iter()
            .position(|byte| (b'@'..=b'~').contains(byte));
        let length = end.map_or(sequence.len(), |end| end + 3);
        let (sequence, after) = sequence.split_at(length);
        match sequence {
            [_, _, words @ .., b'm'] => drawn.extend(attributes(words)),
            _ => drawn.extend(sequence),
        }
        left = after;
    }
    drawn.extend(left);
    drawn
}

/// One colour sequence as [`faint_underlined`] writes it. Input: what stands between its
/// start and its `m`.
fn attributes(words: &[u8]) -> Vec<u8> {
    let mut kept: Vec<&[u8]> = Vec::new();
    let mut words = words.split(|byte| *byte == b';');
    while let Some(word) = words.next() {
        match word {
            b"38" | b"48" => {
                kept.push(word);
                let kind = words.next().unwrap_or_default();
                kept.push(kind);
                kept.extend(words.by_ref().take(if kind == b"2" { 3 } else { 1 }));
            }
            b"2" => kept.push(b"4"),
            b"22" => kept.extend([&b"22"[..], b"24"]),
            b"4" | b"21" | b"24" => {}
            _ if word.starts_with(b"4:") => {}
            _ => kept.push(word),
        }
    }
    if kept.is_empty() {
        return Vec::new();
    }
    [b"\x1b[", kept.join(&b';').as_slice(), b"m"].concat()
}

/// The rows of a screen without the spaces that end them.
fn rows(screen: &vt100::Screen) -> Vec<String> {
    let rows = screen.rows(0, COLS);
    rows.map(|row| row.trim_end().to_owned()).collect()
}

/// What the live input box at the end of a screen holds. Inputs: whether the harness is Codex,
/// the screen and whether the box may be in shell mode. Output: none where no such box is seen.
pub(super) fn holds(codex: bool, screen: &vt100::Screen, shell: bool) -> Option<Holds> {
    let rows = rows(screen);
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    if codex {
        codex_box(screen, &rows, shell)
    } else {
        claude_box(screen, &rows, shell)
    }
}

/// Whether a harness has started, so that a question it asks first is behind it. Codex draws
/// its box before it asks about the folder, and its model and folder line once it has started.
/// Inputs: whether the harness is Codex and the screen.
pub(super) fn started(codex: bool, screen: &vt100::Screen) -> bool {
    let rows = rows(screen);
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    !codex || model_line(&rows).is_some()
}

/// Claude Code's box: two rules that start at the edge of the screen, where no later line of a
/// draft does, the mark of a message in the first row between them and one of the lines known
/// to stand under it as the last on the screen. A text taller than the box has its first rows
/// and that mark out of sight, and the upper rule says so; in a low terminal nothing but rows
/// of that text and the lower rule, or only some of those rows, stand under it.
fn claude_box(screen: &vt100::Screen, rows: &[&str], shell: bool) -> Option<Holds> {
    let last = rows.iter().rposition(|row| shown(row))?;
    let inner = |row: &&str| row.is_empty() || row.starts_with("  ");
    let above = rows.iter().rposition(|row| scrolled(row));
    let end = if ruled(rows[last]) { last } else { last + 1 };
    if above.is_some_and(|above| above + 1 < end && rows[above + 1..end].iter().all(inner)) {
        return Some(Holds::Text);
    }
    let folded = rows[last].trim() == FOLDED_FOOTER;
    let stands = folded || (shell && rows[last].trim() == SHELL_FOOTER);
    let foot = footer(rows).or(stands.then_some(last))?;
    let bottom = rows[..foot].iter().rposition(|row| shown(row))?;
    let top = rows[..bottom].iter().rposition(|row| ruled(row))?;
    let within = &rows[top + 1..bottom];
    let first = within.first()?;
    if !ruled(rows[bottom]) || (folded && !within.iter().any(|row| row.contains(FOLDED))) {
        return None;
    }
    if scrolled(rows[top]) {
        return Some(Holds::Text);
    }
    let sided = rows[top].starts_with('\u{256d}');
    let edge = |each: &char| *each == ' ' || (sided && *each == '\u{2502}');
    let before = first.chars().take_while(edge).count();
    let mark = first.chars().nth(before)?;
    let marked = CLAUDE_MARKS.contains(&mark) || (shell && mark == SHELL_MARK);
    marked.then(|| held(screen, top + 1..bottom, before + 1, sided))
}

/// Codex's box: the rows from its mark at the edge of the screen on, with the cursor shown
/// inside, which Codex hides while it asks. Under it stands its model and folder line, or a
/// rule as above it where that line is cut short.
fn codex_box(screen: &vt100::Screen, rows: &[&str], shell: bool) -> Option<Holds> {
    let at = usize::from(screen.cursor_position().0);
    if screen.hide_cursor() || at >= rows.len() {
        return None;
    }
    let inner = |row: &&str| row.is_empty() || row.starts_with("  ");
    let top = rows[..=at].iter().rposition(|row| !inner(row))?;
    let mark = rows[top].chars().next()?;
    if mark != CODEX_MARK && !(shell && mark == SHELL_MARK) {
        return None;
    }
    let line = model_line(rows).filter(|line| *line > at);
    let under = rows[at + 1..].iter().position(|row| !inner(row));
    let rule = under
        .map(|under| at + 1 + under)
        .filter(|under| ruled(rows[*under]));
    let between = rule.is_some() && top > 0 && ruled(rows[top - 1]);
    if line.is_none() && !between {
        return None;
    }
    let end = rule.into_iter().chain(line).min()?;
    Some(held(screen, top..end, 1, false))
}

/// Codex's model and folder line, among the last rows of a screen.
fn model_line(rows: &[&str]) -> Option<usize> {
    let foot = rows.iter().enumerate().filter(|(_, row)| shown(row)).rev();
    foot.take(CODEX_FOOT_ROWS)
        .filter(|(_, row)| row.contains(" \u{b7} /") || row.contains(" \u{b7} ~"))
        .map(|(at, _)| at)
        .last()
}

/// What the cells of a box hold. Claude Code draws its cursor over the first of its own faint
/// words, so one letter with nothing but faint ones after it counts as faint. Inputs: the
/// screen, the rows, the column after the mark and whether the rows have sides.
fn held(screen: &vt100::Screen, rows: std::ops::Range<usize>, mark: usize, sided: bool) -> Holds {
    let place = |at: usize| u16::try_from(at).expect("a row of the screen");
    let cells = rows.flat_map(|row| (0..COLS).map(move |column| (place(row), column)));
    let mut plain = cells.skip(mark).filter_map(|(row, column)| {
        let cell = screen.cell(row, column)?;
        let text = cell.contents();
        let side = sided && text == "\u{2502}";
        (!text.trim().is_empty() && !side).then_some(cell)
    });
    let Some(start) = plain.next() else {
        return Holds::Nothing;
    };
    let mut faint = plain.map(vt100::Cell::underline).peekable();
    let begun = start.underline() || (start.inverse() && faint.peek().is_some());
    if begun && faint.all(|each| each) {
        Holds::Nothing
    } else {
        Holds::Text
    }
}

/// Whether a row of a screen shows anything.
pub(super) fn shown(row: &str) -> bool {
    !row.trim().is_empty()
}

/// Whether a row is the upper or lower rule of an input box.
fn ruled(row: &str) -> bool {
    row.starts_with(['\u{2500}', '\u{256d}', '\u{2570}'])
        && row
            .trim_end()
            .ends_with(['\u{2500}', '\u{256e}', '\u{256f}'])
}

/// Whether the upper rule of Claude Code's box says that rows of its text are above it.
fn scrolled(rule: &str) -> bool {
    if !ruled(rule) {
        return false;
    }
    let count = rule
        .trim_matches(['\u{2500}', ' '])
        .strip_prefix("\u{2191} ")
        .and_then(|words| words.strip_suffix(" more"));
    count.is_some_and(|count| !count.is_empty() && count.bytes().all(|each| each.is_ascii_digit()))
}

/// Where Claude Code's line under its input box starts: the last row that shows anything, when
/// it says permissions are bypassed, or the row a narrow terminal broke that exact line at. The
/// same words higher up are only words. Input: the rows of a screen.
pub(super) fn footer(rows: &[&str]) -> Option<usize> {
    let last = rows.iter().rposition(|row| shown(row))?;
    let words = |row: &&str| {
        let row = row.trim_start_matches(|each: char| !each.is_alphanumeric());
        row.starts_with("bypass permissions on")
    };
    if words(&rows[last]) {
        return Some(last);
    }
    let first = rows[..last].iter().rposition(words)?;
    let line: String = rows[first..=last].concat();
    let line: String = line
        .trim_start_matches(|each: char| !each.is_alphanumeric())
        .split_whitespace()
        .collect();
    BROKEN_FOOTERS.contains(&line.as_str()).then_some(first)
}

#[cfg(test)]
pub(super) mod tests;
