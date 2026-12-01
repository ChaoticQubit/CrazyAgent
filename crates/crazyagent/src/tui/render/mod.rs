use ::ui::{
    CheckedPage, Component, DEPTH_MAX, DESKTOP_ONLY_LINE, Direction, KeyHint, Page, Tone,
    WIDTH_CELLS_MAX,
};
use ratatui::text::Line;

use super::frame::Modal;
use super::glyphs::Glyphs;
use super::text::{join, pad, styled, width};
use super::theme::{Role, Theme};
use super::widgets::{buttons, checkbox, radio};

/// The most lines a row of side-by-side columns draws: no terminal shows more, and the bound
/// keeps the padding of short columns from growing with the tallest one.
const ROW_LINES_MAX: usize = 1_024;

/// The narrowest modal box: two border cells and a space on each side, and one cell of body.
const MODAL_WIDTH_MIN: u16 = 5;

/// Draws a checked page whose root is a dialog as the TUI's modal box. Inputs: a page that
/// passed `ui::check` (only it builds a [`CheckedPage`]), the theme and the glyph set.
/// Output: the modal (its width from the root's TUI width hint, else the wider of the widest
/// body line plus the box's four border cells and the title plus its five header cells, never
/// under [`MODAL_WIDTH_MIN`]), or None when the root is not a dialog.
pub(in crate::tui) fn modal(
    checked: &CheckedPage,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Option<Modal> {
    let page = checked.page();
    assert!(usize::from(page.root) < page.nodes.len());
    let root = &page.nodes[usize::from(page.root)];
    let Component::Dialog { title } = &root.component else {
        return None;
    };
    let body = column(page, &root.children, 0, 2, theme, glyphs);
    let title = one_line(title);
    let widest = body.iter().map(Line::width).max().unwrap_or(0);
    let cells = (widest + 4).max(width(&title) + 5);
    let fallback = u16::try_from(cells)
        .unwrap_or(u16::MAX)
        .min(WIDTH_CELLS_MAX);
    let drawn = Modal {
        width: root.width.unwrap_or(fallback).max(MODAL_WIDTH_MIN),
        title,
        body,
        top: None,
    };
    assert!(drawn.width >= MODAL_WIDTH_MIN);
    assert!(root.width.is_some() || drawn.width <= WIDTH_CELLS_MAX);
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
        | Component::List { .. }
        | Component::ListRow { .. }
        | Component::Card { .. } => column(page, below, 0, depth + 1, theme, glyphs),
        Component::Drawer { title } => {
            let mut out = vec![styled(one_line(title), Role::Heading, theme)];
            out.extend(column(page, below, 0, depth + 1, theme, glyphs));
            out
        }
        Component::Tabs {
            labels, selected, ..
        } => {
            assert!(below.len() == labels.len());
            let mut out = vec![tab_strip(labels, *selected, theme)];
            if let Some(&child) = below.get(usize::from(*selected)) {
                out.extend(lines(page, child, depth + 1, theme, glyphs));
            }
            out
        }
        leaf => leaf_lines(leaf, theme, glyphs),
    }
}
/// The lines of a component with no children. Inputs: the component, the theme and the
/// glyph set. Output: its lines; an icon draws nothing.
fn leaf_lines(component: &Component, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    assert!(!component.is_container());
    match component {
        Component::Heading { text } => vec![styled(one_line(text), Role::Heading, theme)],
        Component::Text { text, tone }
        | Component::StatusChip { text, tone }
        | Component::Notice { text, tone } => text_lines(text, tone_role(*tone), theme),
        Component::Empty { text } | Component::Loading { text } => {
            text_lines(text, Some(Role::Muted), theme)
        }
        Component::LoadError { text } => text_lines(text, Some(Role::Error), theme),
        Component::KeyList {
            title,
            rows,
            key_width,
        } => key_list(title, rows, *key_width, theme, glyphs),
        Component::Icon { .. } => Vec::new(),
        Component::DesktopOnly { .. } => vec![styled(DESKTOP_ONLY_LINE, Role::Muted, theme)],
        Component::Button { label, .. } => vec![buttons(&[&one_line(label)], None, theme)],
        Component::Switch { label, on, .. } => vec![Line::raw(checkbox(*on, &one_line(label)))],
        Component::Field { label, value, .. } => {
            let mut out = vec![styled(one_line(label), Role::Muted, theme)];
            out.extend(text_lines(value, None, theme));
            out
        }
        Component::Select {
            label,
            choices,
            selected,
            ..
        } => {
            let chosen = &choices[usize::from(*selected)].label;
            let shown = format!("{} {}", one_line(chosen), glyphs.down);
            vec![join([
                styled(format!("{} ", one_line(label)), Role::Muted, theme),
                Line::raw(shown),
            ])]
        }
        Component::Segmented {
            label,
            choices,
            selected,
            ..
        } => {
            let picks: Vec<String> = choices
                .iter()
                .enumerate()
                .map(|(index, choice)| {
                    radio(index == usize::from(*selected), &one_line(&choice.label))
                })
                .collect();
            vec![
                styled(one_line(label), Role::Muted, theme),
                Line::raw(picks.join("   ")),
            ]
        }
        Component::OwnerConfirmation {} => unreachable!("ui::check refuses owner_confirmation"),
        Component::Stack { .. }
        | Component::List { .. }
        | Component::ListRow { .. }
        | Component::Card { .. }
        | Component::Dialog { .. }
        | Component::Drawer { .. }
        | Component::Tabs { .. } => unreachable!("containers are drawn by lines"),
    }
}

/// The colour role of a tone; a normal tone is unstyled. Input: the tone. Output: the role.
fn tone_role(tone: Tone) -> Option<Role> {
    match tone {
        Tone::Normal => None,
        Tone::Muted => Some(Role::Muted),
        Tone::Accent => Some(Role::Accent),
        Tone::Success => Some(Role::Success),
        Tone::Warning => Some(Role::Warning),
        Tone::Danger => Some(Role::Error),
    }
}

/// A text that may hold line feeds, one drawn line per text line. Inputs: the text, its
/// colour role if any and the theme. Output: at least one line.
fn text_lines(text: &str, role: Option<Role>, theme: &Theme) -> Vec<Line<'static>> {
    let out: Vec<Line<'static>> = cell_text(text)
        .split('\n')
        .map(|part| match role {
            Some(role) => styled(part.to_owned(), role, theme),
            None => Line::raw(part.to_owned()),
        })
        .collect();
    assert!(out.len() == text.matches('\n').count() + 1);
    out
}

/// A text for a one-line slot (a title, label, key or heading): line feeds become spaces.
/// Input: the text. Output: the line's text.
fn one_line(text: &str) -> String {
    let flat = cell_text(text).replace('\n', " ");
    assert!(flat.len() == text.len());
    flat
}

/// The tab labels on one line, the selected one in the accent role. Inputs: the labels, the
/// selected index and the theme. Output: the line.
fn tab_strip(labels: &[String], selected: u16, theme: &Theme) -> Line<'static> {
    assert!(usize::from(selected) < labels.len());
    let mut parts = Vec::with_capacity(labels.len() * 2);
    for (index, label) in labels.iter().enumerate() {
        if index > 0 {
            parts.push(Line::raw("   "));
        }
        let role = if index == usize::from(selected) {
            Role::Accent
        } else {
            Role::Muted
        };
        parts.push(styled(one_line(label), role, theme));
    }
    join(parts)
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
/// its widest line), at most `WIDTH_CELLS_MAX` cells, `gap` spaces between columns, as many
/// rows as the tallest child up to [`ROW_LINES_MAX`].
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
            (cells.min(usize::from(WIDTH_CELLS_MAX)), drawn)
        })
        .collect();
    let height = columns
        .iter()
        .map(|(_, drawn)| drawn.len())
        .max()
        .unwrap_or(0)
        .min(ROW_LINES_MAX);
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
    assert!(out.len() <= ROW_LINES_MAX);
    assert!(
        columns
            .iter()
            .all(|(cells, _)| *cells <= usize::from(WIDTH_CELLS_MAX))
    );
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
        out.push(styled(one_line(title), Role::Heading, theme));
    }
    for hint in rows {
        out.push(join([
            pad(
                styled(one_line(&hint.keys), Role::Muted, theme),
                cells,
                glyphs,
            ),
            Line::raw(one_line(&hint.meaning)),
        ]));
    }
    assert!(out.len() <= rows.len() + 1);
    out
}

/// A plugin text bound for terminal cells. Input: a text from a checked page. Output: an
/// owned copy. Panics if it holds a control character `ui::check` refuses, since a
/// terminal would act on it.
fn cell_text(text: &str) -> String {
    assert!(!text.chars().any(::ui::is_refused_control));
    text.to_owned()
}

#[cfg(test)]
mod tests;
