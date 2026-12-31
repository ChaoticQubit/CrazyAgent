use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::app::places::Places;
use crate::app::{App, Effect};
use crate::glyphs::UNICODE;
use crate::js_host::HostCall;
use crate::keys::Key;
use crate::theme::{Appearance, Colors, Depth};

const BELOW: &str = "There is more below. PageDown shows it, PageUp goes back.";
const ABOVE: &str = "There is more above. PageUp goes back.";
const NOT_YET: &str = "You can answer once you have seen all of it.";
const TOO_SMALL: &str = "Too small to answer.";
const TOO_FAST: &str = "Press it once more.";
const KEYS: &str = "y confirms. n or Esc cancels.";

fn home() -> App {
    let arrows = ::ui::Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    App::new(Places::shipped(), arrows, Instant::now())
}

/// What a screen of that size shows, one text for each row.
fn frame(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    draw(app, &mut buffer, area, &theme, &UNICODE);
    let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
    let rows = cells.chunks(usize::from(width));
    rows.map(<[&str]>::concat).collect()
}

fn holds(shown: &[String], text: &str) -> bool {
    let bare = |text: &str| text.replace(' ', "");
    bare(&shown.concat()).contains(&bare(text))
}

/// Long after anything drawn before now.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

/// The two prompts that take a yes: the one the session asks for and the one of a page's call.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Session,
    Page,
}

fn words() -> Vec<String> {
    (0..14)
        .flat_map(|at| {
            [
                format!("R{at:02}"),
                format!("v{at:02}"),
                format!("w{at:02}"),
            ]
        })
        .collect()
}

fn put(app: &mut App, kind: Kind) {
    let page = app.pages[0].serial;
    let rows: Vec<(String, String)> = (0..14)
        .map(|at| (format!("R{at:02}"), format!("v{at:02} w{at:02}")))
        .collect();
    match kind {
        Kind::Session => {
            let ask = json!({
                "ticket": 1, "kind": "confirm", "action": "Accept", "words": "Now.", "rows": rows,
            });
            assert!(app.ask(page, 1, &ask, Instant::now()));
        }
        Kind::Page => {
            let input = rows
                .into_iter()
                .map(|(name, value)| (name, Value::from(value)));
            let call = HostCall {
                id: 1,
                capability: "questions.answer".into(),
                input: input.collect(),
            };
            app.asks.push(page, "outside", "Outside", call);
        }
    }
}

fn open(app: &App) -> bool {
    app.asking() || app.prompt().is_some()
}

#[test]
fn a_yes_counts_only_after_every_row_and_the_keys_were_drawn_at_any_size() {
    let mut app = home();
    let mut answered = 0;
    for kind in [Kind::Session, Kind::Page] {
        for width in (20..=200).step_by(12).chain([55, 56]) {
            for height in 1..=60 {
                let size = format!("{kind:?} {width}x{height}");
                put(&mut app, kind);
                let mut left = words();
                let mut before = Vec::new();
                loop {
                    let shown = frame(&mut app, width, height);
                    left.retain(|word| !holds(&shown, word));
                    app.key(&Key::Char('y'), later());
                    if !open(&app) {
                        assert!(left.is_empty(), "{size}: not shown {left:?}");
                        assert!(holds(&shown, KEYS), "{size}: {shown:#?}");
                        answered += 1;
                        break;
                    }
                    let why = holds(&shown, NOT_YET) || holds(&shown, TOO_SMALL);
                    assert!(why || height == 1, "{size}: {shown:#?}");
                    if shown == before {
                        assert!(left.is_empty(), "{size}: never shown {left:?}");
                        assert!(
                            holds(&shown, TOO_SMALL) || height == 1,
                            "{size}: {shown:#?}"
                        );
                        app.key(&Key::Esc, later());
                        break;
                    }
                    before = shown;
                    app.key(&Key::PageDown, later());
                }
                assert!(!open(&app), "{size}");
            }
        }
    }
    assert!(answered > 1_000, "{answered}");
}

fn read_to_the_end(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut shown = frame(app, width, height);
    while holds(&shown, BELOW) {
        app.key(&Key::PageDown, later());
        shown = frame(app, width, height);
    }
    shown
}

#[test]
fn a_row_no_frame_drew_is_never_skipped() {
    for kind in [Kind::Session, Kind::Page] {
        let mut app = home();
        put(&mut app, kind);
        frame(&mut app, 80, 12);
        for _ in 0..9 {
            app.key(&Key::PageDown, later());
        }
        app.key(&Key::Char('y'), later());
        assert!(open(&app), "{kind:?}: the pages between were not drawn");
        let shown = frame(&mut app, 80, 12);
        app.key(&Key::Char('y'), later());
        assert!(open(&app) && holds(&shown, NOT_YET), "{kind:?}: {shown:#?}");
        read_to_the_end(&mut app, 80, 12);
        app.key(&Key::Char('y'), later());
        assert!(!open(&app), "{kind:?}");
    }
}

#[test]
fn another_size_starts_the_reading_again() {
    for kind in [Kind::Session, Kind::Page] {
        let mut app = home();
        put(&mut app, kind);
        read_to_the_end(&mut app, 80, 12);
        for size in [(80, 11), (60, 11), (19, 60)] {
            let shown = frame(&mut app, size.0, size.1);
            assert!(holds(&shown, "R00"), "{kind:?} {size:?}: {shown:#?}");
            app.key(&Key::Char('y'), later());
            assert!(open(&app), "{kind:?} {size:?}");
        }
        read_to_the_end(&mut app, 80, 12);
        app.key(&Key::Char('y'), later());
        assert!(!open(&app), "{kind:?}");
    }
}

#[test]
fn an_answer_pressed_too_soon_says_to_press_it_again() {
    for kind in [Kind::Session, Kind::Page] {
        let mut app = home();
        put(&mut app, kind);
        read_to_the_end(&mut app, 80, 12);
        app.key(&Key::Char('y'), Instant::now());
        assert!(open(&app), "{kind:?}");
        let shown = frame(&mut app, 80, 12);
        assert!(holds(&shown, TOO_FAST), "{kind:?}: {shown:#?}");
        app.key(&Key::Char('y'), later());
        assert!(!open(&app), "{kind:?}");
    }
}

#[test]
fn the_end_of_a_long_sheet_says_there_is_more_above() {
    for kind in [Kind::Session, Kind::Page] {
        let mut app = home();
        put(&mut app, kind);
        let first = frame(&mut app, 80, 12);
        assert!(holds(&first, BELOW) && !holds(&first, ABOVE), "{first:#?}");
        let end = read_to_the_end(&mut app, 80, 12);
        assert!(holds(&end, ABOVE) && !holds(&end, NOT_YET), "{end:#?}");
        app.key(&Key::PageUp, later());
        let back = frame(&mut app, 80, 12);
        assert!(holds(&back, BELOW) && !holds(&back, NOT_YET), "{back:#?}");
        let mut app = home();
        put(&mut app, kind);
        let whole = frame(&mut app, 80, 40);
        assert!(!holds(&whole, BELOW) && !holds(&whole, ABOVE), "{whole:#?}");
    }
}

fn settled(app: &mut App) -> Option<(bool, Option<String>)> {
    app.effects().into_iter().find_map(|effect| match effect {
        Effect::Settle {
            approve, folder, ..
        } => Some((approve, folder)),
        _ => None,
    })
}

#[test]
fn a_key_is_taken_only_after_the_owner_saw_where_it_goes() {
    let mut app = home();
    let page = app.pages[0].serial;
    let rows: Vec<[String; 2]> = (0..12).map(|at| [format!("R{at}"), "x".into()]).collect();
    let ask = json!({
        "ticket": 1, "kind": "secret", "action": "Add a key", "words": "Now.", "rows": rows,
        "hosts": ["elsewhere.example"],
    });
    assert!(app.ask(page, 1, &ask, Instant::now()));
    let first = frame(&mut app, 80, 12);
    assert!(!holds(&first, "elsewhere.example"), "{first:#?}");
    app.key(&Key::paste("sk-1".into()), later());
    app.key(&Key::Enter, later());
    assert_eq!(settled(&mut app), None);
    let end = read_to_the_end(&mut app, 80, 12);
    assert!(holds(&end, "elsewhere.example"), "{end:#?}");
    app.key(&Key::Enter, later());
    assert_eq!(settled(&mut app), Some((true, None)));
}

#[test]
fn a_typed_path_of_any_length_can_be_sent_and_is_shown_whole_before_it_is_used() {
    let root = if cfg!(windows) { "C:/" } else { "/" };
    let path = format!("{root}{}/end", "deep".repeat(200));
    for reviewed in [false, true] {
        let mut app = home();
        let page = app.pages[0].serial;
        let ask = json!({
            "ticket": 1, "kind": "folder", "action": "Move", "words": "Now.", "rows": [],
            "review": reviewed,
        });
        assert!(app.ask(page, 1, &ask, Instant::now()));
        frame(&mut app, 40, 20);
        for part in [&path[..300], &path[300..]] {
            app.key(&Key::paste(part.into()), later());
            frame(&mut app, 40, 20);
        }
        app.key(&Key::Enter, later());
        if reviewed {
            assert_eq!(settled(&mut app), None);
            let mut seen = frame(&mut app, 40, 20);
            app.key(&Key::Char('y'), later());
            assert_eq!(settled(&mut app), None, "{seen:#?}");
            for _ in 0..4 {
                app.key(&Key::PageDown, later());
                seen = frame(&mut app, 40, 20);
            }
            assert!(holds(&seen, "/end"), "{seen:#?}");
            app.key(&Key::Char('y'), later());
        }
        assert_eq!(settled(&mut app), Some((true, Some(path.clone()))));
    }
}
