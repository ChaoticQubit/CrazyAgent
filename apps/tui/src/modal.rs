use crate::glyphs::Glyphs;
use crate::text::{cut, join, pad, width};
use crate::theme::{Role, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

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

impl Modal {
    /// Dims the body rows of the frame, then draws the bordered box centered, its title cut to
    /// the header's room so both corners stay. A box taller than the area keeps its bottom
    /// border and ends its body in an ellipsis line, so the owner sees that text is hidden.
    /// Inputs: buffer, full frame area, theme and glyphs. Output: the box area
    /// inside the border, for placing a cursor.
    pub fn draw(&self, buffer: &mut Buffer, area: Rect, theme: &Theme, glyphs: &Glyphs) -> Rect {
        let dim = Style::reset().patch(theme.backdrop);
        for y in area.y + 2..area.y + area.height.saturating_sub(2) {
            for x in area.x..area.x + area.width {
                buffer[(x, y)].set_style(dim);
            }
        }
        let box_width = self.width.min(area.width);
        let inner = box_width as usize - 4;
        let title = cut(&self.title, box_width as usize - 5, glyphs.ellipsis);
        assert!(width(&title) <= box_width as usize - 5);
        let title_room = box_width as usize - 5 - width(&title);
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
        for line in &self.body {
            lines.push(join([
                Line::from(Span::styled(format!("{} ", glyphs.vline), theme.accent)),
                pad(line.clone(), inner, glyphs),
                Line::from(Span::styled(format!(" {}", glyphs.vline), theme.accent)),
            ]));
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
        let rows_max = usize::from(area.height);
        if lines.len() > rows_max && rows_max >= 3 {
            let bottom = lines.pop().expect("the box ends in its bottom border");
            lines.truncate(rows_max - 2);
            lines.push(join([
                Line::from(Span::styled(format!("{} ", glyphs.vline), theme.accent)),
                pad(
                    Line::from(Span::styled(glyphs.ellipsis, theme.style(Role::Muted))),
                    inner,
                    glyphs,
                ),
                Line::from(Span::styled(format!(" {}", glyphs.vline), theme.accent)),
            ]));
            lines.push(bottom);
            assert_eq!(lines.len(), rows_max);
        }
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
