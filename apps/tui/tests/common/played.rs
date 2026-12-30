//! The shipped pages drawn over a host the row plays, driven by keys.

#![allow(dead_code)]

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

fn question(id: u32) -> Value {
    json!({ "id": id.to_string(), "project": "p1", "asker": "agent:7", "asker_task": "Fix the cart",
        "question": format!("Which store, round {id}?"), "kind": "single",
        "options": ["SQLite", "Postgres"], "recommended": "SQLite", "context": null,
        "status": "pending", "version": "3", "answer": null, "created": "1000", "settled": null,
        "closed_by": null })
}

fn agent(id: &str, task: &str) -> Value {
    json!({ "id": id, "project": "p1", "harness": "claude-code", "task": task, "state": "running",
        "branch": "agent/x", "base": "b", "target": "main", "terminal": false, "started_ms": "1000",
        "session": false })
}

/// What the played host answers, and whether the hidden page's reads are held or refused.
#[derive(Default)]
pub struct Host {
    pub held: bool,
    pub refused: bool,
    pub task: Option<String>,
    pub paths: Option<Vec<String>>,
    pub searched: Vec<String>,
    /// The id of the one waiting question, none without one.
    pub question: Option<u32>,
    pub made: Vec<(String, Value)>,
    /// Whole replies by their capability, given instead of the host's own.
    pub replies: Vec<(&'static str, Value)>,
}

impl Host {
    pub fn answer(&mut self, capability: &str, input: &Value) -> Value {
        let task = self.task.clone().unwrap_or_else(|| "Fix the cart".into());
        self.made.push((capability.to_owned(), input.clone()));
        if let Some((_, reply)) = self.replies.iter().find(|(name, _)| *name == capability) {
            return reply.clone();
        }
        let ok = match capability {
            "questions.list" => {
                let items: Vec<Value> = self.question.iter().map(|id| question(*id)).collect();
                json!({ "items": items, "next": null })
            }
            "questions.dismiss" | "questions.answer" => json!("settled"),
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

pub struct Client {
    pub app: App,
    pub host: Host,
}

impl Client {
    pub fn new(host: Host) -> Self {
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
    pub fn settle(&mut self) {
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

    /// Takes one key typed after any dwell a draw of [`Client::settle`] could have set.
    pub fn press(&mut self, key: Key) {
        let later = Instant::now() + Duration::from_millis(3 * ACT_DWELL_MS);
        self.app.key(&key, later);
        self.settle();
    }

    pub fn type_in(&mut self, words: &str) {
        for letter in words.chars() {
            self.press(Key::Char(letter));
        }
    }

    pub fn text(&mut self, width: u16, height: u16) -> String {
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
    pub fn choose(&mut self, words: &str) {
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

pub fn ledger(tab: &str) -> Route {
    Route::Project {
        id: "p1".into(),
        tab: tab.into(),
    }
}
