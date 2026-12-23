//! The client with the host's answers played by the row: what the keys do to the placed
//! pages.

use std::time::Instant;

use crazyagent_tui::app::places::Places;
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::{App, Effect, Item, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use host_client::session::Phase;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};

const PUMPS_MAX: usize = 1_000;

fn arrows() -> ui::Arrows {
    ui::Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    }
}

/// What the played host says to one capability.
fn answer(capability: &str) -> Value {
    let item = json!({ "id": "5", "project": "p1", "asker": "agent:7", "question": "Which store?",
        "kind": "single", "options": ["SQLite", "Postgres"], "recommended": "SQLite",
        "context": null, "status": "pending", "version": "3", "answer": null, "created": "1000",
        "settled": null, "closed_by": null });
    match capability {
        "questions.list" => json!({ "ok": { "items": [item], "next": null } }),
        "projects.cards" => json!({ "ok": { "cards": [], "more": false } }),
        _ => json!({ "refused": { "kind": "failed", "code": "not_played" } }),
    }
}

/// Pumps until no page runs, answering every call, and returns the calls made.
fn settle(app: &mut App) -> Vec<(Phase, String, Value)> {
    let mut made = Vec::new();
    for _ in 0..PUMPS_MAX {
        app.pump(Instant::now());
        for effect in app.effects() {
            if let Effect::Call {
                page, phase, call, ..
            } = effect
            {
                app.reply(page, call.id, &answer(&call.capability), false);
                made.push((phase, call.capability, call.input));
            }
        }
        if !app.busy() {
            return made;
        }
    }
    panic!("the pages did not settle");
}

fn text(app: &mut App, width: u16) -> String {
    let area = Rect::new(0, 0, width, 60);
    let mut buffer = Buffer::empty(area);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    screen::draw(app, &mut buffer, area, &theme, &UNICODE);
    let symbols = buffer.content().iter().map(|cell| cell.symbol());
    symbols.collect()
}

fn client() -> App {
    let mut app = App::new(Places::shipped(), arrows(), Instant::now());
    settle(&mut app);
    app
}

/// Tabs until the drawn focus cursor sits right before the words.
fn focus_on(app: &mut App, words: &str) {
    for _ in 0..200 {
        let shown = text(app, 90);
        if shown.split('▸').skip(1).any(|after| {
            after
                .trim_start_matches(['[', ' ', '(', ')', 'x', '•'])
                .starts_with(words)
        }) {
            return;
        }
        app.key(&Key::Tab, Instant::now());
    }
    panic!("no control says {words}: {}", text(app, 90));
}

fn questions() -> App {
    let mut app = client();
    app.go(
        Route::Project {
            id: "p1".into(),
            tab: "questions".into(),
        },
        Instant::now(),
    );
    settle(&mut app);
    app
}

#[test]
fn the_questions_tab_draws_the_waiting_question_as_a_full_page() {
    let mut app = questions();
    let shown = text(&mut app, 120);
    assert!(shown.contains("Which store?"), "{shown}");
    assert!(shown.contains("Questions"), "{shown}");
}

#[test]
fn a_typed_answer_goes_to_the_host_from_the_act_phase() {
    let mut app = questions();
    let field = (0..200).find(|_| {
        app.key(&Key::Tab, Instant::now());
        text(&mut app, 90).contains('█')
    });
    assert!(field.is_some(), "no text field takes focus");
    for letter in "both".chars() {
        app.key(&Key::Char(letter), Instant::now());
    }
    let shown = text(&mut app, 90);
    assert!(shown.contains("both"), "{shown}");
    focus_on(&mut app, "Answer");
    app.key(&Key::Enter, Instant::now());
    let made = settle(&mut app);
    let (phase, _, input) = made
        .iter()
        .find(|(_, capability, _)| capability == "questions.answer")
        .unwrap_or_else(|| panic!("no answer sent: {made:?}"));
    assert_eq!(*phase, Phase::Act);
    assert!(input.to_string().contains("both"), "{input}");
}

#[test]
fn leaving_the_route_releases_the_plugins_session() {
    let mut app = questions();
    app.go(Route::Home, Instant::now());
    let released = app.effects().into_iter().any(|effect| {
        matches!(effect, Effect::Close { plugin, release: true } if plugin == "questions-ui")
    });
    assert!(released);
}

#[test]
fn the_links_move_between_home_and_settings() {
    let mut app = client();
    focus_on(&mut app, "Settings");
    assert_eq!(app.focus(), Some(&Item::Settings));
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    assert!(matches!(app.route(), Route::Settings { .. }));
    let shown = text(&mut app, 90);
    assert!(shown.contains("Coming in later builds"), "{shown}");
}

#[test]
fn a_dead_link_shows_why_without_the_controls_of_a_hostile_reason() {
    let mut app = client();
    app.set_link(&json!({ "state": "host_failed", "failure": "bad\u{1b}[2J\u{202e}reason" }));
    let shown = text(&mut app, 90);
    assert!(
        shown.contains("background service did not start"),
        "{shown}"
    );
    assert!(shown.contains("bad[2Jreason"), "{shown}");
}
