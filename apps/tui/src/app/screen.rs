//! Draws the client: the links, the tabs or areas, the pages placed on the route and the
//! overlay over them. Every word that did not come from this crate has what cannot be seen
//! written out before it reaches the terminal.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::confirm::Prompt;
use super::places::{LATER_AREA, LATER_TITLE};
use super::route::Route;
use super::terminal_area::{TERMINAL_AREA, TERMINAL_TITLE};
use super::view::FOCUS_MARK;
use super::{App, Instance, Item};
use crate::glyphs::Glyphs;
use crate::modal::draw_lines;
use crate::render;
use crate::text::{join, seen, squeeze, styled, wrap};
use crate::theme::{Role, Theme};

const NAV_CELLS: u16 = 30;
const NAV_BESIDE_CELLS_MIN: u16 = 100;
const PAGE_CELLS_MIN: u16 = 20;
const KEY_BAR: &str = "Tab next   Enter press   [ ] section   ? keys   Ctrl-Q quit";
const FROZEN: &str = "This page will not update by itself.";
const UNCERTAIN: &str =
    "We couldn't confirm that change. The page shows what the app has now. Esc dismisses this.";

/// A text from outside this crate as the terminal may draw it on one line: every character
/// that cannot be seen is written out as its code, a line break is a space. Input: the text.
/// Output: the plain text.
pub fn plain(text: &str) -> String {
    seen(&text.replace(['\n', '\t'], " "))
}

/// A value the owner decides on as the terminal may draw it: every character that cannot be
/// seen or that reorders the text is written out as its code. Input: the text. Output: the
/// text, with its line breaks.
pub(super) fn spelled(text: &str) -> String {
    seen(&text.replace('\t', " "))
}

/// One row of a sheet. Only its first line starts at the edge, so no value can look like a
/// row of its own. Inputs: the label, the value and the width. Output: its lines.
pub(super) fn fact(label: &str, value: &str, width: usize) -> Vec<Line<'static>> {
    const INDENT: &str = "  ";
    let room = width.saturating_sub(INDENT.len()).max(1);
    let lines = wrap(&squeeze(&format!("{label}: {value}")), room).into_iter();
    lines
        .enumerate()
        .map(|(at, line)| match at {
            0 => Line::raw(line),
            _ => Line::raw([INDENT, &line].concat()),
        })
        .collect()
}

fn link_line(state: &str) -> Option<&'static str> {
    Some(match state {
        "connected" => return None,
        "starting" => "Connecting to the app's background service.",
        "host_failed" => "The app's background service did not start.",
        "host_stopped" => {
            "The app's background service stopped. Quit CrazyAgent and open it again."
        }
        "refused" => "The background service did not let this terminal in. Quit and open it again.",
        "wire_mismatch" => "This terminal and its background service are from different builds.",
        _ => "The app's background service is not answering.",
    })
}

fn paragraphs(text: &str, role: Role, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let cells = usize::from(width).max(1);
    let broken = wrap(text, cells).into_iter();
    broken.map(|line| styled(line, role, theme)).collect()
}

/// The labels of a row of links, wrapped to the width. The focused one carries the mark.
fn strip(
    entries: &[(Item, String, bool)],
    app: &App,
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let focused = app.focused();
    let mut lines = Vec::new();
    let mut parts: Vec<Line<'static>> = Vec::new();
    let mut used = 0;
    for (item, label, current) in entries {
        let mark = if focused.as_ref() == Some(item) {
            FOCUS_MARK.to_string()
        } else {
            String::new()
        };
        let text = format!("{mark}{}", plain(label));
        let cells = crate::text::width(&text) + 3;
        if used + cells > usize::from(width) && !parts.is_empty() {
            lines.push(join(std::mem::take(&mut parts)));
            used = 0;
        }
        let role = if *current { Role::Accent } else { Role::Muted };
        parts.push(styled(text, role, theme));
        parts.push(Line::raw("   "));
        used += cells;
    }
    if !parts.is_empty() {
        lines.push(join(parts));
    }
    lines
}

fn page_lines(
    page: &Instance,
    app: &App,
    width: u16,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    let focus = match app.focused() {
        Some(Item::Page { page: serial, stop }) if serial == page.serial => Some(stop),
        _ => None,
    };
    let shown = page.values.shown(page.shown.page(), focus);
    let mut lines = render::page(&shown, usize::from(width), theme, glyphs);
    if page.frozen {
        lines.extend(paragraphs(FROZEN, Role::Warning, width, theme));
    }
    if page.uncertain {
        lines.extend(paragraphs(UNCERTAIN, Role::Warning, width, theme));
    }
    lines
}

fn slot_lines(
    app: &App,
    slot: &str,
    width: u16,
    theme: &Theme,
    glyphs: &Glyphs,
) -> Vec<Line<'static>> {
    let placed = app.pages.iter().filter(|page| page.slot == slot);
    placed
        .map(|page| page_lines(page, app, width, theme, glyphs))
        .fold(Vec::new(), |mut above, mut own| {
            if !above.is_empty() {
                above.push(Line::default());
            }
            above.append(&mut own);
            above
        })
}

/// The line the focus is on, with every mark drawn as the cursor.
fn marked(lines: &mut [Line<'static>], theme: &Theme, glyphs: &Glyphs) -> Option<usize> {
    let mut found = None;
    for (at, line) in lines.iter_mut().enumerate() {
        if !line
            .spans
            .iter()
            .any(|span| span.content.contains(FOCUS_MARK))
        {
            continue;
        }
        found.get_or_insert(at);
        let mut spans = Vec::with_capacity(line.spans.len() + 2);
        for span in line.spans.drain(..) {
            let mut rest: &str = &span.content;
            while let Some(cut) = rest.find(FOCUS_MARK) {
                spans.push(Span::styled(rest[..cut].to_owned(), span.style));
                let cursor = if glyphs.ascii { ">" } else { "\u{25b8}" };
                let style = theme.style(Role::Accent).add_modifier(Modifier::REVERSED);
                spans.push(Span::styled(cursor, style));
                rest = &rest[cut + FOCUS_MARK.len_utf8()..];
            }
            spans.push(Span::styled(rest.to_owned(), span.style));
        }
        line.spans = spans;
    }
    found
}

/// The head of the screen: the app links, the sections of the route and the link state.
fn head(app: &App, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let links = [
        (Item::Home, "Home".to_owned(), app.route == Route::Home),
        (
            Item::Settings,
            "Settings".to_owned(),
            matches!(app.route, Route::Settings { .. }),
        ),
    ];
    let mut lines = strip(&links, app, width, theme);
    let sections = app.sections();
    if !sections.is_empty() {
        lines.extend(strip(&sections, app, width, theme));
    }
    if let Some(line) = link_line(&app.link.state) {
        lines.extend(paragraphs(line, Role::Warning, width, theme));
        if let Some(failure) = &app.link.failure {
            lines.extend(paragraphs(&plain(failure), Role::Muted, width, theme));
        }
    }
    lines.push(Line::default());
    lines
}

/// The body of the route: the placed pages, the nav pages beside them on a wide terminal
/// and under them on a narrow one.
fn body(app: &App, width: u16, theme: &Theme, glyphs: &Glyphs) -> Vec<Line<'static>> {
    let beside = width >= NAV_BESIDE_CELLS_MIN && app.pages.iter().any(|page| page.slot == "nav");
    let main_cells = if beside { width - NAV_CELLS - 2 } else { width };
    let mut main = slot_lines(app, "main", main_cells, theme, glyphs);
    if matches!(&app.route, Route::Settings { area } if area == LATER_AREA) {
        main.push(styled(LATER_TITLE, Role::Heading, theme));
        let names = app.places.later.iter();
        let names = names.filter(|name| *name != TERMINAL_TITLE);
        main.extend(names.map(|name| Line::raw(plain(name))));
    } else if matches!(&app.route, Route::Settings { area } if area == TERMINAL_AREA) {
        main.extend(app.terminal_lines(main_cells, theme, glyphs));
    } else if let Some(name) = app.switched.away(&app.route) {
        let words = format!("The plugin \"{}\" is switched off.", plain(name));
        main.extend(paragraphs(&words, Role::Warning, main_cells, theme));
        let mark = if app.focused() == Some(Item::AppPlugins) {
            FOCUS_MARK.to_string()
        } else {
            String::new()
        };
        let link = format!("{mark}Open App plugins");
        main.push(styled(link, Role::Accent, theme));
    } else if main.is_empty() && !app.placed_anywhere() {
        main.push(styled(
            "This page comes in a later build.",
            Role::Muted,
            theme,
        ));
    }
    let nav_cells = if beside { NAV_CELLS } else { width };
    let nav = slot_lines(app, "nav", nav_cells, theme, glyphs);
    if !beside {
        main.push(Line::default());
        main.extend(nav);
        return main;
    }
    let widths = [usize::from(NAV_CELLS), usize::from(main_cells)];
    (0..nav.len().max(main.len()))
        .map(|at| {
            let parts = vec![
                nav.get(at).cloned().unwrap_or_default(),
                main.get(at).cloned().unwrap_or_default(),
            ];
            crate::text::cells(&widths, parts, 2, glyphs)
        })
        .collect()
}

/// The owner's prompt, alone on the screen so no page can imitate or cover it. The keys
/// that answer it stay on the last line however long the input is.
fn confirmation(
    app: &mut App,
    prompt: &Prompt,
    buffer: &mut Buffer,
    area: Rect,
    theme: &Theme,
    glyphs: &Glyphs,
) {
    let width = area.width.max(PAGE_CELLS_MIN);
    let mut lines = paragraphs("Confirm this change", Role::Heading, width, theme);
    let asks = format!("{} asks to run {}", prompt.asker, prompt.capability);
    lines.extend(paragraphs(&asks, Role::Warning, width, theme));
    lines.push(Line::default());
    for (name, value) in &prompt.fields {
        lines.extend(fact(name, value, usize::from(width)));
    }
    let room = usize::from(area.height).saturating_sub(2).max(1);
    app.asks.scroll = app.asks.scroll.min(lines.len().saturating_sub(room));
    let more = lines.len() > room;
    let mut shown: Vec<Line<'static>> =
        lines.into_iter().skip(app.asks.scroll).take(room).collect();
    shown.resize(room, Line::default());
    let rest = if more {
        "  PgUp PgDn shows the rest."
    } else {
        ""
    };
    let keys = format!("y confirms. n or Esc cancels.{rest}");
    shown.push(Line::default());
    shown.push(styled(keys, Role::Accent, theme));
    draw_lines(buffer, area, &shown, glyphs);
    app.prompt_drawn(Instant::now());
}

/// A label cut to a width from its start, so a long path keeps its file name.
fn tail(label: String, cells: usize, ellipsis: &str) -> String {
    if crate::text::width(&label) <= cells {
        return label;
    }
    let room = cells.saturating_sub(crate::text::width(ellipsis));
    let span = Span::raw(&label);
    let mut used = 0;
    let mut kept: Vec<&str> = span
        .styled_graphemes(Style::default())
        .map(|drawn| drawn.symbol)
        .collect();
    kept.reverse();
    let whole = kept.iter().take_while(|drawn| {
        used += crate::text::width(drawn);
        used <= room
    });
    kept.truncate(whole.count());
    kept.reverse();
    format!("{ellipsis}{}", kept.concat())
}

/// Go to, alone on the screen: the typed query over the rows it matches, those around the
/// cursor when they do not all fit.
fn go_to(app: &App, buffer: &mut Buffer, area: Rect, theme: &Theme, glyphs: &Glyphs) {
    let Some(open) = &app.go_to else {
        return;
    };
    let mut lines = vec![
        styled("Go to", Role::Heading, theme),
        Line::raw(format!("{}\u{2588}", plain(&open.query))),
        Line::default(),
    ];
    let matches = app.go_to_matches();
    let notes = app.go_to_notes();
    let mut end = Vec::new();
    for note in &notes {
        end.extend(paragraphs(&plain(note), Role::Muted, area.width, theme));
    }
    end.push(Line::default());
    end.push(styled("Enter opens. Esc closes.", Role::Muted, theme));
    let room = usize::from(area.height)
        .saturating_sub(lines.len() + end.len())
        .max(1);
    let selected = open.at(&matches);
    let room = match matches.len() > room {
        true => room.saturating_sub(2).max(1),
        false => room,
    };
    let first = (selected + 1).saturating_sub(room);
    let hidden = || styled(glyphs.ellipsis.to_owned(), Role::Muted, theme);
    if first > 0 {
        lines.push(hidden());
    }
    for (at, target) in matches.iter().enumerate().skip(first).take(room) {
        let kind = match target.kind.as_str() {
            "" => String::new(),
            kind => format!("  {}", plain(kind)),
        };
        let taken = 2 + crate::text::width(&kind);
        let cells = usize::from(area.width).saturating_sub(taken);
        let label = tail(plain(&target.label), cells, glyphs.ellipsis);
        if at == selected {
            let cursor = if glyphs.ascii { ">" } else { "\u{25b8}" };
            lines.push(styled(
                format!("{cursor} {label}{kind}"),
                Role::Accent,
                theme,
            ));
        } else {
            let mut line = vec![Line::raw(format!("  {label}"))];
            line.push(styled(kind, Role::Muted, theme));
            lines.push(join(line));
        }
    }
    if first + room < matches.len() {
        lines.push(hidden());
    }
    if matches.is_empty() {
        lines.push(styled("No match", Role::Muted, theme));
    }
    lines.extend(end);
    draw_lines(buffer, area, &lines, glyphs);
}

/// Draws the whole client. Inputs: the client, the buffer, its area, the theme and the
/// glyphs. The client keeps the scroll that shows its focus.
pub fn draw(app: &mut App, buffer: &mut Buffer, area: Rect, theme: &Theme, glyphs: &Glyphs) {
    let width = area.width.max(PAGE_CELLS_MIN);
    let size = (width, area.height);
    if let Some(lines) = app.owner_lines(size, theme, glyphs.ascii, Instant::now()) {
        draw_lines(buffer, area, &lines, glyphs);
        return;
    }
    if let Some(prompt) = app.prompt() {
        confirmation(app, &prompt, buffer, area, theme, glyphs);
        return;
    }
    if app.go_to.is_some() {
        go_to(app, buffer, area, theme, glyphs);
        return;
    }
    let mut head = head(app, width, theme);
    let head_focus = marked(&mut head, theme, glyphs);
    let mut body = body(app, width, theme, glyphs);
    let focus = marked(&mut body, theme, glyphs);
    let room = usize::from(area.height)
        .saturating_sub(head.len() + 1)
        .max(1);
    if app.follow {
        match focus {
            Some(line) if line < app.scroll => app.scroll = line.saturating_sub(1),
            Some(line) if line >= app.scroll + room => app.scroll = line + 2 - room.min(line + 2),
            None if head_focus.is_some() => app.scroll = 0,
            _ => {}
        }
    }
    app.scroll = app.scroll.min(body.len().saturating_sub(room));
    let past = match (app.scroll > 0, app.scroll + room < body.len()) {
        (true, true) => "More above and below.   ",
        (true, false) => "More above.   ",
        (false, true) => "More below.   ",
        (false, false) => "",
    };
    let mut lines = head;
    lines.extend(body.into_iter().skip(app.scroll).take(room));
    lines.resize(usize::from(area.height).saturating_sub(1), Line::default());
    lines.push(styled([past, KEY_BAR].concat(), Role::Muted, theme));
    draw_lines(buffer, area, &lines, glyphs);
    if !app.overlay {
        return;
    }
    for page in app.pages.iter().filter(|page| page.slot == "overlay") {
        if let Some(modal) = render::modal(&page.shown, theme, glyphs, area.width) {
            modal.draw(buffer, area, theme, glyphs);
        }
    }
}

#[cfg(test)]
mod tests;
