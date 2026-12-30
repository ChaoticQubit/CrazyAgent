use ::ui::{
    ChartBar, CheckedPage, Column, Component, DEPTH_MAX, DESKTOP_ONLY_LINE, DiffKind, DiffLine,
    Direction, GRID_COLUMNS_MAX, KeyHint, KvRow, Page, TableRow, Tone, WIDTH_CELLS_MAX,
};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::glyphs::Glyphs;
use super::markdown::{self, Role as MdRole};
use super::text::{
    BLANK_MARK, FOCUS_MARK, cells, cut, join, line_width, pad, seen, squeeze, styled, width, wrap,
};
use super::theme::{Role, Theme};
use super::widgets::{buttons, checkbox, radio};
use crate::modal::Modal;

/// The most lines a row of side-by-side columns draws: no terminal shows more, and the bound
/// keeps the padding of short columns from growing with the tallest one.
const ROW_LINES_MAX: usize = 1_024;

/// The narrowest modal box: two border cells and a space on each side, and one cell of body.
pub(crate) const MODAL_WIDTH_MIN: u16 = 5;

/// The cells a modal box spends around its body: a border and a space on each side.
const MODAL_FRAME_CELLS: u16 = 4;

/// The narrowest body budget at which a row split sets its children side by side; below it
/// they stack.
pub const SPLIT_SIDE_CELLS_MIN: u16 = 60;

/// The blank cells between the two sides of a split, between table columns, and between a
/// key and its value.
const GAP_CELLS: usize = 2;

/// The narrowest cell at which a grid sets its children side by side; below it they stack.
/// A two-column grid goes side by side from the same body width as a split.
pub const GRID_CELL_CELLS_MIN: u16 = 29;

const _: () =
    assert!(2 * GRID_CELL_CELLS_MIN as usize + GAP_CELLS == SPLIT_SIDE_CELLS_MIN as usize);

/// Draws a checked page whose root is a dialog as the TUI's modal box. Inputs: a page that
/// passed `ui::check` (only it builds a [`CheckedPage`]), the theme, the glyph set and the
/// screen width in cells. The body's budget is the root's width hint, else the screen width,
/// less the box's four frame cells; splits, grids, tables and key-value lists fit it. Output: the
/// modal (its width from the root's TUI width hint, else the wider of the widest body line
/// plus the four frame cells and the title plus its five header cells, at most the screen
/// width and never under [`MODAL_WIDTH_MIN`]), or None when the root is not a dialog.
pub fn modal(
    checked: &CheckedPage,
    theme: &Theme,
    glyphs: &Glyphs,
    area_width: u16,
) -> Option<Modal> {
    let page = checked.page();
    assert!(usize::from(page.root) < page.nodes.len());
    let root = &page.nodes[usize::from(page.root)];
    let Component::Dialog { title, .. } = &root.component else {
        return None;
    };
    let room = root.width.unwrap_or(area_width).min(WIDTH_CELLS_MAX);
    let budget = usize::from(room.min(area_width).saturating_sub(MODAL_FRAME_CELLS));
    let body = column(page, &root.children, 0, 2, budget, theme, glyphs);
    let title = one_line(title);
    let widest = body.iter().map(line_width).max().unwrap_or(0);
    let cells = (widest + usize::from(MODAL_FRAME_CELLS)).max(width(&title) + 5);
    let fallback = u16::try_from(cells)
        .unwrap_or(u16::MAX)
        .min(WIDTH_CELLS_MAX)
        .min(area_width);
    let drawn = Modal {
        width: root.width.unwrap_or(fallback).max(MODAL_WIDTH_MIN),
        title,
        body,
        top: None,
    };
    assert!(drawn.width >= MODAL_WIDTH_MIN);
    assert!(root.width.is_some() || drawn.width <= area_width.max(MODAL_WIDTH_MIN));
    assert!(budget <= usize::from(WIDTH_CELLS_MAX));
    Some(drawn)
}

/// The lines of a whole page drawn in the body of the screen, not in a box: a dialog at the
/// root shows its title as a heading. Inputs: the page, the width in cells, the theme and
/// the glyphs. Output: the lines.
pub fn page(page: &Page, budget: usize, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    assert!(usize::from(page.root) < page.nodes.len());
    let budget = budget.min(usize::from(WIDTH_CELLS_MAX));
    let mut out = Vec::new();
    if let Component::Dialog { title, .. } = &page.nodes[usize::from(page.root)].component {
        out.push(styled(one_line(title), Role::Heading, theme));
    }
    out.extend(lines(page, page.root, 0, budget, theme, glyphs));
    out
}

/// The lines of one node and its children. Inputs: the page, the node index, its depth from
/// the root (the root is 1), the body budget in cells, the theme and the glyph set. Output:
/// the node's lines; splits, grids, tables and key-value lists stay within the budget.
fn lines(
    page: &Page,
    at: u16,
    depth: usize,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX);
    assert!(usize::from(at) < page.nodes.len());
    let node = &page.nodes[usize::from(at)];
    let below = &node.children;
    match &node.component {
        Component::Stack {
            direction: Direction::Column,
            gap,
        } => column(page, below, *gap, depth + 1, budget, theme, glyphs),
        Component::Stack {
            direction: Direction::Row,
            gap,
        } => row(page, below, *gap, depth + 1, budget, theme, glyphs),
        Component::ListRow {
            current: Some(true),
            ..
        } => {
            let mark = format!("{} ", glyphs.active);
            let room = budget.saturating_sub(width(&mark));
            let mut out = column(page, below, 0, depth + 1, room, theme, glyphs);
            if let Some(first) = out.first_mut() {
                *first = join([Line::raw(mark), std::mem::take(first)]);
            }
            out
        }
        Component::Dialog { .. }
        | Component::List { .. }
        | Component::ListRow { .. }
        | Component::Card { .. } => column(page, below, 0, depth + 1, budget, theme, glyphs),
        Component::Drawer { title, .. }
        | Component::Menu { label: title }
        | Component::Fold { title, .. } => {
            let mut out = vec![styled(one_line(title), Role::Heading, theme)];
            out.extend(column(page, below, 0, depth + 1, budget, theme, glyphs));
            out
        }
        Component::Tabs {
            labels, selected, ..
        } => {
            assert!(below.len() == labels.len());
            let mut out = vec![tab_strip(labels, *selected, theme)];
            if let Some(&child) = below.get(usize::from(*selected)) {
                out.extend(lines(page, child, depth + 1, budget, theme, glyphs));
            }
            out
        }
        Component::Split {
            direction: Direction::Row,
            ratio,
            ..
        } if budget >= usize::from(SPLIT_SIDE_CELLS_MIN) => {
            sides(page, below, *ratio, depth + 1, budget, theme, glyphs)
        }
        Component::Split { .. } => column(page, below, 1, depth + 1, budget, theme, glyphs),
        Component::Grid { columns } => {
            grid(page, below, *columns, depth + 1, budget, theme, glyphs)
        }
        Component::Form { label, .. } => {
            let mut out = column(page, below, 0, depth + 1, budget, theme, glyphs);
            out.push(Line::default());
            out.push(buttons(&[&one_line(label)], None, theme));
            out
        }
        leaf => leaf_lines(leaf, budget, theme, glyphs),
    }
}
/// The lines of a component with no children. Inputs: the component, the body budget in
/// cells, the theme and the glyph set. Output: its lines; an icon draws nothing.
fn leaf_lines(
    component: &Component,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(!component.is_container());
    match component {
        Component::Heading { text } => vec![styled(one_line(text), Role::Heading, theme)],
        Component::Text { text, tone }
        | Component::StatusChip { text, tone }
        | Component::Notice { text, tone } => text_lines(text, tone_role(*tone), budget, theme),
        Component::Empty { text } | Component::Loading { text } => {
            text_lines(text, Some(Role::Muted), budget, theme)
        }
        Component::LoadError { text } => text_lines(text, Some(Role::Error), budget, theme),
        Component::KeyList {
            title,
            rows,
            key_width,
        } => key_list(title, rows, *key_width, theme, glyphs),
        Component::Table { columns, rows } => table(columns, rows, budget, theme, glyphs),
        Component::Kv { rows } => kv(rows, budget, theme, glyphs),
        Component::Chart {
            title,
            series,
            bars,
        } => chart(title, series, bars, budget, theme, glyphs),
        Component::Meter {
            label, text, tone, ..
        } => text_lines(&format!("{label}: {text}"), tone_role(*tone), budget, theme),
        Component::Markdown { text } => markdown_lines(text, budget, theme, glyphs),
        Component::Diff { path, lines } => diff_lines(path, lines, budget, theme, glyphs),
        Component::Message {
            author,
            tone,
            text,
            time,
        } => message(author, *tone, text, time.as_deref(), budget, theme),
        Component::Icon { .. } => Vec::new(),
        Component::DesktopOnly { .. } => vec![styled(DESKTOP_ONLY_LINE, Role::Muted, theme)],
        Component::Button { label, needs, .. } => {
            let drawn = buttons(&[&one_line(label)], None, theme);
            vec![match needs {
                Some(needs) => {
                    let off = format!("{drawn} {}", one_line(&needs.why));
                    styled(off, Role::Muted, theme)
                }
                None => drawn,
            }]
        }
        Component::Switch { label, on, .. } => vec![Line::raw(checkbox(*on, &one_line(label)))],
        Component::Field { label, value, .. } => {
            let mut out = vec![styled(one_line(label), Role::Muted, theme)];
            out.extend(text_lines(value, None, budget, theme));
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
        Component::RadioGroup {
            label,
            choices,
            selected,
            ..
        } => {
            let mut out = vec![styled(one_line(label), Role::Muted, theme)];
            for (index, choice) in choices.iter().enumerate() {
                let on = selected.map(usize::from) == Some(index);
                out.extend(radio_lines(on, &one_line(&choice.label), budget));
            }
            out
        }
        Component::OwnerConfirmation {} => unreachable!("ui::check refuses owner_confirmation"),
        Component::Stack { .. }
        | Component::List { .. }
        | Component::ListRow { .. }
        | Component::Card { .. }
        | Component::Dialog { .. }
        | Component::Drawer { .. }
        | Component::Tabs { .. }
        | Component::Split { .. }
        | Component::Grid { .. }
        | Component::Form { .. }
        | Component::Menu { .. }
        | Component::Fold { .. } => unreachable!("containers are drawn by lines"),
    }
}

/// One choice of a radio group, broken to the budget with its words under each other. Inputs:
/// whether it is picked, its label and the budget in cells. Output: at least one line.
fn radio_lines(on: bool, label: &str, budget: usize) -> Vec<Line<'static>> {
    let mark = radio(on, "");
    let room = budget.saturating_sub(width(&mark)).max(1);
    let blank = " ".repeat(width(&mark));
    let words = broken(label, room).into_iter().enumerate();
    words
        .map(|(at, part)| Line::raw([if at == 0 { &mark } else { &blank }, part.as_str()].concat()))
        .collect()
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

/// A text that may hold line feeds, each of its lines wrapped to the budget and each long
/// run of blanks shown short. Inputs: the text, its colour role if any, the budget in cells
/// and the theme. Output: at least one line.
fn text_lines(text: &str, role: Option<Role>, budget: usize, theme: &Theme) -> Vec<Line<'static>> {
    let checked = cell_text(text);
    let room = budget.max(1);
    let mut drawn = Vec::new();
    for line in checked.split('\n') {
        let parts = match width(line) > room {
            true => broken(line, room),
            false => vec![line.to_owned()],
        };
        drawn.extend(parts.into_iter().map(|part| match role {
            Some(role) => styled(part, role, theme),
            None => Line::raw(part),
        }));
    }
    assert!(!drawn.is_empty());
    drawn
}

/// One line of a text broken to a width. Inputs: the line and the width. Output: at least one
/// line; one of blanks too long for the width is shown as the mark of blank space.
fn broken(line: &str, room: usize) -> Vec<String> {
    let parts = wrap(line, room);
    match parts.is_empty() {
        true if width(line) > room => wrap(BLANK_MARK, room),
        true => vec![String::new()],
        false => parts,
    }
}

/// The narrowest budget the Markdown parser wraps to; a narrower body cuts its lines.
const MARKDOWN_CELLS_MIN: usize = 8;

/// Draws a Markdown document with the shared parser: headings and bold in the heading style,
/// code and quotes muted, links in the accent, the rest plain. A body narrower than the
/// parser's minimum gets each line cut. Inputs: the checked text, the budget in cells, the
/// theme and the glyphs. Output: lines no wider than the budget.
fn markdown_lines(text: &str, budget: usize, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    let parsed = markdown::render(text, budget.max(MARKDOWN_CELLS_MIN));
    let drawn: Vec<Line<'static>> = if budget < MARKDOWN_CELLS_MIN {
        parsed
            .iter()
            .map(|line| Line::raw(cut(&markdown::line_text(line), budget, glyphs.ellipsis)))
            .collect()
    } else {
        parsed
            .iter()
            .map(|line| markdown_line(line, theme))
            .map(|line| match line_width(&line) > budget {
                true => pad(line, budget, glyphs),
                false => line,
            })
            .collect()
    };
    assert!(drawn.iter().all(|line| line_width(line) <= budget));
    drawn
}

/// Draws a diff as 2.4.4 does: the path as a muted header row, then one row per line, its
/// mark and text in the kind's look (hunk accent, add success, remove error, the rest plain).
/// Each row is cut to the budget with the ellipsis, and a clipped line ends in it. Inputs:
/// the path, the lines, the budget in cells, the theme and the glyphs. Output: one line more
/// than the diff has, none wider than the budget.
fn diff_lines(
    path: &str,
    lines: &[DiffLine],
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    let row = |text: &str, style: Style| {
        Line::from(Span::styled(cut(text, budget, glyphs.ellipsis), style))
    };
    let mut drawn = Vec::with_capacity(lines.len() + 1);
    drawn.push(row(&seen(path), theme.style(Role::Muted)));
    for line in lines {
        let (mark, style) = match line.kind {
            DiffKind::Hunk => ("", theme.style(Role::Accent)),
            DiffKind::Context => (" ", Style::default()),
            DiffKind::Add => ("+", theme.style(Role::Success)),
            DiffKind::Remove => ("-", theme.style(Role::Error)),
            DiffKind::NoNewline => ("\\", Style::default()),
        };
        let end = if line.clipped { glyphs.ellipsis } else { "" };
        drawn.push(row(&format!("{mark}{}{end}", seen(&line.text)), style));
    }
    assert_eq!(drawn.len(), lines.len() + 1);
    assert!(drawn.iter().all(|line| line_width(line) <= budget));
    drawn
}

/// Styles one parsed Markdown line. Inputs: the line and the theme. Output: the line.
fn markdown_line(line: &markdown::MdLine, theme: &Theme) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .iter()
        .map(|(piece, role)| {
            let style = match role {
                MdRole::Plain | MdRole::Italic => Style::default(),
                MdRole::Heading | MdRole::Bold => theme.style(Role::Heading),
                MdRole::Code | MdRole::Muted => theme.style(Role::Muted),
                MdRole::Link => theme.style(Role::Accent),
            };
            Span::styled(piece.clone(), style)
        })
        .collect();
    Line::from(spans)
}

/// A text for a one-line slot (a title, label, key or heading): line feeds become spaces.
/// Input: the text. Output: the line's text.
fn one_line(text: &str) -> String {
    cell_text(&text.replace('\n', " "))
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
/// child indexes, the gap, the children's depth, the body budget, the theme and the glyph
/// set. Output: the lines.
fn column(
    page: &Page,
    below: &[u16],
    gap: u8,
    depth: usize,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX + 1);
    let mut out = Vec::new();
    for (index, &child) in below.iter().enumerate() {
        if index > 0 {
            out.extend((0..gap).map(|_| Line::default()));
        }
        out.extend(lines(page, child, depth, budget, theme, glyphs));
    }
    assert!(out.len() >= usize::from(gap) * below.len().saturating_sub(1));
    out
}

/// Children side by side: a hinted child draws at its hint (at most the budget), each child is a
/// column padded or cut to its hint (else its widest line), at most `WIDTH_CELLS_MAX` cells,
/// `gap` spaces between columns, as many rows as the tallest child up to [`ROW_LINES_MAX`].
/// Inputs: the page, the child indexes, the gap, the children's depth, the body budget, the
/// theme and the glyph set. Output: the lines.
fn row(
    page: &Page,
    below: &[u16],
    gap: u8,
    depth: usize,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(depth <= DEPTH_MAX + 1);
    let columns: Vec<(usize, Vec<Line<'static>>)> = below
        .iter()
        .map(|&child| {
            let hint = page.nodes[usize::from(child)].width.map(usize::from);
            let inner = hint.map_or(budget, |cells| cells.min(budget));
            let drawn = lines(page, child, depth, inner, theme, glyphs);
            let cells = hint.unwrap_or_else(|| drawn.iter().map(line_width).max().unwrap_or(0));
            (cells.min(usize::from(WIDTH_CELLS_MAX)), drawn)
        })
        .collect();
    let full = columns
        .iter()
        .map(|(_, drawn)| drawn.len())
        .max()
        .unwrap_or(0);
    let height = full.min(ROW_LINES_MAX);
    let spacer = " ".repeat(usize::from(gap));
    let mut out: Vec<Line<'static>> = (0..height)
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
    mark_cut(&mut out, full, glyphs);
    assert!(out.len() <= ROW_LINES_MAX);
    assert!(
        columns
            .iter()
            .all(|(cells, _)| *cells <= usize::from(WIDTH_CELLS_MAX))
    );
    out
}

/// A row split side by side: the first child in `ratio` percent of the budget less the gap,
/// the second in the rest, each line padded or cut to its side, as many lines as the taller
/// side up to [`ROW_LINES_MAX`]. Inputs: the page, the two child indexes, the ratio, the
/// children's depth, the budget (at least [`SPLIT_SIDE_CELLS_MIN`]), the theme and the glyph
/// set. Output: lines exactly the budget wide.
fn sides(
    page: &Page,
    below: &[u16],
    ratio: u8,
    depth: usize,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(below.len() == 2);
    assert!(budget >= usize::from(SPLIT_SIDE_CELLS_MIN));
    assert!((1..100).contains(&ratio));
    let room = budget - GAP_CELLS;
    let first = room * usize::from(ratio) / 100;
    let widths = [first, room - first];
    let drawn: Vec<Vec<Line<'static>>> = below
        .iter()
        .zip(widths)
        .map(|(&child, side)| lines(page, child, depth, side, theme, glyphs))
        .collect();
    let full = drawn.iter().map(Vec::len).max().unwrap_or(0);
    let height = full.min(ROW_LINES_MAX);
    let mut out: Vec<Line<'static>> = (0..height)
        .map(|index| {
            let parts = drawn
                .iter()
                .map(|side| side.get(index).cloned().unwrap_or_default())
                .collect();
            cells(&widths, parts, GAP_CELLS, glyphs)
        })
        .collect();
    mark_cut(&mut out, full, glyphs);
    if let (true, Some(last)) = (full > height, out.last_mut()) {
        *last = pad(std::mem::take(last), budget, glyphs);
    }
    assert!(out.iter().all(|line| line_width(line) == budget));
    out
}

/// The lines of a grid: its children in rows of `columns` equal cells, a blank line between
/// rows, or stacked as a column when there is one column or a cell would be narrower than
/// [`GRID_CELL_CELLS_MIN`]. Inputs: the page, the children, the column count, the children's
/// depth, the body budget, the theme and the glyph set. Output: lines within the budget when
/// set side by side.
fn grid(
    page: &Page,
    below: &[u16],
    columns: u8,
    depth: usize,
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!((1..=GRID_COLUMNS_MAX).contains(&columns));
    let count = usize::from(columns);
    let cell = budget.saturating_sub(GAP_CELLS * (count - 1)) / count;
    if count == 1 || cell < usize::from(GRID_CELL_CELLS_MIN) {
        return column(page, below, 1, depth, budget, theme, glyphs);
    }
    let mut out = Vec::new();
    for (place, chunk) in below.chunks(count).enumerate() {
        if place > 0 {
            out.push(Line::default());
        }
        let widths = vec![cell; chunk.len()];
        let drawn: Vec<Vec<Line<'static>>> = chunk
            .iter()
            .map(|&child| lines(page, child, depth, cell, theme, glyphs))
            .collect();
        let full = drawn.iter().map(Vec::len).max().unwrap_or(0);
        let height = full.min(ROW_LINES_MAX);
        out.extend((0..height).map(|index| {
            let parts = drawn
                .iter()
                .map(|side| side.get(index).cloned().unwrap_or_default())
                .collect();
            cells(&widths, parts, GAP_CELLS, glyphs)
        }));
        mark_cut(&mut out, full, glyphs);
    }
    assert!(out.iter().all(|line| line_width(line) <= budget));
    out
}

/// A chart as the terminal shows it: its title over a table with one row per bar, the bar's
/// label and then each series' text. Inputs: the title, series, bars, cells, theme and glyphs.
/// Output: the lines.
fn chart(
    title: &str,
    series: &[String],
    bars: &[ChartBar],
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    let columns: Vec<Column> = std::iter::once(String::new())
        .chain(series.iter().cloned())
        .map(|label| Column { label, width: None })
        .collect();
    let rows: Vec<TableRow> = bars
        .iter()
        .map(|bar| TableRow {
            cells: std::iter::once(bar.label.clone())
                .chain(bar.texts.iter().cloned())
                .collect(),
            action: None,
        })
        .collect();
    let mut out = vec![styled(one_line(title), Role::Heading, theme)];
    out.extend(table(&columns, &rows, budget, theme, glyphs));
    out
}

/// A table: a muted header line of the column labels, then one line per row, each cell padded
/// or cut to its column and never wrapped. Hinted columns take their hint left to right while
/// one cell stays for every column still to place; the others share the rest after the gaps,
/// each at least one cell. Inputs: the columns, the rows, the budget, the theme and the glyph
/// set. Output: one line more than the rows, within the budget when it holds a cell a column.
fn table(
    columns: &[Column],
    rows: &[TableRow],
    budget: usize,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    assert!(!columns.is_empty());
    let gaps = GAP_CELLS * (columns.len() - 1);
    let room = budget.saturating_sub(gaps);
    let mut left = room;
    let mut waiting = columns.len();
    let mut widths = vec![0_usize; columns.len()];
    for (at, column) in columns.iter().enumerate() {
        if let Some(hint) = column.width {
            waiting -= 1;
            let cells = usize::from(hint).min(left.saturating_sub(waiting)).max(1);
            left = left.saturating_sub(cells);
            widths[at] = cells;
        }
    }
    let unhinted = widths.iter().filter(|cells| **cells == 0).count();
    assert!(waiting == unhinted);
    let share = (left / unhinted.max(1)).max(1);
    for cells in widths.iter_mut().filter(|cells| **cells == 0) {
        *cells = share;
    }
    assert!(widths.iter().all(|cells| *cells >= 1));
    assert!(room < columns.len() || widths.iter().sum::<usize>() + gaps <= budget);
    let header = columns
        .iter()
        .map(|column| styled(one_line(&column.label), Role::Muted, theme))
        .collect();
    let mut out = vec![cells(&widths, header, GAP_CELLS, glyphs)];
    for row in rows {
        assert!(row.cells.len() == columns.len());
        let drawn = row
            .cells
            .iter()
            .map(|cell| Line::raw(one_line(cell)))
            .collect();
        out.push(cells(&widths, drawn, GAP_CELLS, glyphs));
    }
    assert!(out.len() == rows.len() + 1);
    out
}

/// A key-value list: each key muted in a column of the longest key plus two cells, at most
/// half the budget (a longer key is cut with the ellipsis), and its value in its tone's role
/// after it, wrapped to the rest of the budget. Inputs: the rows, the budget, the theme and
/// the glyph set. Output: at least one line per row.
fn kv(rows: &[KvRow], budget: usize, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    let keys: Vec<String> = rows.iter().map(|row| one_line(&row.key)).collect();
    let longest = keys.iter().map(|key| width(key)).max().unwrap_or(0);
    let column = (longest + GAP_CELLS).min(budget / 2).max(GAP_CELLS + 1);
    let room = budget.saturating_sub(column).max(1);
    let mut out = Vec::with_capacity(rows.len());
    for (row, key) in rows.iter().zip(keys) {
        let key = pad(styled(key, Role::Muted, theme), column - GAP_CELLS, glyphs);
        let parts = broken(&one_line(&row.value), room);
        for (index, part) in parts.into_iter().enumerate() {
            let value = match tone_role(row.tone) {
                Some(role) => styled(part, role, theme),
                None => Line::raw(part),
            };
            let lead = if index == 0 {
                join([key.clone(), Line::raw(" ".repeat(GAP_CELLS))])
            } else {
                Line::raw(" ".repeat(column))
            };
            out.push(join([lead, value]));
        }
    }
    assert!(out.len() >= rows.len());
    out
}

/// The lines of a message: its author in its tone (a heading when the tone is normal) and its
/// time label muted on one line, then its text wrapped to the budget. Inputs: the author, the
/// tone, the text, the time label if any, the body budget and the theme. Output: the lines.
fn message(
    author: &str,
    tone: Tone,
    text: &str,
    time: Option<&str>,
    budget: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let role = tone_role(tone).unwrap_or(Role::Heading);
    let mut head = vec![styled(one_line(author), role, theme)];
    if let Some(time) = time {
        head.push(Line::raw(" ".repeat(GAP_CELLS)));
        head.push(styled(one_line(time), Role::Muted, theme));
    }
    let mut out = vec![join(head)];
    let checked = cell_text(text);
    let checked = checked.trim_end_matches('\n');
    let lines = checked.split('\n').filter(|_| !checked.is_empty());
    out.extend(lines.flat_map(|line| broken(line, budget.max(1)).into_iter().map(Line::raw)));
    assert!(!out.is_empty());
    out
}

/// Marks the last line when lines past the most one row draws are left out. Inputs: the
/// drawn lines, how many there were and the glyph set. Output: none.
fn mark_cut(out: &mut [Line<'static>], full: usize, glyphs: &Glyphs) {
    if let (true, Some(last)) = (full > ROW_LINES_MAX, out.last_mut()) {
        *last = Line::raw(glyphs.ellipsis);
    }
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
    let longest = rows.iter().map(|row| width(&one_line(&row.keys)));
    let longest = longest.max().unwrap_or(0);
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

/// A plugin text bound for terminal cells. Input: a text from a checked page, with the focus
/// mark the app may have put in it. Output: the text with every character shown and each long
/// run of blanks short, the marks where they were. Panics if it holds another control character
/// `ui::check` refuses, since a terminal would act on it.
fn cell_text(text: &str) -> String {
    let parts = text.split(FOCUS_MARK).map(|part| {
        assert!(!part.chars().any(::ui::is_refused_control));
        seen(&squeeze(part))
    });
    parts.collect::<Vec<_>>().join(&FOCUS_MARK.to_string())
}

#[cfg(test)]
mod seen_tests;
#[cfg(test)]
mod tests;
