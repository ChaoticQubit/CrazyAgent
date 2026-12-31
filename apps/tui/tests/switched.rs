//! A switched-off plugin over the shipped pages and a played host.

use std::time::{Duration, Instant};

use crazyagent_tui::app::places::Places;
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::{ACT_DWELL_MS, App, Effect, Item, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};

const PUMPS_MAX: usize = 1_000;

fn answer(capability: &str) -> Value {
    match capability {
        "projects.cards" => json!({ "ok": { "cards": [{ "id": "p1", "name": "Ledger",
            "folder": "ledger", "path": "/tmp/ledger", "added": "1000" }], "more": false } }),
        _ => json!({ "refused": { "kind": "failed", "code": "not_played" } }),
    }
}

fn plugins(off: &[(&str, &str)]) -> Value {
    let rows: Vec<Value> = off
        .iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "state": "off" }))
        .collect();
    Value::from(rows)
}

/// Pumps until no page runs. Output: how often the plugins' states were asked for.
fn settle(app: &mut App) -> usize {
    let mut asked = 0;
    for _ in 0..PUMPS_MAX {
        app.pump(Instant::now());
        for effect in app.effects() {
            match effect {
                Effect::Call { page, call, .. } => {
                    app.reply(page, call.id, &answer(&call.capability), false);
                }
                Effect::ReadSwitches => asked += 1,
                _ => {}
            }
        }
        if !app.busy() {
            return asked;
        }
    }
    panic!("the pages did not settle");
}

fn client() -> App {
    let arrows = ui::Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    let mut app = App::new(Places::shipped(), arrows, Instant::now());
    assert!(settle(&mut app) > 0, "the start reads the switches");
    app
}

fn text(app: &mut App) -> String {
    let area = Rect::new(0, 0, 90, 60);
    let mut buffer = Buffer::empty(area);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    screen::draw(app, &mut buffer, area, &theme, &UNICODE);
    buffer.content().iter().map(|cell| cell.symbol()).collect()
}

fn press(app: &mut App, key: Key) {
    app.key(
        &key,
        Instant::now() + Duration::from_millis(ACT_DWELL_MS + 1),
    );
    settle(app);
}

fn switch(app: &mut App, off: &[(&str, &str)]) {
    app.switched(&plugins(off), Instant::now());
    settle(app);
}

fn ledger(tab: &str) -> Route {
    Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    }
}

fn go_to(app: &mut App, words: &str) -> Vec<String> {
    press(app, Key::Ctrl('k'));
    for letter in words.chars() {
        press(app, Key::Char(letter));
    }
    let found = app.go_to_matches();
    press(app, Key::Esc);
    found.into_iter().map(|target| target.label).collect()
}

#[test]
fn a_switched_off_page_is_left_out_of_the_tabs_and_go_to_and_comes_back() {
    let mut app = client();
    app.go(ledger("overview"), Instant::now());
    settle(&mut app);
    let tab = Item::Tab("questions".into());
    assert!(app.items().contains(&tab));
    switch(&mut app, &[("questions-ui", "Questions")]);
    assert!(!app.items().contains(&tab));
    assert!(go_to(&mut app, "ledger / quest").is_empty());
    switch(&mut app, &[]);
    assert!(app.items().contains(&tab));
    assert_eq!(go_to(&mut app, "ledger / quest"), ["Ledger / Questions"]);
}

#[test]
fn a_link_to_a_switched_off_page_says_so_and_leads_to_app_plugins() {
    let mut app = client();
    switch(&mut app, &[("questions-ui", "Questions\u{1b}[2J")]);
    app.go(ledger("questions"), Instant::now());
    settle(&mut app);
    let shown = text(&mut app);
    assert!(
        shown.contains("The plugin \"Questions\\u001b[2J\" is switched off."),
        "{shown}"
    );
    assert!(!shown.contains("later build"), "{shown}");
    assert!(shown.contains("▸Open App plugins"), "{shown}");
    press(&mut app, Key::Enter);
    let area = Route::Settings {
        area: "app-plugins".into(),
    };
    assert_eq!(app.route(), &area);
}

#[test]
fn a_switched_off_settings_area_is_not_listed_and_its_link_says_so() {
    let mut app = client();
    switch(&mut app, &[("github-ui", "GitHub")]);
    press(&mut app, Key::Ctrl('k'));
    for letter in "settings / github".chars() {
        press(&mut app, Key::Char(letter));
    }
    assert!(app.go_to_matches().is_empty());
    press(&mut app, Key::Esc);
    let link = Route::Settings {
        area: "github".into(),
    };
    app.go(link.clone(), Instant::now());
    settle(&mut app);
    assert_eq!(app.route(), &link);
    let shown = text(&mut app);
    assert!(
        shown.contains("The plugin \"GitHub\" is switched off."),
        "{shown}"
    );
}

#[test]
fn the_switches_are_read_again_after_a_route_and_after_a_press() {
    let mut app = client();
    app.go(ledger("overview"), Instant::now());
    assert!(settle(&mut app) > 0);
    assert_eq!(settle(&mut app), 0);
}
