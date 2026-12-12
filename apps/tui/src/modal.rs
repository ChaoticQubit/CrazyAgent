use crate::glyphs::Glyphs;
use crate::keys::Key;
use crate::render::MODAL_WIDTH_MIN;
use crate::text::{cut, join, pad, width};
use crate::theme::{Role, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// The fewest area rows a modal scrolls in: the title, a marker above, one body row, a
/// marker below and the bottom border.
const SCROLL_ROWS_MIN: usize = 5;

/// Draws lines into an area, one per row, cut at the area's width.
/// Inputs: buffer, area and lines. Output: the rows drawn; extra lines are
/// dropped.
pub fn draw_lines(buffer: &mut Buffer, area: Rect, lines: &[Line<'static>]) {
    for (index, line) in lines.iter().take(area.height as usize).enumerate() {
        buffer.set_line(area.x, area.y + index as u16, line, area.width);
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
        let box_width = self.width.min(area.width);
        if box_width < MODAL_WIDTH_MIN {
            *scroll = Scroll::default();
            return Rect::new(area.x, area.y, 0, 0);
        }
        let dim = Style::reset().patch(theme.backdrop);
        for y in area.y + 2..area.y + area.height.saturating_sub(2) {
            for x in area.x..area.x + area.width {
                buffer[(x, y)].set_style(dim);
            }
        }
        let inner = box_width as usize - 4;
        let title = cut(&self.title, box_width as usize - 5, glyphs.ellipsis);
        assert!(width(&title) <= box_width as usize - 5);
        let title_room = box_width as usize - 5 - width(&title);
        let framed = |line: Line<'static>| {
            join([
                Line::from(Span::styled(format!("{} ", glyphs.vline), theme.accent)),
                pad(line, inner, glyphs),
                Line::from(Span::styled(format!(" {}", glyphs.vline), theme.accent)),
            ])
        };
        let marker = || {
            framed(Line::from(Span::styled(
                glyphs.ellipsis,
                theme.style(Role::Muted),
            )))
        };
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("{}{} ", glyphs.top_left, glyphs.hline),
                theme.accent,
            ),
            Span::styled(title, theme.heading),
            Span::styled(
                format!(" {}{}", glyphs.hline.repeat(title_room), glyphs.top_right),
                theme.accent,
            ),
        ])];
        let rows_max = usize::from(area.height);
        let total = self.body.len();
        let overflow = total + 2 > rows_max && rows_max >= 3;
        let (step, max) = if overflow && rows_max >= SCROLL_ROWS_MIN {
            (rows_max - 4, total - (rows_max - 3))
        } else {
            (0, 0)
        };
        scroll.offset = scroll.offset.min(max);
        scroll.step = step;
        scroll.max = max;
        assert!(scroll.offset <= scroll.max);
        assert!(scroll.step <= rows_max);
        if overflow {
            let offset = scroll.offset;
            let above = offset > 0;
            let room = rows_max - 2 - usize::from(above);
            let below = total - offset > room;
            let window = if below { room - 1 } else { total - offset };
            assert!(offset + window <= total);
            if above {
                lines.push(marker());
            }
            lines.extend(
                self.body[offset..offset + window]
                    .iter()
                    .cloned()
                    .map(framed),
            );
            if below {
                lines.push(marker());
            }
        } else {
            lines.extend(self.body.iter().cloned().map(framed));
        }
        lines.push(Line::from(Span::styled(
            format!(
                "{}{}{}",
                glyphs.bottom_left,
                glyphs.hline.repeat(box_width as usize - 2),
                glyphs.bottom_right
            ),
            theme.accent,
        )));
        assert!(!overflow || lines.len() == rows_max);
        let height = (lines.len() as u16).min(area.height);
        let x = area.x + (area.width - box_width) / 2;
        let y = area.y
            + self
                .top
                .unwrap_or((area.height.saturating_sub(height)) / 2)
                .min(area.height - height);
        let boxed = Rect::new(x, y, box_width, height);
        let base = theme.paint.unwrap_or_default();
        for row_y in boxed.y..boxed.y + boxed.height {
            for column in boxed.x..boxed.x + boxed.width {
                buffer[(column, row_y)].reset();
                buffer[(column, row_y)].set_style(base);
            }
        }
        draw_lines(buffer, boxed, &lines);
        Rect::new(
            x + 2,
            y + 1,
            box_width.saturating_sub(4),
            height.saturating_sub(2),
        )
    }
}

#[cfg(test)]
mod tests;
