use super::style::{Theme, blend};
use crate::pane::Replies;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{RenderableContent, Term};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use unicode_width::UnicodeWidthChar;

/// The most zero-width characters one cell gives the accessibility text; more are dropped.
pub const ZERO_WIDTH_MAX: usize = 4;

/// The size of one cell and the padding in physical pixels, the display scale and the
/// first screen row the view draws, which turn cells into view points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub cell: (f64, f64),
    pub pad: f64,
    pub scale: f64,
    pub top: usize,
}

/// The cells a character takes in the terminal grid: 0 when zero-width, else 1 or 2, since
/// the grid draws every character wider than one cell (U+17D8 is 3) across two cells.
/// Input: the character. Output: its cells.
pub fn char_cells(c: char) -> usize {
    c.width().unwrap_or(0).min(2)
}

/// A fixed grid size for a terminal: no scrollback beyond the screen.
pub struct GridSize {
    pub columns: usize,
    pub lines: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

/// A run of cells in one row that share colour and style: `cells` cells from `column` on,
/// one character per cell; or one cell group drawn as a whole, a wide character over two
/// cells (`wide`) or a character with its zero-width characters, such as combining marks,
/// variation selectors and joiners (`cluster`).
pub struct Span {
    pub text: String,
    pub column: usize,
    pub cells: usize,
    pub wide: bool,
    pub cluster: bool,
    pub fg: Rgb,
    pub bold: bool,
    pub italic: bool,
}

/// A background rectangle: a run of cells in one row with a non-default background.
pub struct Fill {
    pub row: usize,
    pub column: usize,
    pub width: usize,
    pub color: Rgb,
}

/// The cursor a frame draws: its cell and shape. A block is drawn into the cell's colours;
/// the other shapes are drawn over the cell in the theme's cursor colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub column: usize,
    pub shape: CursorShape,
}

/// What one frame draws: the spans of every row, a hash per row to skip unchanged rows, the
/// background fills, the cursor and the marked text's cells.
pub struct Frame {
    pub rows: Vec<Vec<Span>>,
    pub keys: Vec<u64>,
    pub fills: Vec<Fill>,
    pub cursor: Option<Cursor>,
    pub preedit: Option<Preedit>,
}

/// The cells marked text (an input method's composition) covers: its row, first column and
/// width in cells, underlined by the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preedit {
    pub row: usize,
    pub column: usize,
    pub cells: usize,
}

/// The xterm 256-colour palette entry for an index, with the theme's 16 colours first.
/// Inputs: the index and the theme. Output: the colour.
pub fn indexed(index: u8, theme: &Theme) -> Rgb {
    if index < 16 {
        return theme.ansi[usize::from(index)];
    }
    let value = if index < 232 {
        let level = |n: u8| if n == 0 { 0 } else { 55 + u32::from(n) * 40 };
        let cube = index - 16;
        (level(cube / 36) << 16) | (level(cube / 6 % 6) << 8) | level(cube % 6)
    } else {
        let gray = 8 + u32::from(index - 232) * 10;
        (gray << 16) | (gray << 8) | gray
    };
    assert!(value <= 0xffffff);
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

/// The colour a cell colour shows as, with the terminal's own overrides first.
fn resolve(color: Color, colors: &Colors, theme: &Theme) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => {
            colors[usize::from(index)].unwrap_or_else(|| indexed(index, theme))
        }
        Color::Named(name) => {
            let slot = name as usize;
            if let Some(rgb) = colors[slot] {
                return rgb;
            }
            let dims = NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize;
            match name {
                NamedColor::Background => theme.background,
                NamedColor::Cursor => theme.cursor,
                NamedColor::DimForeground => blend(theme.foreground, 0.5, theme.background),
                _ if slot < 16 => theme.ansi[slot],
                _ if dims.contains(&slot) => {
                    let base = theme.ansi[slot - NamedColor::DimBlack as usize];
                    blend(base, 0.5, theme.background)
                }
                _ => theme.foreground,
            }
        }
    }
}

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x0000_0100_0000_01b3)
}

/// The colours one cell draws in, as the xterm panel draws them: bold base colours take
/// their bright twin, inverse swaps, the block cursor is the cursor over its accent, faint
/// is half foreground, hidden is the background, selection lies over the background.
/// Inputs: the cell, the palette, the theme, whether the block cursor is on it and whether
/// it is selected. Output: (foreground, background).
fn cell_colors(
    cell: &Cell,
    colors: &Colors,
    theme: &Theme,
    block: bool,
    selected: bool,
) -> (Rgb, Rgb) {
    let bold = cell.flags.contains(Flags::BOLD);
    let fg_color = match cell.fg {
        Color::Named(name) if bold && (name as usize) < 8 => Color::Indexed(name as u8 + 8),
        Color::Indexed(index) if bold && index < 8 => Color::Indexed(index + 8),
        color => color,
    };
    let (mut fg, mut bg) = (
        resolve(fg_color, colors, theme),
        resolve(cell.bg, colors, theme),
    );
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if block {
        (fg, bg) = (theme.cursor_accent, theme.cursor);
    }
    if cell.flags.contains(Flags::DIM) {
        fg = blend(fg, 0.5, bg);
    }
    if cell.flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    if selected {
        bg = blend(theme.selection, theme.selection_alpha, bg);
    }
    assert!(!cell.flags.contains(Flags::HIDDEN) || selected || fg == bg);
    assert!(!block || selected || bg == theme.cursor);
    (fg, bg)
}

/// Where the cursor shows on screen, if it does: its row, column and shape. Inputs: the
/// terminal's renderable content, the screen lines and whether the blink shows it now.
fn cursor_at(content: &RenderableContent<'_>, lines: usize, shown: bool) -> Option<Cursor> {
    let shape = content.cursor.shape;
    if !shown || shape == CursorShape::Hidden {
        return None;
    }
    let row = usize::try_from(content.cursor.point.line.0 + content.display_offset as i32).ok()?;
    let column = content.cursor.point.column.0;
    (row < lines).then_some(Cursor { row, column, shape })
}

/// Where marked text goes: the terminal cursor cell (followed even while the cursor is
/// hidden, as input methods expect), clipped to the cells left in the row; zero-width
/// characters are not drawn, since a span cell holds one character. Inputs: the marked
/// text, the cursor point, the display offset and the screen size. Output: the marked cells
/// and the text that fits, or none when nothing is marked or the cursor is off the screen.
fn place_marked(
    marked: Option<&str>,
    point: Point,
    offset: i32,
    size: (usize, usize),
) -> Option<(Preedit, String)> {
    let (columns, lines) = size;
    assert!(columns > 0 && lines > 0);
    let marked = marked.filter(|text| !text.is_empty())?;
    let row = usize::try_from(point.line.0 + offset)
        .ok()
        .filter(|row| *row < lines)?;
    let column = point.column.0.min(columns - 1);
    let room = columns - column;
    let mut text = String::new();
    let mut cells = 0usize;
    for c in marked.chars() {
        let width = char_cells(c);
        assert!(width <= 2);
        if width == 0 {
            continue;
        }
        if cells + width > room {
            break;
        }
        text.push(c);
        cells += width;
    }
    if cells == 0 {
        return None;
    }
    assert!(column + cells <= columns);
    Some((Preedit { row, column, cells }, text))
}

/// Adds one cell's background to the fills, widening the last fill when it is the cell to
/// its left in the same colour. Inputs: the fills, the cell's row and column, its colour.
fn push_fill(fills: &mut Vec<Fill>, row: usize, column: usize, color: Rgb) {
    let count = fills.len();
    match fills.last_mut() {
        Some(f) if f.row == row && f.column + f.width == column && f.color == color => f.width += 1,
        _ => fills.push(Fill {
            row,
            column,
            width: 1,
            color,
        }),
    }
    assert!(fills.len() == count || fills.len() == count + 1);
}

/// Appends one cell's character to a row's spans and folds it into the row's key: a plain
/// narrow character joins the span it continues; a wide one, or one with zero-width
/// characters after it (the first `ZERO_WIDTH_MAX` only), is its own span. Inputs: the row's
/// spans and key, the character and its zero-width characters, its colour and (bold,
/// italic, marked), its column and wide.
fn push_char(
    spans: &mut Vec<Span>,
    key: &mut u64,
    (c, zero): (char, &[char]),
    (fg, (bold, italic, marked)): (Rgb, (bool, bool, bool)),
    (column, wide): (usize, bool),
) {
    let count = spans.len();
    let zero = &zero[..zero.len().min(ZERO_WIDTH_MAX)];
    assert!(zero.len() <= ZERO_WIDTH_MAX);
    let packed = (u64::from(fg.r) << 16) | (u64::from(fg.g) << 8) | u64::from(fg.b);
    let flags = (u64::from(bold) << 24) | (u64::from(italic) << 25) | (u64::from(marked) << 26);
    *key = mix(mix(*key, c as u64), packed | flags);
    *key = zero.iter().fold(*key, |key, mark| mix(key, *mark as u64));
    let cluster = !zero.is_empty();
    match spans.last_mut() {
        Some(s)
            if !wide
                && !cluster
                && !s.wide
                && !s.cluster
                && s.column + s.cells == column
                && (s.fg, s.bold, s.italic) == (fg, bold, italic) =>
        {
            s.text.push(c);
            s.cells += 1;
        }
        _ => spans.push(Span {
            text: std::iter::once(c).chain(zero.iter().copied()).collect(),
            column,
            cells: if wide { 2 } else { 1 },
            wide,
            cluster,
            fg,
            bold,
            italic,
        }),
    }
    assert!(spans.len() == count || spans.len() == count + 1);
    assert!(
        spans
            .last()
            .is_some_and(|s| s.column + s.cells == column + 1 + usize::from(wide))
    );
}

/// Builds the frame for the visible screen. Inputs: the terminal, the theme, whether the
/// cursor shows now (false in a blink's off phase) and the marked text, if any. Output:
/// rows, fills, the cursor and the marked text's cells; wide-character spacer cells add no
/// text, and marked text replaces the cells from the terminal cursor on (clipped at the row
/// end, in the foreground on the background, the cursor hidden while it shows).
pub fn frame(
    term: &Term<Replies>,
    theme: &Theme,
    cursor_shown: bool,
    marked: Option<&str>,
) -> Frame {
    let content = term.renderable_content();
    let lines = term.screen_lines();
    let offset = content.display_offset as i32;
    let size = (term.columns(), lines);
    let overlay = place_marked(marked, content.cursor.point, offset, size);
    let cursor = cursor_at(&content, lines, cursor_shown && overlay.is_none());
    let mut rows: Vec<Vec<Span>> = (0..lines).map(|_| Vec::new()).collect();
    let mut keys = vec![0xcbf2_9ce4_8422_2325u64; lines];
    let mut fills: Vec<Fill> = Vec::new();
    let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    let selection = content.selection;
    for indexed in content.display_iter {
        let row = usize::try_from(indexed.point.line.0 + offset).unwrap_or(usize::MAX);
        assert!(row < lines, "display row inside the screen");
        let column = indexed.point.column.0;
        if let Some((cells, text)) = overlay.as_ref()
            && cells.row == row
            && (cells.column..cells.column + cells.cells).contains(&column)
        {
            if column == cells.column {
                let mut at = cells.column;
                for c in text.chars() {
                    let wide = char_cells(c) == 2;
                    let style = (false, false, true);
                    let fg = theme.foreground;
                    let place = (at, wide);
                    push_char(&mut rows[row], &mut keys[row], (c, &[]), (fg, style), place);
                    at += 1 + usize::from(wide);
                }
                assert_eq!(at, cells.column + cells.cells);
            }
            continue;
        }
        let cell = indexed.cell;
        let block = cursor
            .is_some_and(|c| c.shape == CursorShape::Block && (c.row, c.column) == (row, column));
        let selected = selection.is_some_and(|range| range.contains(indexed.point));
        let (fg, bg) = cell_colors(cell, content.colors, theme, block, selected);
        if bg != theme.background {
            push_fill(&mut fills, row, column, bg);
        }
        if cell.flags.intersects(spacer) {
            continue;
        }
        let style = (
            cell.flags.contains(Flags::BOLD),
            cell.flags.contains(Flags::ITALIC),
            false,
        );
        let text = (cell.c, cell.zerowidth().unwrap_or(&[]));
        let at = (column, cell.flags.contains(Flags::WIDE_CHAR));
        push_char(&mut rows[row], &mut keys[row], text, (fg, style), at);
    }
    let preedit = overlay.map(|(cells, _)| cells);
    assert_eq!(rows.len(), lines);
    assert!(cursor.is_none_or(|c| c.row < lines));
    assert!(preedit.is_none() || cursor.is_none());
    assert!(rows.iter().flatten().all(|s| !s.wide || s.cells == 2));
    Frame {
        rows,
        keys,
        fills,
        cursor,
        preedit,
    }
}

/// The first row a view `shown` rows tall draws of its screen: none cut when the screen
/// fits, else the rows that end at the cursor's row, so the cursor stays in view; a cursor
/// scrolled out of view counts as the last row. Inputs: the screen and how many rows the
/// view fits. Output: the row.
pub fn top_row(term: &Term<Replies>, shown: usize) -> usize {
    assert!(shown >= 1);
    let lines = term.screen_lines();
    if shown >= lines {
        return 0;
    }
    let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
    let line = term.grid().cursor.point.line.0.saturating_add(offset);
    let row = usize::try_from(line).unwrap_or(0).min(lines - 1);
    let top = (row + 1).saturating_sub(shown).min(lines - shown);
    assert!(top + shown <= lines && (top..top + shown).contains(&row));
    top
}

/// Keeps `shown` rows of a frame from row `top` on, for a view whose pane holds more rows
/// than it fits: the rows, their keys, fills, cursor and marked text move up by `top`, and
/// what lies outside is dropped. Inputs: the frame, the first row kept and how many.
/// Output: the frame of those rows.
pub fn clipped(frame: Frame, top: usize, shown: usize) -> Frame {
    assert!(shown >= 1 && top + shown <= frame.rows.len());
    let kept = top..top + shown;
    let fills = frame
        .fills
        .into_iter()
        .filter(|fill| kept.contains(&fill.row))
        .map(|fill| Fill {
            row: fill.row - top,
            ..fill
        })
        .collect();
    let cursor = frame
        .cursor
        .filter(|cursor| kept.contains(&cursor.row))
        .map(|cursor| Cursor {
            row: cursor.row - top,
            ..cursor
        });
    let preedit = frame
        .preedit
        .filter(|cells| kept.contains(&cells.row))
        .map(|cells| Preedit {
            row: cells.row - top,
            ..cells
        });
    let clipped = Frame {
        keys: frame.keys[kept.clone()].to_vec(),
        rows: frame.rows.into_iter().skip(top).take(shown).collect(),
        fills,
        cursor,
        preedit,
    };
    assert!(clipped.rows.len() == shown && clipped.keys.len() == shown);
    clipped
}

/// The plain text of each row, for the rows that check a frame. Input: the frame. Output:
/// one string per row, trailing spaces trimmed.
#[cfg(test)]
pub fn text_rows(frame: &Frame) -> Vec<String> {
    let rows: Vec<String> = frame
        .rows
        .iter()
        .map(|spans| {
            spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    assert_eq!(rows.len(), frame.rows.len());
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    fn screen(bytes: &[u8]) -> Term<Replies> {
        let size = GridSize {
            columns: 10,
            lines: 2,
        };
        let mut term = Term::new(Config::default(), &size, Replies::default());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes);
        term
    }

    /// V243-PANE-SIZE-ACROSS-WINDOWS: a view shorter than its pane draws the rows that end at
    /// the cursor's row, with their fills (the red run and the block cursor's cell) and the
    /// cursor moved up with them; a view its pane fits draws every row from the top.
    #[test]
    fn a_clipped_view_draws_the_rows_that_end_at_the_cursor() {
        let size = GridSize {
            columns: 10,
            lines: 6,
        };
        let mut term = Term::new(Config::default(), &size, Replies::default());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"r0\r\nr1\r\nr2\r\n\x1b[41mr3\x1b[0m\r\nr4");
        let theme = Theme::default();
        assert_eq!(
            top_row(&term, 6),
            0,
            "a view the pane fits starts at the top"
        );
        assert_eq!(top_row(&term, 9), 0);
        let top = top_row(&term, 3);
        assert_eq!(top, 2, "rows 2 to 4, the cursor's row last");
        let shown = clipped(frame(&term, &theme, true, None), top, 3);
        assert_eq!(text_rows(&shown), ["r2", "r3", "r4"]);
        let fills: Vec<(usize, usize, usize)> = shown
            .fills
            .iter()
            .map(|fill| (fill.row, fill.column, fill.width))
            .collect();
        assert_eq!(
            fills,
            [(1, 0, 2), (2, 2, 1)],
            "the red run, then the block cursor"
        );
        assert_eq!(
            shown.cursor.map(|cursor| (cursor.row, cursor.column)),
            Some((2, 2))
        );
        let full = frame(&term, &theme, true, None);
        assert_eq!(text_rows(&clipped(full, 0, 6)).len(), 6);
    }

    #[test]
    fn palette_corners() {
        let theme = Theme::default();
        assert_eq!(indexed(16, &theme), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(
            indexed(231, &theme),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(indexed(232, &theme), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(
            indexed(255, &theme),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
        assert_eq!(indexed(1, &theme), theme.ansi[1]);
    }

    #[test]
    fn cells_draw_in_the_theme_colours() {
        let theme = Theme::default();
        let term = screen(b"\x1b[1;31mA\x1b[0;31mB\x1b[0;7mC\x1b[0mD");
        let frame = frame(&term, &theme, true, None);
        let fg: Vec<Rgb> = frame.rows[0].iter().map(|s| s.fg).collect();
        let (back, fore) = (theme.background, theme.foreground);
        assert_eq!(theme.cursor_accent, back);
        assert_eq!(
            fg,
            vec![theme.ansi[9], theme.ansi[1], back, fore, back, fore]
        );
        let cells: Vec<(usize, usize)> =
            frame.rows[0].iter().map(|s| (s.column, s.cells)).collect();
        assert_eq!(cells, vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 5)]);
        assert_eq!(
            frame.rows[0]
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>(),
            "ABCD      "
        );
        let fills: Vec<(usize, usize, Rgb)> = frame
            .fills
            .iter()
            .map(|f| (f.column, f.width, f.color))
            .collect();
        assert_eq!(fills, vec![(2, 1, theme.foreground), (4, 1, theme.cursor)]);
        let cursor = Cursor {
            row: 0,
            column: 4,
            shape: CursorShape::Block,
        };
        assert_eq!(frame.cursor, Some(cursor));
    }

    #[test]
    fn a_wide_character_is_its_own_two_cell_span() {
        let theme = Theme::default();
        let term = screen("a\u{4e2d}b".as_bytes());
        let frame = frame(&term, &theme, false, None);
        let spans: Vec<(&str, usize, usize, bool)> = frame.rows[0]
            .iter()
            .map(|s| (s.text.as_str(), s.column, s.cells, s.wide))
            .collect();
        let wide = ("\u{4e2d}", 1, 2, true);
        assert_eq!(
            spans,
            vec![("a", 0, 1, false), wide, ("b      ", 3, 7, false)]
        );
    }

    #[test]
    fn zero_width_characters_stay_in_their_cell_and_change_the_row_key() {
        let theme = Theme::default();
        let marked = frame(
            &screen("e\u{301}x\u{2764}\u{fe0f}y".as_bytes()),
            &theme,
            false,
            None,
        );
        let plain = frame(&screen("ex\u{2764}y".as_bytes()), &theme, false, None);
        let spans: Vec<(&str, usize, usize, bool)> = marked.rows[0]
            .iter()
            .map(|s| (s.text.as_str(), s.column, s.cells, s.cluster))
            .collect();
        assert_eq!(
            spans,
            vec![
                ("e\u{301}", 0, 1, true),
                ("x", 1, 1, false),
                ("\u{2764}\u{fe0f}", 2, 1, true),
                ("y      ", 3, 7, false),
            ]
        );
        assert_ne!(marked.keys[0], plain.keys[0]);
        assert_eq!(text_rows(&marked)[0], "e\u{301}x\u{2764}\u{fe0f}y");
        assert_eq!(text_rows(&plain)[0], "ex\u{2764}y");
    }

    #[test]
    fn a_cell_keeps_at_most_zero_width_max_marks_in_its_text_and_row_key() {
        let most = crate::screen::ZERO_WIDTH_MAX;
        let theme = Theme::default();
        let flood = format!("e{}x", "\u{301}".repeat(200));
        let held = format!("e{}x", "\u{301}".repeat(most));
        let flood = frame(&screen(flood.as_bytes()), &theme, false, None);
        let held = frame(&screen(held.as_bytes()), &theme, false, None);
        let first = &flood.rows[0][0];
        assert!(first.cluster);
        assert_eq!(first.text.chars().count(), 1 + most);
        assert_eq!(first.text, held.rows[0][0].text);
        assert_eq!(flood.keys[0], held.keys[0]);
        assert_eq!(flood.rows[0][1].column, 1);
    }

    #[test]
    fn a_blink_off_phase_hides_the_cursor_and_its_block() {
        let theme = Theme::default();
        let term = screen(b"AB");
        let frame = frame(&term, &theme, false, None);
        assert_eq!(frame.cursor, None);
        assert!(frame.fills.is_empty());
        let shown = super::frame(&term, &theme, true, None);
        assert_ne!(shown.keys[0], frame.keys[0]);
    }

    fn sized(columns: usize, lines: usize, bytes: &[u8]) -> Term<Replies> {
        let size = GridSize { columns, lines };
        let mut term = Term::new(Config::default(), &size, Replies::default());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes);
        term
    }

    #[test]
    fn marked_text_replaces_cells_from_the_cursor_and_changes_only_its_row_key() {
        let theme = Theme::default();
        let term = sized(10, 3, b"ab\r\ncd");
        let plain = frame(&term, &theme, true, None);
        assert_eq!(plain.preedit, None);
        assert_eq!(plain.cursor.map(|c| (c.row, c.column)), Some((1, 2)));
        let marked = frame(&term, &theme, true, Some("\u{306b}x"));
        assert_eq!(text_rows(&marked), vec!["ab", "cd\u{306b}x", ""]);
        assert_eq!(marked.keys[0], plain.keys[0]);
        assert_ne!(marked.keys[1], plain.keys[1]);
        assert_eq!(marked.keys[2], plain.keys[2]);
        let cells = Preedit {
            row: 1,
            column: 2,
            cells: 3,
        };
        assert_eq!(marked.preedit, Some(cells));
        assert_eq!(marked.cursor, None);
        assert!(marked.fills.is_empty());
        let long = frame(&term, &theme, true, Some(&"\u{754c}".repeat(5)));
        assert_eq!(text_rows(&long)[1], format!("cd{}", "\u{754c}".repeat(4)));
        assert_eq!(long.preedit.map(|p| p.cells), Some(8));
        assert!(frame(&term, &theme, true, Some("")).preedit.is_none());
    }

    #[test]
    fn marked_text_covers_the_text_under_it_and_follows_a_hidden_cursor() {
        let theme = Theme::default();
        let over = frame(&sized(10, 2, b"abcd\x1b[1;2H"), &theme, true, Some("x"));
        assert_eq!(text_rows(&over)[0], "axcd");
        assert_eq!(
            over.preedit.map(|p| (p.row, p.column, p.cells)),
            Some((0, 1, 1))
        );
        let hidden = frame(&sized(10, 2, b"\x1b[?25lab"), &theme, true, Some("y"));
        assert_eq!(text_rows(&hidden)[0], "aby");
        assert_eq!(hidden.preedit.map(|p| p.column), Some(2));
        let blink = frame(&sized(10, 2, b"ab"), &theme, false, Some("z"));
        assert_eq!(text_rows(&blink)[0], "abz");
        assert_eq!(blink.cursor, None);
    }

    #[test]
    fn a_marked_character_wider_than_two_cells_takes_two_like_the_grid() {
        let theme = Theme::default();
        let typed = frame(&sized(10, 2, "\u{17D8}x".as_bytes()), &theme, true, None);
        assert_eq!(typed.cursor.map(|c| c.column), Some(3));
        let marked = frame(&sized(10, 2, b"ab"), &theme, true, Some("\u{17D8}x"));
        assert_eq!(text_rows(&marked)[0], "ab\u{17D8}x");
        assert_eq!(marked.preedit.map(|p| (p.column, p.cells)), Some((2, 3)));
        let wide = marked.rows[0].iter().find(|s| s.column == 2);
        assert!(wide.is_some_and(|s| s.wide && s.cells == 2));
    }
}
