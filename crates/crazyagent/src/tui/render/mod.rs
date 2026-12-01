use ::ui::{Component, DEPTH_MAX, DESKTOP_ONLY_LINE, Direction, KeyHint, Page, Tone};
use ratatui::text::Line;

use super::frame::Modal;
use super::glyphs::Glyphs;
use super::text::{join, pad, styled, width};
use super::theme::{Role, Theme};

/// The line the TUI shows for a component it cannot draw yet.
const NOT_READY: &str = "Not ready yet";

/// Draws a checked page whose root is a dialog as the TUI's modal box. Inputs: a page that
/// passed `ui::check`, the theme and the glyph set. Output: the modal (its width from the
/// root's TUI width hint, else the widest body line plus the box's four border cells), or
/// None when the root is not a dialog.
pub(in crate::tui) fn modal(page: &Page, theme: &Theme, glyphs: &Glyphs) -> Option<Modal> {
    assert!(usize::from(page.root) < page.nodes.len());
    let root = &page.nodes[usize::from(page.root)];
    let Component::Dialog { title } = &root.component else {
        return None;
    };
    let body = column(page, &root.children, 0, 2, theme, glyphs);
    let widest = body.iter().map(Line::width).max().unwrap_or(0);
    let fallback = u16::try_from(widest + 4).unwrap_or(u16::MAX);
    let drawn = Modal {
        width: root.width.unwrap_or(fallback),
        title: title.clone(),
        body,
        top: None,
    };
    assert!(drawn.width >= 1);
    Some(drawn)
}

/// The lines of one node and its children. Inputs: the page, the node index, its depth from
/// the root (the root is 1), the theme and the glyph set. Output: the node's lines.
fn lines(page: &Page, at: u16, depth: usize, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX);
    assert!(usize::from(at) < page.nodes.len());
    let node = &page.nodes[usize::from(at)];
    let below = &node.children;
    match &node.component {
        Component::Stack {
            direction: Direction::Column,
            gap,
        } => column(page, below, *gap, depth + 1, theme, glyphs),
        Component::Stack {
            direction: Direction::Row,
            gap,
        } => row(page, below, *gap, depth + 1, theme, glyphs),
        Component::Dialog { .. }
        | Component::Drawer { .. }
        | Component::List { .. }
        | Component::ListRow { .. }
        | Component::Card { .. } => column(page, below, 0, depth + 1, theme, glyphs),
        Component::Heading { text } => vec![styled(text.clone(), Role::Heading, theme)],
        Component::Text { text, tone }
        | Component::StatusChip { text, tone }
        | Component::Notice { text, tone } => vec![toned(text, *tone, theme)],
        Component::Empty { text } | Component::Loading { text } => {
            vec![styled(text.clone(), Role::Muted, theme)]
        }
        Component::LoadError { text } => vec![styled(text.clone(), Role::Error, theme)],
        Component::KeyList {
            title,
            rows,
            key_width,
        } => key_list(title, rows, *key_width, theme, glyphs),
        Component::Icon { .. } => Vec::new(),
        Component::DesktopOnly { .. } => vec![styled(DESKTOP_ONLY_LINE, Role::Muted, theme)],
        Component::Button { .. }
        | Component::Field { .. }
        | Component::Select { .. }
        | Component::Segmented { .. }
        | Component::Switch { .. }
        | Component::Tabs { .. }
        | Component::OwnerConfirmation {} => vec![styled(NOT_READY, Role::Muted, theme)],
    }
}

/// One text in its tone's colour role; a normal tone is unstyled. Inputs: the text, its tone
/// and the theme. Output: the line.
fn toned(text: &str, tone: Tone, theme: &Theme) -> Line<'static> {
    let role = match tone {
        Tone::Normal => return Line::raw(text.to_owned()),
        Tone::Muted => Role::Muted,
        Tone::Accent => Role::Accent,
        Tone::Success => Role::Success,
        Tone::Warning => Role::Warning,
        Tone::Danger => Role::Error,
    };
    styled(text.to_owned(), role, theme)
}

/// Children stacked top to bottom with `gap` empty lines between them. Inputs: the page, the
/// child indexes, the gap, the children's depth, the theme and the glyph set. Output: the
/// lines.
fn column(
    page: &Page,
    below: &[u16],
    gap: u8,
    depth: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX + 1);
    let mut out = Vec::new();
    for (index, &child) in below.iter().enumerate() {
        if index > 0 {
            out.extend((0..gap).map(|_| Line::default()));
        }
        out.extend(lines(page, child, depth, theme, glyphs));
    }
    assert!(out.len() >= usize::from(gap) * below.len().saturating_sub(1));
    out
}

/// Children side by side: each child is a column padded or cut to its TUI width hint (else
/// its widest line), `gap` spaces between columns, as many rows as the tallest child.
/// Inputs: the page, the child indexes, the gap, the children's depth, the theme and the
/// glyph set. Output: the lines.
fn row(
    page: &Page,
    below: &[u16],
    gap: u8,
    depth: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX + 1);
    let columns: Vec<(usize, Vec<Line<'static>>)> = below
        .iter()
        .map(|&child| {
            let drawn = lines(page, child, depth, theme, glyphs);
            let hint = page.nodes[usize::from(child)].width.map(usize::from);
            let cells = hint.unwrap_or_else(|| drawn.iter().map(Line::width).max().unwrap_or(0));
            (cells, drawn)
        })
        .collect();
    let height = columns
        .iter()
        .map(|(_, drawn)| drawn.len())
        .max()
        .unwrap_or(0);
    let spacer = " ".repeat(usize::from(gap));
    let out: Vec<Line<'static>> = (0..height)
        .map(|index| {
            let mut parts = Vec::with_capacity(columns.len() * 2);
            for (place, (cells, drawn)) in columns.iter().enumerate() {
                if place > 0 && gap > 0 {
                    parts.push(Line::raw(spacer.clone()));
                }
                parts.push(pad(
                    drawn.get(index).cloned().unwrap_or_default(),
                    *cells,
                    glyphs,
                ));
            }
            join(parts)
        })
        .collect();
    assert!(out.len() == height);
    out
}

/// A key list: its title as a heading, then one line per key, the key muted in a column of
/// `key_width` cells (else the longest key plus two) and its meaning after it. Inputs: the
/// title, the rows, the width hint, the theme and the glyph set. Output: the lines.
fn key_list(
    title: &str,
    rows: &[KeyHint],
    key_width: Option<u8>,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    let longest = rows.iter().map(|row| width(&row.keys)).max().unwrap_or(0);
    let cells = key_width.map_or(longest + 2, usize::from);
    assert!(cells >= 1);
    let mut out = Vec::with_capacity(rows.len() + 1);
    if !title.is_empty() {
        out.push(styled(title.to_owned(), Role::Heading, theme));
    }
    for hint in rows {
        out.push(join([
            pad(styled(hint.keys.clone(), Role::Muted, theme), cells, glyphs),
            Line::raw(hint.meaning.clone()),
        ]));
    }
    assert!(out.len() <= rows.len() + 1);
    out
}

#[cfg(test)]
mod tests;
