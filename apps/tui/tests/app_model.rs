//! The client with the host's answers played by the row: what the keys do to the placed
//! pages.

use std::time::{Duration, Instant};

use crazyagent_tui::app::confirm::CONFIRM_DWELL_MS;
use crazyagent_tui::app::owner_entry::{ASK_HELD_MAX, ASK_WAIT_MAX};
use crazyagent_tui::app::places::Places;
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::{ACT_DWELL_MS, App, Effect, Item, screen};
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
    let item = json!({ "id": "5", "project": "p1", "asker": "agent:7", "asker_task": "Fix the cart", "question": "Which store?",
        "kind": "single", "options": ["SQLite", "Postgres"], "recommended": "SQLite",
        "context": null, "status": "pending", "version": "3", "answer": null, "created": "1000",
        "settled": null, "closed_by": null });
    match capability {
        "questions.list" => json!({ "ok": { "items": [item], "next": null } }),
        "projects.cards" => json!({ "ok": { "cards": [
            { "id": "p1", "name": "Ledger", "folder": "ledger", "path": "/tmp/ledger", "added": "1000" }
        ], "more": false } }),
        "projects.setup" => json!({ "ok": { "about": "", "tech_stack": [], "platforms": ["cli"],
            "research": [], "pool": null } }),
        "agent_desk.landing" => json!({ "ok": { "branch": null, "mode": "squash" } }),
        "agent_desk.graph" => json!({ "ok": { "state": "waiting", "built_ms": null,
            "commit": null, "reason": null } }),
        "packs.skills" | "packs.hooks" => json!({ "ok": [] }),
        "owner.keep_folder" => json!({ "ok": { "folder": "a".repeat(64), "copying": false,
            "left_out": [], "left_out_count": 0 } }),
        "packs.hooks_in" => json!({ "ok": { "name": "guard", "description": "", "hooks": [
            { "event": "Stop", "matcher": null, "command": long_command(), "timeout": null }
        ], "claude_only": [], "refused": [] } }),
        _ => json!({ "refused": { "kind": "failed", "code": "not_played" } }),
    }
}

/// A command near the longest one a hook can have, of words that are all different.
fn long_command() -> String {
    let words: Vec<String> = (0..500).map(|at| format!("w{at:06}")).collect();
    words.join(" ")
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
        if !app.busy() || app.prompt().is_some() {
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
fn a_section_of_a_projects_settings_keeps_the_settings_tab_open() {
    let mut app = client();
    let tab = |tab: &str| Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    };
    app.go(tab("settings-pool"), Instant::now());
    settle(&mut app);
    app.key(&Key::ShiftRight, Instant::now());
    settle(&mut app);
    let after_section = app.route().clone();
    app.go(tab("settings"), Instant::now());
    settle(&mut app);
    app.key(&Key::ShiftRight, Instant::now());
    assert_eq!(app.route(), &after_section);
}

#[test]
fn the_sections_other_plugins_draw_lead_to_every_other_section() {
    let mut app = client();
    let tab = |tab: &str| Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    };
    for (label, section) in [
        ("MCP servers", "settings-mcp"),
        ("GitHub", "settings-github"),
    ] {
        app.go(tab("settings"), Instant::now());
        settle(&mut app);
        focus_on(&mut app, label);
        app.key(&Key::Enter, Instant::now());
        settle(&mut app);
        assert_eq!(app.route(), &tab(section));
        for (label, section) in [
            ("Remove project", "settings-remove"),
            ("General", "settings"),
        ] {
            let from = app.route().clone();
            focus_on(&mut app, label);
            app.key(&Key::Enter, Instant::now());
            settle(&mut app);
            assert_eq!(app.route(), &tab(section));
            app.go(from, Instant::now());
            settle(&mut app);
        }
        app.key(&Key::ShiftRight, Instant::now());
        settle(&mut app);
        app.key(&Key::ShiftLeft, Instant::now());
        settle(&mut app);
        assert_eq!(app.route(), &tab("settings"));
    }
}

#[test]
fn a_projects_settings_lead_from_one_section_to_the_next() {
    let mut app = client();
    let tab = |tab: &str| Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    };
    app.go(tab("settings"), Instant::now());
    settle(&mut app);
    let shown = text(&mut app, 80);
    for label in [
        "Overview",
        "Pool",
        "MCP servers",
        "Skills and hooks",
        "Memory",
        "Agent access",
        "Sandbox",
        "GitHub",
        "Remove project",
    ] {
        assert!(shown.contains(label), "{label}: {shown}");
    }
    focus_on(&mut app, "Remove project");
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    assert_eq!(app.route(), &tab("settings-remove"));
    let shown = text(&mut app, 120);
    assert!(shown.contains("Move folder to Trash"), "{shown}");
}

#[test]
fn a_hook_waiting_for_approval_is_drawn_whole_at_80_columns() {
    let mut app = client();
    app.go(
        Route::Project {
            id: "p1".into(),
            tab: "settings-skills".into(),
        },
        Instant::now(),
    );
    settle(&mut app);
    focus_on(&mut app, "Add hooks");
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    let area = Rect::new(0, 0, 80, 200);
    let mut buffer = Buffer::empty(area);
    let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
    screen::draw(&mut app, &mut buffer, area, &theme, &UNICODE);
    let shown: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
    assert!(shown.contains("Needs approval"), "{shown}");
    for word in long_command().split(' ') {
        assert!(shown.contains(word), "{word}: {shown}");
    }
}

#[test]
fn a_projects_settings_save_on_the_press() {
    let mut app = client();
    app.go(
        Route::Project {
            id: "p1".into(),
            tab: "settings".into(),
        },
        Instant::now(),
    );
    settle(&mut app);
    focus_on(&mut app, "Website");
    app.key(&Key::Enter, Instant::now());
    let made = settle(&mut app);
    let saved = made
        .iter()
        .find(|(_, capability, _)| capability == "projects.save_setup");
    let (_, _, sent) = saved.expect("a flipped platform is saved");
    assert_eq!(sent["setup"]["platforms"], json!(["cli", "website"]));
    focus_on(&mut app, "Merge commit");
    let rested = Instant::now() + Duration::from_millis(ACT_DWELL_MS);
    app.key(&Key::Enter, rested);
    settle(&mut app);
    assert!(app.prompt().is_some(), "the owner is asked first");
}

/// Types an answer into the question's note and presses its Answer button.
fn answering() -> App {
    let mut app = questions();
    focus_on(&mut app, "Add a comment");
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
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
    let rested = Instant::now() + Duration::from_millis(ACT_DWELL_MS);
    app.key(&Key::Enter, rested);
    let made = settle(&mut app);
    assert!(
        made.iter()
            .all(|(_, capability, _)| capability != "questions.answer"),
        "an owner capability was called without the owner: {made:?}"
    );
    app
}

/// A time by which a drawn prompt takes its confirming key.
fn seen() -> Instant {
    Instant::now() + Duration::from_millis(CONFIRM_DWELL_MS + 1)
}

fn confirmed(app: &mut App) -> Option<(u64, u64, String, Value)> {
    app.effects().into_iter().find_map(|effect| match effect {
        Effect::Confirmed { page, call, .. } => Some((page, call.id, call.capability, call.input)),
        _ => None,
    })
}

#[test]
fn an_owner_capability_waits_behind_a_prompt_the_app_draws_alone() {
    let mut app = answering();
    let shown = text(&mut app, 90);
    assert!(shown.contains("asks to run questions.answer"), "{shown}");
    assert!(shown.contains("both"), "{shown}");
    assert!(shown.contains("y confirms"), "{shown}");
    assert!(!shown.contains("Which store?"), "{shown}");
}

#[test]
fn only_a_y_typed_after_the_prompt_was_seen_confirms() {
    let mut app = answering();
    let before = Instant::now();
    app.key(&Key::Char('y'), seen());
    assert_eq!(confirmed(&mut app), None, "the prompt was never drawn");
    text(&mut app, 90);
    app.key(&Key::Char('y'), before);
    app.key(&Key::Enter, seen());
    app.key(&Key::Char('Y'), seen());
    app.key(&Key::Paste("y".into()), seen());
    assert_eq!(confirmed(&mut app), None);
    app.key(&Key::Char('y'), seen());
    let (page, call, capability, input) = confirmed(&mut app).expect("the call is confirmed");
    assert_eq!(capability, "questions.answer");
    assert!(input.to_string().contains("both"), "{input}");
    assert!(app.prompt().is_none());
    app.reply(page, call, &json!({ "ok": "settled" }), false);
    settle(&mut app);
    let shown = text(&mut app, 90);
    assert!(!shown.contains("stopped"), "{shown}");
}

#[test]
fn a_cancelled_prompt_calls_nothing_and_a_slow_owner_stops_no_plugin() {
    let mut app = answering();
    text(&mut app, 90);
    let later = Instant::now() + Duration::from_secs(10);
    app.pump(later);
    app.key(&Key::Esc, later);
    app.pump(later);
    let made = settle(&mut app);
    assert!(
        made.iter()
            .all(|(_, capability, _)| capability != "questions.answer")
    );
    assert!(app.prompt().is_none());
    let shown = text(&mut app, 90);
    assert!(shown.contains("Which store?"), "{shown}");
    assert!(!shown.contains("stopped"), "{shown}");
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
    assert!(text(&mut app, 90).contains("Ctrl-Q quit"));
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
    assert!(shown.contains("bad\\u001b[2J\\u202ereason"), "{shown}");
    assert!(!shown.contains(['\u{1b}', '\u{202e}']), "{shown}");
}

#[test]
fn ctrl_k_searches_the_projects_and_enter_opens_the_chosen_place() {
    let mut app = client();
    app.key(&Key::Ctrl('k'), Instant::now());
    for letter in "ledger / quest".chars() {
        app.key(&Key::Char(letter), Instant::now());
    }
    let shown = text(&mut app, 90);
    assert!(shown.contains("Ledger / Questions"), "{shown}");
    assert!(!shown.contains("Settings /"), "{shown}");
    app.key(&Key::Enter, Instant::now());
    let asked = Route::Project {
        id: "p1".into(),
        tab: "questions".into(),
    };
    assert_eq!(app.route(), &asked);
    assert!(app.go_to_matches().is_empty());
}

#[test]
fn ctrl_k_works_from_a_text_field_and_esc_leaves_the_field_as_it_was() {
    let mut app = questions();
    focus_on(&mut app, "Add a comment");
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    let field = (0..200).find(|_| {
        app.key(&Key::Tab, Instant::now());
        text(&mut app, 90).contains('█')
    });
    assert!(field.is_some());
    app.key(&Key::Char('a'), Instant::now());
    app.key(&Key::Ctrl('k'), Instant::now());
    app.key(&Key::Char('z'), Instant::now());
    assert!(text(&mut app, 90).contains("No match"));
    app.key(&Key::Esc, Instant::now());
    let shown = text(&mut app, 90);
    assert!(shown.contains('a') && !shown.contains("Go to"), "{shown}");
    assert_eq!(app.route().key(), "project/questions");
}

#[test]
fn new_project_from_go_to_opens_the_form_on_home() {
    let mut app = questions();
    app.key(&Key::Ctrl('k'), Instant::now());
    for letter in "new project".chars() {
        app.key(&Key::Char(letter), Instant::now());
    }
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    assert_eq!(app.route(), &Route::Home);
    let shown = text(&mut app, 120);
    assert!(shown.contains("Cancel"), "{shown}");
}

#[test]
fn an_option_row_is_picked_and_sent_from_the_keyboard() {
    let mut app = questions();
    focus_on(&mut app, "SQLite");
    app.key(&Key::Enter, Instant::now());
    settle(&mut app);
    focus_on(&mut app, "Answer");
    let rested = Instant::now() + Duration::from_millis(ACT_DWELL_MS);
    app.key(&Key::Enter, rested);
    settle(&mut app);
    text(&mut app, 90);
    app.key(&Key::Char('y'), seen());
    let (_, _, capability, input) = confirmed(&mut app).expect("the call is confirmed");
    assert_eq!(capability, "questions.answer");
    assert_eq!(input["picks"], json!([0]), "{input}");
}

/// The client with one call of a home page waiting for the session's ask.
fn waiting() -> (App, u64, u64) {
    let mut app = App::new(Places::shipped(), arrows(), Instant::now());
    app.pump(Instant::now());
    let call = app.effects().into_iter().find_map(|effect| match effect {
        Effect::Call { page, call, .. } => Some((page, call.id)),
        _ => None,
    });
    let (page, call) = call.expect("a home page reads something");
    (app, page, call)
}

fn sheet(kind: &str, review: bool) -> Value {
    json!({ "ticket": 7, "kind": kind, "action": "Move your projects folder",
        "words": "Your projects move there.", "rows": [], "review": review })
}

fn settled(app: &mut App) -> Vec<(bool, Option<String>)> {
    let effects = app.effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            Effect::Settle {
                approve, folder, ..
            } => Some((approve, folder)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_key_is_handed_over_once_after_a_seen_enter_and_is_in_no_effect() {
    let (mut app, page, call) = waiting();
    assert!(app.ask(page, call, &sheet("secret", false), Instant::now()));
    text(&mut app, 90);
    app.key(&Key::paste("sk-CANARY-91".to_owned()), Instant::now());
    app.key(&Key::Enter, Instant::now());
    assert!(app.asking(), "an Enter typed before the prompt was seen");
    app.key(&Key::paste("two\nlines".to_owned()), seen());
    assert!(text(&mut app, 90).contains("one line"));
    app.key(&Key::paste("x".repeat(2_000)), seen());
    assert!(text(&mut app, 90).contains("longer than a key"));
    app.key(&Key::Enter, seen());
    let effects = app.effects();
    assert!(!format!("{effects:?}").contains("CANARY"), "{effects:?}");
    assert!(matches!(
        effects.as_slice(),
        [Effect::Settle {
            ticket: 7,
            approve: true,
            folder: None,
            ..
        }]
    ));
    assert_eq!(
        app.take_key(7).as_deref().map(String::as_str),
        Some("sk-CANARY-91")
    );
    assert_eq!(app.take_key(7), None);
    assert!(!app.asking());
}

#[cfg(unix)]
#[test]
fn a_reviewed_folder_waits_for_a_second_yes() {
    let (mut app, page, call) = waiting();
    assert!(app.ask(page, call, &sheet("folder", true), Instant::now()));
    text(&mut app, 90);
    app.key(&Key::paste("/tmp/next".to_owned()), seen());
    app.key(&Key::Enter, seen());
    assert!(settled(&mut app).is_empty());
    app.key(&Key::Char('y'), seen());
    assert!(settled(&mut app).is_empty(), "the review was not drawn yet");
    assert!(text(&mut app, 90).contains("Folder: /tmp/next"));
    app.key(&Key::Char('y'), seen());
    assert_eq!(settled(&mut app), [(true, Some("/tmp/next".to_owned()))]);
}

#[test]
fn an_ask_left_too_long_is_declined_and_an_unknown_one_is_not_taken() {
    let (mut app, page, call) = waiting();
    assert!(!app.ask(page, call, &sheet("password", false), Instant::now()));
    assert!(!app.ask(page + 99, call, &sheet("confirm", false), Instant::now()));
    assert!(app.ask(page, call, &sheet("confirm", false), Instant::now()));
    app.pump(Instant::now() + ASK_WAIT_MAX);
    assert_eq!(settled(&mut app), [(false, None)]);
    assert!(!app.asking());
}

#[test]
fn a_change_to_what_a_shown_page_reads_makes_the_client_busy_again() {
    let mut app = questions();
    assert!(!app.busy());
    let watches = app.watches();
    let watched: Vec<Value> = watches
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|one| one["kinds"].as_array().cloned().unwrap_or_default())
        .collect();
    assert!(!watched.is_empty(), "the questions page watches something");
    app.feed(&json!({ "link": { "state": "connected" }, "kinds": watched }));
    assert!(app.busy());
}

#[test]
fn an_ask_waits_for_as_long_as_the_owner_types_and_no_longer_than_the_host_does() {
    let (mut app, page, call) = waiting();
    let raised = Instant::now();
    assert!(app.ask(page, call, &sheet("secret", false), raised));
    text(&mut app, 90);
    let typed = raised + ASK_WAIT_MAX - Duration::from_secs(1);
    app.key(&Key::Char('s'), typed);
    app.pump(raised + ASK_WAIT_MAX);
    assert!(settled(&mut app).is_empty(), "the owner was typing");
    app.key(
        &Key::Char('k'),
        raised + ASK_HELD_MAX - Duration::from_secs(1),
    );
    app.pump(raised + ASK_HELD_MAX);
    assert_eq!(settled(&mut app), [(false, None)]);
}

#[test]
fn what_is_typed_after_an_ask_lapsed_reaches_no_page() {
    let (mut app, page, call) = waiting();
    assert!(app.ask(page, call, &sheet("secret", false), Instant::now()));
    text(&mut app, 90);
    app.key(&Key::Char('s'), Instant::now());
    let late = Instant::now() + ASK_WAIT_MAX;
    app.pump(late);
    assert_eq!(settled(&mut app), [(false, None)]);
    assert!(app.asking());
    let shown = text(&mut app, 90);
    assert!(
        shown.contains("Nothing was added") && shown.contains("Esc"),
        "{shown}"
    );
    app.key(&Key::paste("k-CANARY".to_owned()), late);
    app.key(&Key::Enter, late);
    assert!(app.asking());
    assert!(!text(&mut app, 90).contains("CANARY"));
    app.key(&Key::Esc, late);
    assert!(!app.asking());
    assert!(!text(&mut app, 90).contains("CANARY"));
    assert!(app.effects().is_empty());
}

#[test]
fn a_folder_path_that_is_too_long_is_not_called_a_key() {
    let (mut app, page, call) = waiting();
    assert!(app.ask(page, call, &sheet("folder", false), Instant::now()));
    text(&mut app, 90);
    app.key(&Key::paste(format!("/{}", "x".repeat(5_000))), seen());
    let shown = text(&mut app, 90);
    assert!(shown.contains("longer than a folder path"), "{shown}");
    assert!(!shown.contains("a key can be"), "{shown}");
}
