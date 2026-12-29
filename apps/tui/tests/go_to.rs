//! Go to's running agents and files over the shipped pages and a played host.

use std::time::{Duration, Instant};

use crazyagent_tui::app::places::Places;
use crazyagent_tui::app::route::Route;
use crazyagent_tui::app::{ACT_DWELL_MS, App, Effect, screen};
use crazyagent_tui::glyphs::UNICODE;
use crazyagent_tui::keys::Key;
use crazyagent_tui::theme::{Appearance, Colors, Depth, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};

const PUMPS_MAX: usize = 2_000;
const PRINTED: &str = "eyJ0eXBlIjoicmVzdWx0IiwicmVzdWx0IjoiSMOpbGxvIGZyb20gdGhlIGFnZW50In0K";

fn agent(id: &str, task: &str) -> Value {
    json!({ "id": id, "project": "p1", "harness": "claude-code", "task": task, "state": "running",
        "branch": "agent/x", "base": "b", "target": "main", "terminal": false, "started_ms": "1000",
        "session": false })
}

/// What the played host answers, and whether the hidden page's reads are held or refused.
#[derive(Default)]
struct Host {
    held: bool,
    refused: bool,
    task: Option<String>,
    paths: Option<Vec<String>>,
    searched: Vec<String>,
    held_calls: Vec<(u64, u64)>,
}

impl Host {
    fn answer(&mut self, capability: &str, input: &Value) -> Value {
        let task = self.task.clone().unwrap_or_else(|| "Fix the cart".into());
        let ok = match capability {
            "projects.cards" => json!({ "cards": [{ "id": "p1", "name": "Ledger",
                "folder": "ledger", "path": "/tmp/ledger", "added": "1000" }], "more": false }),
            "agent_desk.counts" => json!({ "more": false, "places": [], "items": [
                { "project": "p1", "running": 1, "stopped": 0, "finished": 0 }] }),
            "agent_desk.list" => json!({ "more": false, "items": [agent("ag-1", &task)] }),
            "project_policy.files" => {
                let query = input["query"].as_str().unwrap_or("").to_owned();
                self.searched.push(query);
                let paths = self.paths.clone();
                let paths = paths.unwrap_or_else(|| vec!["src/main.rs".into()]);
                json!({ "paths": paths, "more": false, "left_out": 0 })
            }
            "agent_desk.repository" => {
                json!({ "state": "ready", "files": 0, "commit": [], "left_out": [], "digest": "" })
            }
            "agent_desk.finished" | "agent_desk.leftovers" => {
                json!({ "items": [], "more": false })
            }
            "agent_desk.output" if input["from"] == "0" => {
                json!({ "data": PRINTED, "next": "9", "ended": false, "dropped": "0" })
            }
            "agent_desk.output" => {
                json!({ "data": "", "next": "9", "ended": false, "dropped": "0" })
            }
            "agent_desk.given" => json!({ "chunks": [], "more": false, "unsent": false }),
            "harness.list" => json!([{ "id": "claude-code", "name": "c", "path": "/bin/c",
                "version": null, "chosen": false }]),
            "model.pick" => json!({ "account": "1", "model": "" }),
            _ => return json!({ "refused": { "kind": "failed", "code": "not_played" } }),
        };
        json!({ "ok": ok })
    }
}

struct Client {
    app: App,
    host: Host,
}

impl Client {
    fn new(host: Host) -> Self {
        let arrows = ui::Arrows {
            left: "<".into(),
            right: ">".into(),
            up: "^".into(),
            down: "v".into(),
        };
        let app = App::new(Places::shipped(), arrows, Instant::now());
        let mut client = Self { app, host };
        client.settle();
        client
    }

    /// Runs the pages until none waits for anything this host still owes.
    fn settle(&mut self) {
        let mut quiet = 0;
        for _ in 0..PUMPS_MAX {
            let later = Instant::now() + Duration::from_millis(ACT_DWELL_MS + 1);
            self.app.pump(later);
            let effects = self.app.effects();
            quiet = if effects.is_empty() { quiet + 1 } else { 0 };
            for effect in effects {
                let Effect::Call {
                    page, plugin, call, ..
                } = effect
                else {
                    continue;
                };
                let hidden = plugin == "projects-ui"
                    && matches!(call.capability.as_str(), "agent_desk.counts");
                if hidden && self.host.held {
                    self.host.held_calls.push((page, call.id));
                    continue;
                }
                let reply = if hidden && self.host.refused {
                    json!({ "refused": { "kind": "failed", "code": "sdk_transport_failed" } })
                } else {
                    self.host.answer(&call.capability, &call.input)
                };
                self.app.reply(page, call.id, &reply, false);
            }
            if !self.app.busy() || quiet > 50 {
                return;
            }
            std::thread::yield_now();
        }
        panic!("the pages did not settle");
    }

    fn press(&mut self, key: Key) {
        let later = Instant::now() + Duration::from_millis(ACT_DWELL_MS + 1);
        self.app.key(&key, later);
        self.settle();
    }

    fn type_in(&mut self, words: &str) {
        for letter in words.chars() {
            self.press(Key::Char(letter));
        }
    }

    fn text(&mut self, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let theme = Theme::new(Depth::NoColor, Colors::Dark, Appearance::Dark);
        screen::draw(&mut self.app, &mut buffer, area, &theme, &UNICODE);
        let rows = (0..height).map(|y| {
            let row = (0..width).map(|x| buffer[(x, y)].symbol().to_owned());
            row.collect::<String>().trim_end().to_owned()
        });
        rows.collect::<Vec<_>>().join("\n")
    }

    /// Moves Go to's cursor down until it rests on a row that says the words, then opens it.
    fn choose(&mut self, words: &str) {
        for _ in 0..30 {
            let shown = self.text(90, 40);
            let on = shown.lines().find(|line| line.starts_with('▸'));
            if on.is_some_and(|line| line.contains(words)) {
                return self.press(Key::Enter);
            }
            self.press(Key::Down);
        }
        panic!("no row says {words}: {}", self.text(90, 40));
    }
}

fn ledger(tab: &str) -> Route {
    Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    }
}

fn in_ledger(host: Host) -> Client {
    let mut client = Client::new(host);
    client.app.go(ledger("questions"), Instant::now());
    client.settle();
    client.press(Key::Ctrl('k'));
    client
}

#[test]
fn go_to_lists_the_running_agents_and_the_files_that_match_under_the_places() {
    let mut client = in_ledger(Host::default());
    let shown = client.text(90, 40);
    assert!(shown.contains("Fix the cart  Agent in Ledger"), "{shown}");
    assert!(!shown.contains("File"), "{shown}");
    client.type_in("ma");
    let shown = client.text(90, 40);
    assert!(shown.contains("src/main.rs  File"), "{shown}");
    assert!(!shown.contains("Fix the cart"), "{shown}");
    assert_eq!(client.host.searched.last().map(String::as_str), Some("ma"));
}

#[test]
fn keys_typed_while_the_hidden_page_works_are_searched_once_it_is_free() {
    let mut client = in_ledger(Host::default());
    let now = Instant::now();
    for letter in "main".chars() {
        client.app.key(&Key::Char(letter), now);
        client.app.pump(now);
    }
    client.settle();
    assert_eq!(
        client.host.searched.last().map(String::as_str),
        Some("main")
    );
    assert!(client.text(90, 40).contains("src/main.rs  File"));
}

#[test]
fn a_chosen_agent_opens_its_project_with_the_agent_picked() {
    let mut client = Client::new(Host::default());
    client.press(Key::Ctrl('k'));
    client.type_in("cart");
    client.choose("Agent in Ledger");
    assert_eq!(client.app.route(), &ledger("agents"));
    let shown = client.text(100, 60);
    assert!(shown.contains("Message to the agent"), "{shown}");
}

#[test]
fn a_chosen_file_is_tagged_in_the_task_box_of_its_project() {
    let mut client = in_ledger(Host {
        paths: Some(vec!["docs/a b.md".into()]),
        ..Host::default()
    });
    client.type_in("md");
    client.choose("docs/a b.md  File");
    assert_eq!(client.app.route(), &ledger("agents"));
    let shown = client.text(100, 60);
    assert!(shown.contains("@\"docs/a b.md\""), "{shown}");
}

#[test]
fn a_held_or_refused_page_leaves_the_places_listed_and_usable() {
    for (held, refused) in [(true, false), (false, true)] {
        let mut client = Client::new(Host::default());
        client.app.go(ledger("questions"), Instant::now());
        client.settle();
        (client.host.held, client.host.refused) = (held, refused);
        client.press(Key::Ctrl('k'));
        let shown = client.text(90, 40);
        assert!(shown.contains("Ledger / Agents"), "{held} {shown}");
        assert!(!shown.contains("Agent in"), "{held} {shown}");
        client.type_in("home");
        client.press(Key::Enter);
        assert_eq!(client.app.route(), &Route::Home, "{held}");
    }
}

#[test]
fn a_hostile_name_reaches_the_terminal_without_its_controls() {
    let mut client = in_ledger(Host {
        task: Some("cart\u{1b}]52;c;eA==\u{7}\u{202e}evil".into()),
        paths: Some(vec!["cart\u{1b}[2J\u{202e}.rs".into()]),
        ..Host::default()
    });
    client.type_in("cart");
    let shown = client.text(90, 40);
    for refused in ['\u{1b}', '\u{7}', '\u{202e}'] {
        assert!(!shown.contains(refused), "{refused:?}");
    }
}

#[test]
fn the_row_under_the_cursor_stays_in_sight_on_a_short_screen() {
    let paths = (0..8).map(|at| format!("src/file{at}.rs")).collect();
    let mut client = in_ledger(Host {
        paths: Some(paths),
        ..Host::default()
    });
    client.type_in("file");
    for _ in 0..20 {
        client.press(Key::Down);
    }
    let shown = client.text(60, 10);
    assert!(shown.contains("▸ src/file7.rs"), "{shown}");
    assert!(shown.contains("Esc closes"), "{shown}");
}

#[test]
fn closing_go_to_drops_the_hidden_page_and_its_rows() {
    let mut client = in_ledger(Host::default());
    client.press(Key::Esc);
    assert!(client.app.go_to_matches().is_empty());
    let shown = client.text(100, 60);
    assert!(!shown.contains("Agent in Ledger"), "{shown}");
    assert!(!shown.contains("Search"), "{shown}");
}
