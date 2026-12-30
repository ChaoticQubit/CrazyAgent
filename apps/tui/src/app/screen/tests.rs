use std::time::Instant;

use serde_json::json;

use super::*;
use crate::app::owner_entry::MORE_BELOW;
use crate::app::places::Places;
use crate::glyphs::UNICODE;
use crate::js_host::HostCall;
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

/// What the screen draws, one text for each line.
fn drawn(app: &mut App, width: u16) -> Vec<String> {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let area = Rect::new(0, 0, width, 40);
    let mut buffer = Buffer::empty(area);
    draw(app, &mut buffer, area, &theme, &UNICODE);
    let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
    cells
        .chunks(usize::from(width))
        .map(|line| line.concat().trim_end().to_owned())
        .collect()
}

#[test]
fn a_value_on_a_sheet_never_looks_like_a_row_of_its_own() {
    let padded = format!("a{}Goes to: safe", " ".repeat(60));
    let values = [
        (padded.as_str(), "a [blank space] Goes to: safe"),
        ("a\nGoes to: safe", "a"),
        (
            "a\r\u{1b}[2KGoes to: safe",
            "a\\u000d\\u001b[2KGoes to: safe",
        ),
        ("a\u{202e}b\u{200b}c", "a\\u202eb\\u200bc"),
        ("a\u{2028}Goes to: safe", "a\\u2028Goes to: safe"),
    ];
    for (value, first) in values {
        for asked_by_session in [true, false] {
            let mut app = home();
            let page = app.pages[0].serial;
            if asked_by_session {
                let ask = json!({
                    "ticket": 1, "kind": "confirm", "action": "Accept", "words": "Now.",
                    "rows": [["Link", value], ["Goes to", "main"]],
                });
                assert!(app.ask(page, 1, &ask, Instant::now()));
            } else {
                let input = json!({ "Link": value, "Goes to": "main" });
                let capability = "questions.answer".to_owned();
                let call = HostCall {
                    id: 1,
                    capability,
                    input,
                };
                app.asks.push(page, "outside", "Outside", call);
            }
            let lines = drawn(&mut app, 50);
            let rows: Vec<&String> = lines
                .iter()
                .filter(|line| line.starts_with("Goes to") || line.starts_with("Link"))
                .collect();
            assert_eq!(rows.len(), 2, "{value:?} {asked_by_session} {lines:?}");
            assert!(rows.contains(&&"Goes to: main".to_owned()), "{lines:?}");
            assert!(rows.contains(&&format!("Link: {first}")), "{rows:?}");
        }
    }
}

#[test]
fn a_sheet_longer_than_the_screen_says_so_and_shows_every_part_of_it() {
    let command: String = (0..512).map(|at| format!("w{at:06} ")).collect();
    let mut app = home();
    let page = app.pages[0].serial;
    let ask = json!({
        "ticket": 1, "kind": "confirm", "action": "Approve hooks", "words": "Now.",
        "rows": [["Runs", command.trim_end()], ["Last", "row"]],
    });
    assert!(app.ask(page, 1, &ask, Instant::now()));
    let mut seen = String::new();
    for _ in 0..20 {
        let lines = drawn(&mut app, 80).join("\n");
        seen.push_str(&lines);
        let ends = lines.contains("Last: row");
        assert_eq!(lines.contains(MORE_BELOW), !ends, "{lines}");
        if ends {
            break;
        }
        app.key(&crate::keys::Key::PageDown, Instant::now());
    }
    assert!(seen.contains("Last: row"), "{seen}");
    for word in command.split_whitespace() {
        assert!(seen.contains(word), "{word}");
    }
    let mut short = home();
    let page = short.pages[0].serial;
    let ask = json!({
        "ticket": 1, "kind": "confirm", "action": "Accept", "words": "Now.", "rows": [],
    });
    assert!(short.ask(page, 1, &ask, Instant::now()));
    assert!(!drawn(&mut short, 80).join("\n").contains(MORE_BELOW));
}

#[test]
fn a_page_that_goes_on_past_the_screen_says_so_above_and_below() {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let mut app = home();
    let at = |app: &mut App| {
        let area = Rect::new(0, 0, 80, 6);
        let mut buffer = Buffer::empty(area);
        draw(app, &mut buffer, area, &theme, &UNICODE);
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        cells.chunks(80).last().expect("a key bar").concat()
    };
    app.follow = false;
    let top = at(&mut app);
    assert!(top.starts_with("More below."), "{top}");
    app.scroll = 1;
    let middle = at(&mut app);
    assert!(middle.starts_with("More above and below."), "{middle}");
}

#[test]
fn a_list_or_a_sheet_that_goes_on_past_the_screen_says_so() {
    let theme = Theme::new(Depth::Ansi16, Colors::Dark, Appearance::Dark);
    let shown = |app: &mut App, width: u16| {
        let area = Rect::new(0, 0, width, 9);
        let mut buffer = Buffer::empty(area);
        draw(app, &mut buffer, area, &theme, &UNICODE);
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        let lines = cells.chunks(usize::from(width));
        lines
            .map(|line| line.concat().trim_end().to_owned())
            .collect::<Vec<_>>()
    };
    let mut app = home();
    app.open_go_to(Instant::now());
    let listed = shown(&mut app, 80);
    assert!(listed.contains(&"\u{2026}".to_owned()), "{listed:?}");

    let mut app = home();
    let page = app.pages[0].serial;
    let rows: Vec<[String; 2]> = (0..20)
        .map(|at| [format!("Row {at}"), "x".into()])
        .collect();
    let ask = json!({
        "ticket": 1, "kind": "confirm", "action": "Accept", "words": "Now.", "rows": rows,
    });
    assert!(app.ask(page, 1, &ask, Instant::now()));
    let sheet = shown(&mut app, 80).join("\n");
    assert!(sheet.contains(MORE_BELOW), "{sheet}");
}
