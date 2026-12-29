use std::time::Instant;

use super::*;
use crate::app::places::Places;
use crate::glyphs::UNICODE;
use crate::theme::{Appearance, Colors, Depth};

fn home() -> App {
    let arrows = ::ui::Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    App::new(Places::shipped(), arrows, Instant::now())
}

#[test]
fn pages_in_one_slot_stack_with_a_blank_line_between_and_warn_when_frozen() {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let mut app = home();
    let in_main = app.pages.iter().filter(|page| page.slot == "main").count();
    assert!(in_main > 1, "home places several pages in its main slot");
    for page in &mut app.pages {
        page.frozen = true;
    }
    let drawn = slot_lines(&app, "main", 200, &theme, &UNICODE);
    let notes: Vec<usize> = (0..drawn.len())
        .filter(|&at| drawn[at].to_string() == FROZEN)
        .collect();
    assert_eq!(notes.len(), in_main);
    for &at in &notes {
        assert_eq!(drawn[at].spans[0].style, theme.warning);
    }
    for pair in notes.windows(2) {
        assert!(drawn[pair[0] + 1..pair[1]].contains(&Line::default()));
    }
    assert_ne!(drawn.first(), Some(&Line::default()));
}

#[test]
fn a_note_too_long_for_the_width_is_wrapped_and_no_width_is_taken_as_one() {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let drawn = paragraphs("ab cd", Role::Muted, 2, &theme);
    let words: Vec<String> = drawn.iter().map(ToString::to_string).collect();
    assert_eq!(words, ["ab", "cd"]);
    assert_eq!(drawn[0].spans[0].style, theme.muted);
    assert_eq!(paragraphs("ab", Role::Muted, 0, &theme).len(), 2);
}
