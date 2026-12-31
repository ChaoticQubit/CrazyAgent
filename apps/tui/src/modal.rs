use crate::glyphs::Glyphs;
use crate::keys::Key;
use crate::render::MODAL_WIDTH_MIN;
use crate::text::{cut, join, line_width, pad, width};
use crate::theme::{Role, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::ops::Range;

/// The fewest area rows a modal scrolls in: the title, a marker above, one body row, a
/// marker below and the bottom border.
const SCROLL_ROWS_MIN: usize = 5;

/// Writes lines down an area from its first row, each cut at its width.
/// Inputs: buffer, area and lines. Output: none; lines past the last row are not drawn.
pub fn draw_lines(buffer: &mut Buffer, area: Rect, lines: &[Line<'static>], glyphs: &Glyphs) {
    let wide = usize::from(area.width);
    for (row, line) in (area.y..area.bottom()).zip(lines) {
        if line_width(line) > wide {
            let marked = pad(line.clone(), wide, glyphs);
            buffer.set_line(area.x, row, &marked, area.width);
        } else {
            buffer.set_line(area.x, row, line, area.width);
        }
    }
}

/// A modal box drawn over a dimmed screen.
/// Input: width, title, body lines and an optional top row. Output: drawn by
/// `Modal::draw`.
#[derive(Clone, Debug)]
pub struct Modal {
    pub width: u16,
    pub title: String,
    pub body: Vec<Line<'static>>,
    pub top: Option<u16>,
}

/// Where the window of a modal body taller than its area starts. The caller owns it, so it
/// outlives a modal rebuilt for a new width; a new page starts from `Scroll::default()`.
/// Input: keys through `Scroll::key` and the area through `Modal::draw_scrolled`, which
/// clamps the offset and records the page step and the largest offset. Output: the offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    offset: usize,
    step: usize,
    max: usize,
}

impl Scroll {
    /// The first body row the window shows. Output: the offset in body rows.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Moves the window by one key, by the geometry of the last draw: `PageUp` and
    /// `PageDown` by the window less one row, `Home` and `End` to the top and the bottom.
    /// The caller offers a key to the page first, a focused field and then a key a button
    /// declares, and passes here only a key nobody took. Input: the key. Output: true only
    /// when the body overflows and the offset changed.
    pub fn key(&mut self, key: &Key) -> bool {
        if self.max == 0 {
            return false;
        }
        let before = self.offset;
        self.offset = match key {
            Key::PageUp => self.offset.saturating_sub(self.step),
            Key::PageDown => self.offset.saturating_add(self.step).min(self.max),
            Key::Home => 0,
            Key::End => self.max,
            _ => return false,
        };
        assert!(self.offset <= self.max);
        self.offset != before
    }

    /// Fits the window to a body and an area, keeping the last one's page step and largest
    /// offset. Inputs: the body's rows and the area's rows. Output: the body rows to draw.
    fn window(&mut self, total: usize, rows: usize) -> Range<usize> {
        let hides = total + 2 > rows && rows >= 3;
        (self.step, self.max) = if hides && rows >= SCROLL_ROWS_MIN {
            (rows - 4, total - (rows - 3))
        } else {
            (0, 0)
        };
        self.offset = self.offset.min(self.max);
        assert!(self.step <= rows);
        if !hides {
            return 0..total;
        }
        let room = rows - 2 - usize::from(self.offset > 0);
        let left = total - self.offset;
        let shown = if left > room { room - 1 } else { left };
        assert!(shown <= left);
        self.offset..self.offset + shown
    }
}

impl Modal {
    /// Dims the body rows of the frame, then draws the bordered box centered, its title cut to
    /// the header's room so both corners stay. A box taller than the area keeps its bottom
    /// border and ends its body in an ellipsis line, so the owner sees that text is hidden.
    /// Inputs: buffer, full frame area, theme and glyphs. Output: the box area
    /// inside the border, for placing a cursor.
    pub fn draw(&self, buffer: &mut Buffer, area: Rect, theme: &Theme, glyphs: &Glyphs) -> Rect {
        self.draw_scrolled(buffer, area, theme, glyphs, &mut Scroll::default())
    }

    /// Draws the box as `Modal::draw` does, its body window starting at the scroll offset,
    /// first clamped so no row stays blank; an ellipsis line under the title or above the
    /// bottom border marks hidden rows, and a box under five cells wide draws nothing. Inputs:
    /// buffer, full frame area, theme, glyphs and the scroll, which takes this area's page
    /// step and largest offset. Output: the box area inside the border, empty when narrow.
    pub fn draw_scrolled(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        theme: &Theme,
        glyphs: &Glyphs,
        scroll: &mut Scroll,
    ) -> Rect {
        let width = self.width.min(area.width);
        if width < MODAL_WIDTH_MIN {
            *scroll = Scroll::default();
            return Rect::new(area.x, area.y, 0, 0);
        }
        let behind = Rect {
            y: area.y + 2,
            height: area.height.saturating_sub(4),
            ..area
        };
        buffer.set_style(behind, Style::reset().patch(theme.backdrop));
        let shown = scroll.window(self.body.len(), usize::from(area.height));
        let frame = Frame {
            cells: usize::from(width),
            theme,
            glyphs,
        };
        let mut lines = vec![frame.head(&self.title)];
        if shown.start > 0 {
            lines.push(frame.more());
        }
        let below = shown.end < self.body.len();
        lines.extend(self.body[shown].iter().map(|line| frame.side(line.clone())));
        if below {
            lines.push(frame.more());
        }
        lines.push(frame.foot());
        let boxed = self.placed(area, width, lines.len());
        for position in boxed.positions() {
            let cell = &mut buffer[position];
            cell.reset();
            cell.set_style(theme.paint.unwrap_or_default());
        }
        draw_lines(buffer, boxed, &lines, glyphs);
        Rect::new(
            boxed.x + 2,
            boxed.y + 1,
            boxed.width.saturating_sub(4),
            boxed.height.saturating_sub(2),
        )
    }

    /// Where the box goes: centred across, at the named top row or centred down, and never
    /// past the area. Inputs: the area, the box's width and its lines. Output: the box.
    fn placed(&self, area: Rect, width: u16, lines: usize) -> Rect {
        let height = u16::try_from(lines).map_or(area.height, |tall| tall.min(area.height));
        let spare = area.height - height;
        let down = self.top.unwrap_or(spare / 2).min(spare);
        Rect::new(
            area.x + (area.width - width) / 2,
            area.y + down,
            width,
            height,
        )
    }
}

/// The border of a box of one width.
struct Frame<'a> {
    cells: usize,
    theme: &'a Theme,
    glyphs: &'a Glyphs,
}

impl Frame<'_> {
    /// The top border with the title, cut so both corners stay.
    fn head(&self, title: &str) -> Line<'static> {
        let room = self.cells - 5;
        let title = cut(title, room, self.glyphs.ellipsis);
        assert!(width(&title) <= room);
        let rest = self.glyphs.hline.repeat(room - width(&title));
        Line::from(vec![
            self.edge([self.glyphs.top_left, self.glyphs.hline, " "].concat()),
            Span::styled(title, self.theme.heading),
            self.edge([" ", &rest, self.glyphs.top_right].concat()),
        ])
    }

    /// One row of the body between the sides.
    fn side(&self, line: Line<'static>) -> Line<'static> {
        let left = self.edge([self.glyphs.vline, " "].concat());
        let right = self.edge([" ", self.glyphs.vline].concat());
        join([
            Line::from(left),
            pad(line, self.cells - 4, self.glyphs),
            Line::from(right),
        ])
    }

    /// The row that says more rows are hidden this way.
    fn more(&self) -> Line<'static> {
        let style = self.theme.style(Role::Muted);
        self.side(Line::from(Span::styled(self.glyphs.ellipsis, style)))
    }

    fn foot(&self) -> Line<'static> {
        let run = self.glyphs.hline.repeat(self.cells - 2);
        let text = [self.glyphs.bottom_left, &run, self.glyphs.bottom_right].concat();
        Line::from(self.edge(text))
    }

    fn edge(&self, text: String) -> Span<'static> {
        Span::styled(text, self.theme.accent)
    }
}

#[cfg(test)]
mod tests;
