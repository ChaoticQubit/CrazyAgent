use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::{Modal, Scroll};
use crate::glyphs::UNICODE;
use crate::keys::Key;
use crate::theme::{Appearance, Colors, Depth, Theme};

/// A plain theme for drawing without colour. Output: the theme.
fn plain() -> Theme {
    Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark)
}

/// A modal of numbered body lines. Input: the line count. Output: the modal, 20 cells wide,
/// whose body line `n` reads `line n`.
fn tall(count: usize) -> Modal {
    Modal {
        width: 20,
        title: "Page".into(),
        body: (0..count)
            .map(|at| Line::raw(format!("line {at}")))
            .collect(),
        top: None,
    }
}

/// Reads a drawn screen back. Inputs: the buffer and the screen size in cells. Output: one
/// string of cell symbols per screen row.
fn screen(buffer: &Buffer, width: u16, height: u16) -> Vec<String> {
    let rows: Vec<String> = (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    assert_eq!(rows.len(), usize::from(height));
    rows
}

/// Draws a modal at a scroll offset over an empty screen. Inputs: the modal, the scroll and
/// the screen size in cells. Output: one string per screen row.
fn scrolled(drawn: &Modal, scroll: &mut Scroll, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    drawn.draw_scrolled(&mut buffer, area, &plain(), &UNICODE, scroll);
    screen(&buffer, width, height)
}

/// Draws a modal with the plain draw over an empty screen. Inputs: the modal and the screen
/// size in cells. Output: one string per screen row.
fn unscrolled(drawn: &Modal, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    drawn.draw(&mut buffer, area, &plain(), &UNICODE);
    screen(&buffer, width, height)
}

/// The text between the side borders of every box row under the title and above the bottom
/// border. Input: the screen rows. Output: one trimmed string per body row, in order.
fn inner(rows: &[String]) -> Vec<String> {
    let top = rows
        .iter()
        .position(|row| row.contains(UNICODE.top_left))
        .expect("the box keeps its title row");
    let bottom = rows
        .iter()
        .rposition(|row| row.contains(UNICODE.bottom_left))
        .expect("the box keeps its bottom border");
    assert!(top < bottom);
    rows[top + 1..bottom]
        .iter()
        .map(|row| {
            let row = row.trim();
            let row = row.strip_prefix(UNICODE.vline).expect("a left border");
            let row = row.strip_suffix(UNICODE.vline).expect("a right border");
            row.trim().to_owned()
        })
        .collect()
}

/// The body lines `line from` through `line to`, both included. Inputs: the bounds. Output:
/// the expected texts.
fn numbered(from: usize, to: usize) -> Vec<String> {
    (from..=to).map(|at| format!("line {at}")).collect()
}

#[test]
fn a_tall_page_draws_its_first_window_with_the_bottom_border_and_the_below_marker() {
    let drawn = tall(40);
    let mut scroll = Scroll::default();
    let rows = scrolled(&drawn, &mut scroll, 30, 12);
    let body = inner(&rows);
    assert_eq!(body.len(), 10, "{rows:#?}");
    assert_eq!(body[..9], numbered(0, 8)[..], "{rows:#?}");
    assert_eq!(body[9], UNICODE.ellipsis, "{rows:#?}");
    assert_eq!(scroll.offset(), 0);
    assert_eq!(rows, unscrolled(&drawn, 30, 12));
}

#[test]
fn page_down_then_page_up_move_by_the_window_less_one_and_return_to_the_top() {
    let drawn = tall(40);
    let mut scroll = Scroll::default();
    scrolled(&drawn, &mut scroll, 30, 12);
    assert!(scroll.key(&Key::PageDown));
    assert_eq!(scroll.offset(), 8);
    let rows = scrolled(&drawn, &mut scroll, 30, 12);
    let body = inner(&rows);
    assert_eq!(body.len(), 10, "{rows:#?}");
    assert_eq!(body[0], UNICODE.ellipsis, "{rows:#?}");
    assert_eq!(body[1..9], numbered(8, 15)[..], "{rows:#?}");
    assert_eq!(body[9], UNICODE.ellipsis, "{rows:#?}");
    assert!(scroll.key(&Key::PageUp));
    assert_eq!(scroll.offset(), 0);
    let body = inner(&scrolled(&drawn, &mut scroll, 30, 12));
    assert_eq!(body[..9], numbered(0, 8)[..]);
}

#[test]
fn end_shows_the_last_row_above_the_bottom_border_and_home_returns_to_the_top() {
    let drawn = tall(40);
    let mut scroll = Scroll::default();
    scrolled(&drawn, &mut scroll, 30, 12);
    assert!(scroll.key(&Key::End));
    assert_eq!(scroll.offset(), 31);
    let rows = scrolled(&drawn, &mut scroll, 30, 12);
    let body = inner(&rows);
    assert_eq!(body.len(), 10, "{rows:#?}");
    assert_eq!(body[0], UNICODE.ellipsis, "{rows:#?}");
    assert_eq!(body[1..], numbered(31, 39)[..], "{rows:#?}");
    assert!(!scroll.key(&Key::End));
    assert_eq!(scroll.offset(), 31);
    assert!(scroll.key(&Key::Home));
    assert_eq!(scroll.offset(), 0);
    let body = inner(&scrolled(&drawn, &mut scroll, 30, 12));
    assert_eq!(body[0], "line 0");
}

#[test]
fn an_offset_at_the_end_clamps_in_a_taller_area_with_no_blank_rows() {
    let drawn = tall(40);
    let mut scroll = Scroll::default();
    scrolled(&drawn, &mut scroll, 30, 12);
    assert!(scroll.key(&Key::End));
    assert_eq!(scroll.offset(), 31);
    let rows = scrolled(&drawn, &mut scroll, 30, 20);
    assert_eq!(scroll.offset(), 23);
    let body = inner(&rows);
    assert_eq!(body.len(), 18, "{rows:#?}");
    assert_eq!(body[0], UNICODE.ellipsis, "{rows:#?}");
    assert_eq!(body[1..], numbered(23, 39)[..], "{rows:#?}");
    assert!(body.iter().all(|row| !row.is_empty()), "{rows:#?}");
}

#[test]
fn a_page_that_fits_takes_no_scroll_key_and_draws_as_before() {
    let drawn = Modal {
        width: 12,
        title: "T".into(),
        body: vec![Line::raw("a"), Line::raw("b")],
        top: None,
    };
    let mut scroll = Scroll::default();
    let rows = scrolled(&drawn, &mut scroll, 20, 10);
    for key in [Key::PageUp, Key::PageDown, Key::Home, Key::End] {
        assert!(!scroll.key(&key), "{key:?}");
        assert_eq!(scroll.offset(), 0);
    }
    let blank = " ".repeat(20);
    let expected = vec![
        blank.clone(),
        blank.clone(),
        blank.clone(),
        "    ┌─ T ──────┐    ".to_owned(),
        "    │ a        │    ".to_owned(),
        "    │ b        │    ".to_owned(),
        "    └──────────┘    ".to_owned(),
        blank.clone(),
        blank.clone(),
        blank,
    ];
    assert_eq!(rows, expected);
    assert_eq!(unscrolled(&drawn, 20, 10), expected);
}

/// Draws a modal at a fresh scroll into a blank screen and checks that nothing was drawn,
/// that the returned area is empty and that no scroll key moves. Inputs: the modal and the
/// screen size in cells. Output: none; panics on any drawn cell.
fn assert_draws_nothing(drawn: &Modal, width: u16, height: u16) {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let mut scroll = Scroll::default();
    let inside = drawn.draw_scrolled(&mut buffer, area, &plain(), &UNICODE, &mut scroll);
    assert_eq!(buffer, Buffer::empty(area), "width {width}");
    assert_eq!((inside.width, inside.height), (0, 0), "width {width}");
    for key in [Key::PageUp, Key::PageDown, Key::Home, Key::End] {
        assert!(!scroll.key(&key), "{key:?} at width {width}");
    }
    assert_eq!(scroll.offset(), 0);
}

#[test]
fn an_area_under_five_cells_wide_draws_nothing_and_takes_no_key() {
    let short = Modal {
        width: 20,
        title: "Page".into(),
        body: vec![Line::raw("a"), Line::raw("b")],
        top: None,
    };
    for width in 0..5 {
        assert_draws_nothing(&tall(40), width, 12);
        assert_draws_nothing(&short, width, 12);
    }
    let rows = scrolled(&short, &mut Scroll::default(), 5, 12);
    assert!(
        rows.iter().any(|row| row.contains(UNICODE.top_left)),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row.contains(UNICODE.bottom_right)),
        "{rows:#?}"
    );
}

#[test]
fn a_modal_declared_four_wide_draws_nothing_in_a_wide_area() {
    let narrow = Modal {
        width: 4,
        title: "Page".into(),
        body: vec![Line::raw("a"), Line::raw("b"), Line::raw("c")],
        top: None,
    };
    assert_draws_nothing(&narrow, 20, 10);
}

#[test]
fn a_title_the_terminal_joins_wider_than_its_letters_still_fits_the_box() {
    for title in ["\u{2602}\u{fe0f}\u{2602}\u{fe0f}\u{2602}\u{fe0f}", "a\u{2602}\u{fe0f}b"] {
        for width in 8..=12 {
            let area = Rect::new(0, 0, width, 6);
            let mut buffer = Buffer::empty(area);
            let modal = Modal {
                width,
                title: title.repeat(3),
                body: vec![Line::raw("body")],
                top: None,
            };
            modal.draw(&mut buffer, area, &plain(), &UNICODE);
        }
    }
}
